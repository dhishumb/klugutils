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
            // The tap's own connection to the app: the tap shows the
            // request, with the real client.
            Output::Flow(f)
                if f.direction == crate::model::Direction::Inbound
                    && hub.is_tap_client(f.remote) => {}
            Output::Flow(f) => {
                hub.captured_flow(&f);
                hub.emit(Event::Flow(f));
            }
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

/// The loopback interface's name.
const LOOPBACK: &str = if cfg!(target_os = "linux") {
    "lo"
} else {
    "lo0"
};

/// Linux: one capture helper (see [`crate::capture_helper`]) reading one
/// interface, its packets read from its standard output.
#[cfg(target_os = "linux")]
mod helper {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::process::{Child, ChildStdout, Command, Stdio};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::{Attribute, Hub, Tracker, apply, lock};
    use crate::capture::Pipeline;
    use crate::capture_helper::{Decoder, parse_header};
    use crate::model::now_ms;
    use crate::net::packet::LinkType;

    pub(super) struct Helper {
        child: Child,
        out: ChildStdout,
        link: LinkType,
        /// Bytes after the header line, read with it.
        rest: Vec<u8>,
    }

    /// Wait up to `ms` for `fd` to be readable. `false` on timeout.
    fn readable(fd: i32, ms: i32) -> bool {
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        unsafe { libc::poll(&mut p, 1, ms) > 0 }
    }

    /// The helper's own words, once it has exited.
    fn complaint(child: &mut Child) -> String {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        let line = err
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.strip_prefix("earwig-capture: ").unwrap_or(l).to_string());
        line.unwrap_or_else(|| "the capture helper stopped".to_string())
    }

    fn stop(child: &mut Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Start the helper on `dev` and read its header (5 s at most).
    pub(super) fn spawn(dev: &str) -> Result<Helper, String> {
        let mut child = Command::new(crate::install::HELPER)
            .arg(dev)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start the capture helper: {e}"))?;
        let Some(mut out) = child.stdout.take() else {
            stop(&mut child);
            return Err("the capture helper has no output".into());
        };
        let fd = out.as_raw_fd();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut head = Vec::new();
        let mut buf = [0u8; 4096];
        let nl = loop {
            if let Some(i) = head.iter().position(|b| *b == b'\n') {
                break i;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || head.len() > 256 {
                stop(&mut child);
                return Err("the capture helper did not start".into());
            }
            if !readable(fd, left.as_millis().min(500) as i32) {
                continue;
            }
            match out.read(&mut buf) {
                Ok(0) | Err(_) => {
                    let _ = child.wait();
                    return Err(complaint(&mut child));
                }
                Ok(n) => head.extend_from_slice(&buf[..n]),
            }
        };
        let line = String::from_utf8_lossy(&head[..=nl]).into_owned();
        let dlt = match parse_header(&line) {
            Ok(d) => d,
            Err(e) => {
                stop(&mut child);
                return Err(e);
            }
        };
        let Some(link) = LinkType::from_dlt(dlt) else {
            stop(&mut child);
            return Err(format!("unsupported link type {dlt}"));
        };
        Ok(Helper {
            child,
            out,
            link,
            rest: head[nl + 1..].to_vec(),
        })
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            stop(&mut self.child);
        }
    }

    /// Read packets from the helper until `stop` says so or it ends.
    pub(super) fn pump(
        h: &mut Helper,
        pipeline: &Mutex<Pipeline>,
        attr: &mut dyn Attribute,
        hub: &Hub,
        tracker: &Mutex<Tracker>,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let fd = h.out.as_raw_fd();
        let mut dec = Decoder::new();
        dec.push(&std::mem::take(&mut h.rest));
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            {
                let mut pl = lock(pipeline);
                while let Some((ts, data)) = dec.next_frame()? {
                    pl.packet(ts, h.link, data, attr);
                }
                let outputs = pl.drain();
                drop(pl);
                apply(hub, tracker, outputs);
            }
            if stop() {
                return Ok(());
            }
            if !readable(fd, 200) {
                let outputs = {
                    let mut pl = lock(pipeline);
                    pl.tick(now_ms());
                    pl.drain()
                };
                apply(hub, tracker, outputs);
                continue;
            }
            match h.out.read(&mut buf) {
                Ok(0) | Err(_) => {
                    let _ = h.child.wait();
                    return Err(complaint(&mut h.child));
                }
                Ok(n) => dec.push(&buf[..n]),
            }
        }
    }
}

/// How one interface is read: libpcap in this process, or (Linux) the
/// capture helper.
enum Source {
    Pcap(pcap::Capture<pcap::Active>),
    #[cfg(target_os = "linux")]
    Helper(helper::Helper),
}

/// Open `dev` the way this machine allows: in this process when it may
/// capture, else through the capture helper (Linux).
fn open_source(device: &str) -> Result<Source, String> {
    #[cfg(target_os = "linux")]
    if !platform::self_can_capture() && platform::helper_usable() {
        return helper::spawn(device).map(Source::Helper);
    }
    open(device).map(Source::Pcap)
}

fn open(device: &str) -> Result<pcap::Capture<pcap::Active>, String> {
    let mut cap = pcap::Capture::from_device(device)
        .map_err(|e| e.to_string())?
        .promisc(false)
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
    let mut devices = vec![LOOPBACK.to_string()];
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
        let mut source = match open_source(&dev) {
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
                let res = match &mut source {
                    Source::Pcap(cap) => pump(cap, &pipeline2, &mut attr, &hub2, &tracker2, &stop),
                    #[cfg(target_os = "linux")]
                    Source::Helper(h) => {
                        helper::pump(h, &pipeline2, &mut attr, &hub2, &tracker2, &stop)
                    }
                };
                if let Err(e) = res {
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
