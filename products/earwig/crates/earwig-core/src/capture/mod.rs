//! From captured frames to flows: attribution to the watched process,
//! TCP reassembly, HTTP/1.x, HTTP/2 and gRPC decoding ([`crate::decode`]),
//! TLS SNI and DNS naming.
//!
//! This part is pure (no libpcap): [`Pipeline::packet`] takes a frame and
//! its link type and produces [`Output`]s. The live capture loop (cargo
//! feature `pcap`) and the tests both drive it. Every table here is
//! bounded.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::aging::AgedMap;
use crate::aws_ranges::AwsRanges;
use crate::decode::{self, AppDecoder, Flows, Out};
use crate::model::{ConnState, Direction, Flow, FlowKind, HostSource, Millis, Protocol};
use crate::net::http;
use crate::net::packet::{LinkType, Segment, parse_frame};
use crate::net::reasm::{Chunk, Reassembler};
use crate::net::{dns, tls};
use crate::services;

/// The watched process's side of a socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub pid: u32,
    pub connection_id: Option<u64>,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub direction: Direction,
    /// The connection's hostname so far.
    pub host: Option<String>,
}

/// Decides whether a packet belongs to the watched process.
pub(crate) trait Attribute {
    /// The owner of the socket with these endpoints (either may be the
    /// local one). `opening` is a TCP SYN without ACK: a new connection,
    /// worth a closer look.
    fn attribute(
        &mut self,
        protocol: Protocol,
        src: SocketAddr,
        dst: SocketAddr,
        opening: bool,
        ts: Millis,
    ) -> Option<Owner>;
}

/// What the pipeline learned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Output {
    /// A new or updated flow (upsert by id).
    Flow(Box<Flow>),
    /// A DNS answer: `ip` is `name`.
    DnsName { ip: IpAddr, name: String },
    /// A hostname for one connection (TLS SNI, HTTP Host).
    ConnHost {
        connection_id: u64,
        name: String,
        source: HostSource,
    },
    /// Capture's view of a connection's state and payload bytes.
    ConnUpdate {
        connection_id: u64,
        state: ConnState,
        bytes_in: u64,
        bytes_out: u64,
        ts: Millis,
    },
}

/// Tracked TCP connections.
pub const MAX_CONNS: usize = 4096;
/// Tracked UDP sockets.
const MAX_UDP: usize = 1024;
/// DNS names remembered.
const MAX_NAMES: usize = 8192;
/// Unattributed endpoints remembered (so they are not looked up again
/// for every packet).
const MAX_IGNORED: usize = 16_384;
/// How long an unattributed endpoint pair is ignored.
const IGNORE_MS: u64 = 2_000;
/// TCP connections and UDP sockets with no packets for this long are
/// forgotten.
const IDLE_MS: u64 = 10 * 60 * 1000;
/// UDP flows end after this long without a datagram.
const UDP_IDLE_MS: u64 = 60 * 1000;
/// Byte-count updates of TCP/TLS/UDP flows: at most this often.
const UPDATE_EVERY_MS: u64 = 1000;
/// Bytes of an undecoded payload kept as its preview.
const PREVIEW: usize = 256;

type Key = (Protocol, SocketAddr, SocketAddr);

#[derive(Debug)]
enum Proto {
    /// No payload yet.
    Unknown,
    /// HTTP/1.x, HTTP/2 or gRPC.
    App(Box<AppDecoder>),
    /// Waiting for the ClientHello.
    TlsHello(Vec<u8>),
    /// Not decoded further (TLS after its hello, other protocols).
    Opaque,
}

#[derive(Debug)]
struct TcpConn {
    owner: Owner,
    /// Data sent by the watched process.
    up: Reassembler,
    /// Data received by the watched process.
    down: Reassembler,
    proto: Proto,
    /// The connection-level flow (undecoded TCP and TLS).
    flow: Option<Flow>,
    flow_dirty: bool,
    flow_sent_ms: Millis,
    state: ConnState,
    fin_up: bool,
    fin_down: bool,
    bytes_in: u64,
    bytes_out: u64,
    packets: u64,
    first_ms: Millis,
    last_ms: Millis,
    conn_dirty: bool,
    conn_sent_ms: Millis,
    /// The connection's SYN was seen (capture did not join mid-stream).
    saw_syn: bool,
}

impl TcpConn {
    /// Is the client the watched process?
    fn local_is_client(&self) -> bool {
        self.owner.direction == Direction::Outbound
    }
}

#[derive(Debug)]
struct UdpSock {
    flow: Flow,
    dirty: bool,
    sent_ms: Millis,
    last_ms: Millis,
}

/// How a [`Pipeline`] decodes.
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineOptions {
    /// Keep credentials in decoded headers instead of redacting them.
    pub reveal: bool,
    /// Connections to this address (earwig's own HTTPS proxy) are counted
    /// but not decoded: the proxy reports their contents.
    pub skip_remote: Option<SocketAddr>,
}

/// Packets in, outputs out. One per session (shared by the capture
/// threads of its interfaces).
pub(crate) struct Pipeline {
    tcp: HashMap<Key, TcpConn>,
    udp: HashMap<Key, UdpSock>,
    /// Sniffed DNS answers; a name goes a day after its last answer.
    names: AgedMap<IpAddr, String>,
    ignored: HashMap<Key, Millis>,
    ranges: Option<Arc<AwsRanges>>,
    /// Flow ids, shared with anything else that makes flows for the
    /// session (the proxy).
    ids: Arc<AtomicU64>,
    opts: PipelineOptions,
    last_tick: Millis,
    out: Vec<Output>,
    /// Packets seen and packets attributed, for diagnostics.
    pub(crate) seen: u64,
    pub(crate) matched: u64,
}

impl Pipeline {
    #[cfg(test)]
    pub(crate) fn new(ranges: Option<Arc<AwsRanges>>) -> Pipeline {
        Pipeline::with(
            ranges,
            Arc::new(AtomicU64::new(1)),
            PipelineOptions::default(),
        )
    }

    pub(crate) fn with(
        ranges: Option<Arc<AwsRanges>>,
        ids: Arc<AtomicU64>,
        opts: PipelineOptions,
    ) -> Pipeline {
        Pipeline {
            tcp: HashMap::new(),
            udp: HashMap::new(),
            names: AgedMap::new(MAX_NAMES),
            ignored: HashMap::new(),
            ranges,
            ids,
            opts,
            last_tick: 0,
            out: Vec::new(),
            seen: 0,
            matched: 0,
        }
    }

    /// Outputs produced since the last call.
    pub(crate) fn drain(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    fn flow_id(&mut self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Handle one captured frame.
    pub(crate) fn packet(
        &mut self,
        ts: Millis,
        link: LinkType,
        frame: &[u8],
        attr: &mut dyn Attribute,
    ) {
        self.seen += 1;
        let Some(seg) = parse_frame(link, frame) else {
            return;
        };
        if seg.protocol == Protocol::Udp && seg.src.port() == 53 {
            self.dns_answer(seg.payload, ts);
        }
        match seg.protocol {
            Protocol::Tcp => self.tcp_segment(ts, &seg, attr),
            Protocol::Udp => self.udp_datagram(ts, &seg, attr),
        }
        if ts >= self.last_tick + 250 {
            self.tick(ts);
        }
    }

    fn dns_answer(&mut self, payload: &[u8], ts: Millis) {
        let Some(answers) = dns::parse_response(payload) else {
            return;
        };
        for a in answers {
            if self.names.get(&a.ip, ts) != Some(&a.name) {
                self.names.insert(a.ip, a.name.clone(), ts);
                self.out.push(Output::DnsName {
                    ip: a.ip,
                    name: a.name,
                });
            }
        }
    }

    /// Find or attribute the socket a segment belongs to. Returns the key
    /// as (protocol, local, remote).
    fn lookup(
        &mut self,
        ts: Millis,
        seg: &Segment<'_>,
        opening: bool,
        attr: &mut dyn Attribute,
    ) -> Option<(Key, Option<Owner>)> {
        let fwd = (seg.protocol, seg.src, seg.dst);
        let rev = (seg.protocol, seg.dst, seg.src);
        let known = |k: &Key| match seg.protocol {
            Protocol::Tcp => self.tcp.contains_key(k),
            Protocol::Udp => self.udp.contains_key(k),
        };
        if known(&fwd) {
            return Some((fwd, None));
        }
        if known(&rev) {
            return Some((rev, None));
        }
        if !opening
            && let Some(t) = self.ignored.get(&fwd)
            && ts < t + IGNORE_MS
        {
            return None;
        }
        match attr.attribute(seg.protocol, seg.src, seg.dst, opening, ts) {
            Some(o) => {
                self.ignored.remove(&fwd);
                Some(((seg.protocol, o.local, o.remote), Some(o)))
            }
            None => {
                if self.ignored.len() >= MAX_IGNORED {
                    self.ignored.clear();
                }
                self.ignored.insert(fwd, ts);
                None
            }
        }
    }

    fn host_for(&self, owner: &Owner) -> Option<String> {
        owner
            .host
            .clone()
            .or_else(|| self.names.peek(&owner.remote.ip()).cloned())
    }

    fn service_for(&self, owner: &Owner, host: Option<&str>) -> Option<crate::model::Service> {
        match owner.direction {
            Direction::Inbound => None,
            Direction::Outbound => services::classify_addr(
                host,
                owner.remote.ip(),
                owner.remote.port(),
                Protocol::Tcp,
                self.ranges.as_deref(),
            ),
        }
    }

    fn new_flow(&mut self, owner: &Owner, protocol: Protocol, kind: FlowKind, ts: Millis) -> Flow {
        let host = self.host_for(owner);
        let service = match protocol {
            Protocol::Tcp => self.service_for(owner, host.as_deref()),
            Protocol::Udp if owner.direction == Direction::Outbound => services::classify_addr(
                host.as_deref(),
                owner.remote.ip(),
                owner.remote.port(),
                Protocol::Udp,
                self.ranges.as_deref(),
            ),
            Protocol::Udp => None,
        };
        Flow {
            id: self.flow_id(),
            connection_id: owner.connection_id,
            ts_ms: ts,
            protocol,
            local: owner.local,
            remote: owner.remote,
            direction: owner.direction,
            kind,
            pid: Some(owner.pid),
            host,
            service,
            ..Flow::default()
        }
    }

    fn evict_tcp(&mut self) {
        if self.tcp.len() < MAX_CONNS {
            return;
        }
        if let Some(k) = self
            .tcp
            .iter()
            .min_by_key(|(_, c)| c.last_ms)
            .map(|(k, _)| *k)
            && let Some(c) = self.tcp.remove(&k)
        {
            let last = c.last_ms;
            self.close_conn(c, last, false);
        }
    }

    fn tcp_segment(&mut self, ts: Millis, seg: &Segment<'_>, attr: &mut dyn Attribute) {
        let opening = seg.flags.syn && !seg.flags.ack;
        // Only connection starts, data and ends are worth attributing; a
        // stray ACK of an unknown connection is not.
        if !opening && seg.wire_len == 0 && !seg.flags.fin && !seg.flags.rst {
            let fwd = (seg.protocol, seg.src, seg.dst);
            let rev = (seg.protocol, seg.dst, seg.src);
            if !self.tcp.contains_key(&fwd) && !self.tcp.contains_key(&rev) {
                return;
            }
        }
        let Some((key, owner)) = self.lookup(ts, seg, opening, attr) else {
            return;
        };
        self.matched += 1;
        if let Some(owner) = owner {
            self.evict_tcp();
            // Traffic through earwig's proxy is reported by the proxy.
            let proto = if self.opts.skip_remote == Some(owner.remote) {
                Proto::Opaque
            } else {
                Proto::Unknown
            };
            self.tcp.insert(
                key,
                TcpConn {
                    owner,
                    up: Reassembler::new(),
                    down: Reassembler::new(),
                    proto,
                    flow: None,
                    flow_dirty: false,
                    flow_sent_ms: 0,
                    state: ConnState::Unknown,
                    fin_up: false,
                    fin_down: false,
                    bytes_in: 0,
                    bytes_out: 0,
                    packets: 0,
                    first_ms: ts,
                    last_ms: ts,
                    conn_dirty: true,
                    conn_sent_ms: 0,
                    saw_syn: false,
                },
            );
        }
        let Some(mut c) = self.tcp.remove(&key) else {
            return;
        };
        let from_local = seg.src == c.owner.local;
        c.packets += 1;
        c.last_ms = ts;
        if seg.flags.syn {
            c.saw_syn = true;
            if from_local {
                c.up.syn(seg.seq);
            } else {
                c.down.syn(seg.seq);
            }
            let st = if seg.flags.ack {
                ConnState::Established
            } else if from_local {
                ConnState::SynSent
            } else {
                ConnState::SynReceived
            };
            if c.state != st {
                c.state = st;
                c.conn_dirty = true;
            }
        }
        if seg.flags.rst {
            self.close_conn(c, ts, true);
            return;
        }
        if seg.wire_len > 0 {
            if from_local {
                c.bytes_out += seg.wire_len as u64;
            } else {
                c.bytes_in += seg.wire_len as u64;
            }
            if c.state != ConnState::Established {
                c.state = ConnState::Established;
            }
            c.conn_dirty = true;
            let chunks = if from_local {
                c.up.push(seg.seq, seg.payload, seg.wire_len)
            } else {
                c.down.push(seg.seq, seg.payload, seg.wire_len)
            };
            self.stream(&mut c, from_local, chunks, ts);
            if let Some(f) = &mut c.flow {
                f.packets = c.packets;
                f.bytes_in = c.bytes_in;
                f.bytes_out = c.bytes_out;
                f.bytes = c.bytes_in + c.bytes_out;
                c.flow_dirty = true;
            }
        }
        if seg.flags.fin {
            if from_local {
                c.fin_up = true;
            } else {
                c.fin_down = true;
            }
            c.state = match (c.fin_up, c.fin_down) {
                (true, true) => ConnState::Closed,
                (true, false) => ConnState::FinWait1,
                _ => ConnState::CloseWait,
            };
            c.conn_dirty = true;
            if c.fin_up && c.fin_down {
                self.close_conn(c, ts, true);
                return;
            }
        }
        self.tcp.insert(key, c);
    }

    /// Feed in-order stream data to whatever decodes this connection.
    fn stream(&mut self, c: &mut TcpConn, from_local: bool, chunks: Vec<Chunk>, ts: Millis) {
        let from_client = from_local == c.local_is_client();
        for chunk in chunks {
            if matches!(c.proto, Proto::Unknown) {
                self.detect(c, from_client, &chunk, ts);
            }
            match &mut c.proto {
                Proto::App(_) => self.app_chunk(c, from_client, &chunk, ts),
                Proto::TlsHello(buf) => {
                    if !from_client {
                        continue;
                    }
                    match &chunk {
                        Chunk::Data(d) => {
                            let room = tls::MAX_HELLO.saturating_sub(buf.len());
                            buf.extend_from_slice(&d[..room.min(d.len())]);
                        }
                        Chunk::Gap(_) => {
                            c.proto = Proto::Opaque;
                            continue;
                        }
                    }
                    match tls::client_hello(buf) {
                        tls::Hello::NeedMore => {}
                        tls::Hello::NotTls => c.proto = Proto::Opaque,
                        tls::Hello::Found { sni, alpn } => {
                            c.proto = Proto::Opaque;
                            if let Some(f) = &mut c.flow {
                                f.alpn = alpn;
                                if let Some(name) = &sni {
                                    f.sni = Some(name.clone());
                                    f.host = Some(name.clone());
                                    f.service = services::classify_addr(
                                        Some(name),
                                        c.owner.remote.ip(),
                                        c.owner.remote.port(),
                                        Protocol::Tcp,
                                        self.ranges.as_deref(),
                                    );
                                }
                                c.flow_dirty = true;
                                // Show the name right away.
                                self.out.push(Output::Flow(Box::new(f.clone())));
                                c.flow_sent_ms = ts;
                                c.flow_dirty = false;
                            }
                            if let (Some(name), Some(id)) = (sni, c.owner.connection_id)
                                && c.owner.direction == Direction::Outbound
                            {
                                c.owner.host = Some(name.clone());
                                self.out.push(Output::ConnHost {
                                    connection_id: id,
                                    name,
                                    source: HostSource::Sni,
                                });
                            }
                        }
                    }
                }
                Proto::Unknown | Proto::Opaque => {}
            }
        }
    }

    /// Decide what a connection speaks from its first bytes.
    fn detect(&mut self, c: &mut TcpConn, from_client: bool, chunk: &Chunk, ts: Millis) {
        let Chunk::Data(d) = chunk else {
            // Joined mid-stream with a hole first: cannot tell.
            self.start_conn_flow(c, FlowKind::Tcp, ts, None);
            c.proto = Proto::Opaque;
            return;
        };
        let settings = decode::Settings {
            client_is_local: c.local_is_client(),
            outbound: c.owner.direction == Direction::Outbound,
            reveal: self.opts.reveal,
            proxied: false,
            decrypted: false,
        };
        if let Some(dec) = AppDecoder::detect(settings, from_client, d, !c.saw_syn) {
            c.proto = Proto::App(Box::new(dec));
        } else if from_client && tls::looks_like_tls(d) {
            self.start_conn_flow(c, FlowKind::Tls, ts, None);
            c.proto = Proto::TlsHello(Vec::new());
        } else {
            let preview = http::printable(&d[..d.len().min(PREVIEW)]);
            self.start_conn_flow(c, FlowKind::Tcp, ts, Some(preview));
            c.proto = Proto::Opaque;
        }
    }

    fn start_conn_flow(
        &mut self,
        c: &mut TcpConn,
        kind: FlowKind,
        ts: Millis,
        preview: Option<String>,
    ) {
        let mut f = self.new_flow(&c.owner, Protocol::Tcp, kind, c.first_ms.min(ts));
        f.preview = preview;
        c.flow = Some(f);
        c.flow_dirty = true;
    }

    fn app_chunk(&mut self, c: &mut TcpConn, from_client: bool, chunk: &Chunk, ts: Millis) {
        let owner = c.owner.clone();
        let Proto::App(dec) = &mut c.proto else {
            return;
        };
        let outs = dec.feed(
            from_client,
            chunk,
            ts,
            &mut Maker {
                p: self,
                owner: &owner,
            },
        );
        self.app_outputs(c, outs);
    }

    /// Turn decoder outputs into pipeline outputs.
    fn app_outputs(&mut self, c: &mut TcpConn, outs: Vec<Out>) {
        for o in outs {
            match o {
                Out::Flow(f) => self.out.push(Output::Flow(f)),
                Out::Host(name) => {
                    if let Some(id) = c.owner.connection_id
                        && c.owner.direction == Direction::Outbound
                    {
                        c.owner.host = Some(name.clone());
                        self.out.push(Output::ConnHost {
                            connection_id: id,
                            name,
                            source: HostSource::HttpHost,
                        });
                    }
                }
                Out::Stopped(why) => {
                    // The rest of the connection is counted as a TCP flow.
                    c.proto = Proto::Opaque;
                    let ts = c.last_ms;
                    let mut f = self.new_flow(&c.owner, Protocol::Tcp, FlowKind::Tcp, ts);
                    f.note = Some(format!("HTTP decoding stopped: {why}"));
                    c.flow = Some(f);
                    c.flow_dirty = true;
                }
            }
        }
    }

    /// The connection ended (or is being forgotten): flush the streams and
    /// send the final flows.
    fn close_conn(&mut self, mut c: TcpConn, ts: Millis, ended: bool) {
        let up = c.up.finish();
        let down = c.down.finish();
        self.stream(&mut c, true, up, ts);
        self.stream(&mut c, false, down, ts);
        let owner = c.owner.clone();
        if let Proto::App(dec) = &mut c.proto {
            let outs = dec.close(
                ts,
                &mut Maker {
                    p: self,
                    owner: &owner,
                },
            );
            self.app_outputs(&mut c, outs);
        }
        if let Some(mut f) = c.flow.take() {
            f.packets = c.packets;
            f.bytes_in = c.bytes_in;
            f.bytes_out = c.bytes_out;
            f.bytes = c.bytes_in + c.bytes_out;
            if ended {
                f.end_ms = Some(ts);
            }
            self.out.push(Output::Flow(Box::new(f)));
        }
        if let Some(id) = c.owner.connection_id {
            self.out.push(Output::ConnUpdate {
                connection_id: id,
                state: if ended { ConnState::Closed } else { c.state },
                bytes_in: c.bytes_in,
                bytes_out: c.bytes_out,
                ts,
            });
        }
    }

    fn udp_datagram(&mut self, ts: Millis, seg: &Segment<'_>, attr: &mut dyn Attribute) {
        let Some((key, owner)) = self.lookup(ts, seg, false, attr) else {
            return;
        };
        self.matched += 1;
        if let Some(owner) = owner {
            if self.udp.len() >= MAX_UDP
                && let Some(k) = self
                    .udp
                    .iter()
                    .min_by_key(|(_, s)| s.last_ms)
                    .map(|(k, _)| *k)
                && let Some(s) = self.udp.remove(&k)
            {
                self.out.push(Output::Flow(Box::new(s.flow)));
            }
            let mut flow = self.new_flow(&owner, Protocol::Udp, FlowKind::Udp, ts);
            flow.preview = Some(http::printable(
                &seg.payload[..seg.payload.len().min(PREVIEW)],
            ));
            self.udp.insert(
                key,
                UdpSock {
                    flow,
                    dirty: true,
                    sent_ms: 0,
                    last_ms: ts,
                },
            );
        }
        let Some(s) = self.udp.get_mut(&key) else {
            return;
        };
        let from_local = seg.src == s.flow.local;
        let n = seg.wire_len as u64;
        if from_local {
            s.flow.bytes_out += n;
        } else {
            s.flow.bytes_in += n;
        }
        s.flow.bytes = s.flow.bytes_in + s.flow.bytes_out;
        s.flow.packets += 1;
        s.flow.end_ms = None;
        s.last_ms = ts;
        s.dirty = true;
    }

    /// Periodic work: send throttled byte-count updates, end idle UDP
    /// flows, forget idle connections. Called by [`Pipeline::packet`] and
    /// by the capture loop when no packets arrive.
    pub(crate) fn tick(&mut self, now: Millis) {
        self.last_tick = now;
        self.names.tick(now);
        let mut idle = Vec::new();
        for (k, c) in self.tcp.iter_mut() {
            if c.flow_dirty
                && now >= c.flow_sent_ms + UPDATE_EVERY_MS
                && let Some(f) = &c.flow
            {
                self.out.push(Output::Flow(Box::new(f.clone())));
                c.flow_dirty = false;
                c.flow_sent_ms = now;
            }
            if c.conn_dirty
                && (now >= c.conn_sent_ms + UPDATE_EVERY_MS || c.conn_sent_ms == 0)
                && let Some(id) = c.owner.connection_id
            {
                self.out.push(Output::ConnUpdate {
                    connection_id: id,
                    state: c.state,
                    bytes_in: c.bytes_in,
                    bytes_out: c.bytes_out,
                    ts: now,
                });
                c.conn_dirty = false;
                c.conn_sent_ms = now;
            }
            if now > c.last_ms + IDLE_MS {
                idle.push(*k);
            }
        }
        for k in idle {
            if let Some(c) = self.tcp.remove(&k) {
                self.close_conn(c, now, false);
            }
        }
        let mut gone = Vec::new();
        for (k, s) in self.udp.iter_mut() {
            if now > s.last_ms + UDP_IDLE_MS {
                s.flow.end_ms = Some(s.last_ms);
                self.out.push(Output::Flow(Box::new(s.flow.clone())));
                gone.push(*k);
            } else if s.dirty && now >= s.sent_ms + UPDATE_EVERY_MS {
                self.out.push(Output::Flow(Box::new(s.flow.clone())));
                s.dirty = false;
                s.sent_ms = now;
            }
        }
        for k in gone {
            self.udp.remove(&k);
        }
        self.ignored.retain(|_, t| now < *t + IGNORE_MS);
    }

    /// Capture is ending: send everything pending. Connections still open
    /// are not marked closed.
    pub(crate) fn finish(&mut self, now: Millis) {
        let keys: Vec<Key> = self.tcp.keys().copied().collect();
        for k in keys {
            if let Some(c) = self.tcp.remove(&k) {
                self.close_conn(c, now, false);
            }
        }
        for (_, s) in self.udp.drain() {
            if s.dirty {
                self.out.push(Output::Flow(Box::new(s.flow)));
            }
        }
    }
}

/// New flows for one connection's decoder.
struct Maker<'a> {
    p: &'a mut Pipeline,
    owner: &'a Owner,
}

impl Flows for Maker<'_> {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow {
        self.p.new_flow(self.owner, Protocol::Tcp, kind, ts)
    }

    fn named(&mut self, f: &mut Flow, host: &str) {
        f.host = Some(host.to_string());
        f.service = services::classify_addr(
            Some(host),
            self.owner.remote.ip(),
            self.owner.remote.port(),
            Protocol::Tcp,
            self.p.ranges.as_deref(),
        );
    }
}

#[cfg(test)]
mod tests;
