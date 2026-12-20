//! Live packet capture for a session (cargo feature `pcap`): libpcap on
//! `lo0` and the default interface, one thread each, feeding a shared
//! [`Pipeline`]; its outputs become `flow` events and update the
//! connection [`Tracker`].

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Finisher;
use super::conns::{Tracker, process_name};
use super::hub::Hub;
use crate::aws_ranges::AwsRanges;
use crate::capture::{Attribute, Output, Owner, Pipeline, PipelineOptions};
use crate::event::{Event, NoticeLevel};
use crate::model::{Connection, Millis, Protocol, now_ms};
use crate::net::packet::LinkType;
use crate::parse::NettopSocket;
use crate::platform;

/// A socket lookup for the given pids (libproc in production).
pub(crate) type Lookup = Box<dyn FnMut(&[u32]) -> Vec<NettopSocket> + Send>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_conns(hub: &Hub, changed: Vec<Connection>) {
    for c in changed {
        hub.emit(Event::Connection(c));
    }
}

/// Attribution backed by the session's connection tracker, with an
/// on-demand socket lookup for connections newer than the last poll.
pub(crate) struct LiveAttr {
    hub: Arc<Hub>,
    tracker: Arc<Mutex<Tracker>>,
    lookup: Lookup,
    last_lookup: Option<Instant>,
    ips_at: Option<Instant>,
    refresh_ips: bool,
}

/// At most one on-demand socket lookup per this interval.
const LOOKUP_EVERY: Duration = Duration::from_millis(2);

impl LiveAttr {
    pub(crate) fn new(
        hub: Arc<Hub>,
        tracker: Arc<Mutex<Tracker>>,
        lookup: Lookup,
        refresh_ips: bool,
    ) -> LiveAttr {
        LiveAttr {
            hub,
            tracker,
            lookup,
            last_lookup: None,
            ips_at: None,
            refresh_ips,
        }
    }
}

impl Attribute for LiveAttr {
    fn attribute(
        &mut self,
        protocol: Protocol,
        src: SocketAddr,
        dst: SocketAddr,
        opening: bool,
        ts: Millis,
    ) -> Option<Owner> {
        if self.refresh_ips
            && self
                .ips_at
                .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
        {
            self.ips_at = Some(Instant::now());
            let ips = platform::local_addrs();
            lock(&self.tracker).set_local_ips(ips);
        }
        let (owner, changed) = lock(&self.tracker).attribute(protocol, src, dst, opening, ts);
        emit_conns(&self.hub, changed);
        if owner.is_some() || !opening {
            return owner;
        }
        // A connection opening that the last poll has not seen: look at
        // the process's sockets right now, while it exists.
        if self.last_lookup.is_some_and(|t| t.elapsed() < LOOKUP_EVERY) {
            return None;
        }
        self.last_lookup = Some(Instant::now());
        let pids = {
            let t = lock(&self.tracker);
            if t.pids.is_empty() {
                vec![self.hub.pid]
            } else {
                t.pids.clone()
            }
        };
        let sockets = (self.lookup)(&pids);
        if sockets.is_empty() {
            return None;
        }
        let changed = lock(&self.tracker).learn(&sockets, ts, process_name);
        emit_conns(&self.hub, changed);
        let (owner, changed) = lock(&self.tracker).attribute(protocol, src, dst, opening, ts);
        emit_conns(&self.hub, changed);
        owner
    }
}

/// Turn pipeline outputs into events and tracker updates.
pub(crate) fn apply(hub: &Hub, tracker: &Mutex<Tracker>, outputs: Vec<Output>) {
    for out in outputs {
        match out {
            // Decoded in-process already (programs earwig started).
            Output::Flow(f) if hub.is_in_process(f.local, f.remote) => {}
            Output::Flow(f) => hub.emit(Event::Flow(f)),
            Output::DnsName { ip, name } => {
                let changed = lock(tracker).set_dns_name(ip, &name, crate::model::now_ms());
                emit_conns(hub, changed);
            }
            Output::ConnHost {
                connection_id,
                name,
                source,
            } => {
                let changed = lock(tracker).set_host(connection_id, &name, source);
                emit_conns(hub, changed);
            }
            Output::ConnUpdate {
                connection_id,
                state,
                bytes_in,
                bytes_out,
                ts,
            } => {
                let changed =
                    lock(tracker).capture_update(connection_id, state, bytes_in, bytes_out, ts);
                emit_conns(hub, changed);
            }
        }
    }
}

fn ts_ms(h: &pcap::PacketHeader) -> Millis {
    let s = u64::try_from(h.ts.tv_sec).unwrap_or(0);
    let us = u64::try_from(h.ts.tv_usec).unwrap_or(0);
    s * 1000 + us / 1000
}

/// Read packets until `stop` says so, the file ends, or an error. Used
/// for live interfaces and for capture files alike.
pub(crate) fn pump<T: pcap::Activated + ?Sized>(
    cap: &mut pcap::Capture<T>,
    pipeline: &Mutex<Pipeline>,
    attr: &mut dyn Attribute,
    hub: &Hub,
    tracker: &Mutex<Tracker>,
    stop: &dyn Fn() -> bool,
) -> Result<(), String> {
    let Some(link) = LinkType::from_dlt(cap.get_datalink().0) else {
        return Err(format!(
            "unsupported link type {:?}",
            cap.get_datalink().get_name().unwrap_or_default()
        ));
    };
    loop {
        if stop() {
            return Ok(());
        }
        let outputs = match cap.next_packet() {
            Ok(p) => {
                let mut pl = lock(pipeline);
                pl.packet(ts_ms(p.header), link, p.data, attr);
                pl.drain()
            }
            Err(pcap::Error::TimeoutExpired) => {
                let mut pl = lock(pipeline);
                pl.tick(now_ms());
                pl.drain()
            }
            Err(pcap::Error::NoMorePackets) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        apply(hub, tracker, outputs);
    }
}

fn open(device: &str) -> Result<pcap::Capture<pcap::Active>, String> {
    let mut cap = pcap::Capture::from_device(device)
        .map_err(|e| e.to_string())?
        .immediate_mode(true)
        .snaplen(65_535)
        .buffer_size(4 << 20)
        .timeout(200)
        .open()
        .map_err(|e| e.to_string())?;
    cap.filter("tcp or udp", true).map_err(|e| e.to_string())?;
    Ok(cap)
}

/// Start capturing for a session. Returns the function that stops
/// capture and flushes what is pending, or `None` when no interface
/// could be opened (a notice says why).
pub(crate) fn start(
    hub: Arc<Hub>,
    tracker: Arc<Mutex<Tracker>>,
    ranges: Arc<AwsRanges>,
    ids: Arc<AtomicU64>,
    opts: PipelineOptions,
) -> Option<Finisher> {
    let mut devices = vec!["lo0".to_string()];
    if let Some(d) = platform::default_interface()
        && !devices.contains(&d)
    {
        devices.push(d);
    }
    let pipeline = Arc::new(Mutex::new(Pipeline::with(Some(ranges), ids, opts)));
    let done = Arc::new(AtomicBool::new(false));
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    let mut opened = Vec::new();
    for dev in devices {
        let mut cap = match open(&dev) {
            Ok(c) => c,
            Err(e) => {
                hub.notice(
                    NoticeLevel::Warn,
                    format!("packet capture on {dev} failed: {e}"),
                );
                continue;
            }
        };
        opened.push(dev.clone());
        let (hub2, tracker2, pipeline2, done2) = (
            Arc::clone(&hub),
            Arc::clone(&tracker),
            Arc::clone(&pipeline),
            Arc::clone(&done),
        );
        let spawned = std::thread::Builder::new()
            .name(format!("earwig-capture-{dev}"))
            .spawn(move || {
                let lookup: Lookup =
                    Box::new(|pids| platform::pid_sockets(pids).unwrap_or_default());
                let mut attr =
                    LiveAttr::new(Arc::clone(&hub2), Arc::clone(&tracker2), lookup, true);
                let stop = || done2.load(Ordering::Acquire) || hub2.stopping();
                if let Err(e) = pump(&mut cap, &pipeline2, &mut attr, &hub2, &tracker2, &stop) {
                    hub2.notice(
                        NoticeLevel::Warn,
                        format!("packet capture on {dev} stopped: {e}"),
                    );
                }
            });
        if let Ok(t) = spawned {
            threads.push(t);
        }
    }
    if threads.is_empty() {
        hub.notice(
            NoticeLevel::Error,
            "packet capture unavailable; showing polled connections only",
        );
        return None;
    }
    hub.notice(
        NoticeLevel::Info,
        format!("packet capture on {}", opened.join(", ")),
    );
    Some(Box::new(move || {
        done.store(true, Ordering::Release);
        for t in threads {
            let _ = t.join();
        }
        let outputs = {
            let mut pl = lock(&pipeline);
            pl.finish(now_ms());
            pl.drain()
        };
        apply(&hub, &tracker, outputs);
    }))
}

#[cfg(test)]
mod tests;
