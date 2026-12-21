//! earwig's side of the interposer: a unix datagram socket the library
//! sends to, and the decoding of its byte streams into Traffic flows
//! (the same [`AppDecoder`] packet capture, the proxy and the tap use).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::proto::{self, Dir, Message, Role};
use crate::decode::{AppDecoder, Flows, Out, Settings};
use crate::model::{Direction, Flow, FlowKind, HostSource, Millis, Protocol, now_ms};
use crate::net::http;
use crate::net::reasm::Chunk;
use crate::net::tls;

/// Connections followed at once; more are ignored (and counted).
pub(crate) const MAX_CONNS: usize = 4096;
/// Bytes of a non-HTTP connection's first message shown as its preview.
const PREVIEW: usize = 256;
/// Receive buffer asked for (the kernel may cap it).
const RCVBUF: libc::c_int = 8 << 20;

/// Where decoded traffic goes (the session, or a test).
pub(crate) trait Sink: Send + Sync {
    fn next_flow_id(&self) -> u64;
    /// Connections earwig itself makes or relays (its proxy, its tap):
    /// not shown twice.
    fn skip(&self, local: SocketAddr, remote: SocketAddr) -> bool;
    /// A connection opened; returns the session's connection id.
    fn opened(
        &self,
        pid: u32,
        local: SocketAddr,
        remote: SocketAddr,
        direction: Direction,
        ts: Millis,
    ) -> Option<u64>;
    fn closed(&self, connection_id: u64, bytes_in: u64, bytes_out: u64, ts: Millis);
    /// A request or TLS hello named the remote host.
    fn named(&self, connection_id: u64, host: &str, source: HostSource);
    fn flow(&self, f: Flow);
    fn hello(&self, pid: u32, ppid: u32, exe: &str);
    fn drops(&self, pid: u32, messages: u64, bytes: u64);
    fn service(&self, host: Option<&str>, remote: SocketAddr) -> Option<crate::model::Service>;
}

/// Decoding state of one connection.
struct Conn {
    pid: u32,
    role: Role,
    local: SocketAddr,
    remote: SocketAddr,
    /// Settled once the first bytes say who the client is.
    client_is_local: Option<bool>,
    connection_id: Option<u64>,
    skip: bool,
    expect: [u64; 2],
    dec: Option<AppDecoder>,
    /// Not HTTP: one flow for the whole connection.
    conn_flow: Option<Flow>,
    tls_hello: Option<Vec<u8>>,
    decided: bool,
    /// The connection carried a flow (so it is not one opaque flow). A
    /// flag, not the ids: a keep-alive connection carries requests for
    /// days.
    any_flow: bool,
    first_ms: Millis,
    /// Descriptors open on this socket (a `dup` or `try_clone` adds one).
    refs: u32,
    /// Bytes in and out over descriptors already closed.
    totals: Option<(u64, u64)>,
    /// The thread writing on it lately (the interposer's `thread`
    /// message): an outbound call's [`Flow::thread`].
    writer: Option<u64>,
}

/// Another descriptor of an open socket (`dup`, `fcntl(F_DUPFD)`,
/// Rust's `try_clone`): its bytes go to the first descriptor's
/// connection. The interposer counts offsets per descriptor, so each
/// direction's are rebased onto the connection's on first use.
struct Alias {
    primary: u32,
    delta: [Option<i64>; 2],
}

impl Conn {
    fn direction(&self) -> Direction {
        match self.client_is_local {
            Some(true) => Direction::Outbound,
            Some(false) => Direction::Inbound,
            None if self.role == Role::Accepted => Direction::Inbound,
            None => Direction::Outbound,
        }
    }

    fn is_client_side(&self, dir: Dir) -> bool {
        match self.client_is_local {
            Some(true) => dir == Dir::Out,
            _ => dir == Dir::In,
        }
    }
}

struct ConnFlows<'a> {
    sink: &'a dyn Sink,
    c: &'a Conn,
}

impl Flows for ConnFlows<'_> {
    fn new_flow(&mut self, kind: FlowKind, ts: Millis) -> Flow {
        new_flow(self.sink, self.c, kind, ts)
    }

    fn named(&mut self, flow: &mut Flow, host: &str) {
        flow.host = Some(host.to_string());
        flow.service = self.sink.service(Some(host), self.c.remote);
    }
}

fn new_flow(sink: &dyn Sink, c: &Conn, kind: FlowKind, ts: Millis) -> Flow {
    Flow {
        id: sink.next_flow_id(),
        connection_id: c.connection_id,
        ts_ms: ts,
        protocol: Protocol::Tcp,
        local: c.local,
        remote: c.remote,
        direction: c.direction(),
        kind,
        pid: Some(c.pid),
        in_process: true,
        service: sink.service(None, c.remote),
        thread: if c.direction() == Direction::Outbound {
            c.writer
        } else {
            None
        },
        ..Flow::default()
    }
}

/// Turns interposer messages into flows and connection updates. Pure:
/// no sockets, so it is tested with hand-made messages.
pub(crate) struct Decoder {
    sink: Arc<dyn Sink>,
    reveal: bool,
    conns: HashMap<(u32, u32), Conn>,
    /// The first descriptor's connection for each socket.
    by_tuple: HashMap<(u32, SocketAddr, SocketAddr), u32>,
    aliases: HashMap<(u32, u32), Alias>,
    /// Connections not followed because [`MAX_CONNS`] were open.
    pub(crate) overflow: u64,
}

fn ms(ts_us: u64) -> Millis {
    if ts_us == 0 { now_ms() } else { ts_us / 1000 }
}

impl Decoder {
    pub(crate) fn new(sink: Arc<dyn Sink>, reveal: bool) -> Decoder {
        Decoder {
            sink,
            reveal,
            conns: HashMap::new(),
            by_tuple: HashMap::new(),
            aliases: HashMap::new(),
            overflow: 0,
        }
    }

    pub(crate) fn handle(&mut self, m: Message) {
        match m {
            Message::Hello { pid, ppid, exe, .. } => self.sink.hello(pid, ppid, &exe),
            Message::Drops {
                pid,
                messages,
                bytes,
            } => self.sink.drops(pid, messages, bytes),
            Message::Open {
                pid,
                conn,
                role,
                local,
                remote,
                ts_us,
                ..
            } => self.open(pid, conn, role, local, remote, ms(ts_us)),
            Message::Data {
                pid,
                conn,
                dir,
                offset,
                bytes,
                skipped,
                ts_us,
            } => self.data(pid, conn, dir, offset, bytes, skipped, ms(ts_us)),
            Message::Close {
                pid,
                conn,
                bytes_in,
                bytes_out,
                ts_us,
            } => self.release((pid, conn), (bytes_in, bytes_out), ms(ts_us)),
            Message::Thread {
                pid, conn, thread, ..
            } => {
                let key = match self.aliases.get(&(pid, conn)) {
                    Some(a) => (pid, a.primary),
                    None => (pid, conn),
                };
                if let Some(c) = self.conns.get_mut(&key) {
                    c.writer = Some(thread);
                }
            }
        }
    }

    /// One descriptor closed: the connection ends with its last one.
    fn release(&mut self, key: (u32, u32), totals: (u64, u64), ts: Millis) {
        let primary = match self.aliases.remove(&key) {
            Some(a) => (key.0, a.primary),
            None => key,
        };
        let Some(c) = self.conns.get_mut(&primary) else {
            return;
        };
        c.refs = c.refs.saturating_sub(1);
        let (i, o) = c.totals.unwrap_or((0, 0));
        c.totals = Some((i + totals.0, o + totals.1));
        if c.refs == 0 {
            let t = c.totals;
            self.close(primary, t, ts);
        }
    }

    fn open(
        &mut self,
        pid: u32,
        conn: u32,
        role: Role,
        local: SocketAddr,
        remote: SocketAddr,
        ts: Millis,
    ) {
        // A reused id (fork, or a missed close): finish the old one.
        if self.aliases.remove(&(pid, conn)).is_none() && self.conns.contains_key(&(pid, conn)) {
            self.close((pid, conn), None, ts);
        }
        // Another descriptor of a socket already followed.
        if let Some(&primary) = self.by_tuple.get(&(pid, local, remote))
            && primary != conn
            && let Some(c) = self.conns.get_mut(&(pid, primary))
        {
            c.refs += 1;
            self.aliases.insert(
                (pid, conn),
                Alias {
                    primary,
                    delta: [None, None],
                },
            );
            return;
        }
        if self.conns.len() >= MAX_CONNS {
            self.overflow += 1;
            return;
        }
        let skip = self.sink.skip(local, remote);
        let mut c = Conn {
            pid,
            role,
            local,
            remote,
            client_is_local: match role {
                Role::Accepted => Some(false),
                Role::Connected => Some(true),
                Role::Found => None,
            },
            connection_id: None,
            skip,
            expect: [0, 0],
            dec: None,
            conn_flow: None,
            tls_hello: None,
            decided: false,
            any_flow: false,
            first_ms: ts,
            refs: 1,
            totals: None,
            writer: None,
        };
        if !skip && role != Role::Found {
            c.connection_id = self.sink.opened(pid, local, remote, c.direction(), ts);
        }
        self.conns.insert((pid, conn), c);
        self.by_tuple.insert((pid, local, remote), conn);
    }

    #[allow(clippy::too_many_arguments)]
    fn data(
        &mut self,
        pid: u32,
        conn: u32,
        dir: Dir,
        offset: u64,
        bytes: Vec<u8>,
        skipped: u64,
        ts: Millis,
    ) {
        let sink = Arc::clone(&self.sink);
        let reveal = self.reveal;
        let d = usize::from(dir == Dir::Out);
        let mut offset = offset;
        let key = match self.aliases.get_mut(&(pid, conn)) {
            Some(a) => {
                let Some(c) = self.conns.get(&(pid, a.primary)) else {
                    return;
                };
                let delta = *a.delta[d].get_or_insert(c.expect[d] as i64 - offset as i64);
                offset = (offset as i64 + delta).max(0) as u64;
                (pid, a.primary)
            }
            None => (pid, conn),
        };
        let Some(c) = self.conns.get_mut(&key) else {
            return;
        };
        if c.skip {
            return;
        }
        let mut chunks: Vec<Chunk> = Vec::new();
        if offset > c.expect[d] {
            let gap = offset - c.expect[d];
            chunks.push(Chunk::Gap(u32::try_from(gap).unwrap_or(u32::MAX)));
        }
        let mut bytes = bytes;
        if offset < c.expect[d] {
            // Overlaps what was fed already (two threads on one socket):
            // keep only the new part.
            let dup = usize::try_from(c.expect[d] - offset).unwrap_or(usize::MAX);
            if dup >= bytes.len() && skipped == 0 {
                return;
            }
            bytes.drain(..dup.min(bytes.len()));
        }
        let len = if skipped > 0 {
            skipped
        } else {
            bytes.len() as u64
        };
        c.expect[d] = offset.max(c.expect[d]) + len;
        if skipped > 0 {
            chunks.push(Chunk::Gap(u32::try_from(skipped).unwrap_or(u32::MAX)));
        } else if !bytes.is_empty() {
            chunks.push(Chunk::Data(bytes));
        }
        for chunk in chunks {
            feed(&*sink, reveal, c, dir, chunk, ts);
        }
    }

    /// The connection ended: flush its decoder, finish its flow, close
    /// its row. `totals`: bytes read and written over it, when known.
    fn close(&mut self, key: (u32, u32), totals: Option<(u64, u64)>, ts: Millis) {
        let Some(mut c) = self.conns.remove(&key) else {
            return;
        };
        if self.by_tuple.get(&(c.pid, c.local, c.remote)) == Some(&key.1) {
            self.by_tuple.remove(&(c.pid, c.local, c.remote));
        }
        self.aliases
            .retain(|k, a| !(k.0 == key.0 && a.primary == key.1));
        if c.skip {
            return;
        }
        let sink = &*self.sink;
        if let Some(mut dec) = c.dec.take() {
            let outs = {
                let mut fm = ConnFlows { sink, c: &c };
                dec.close(ts, &mut fm)
            };
            outputs(sink, &mut c, outs);
        }
        let (bytes_in, bytes_out) = totals.unwrap_or((c.expect[0], c.expect[1]));
        if let Some(mut f) = c.conn_flow.take() {
            f.bytes_in = bytes_in;
            f.bytes_out = bytes_out;
            f.bytes = bytes_in + bytes_out;
            f.end_ms = Some(ts.max(f.ts_ms));
            sink.flow(f);
        }
        if let Some(id) = c.connection_id {
            sink.closed(id, bytes_in, bytes_out, ts);
        }
    }

    /// Close every connection of processes that are gone (a process that
    /// exits never calls `close`).
    pub(crate) fn reap(&mut self, alive: impl Fn(u32) -> bool) {
        let pids: HashSet<u32> = self.conns.keys().map(|(p, _)| *p).collect();
        let dead: Vec<u32> = pids.into_iter().filter(|p| !alive(*p)).collect();
        if dead.is_empty() {
            return;
        }
        let keys: Vec<(u32, u32)> = self
            .conns
            .keys()
            .filter(|(p, _)| dead.contains(p))
            .copied()
            .collect();
        for k in keys {
            self.close(k, None, now_ms());
        }
    }

    /// Close everything (the session ends).
    pub(crate) fn finish(&mut self) {
        let keys: Vec<(u32, u32)> = self.conns.keys().copied().collect();
        for k in keys {
            self.close(k, None, now_ms());
        }
    }

    #[cfg(test)]
    pub(crate) fn open_count(&self) -> usize {
        self.conns.len()
    }
}

fn outputs(sink: &dyn Sink, c: &mut Conn, outs: Vec<Out>) {
    for o in outs {
        match o {
            Out::Flow(f) => {
                c.any_flow = true;
                sink.flow(*f);
            }
            Out::Host(h) => {
                if let Some(id) = c.connection_id {
                    sink.named(id, &h, HostSource::HttpHost);
                }
            }
            Out::Stopped(why) => {
                c.dec = None;
                if !c.any_flow {
                    let mut f = new_flow(sink, c, FlowKind::Tcp, c.first_ms);
                    f.note = Some(format!("decoding stopped: {why}"));
                    c.conn_flow = Some(f);
                }
            }
        }
    }
}

fn feed(sink: &dyn Sink, reveal: bool, c: &mut Conn, dir: Dir, chunk: Chunk, ts: Millis) {
    if !c.decided {
        let Chunk::Data(d) = &chunk else {
            // The start was lost: cannot tell what this is.
            c.decided = true;
            ensure_open(sink, c, ts);
            c.conn_flow = Some(new_flow(sink, c, FlowKind::Tcp, c.first_ms));
            return;
        };
        c.decided = true;
        if c.client_is_local.is_none() {
            // Found already open: whoever sends a request is the client.
            let request = http::looks_like_request(d) || tls::looks_like_tls(d);
            c.client_is_local = Some((dir == Dir::Out) == request);
        }
        ensure_open(sink, c, ts);
        let from_client = c.is_client_side(dir);
        let settings = Settings {
            client_is_local: c.client_is_local == Some(true),
            outbound: c.client_is_local == Some(true),
            reveal,
            proxied: false,
            decrypted: false,
        };
        if let Some(dec) = AppDecoder::detect(settings, from_client, d, false) {
            c.dec = Some(dec);
        } else if from_client && tls::looks_like_tls(d) {
            c.conn_flow = Some(new_flow(sink, c, FlowKind::Tls, c.first_ms));
            c.tls_hello = Some(Vec::new());
        } else {
            let mut f = new_flow(sink, c, FlowKind::Tcp, c.first_ms);
            f.preview = Some(http::printable(&d[..d.len().min(PREVIEW)]));
            c.conn_flow = Some(f);
        }
    }
    let from_client = c.is_client_side(dir);
    if let Some(buf) = c.tls_hello.as_mut() {
        if !from_client {
            return;
        }
        match &chunk {
            Chunk::Data(d) => {
                let room = tls::MAX_HELLO.saturating_sub(buf.len());
                buf.extend_from_slice(&d[..room.min(d.len())]);
            }
            Chunk::Gap(_) => {
                c.tls_hello = None;
                return;
            }
        }
        match tls::client_hello(buf) {
            tls::Hello::NeedMore => {}
            tls::Hello::NotTls => c.tls_hello = None,
            tls::Hello::Found { sni, alpn } => {
                c.tls_hello = None;
                if let Some(f) = c.conn_flow.as_mut() {
                    f.alpn = alpn;
                    if let Some(name) = &sni {
                        f.sni = Some(name.clone());
                        f.host = Some(name.clone());
                        f.service = sink.service(Some(name), c.remote);
                    }
                    // Show the name right away; the totals come at close.
                    sink.flow(f.clone());
                }
                if let (Some(name), Some(id)) = (sni, c.connection_id)
                    && c.client_is_local == Some(true)
                {
                    sink.named(id, &name, HostSource::Sni);
                }
            }
        }
        return;
    }
    let Some(dec) = c.dec.as_mut() else { return };
    let outs = {
        // `dec` is borrowed from `c`: build flows from a copy of what
        // they need.
        let view = Conn {
            pid: c.pid,
            role: c.role,
            local: c.local,
            remote: c.remote,
            client_is_local: c.client_is_local,
            connection_id: c.connection_id,
            skip: false,
            expect: c.expect,
            dec: None,
            conn_flow: None,
            tls_hello: None,
            decided: true,
            any_flow: false,
            first_ms: c.first_ms,
            refs: 0,
            totals: None,
            writer: c.writer,
        };
        let mut fm = ConnFlows { sink, c: &view };
        dec.feed(from_client, &chunk, ts, &mut fm)
    };
    outputs(sink, c, outs);
}

/// A connection found already open gets its row once the bytes say who
/// is the client.
fn ensure_open(sink: &dyn Sink, c: &mut Conn, ts: Millis) {
    if c.connection_id.is_none() && c.role == Role::Found {
        c.connection_id = sink.opened(c.pid, c.local, c.remote, c.direction(), ts);
    }
}

/// The socket the library sends to, and the thread reading it.
pub(crate) struct Receiver {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Receiver {
    /// Bind `path` (in a private directory) and decode what arrives into
    /// `sink` until stopped.
    pub(crate) fn start(
        path: &Path,
        sink: Arc<dyn Sink>,
        reveal: bool,
    ) -> std::io::Result<Receiver> {
        let _ = std::fs::remove_file(path);
        let sock = UnixDatagram::bind(path)?;
        set_rcvbuf(&sock);
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("earwig-inproc".into())
            .spawn(move || run(sock, sink, reveal, &s2))?;
        Ok(Receiver {
            path: path.to_path_buf(),
            stop,
            thread: Some(thread),
        })
    }

    /// Stop reading, flush open connections and remove the socket.
    pub(crate) fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop();
    }
}

fn set_rcvbuf(sock: &UnixDatagram) {
    use std::os::fd::AsRawFd;
    let mut size = RCVBUF;
    while size >= 256 * 1024 {
        // SAFETY: a valid socket and a correctly sized option value.
        let r = unsafe {
            libc::setsockopt(
                sock.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                (&raw const size).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if r == 0 {
            return;
        }
        size /= 2;
    }
}

fn run(sock: UnixDatagram, sink: Arc<dyn Sink>, reveal: bool, stop: &AtomicBool) {
    let mut dec = Decoder::new(sink, reveal);
    let mut buf = vec![0u8; 128 * 1024];
    let mut last_reap = Instant::now();
    loop {
        // Drain what is queued before looking at `stop`, so the last
        // bytes before a stop are decoded.
        match sock.recv(&mut buf) {
            Ok(n) => {
                if let Some(m) = proto::parse(&buf[..n]) {
                    dec.handle(m);
                }
                if last_reap.elapsed() < Duration::from_secs(1) {
                    continue;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
            }
            Err(_) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        if last_reap.elapsed() >= Duration::from_secs(1) {
            last_reap = Instant::now();
            dec.reap(crate::platform::is_alive);
        }
    }
    dec.finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inproc::proto::{encode, encode_open};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    #[derive(Default)]
    struct Collect {
        ids: AtomicU64,
        flows: Mutex<Vec<Flow>>,
        opened: Mutex<Vec<(u32, SocketAddr, SocketAddr, Direction)>>,
        closed: Mutex<Vec<(u64, u64, u64)>>,
        named: Mutex<Vec<(u64, String, HostSource)>>,
        hellos: Mutex<Vec<(u32, String)>>,
        skip_remote: Option<SocketAddr>,
    }

    impl Sink for Collect {
        fn next_flow_id(&self) -> u64 {
            self.ids.fetch_add(1, Ordering::SeqCst) + 1
        }
        fn skip(&self, _local: SocketAddr, remote: SocketAddr) -> bool {
            self.skip_remote == Some(remote)
        }
        fn opened(
            &self,
            pid: u32,
            local: SocketAddr,
            remote: SocketAddr,
            direction: Direction,
            _ts: Millis,
        ) -> Option<u64> {
            let mut o = self.opened.lock().unwrap();
            o.push((pid, local, remote, direction));
            Some(100 + o.len() as u64)
        }
        fn closed(&self, id: u64, bytes_in: u64, bytes_out: u64, _ts: Millis) {
            self.closed.lock().unwrap().push((id, bytes_in, bytes_out));
        }
        fn named(&self, id: u64, host: &str, source: HostSource) {
            self.named.lock().unwrap().push((id, host.into(), source));
        }
        fn flow(&self, f: Flow) {
            let mut v = self.flows.lock().unwrap();
            match v.iter_mut().find(|x| x.id == f.id) {
                Some(x) => *x = f,
                None => v.push(f),
            }
        }
        fn hello(&self, pid: u32, _ppid: u32, exe: &str) {
            self.hellos.lock().unwrap().push((pid, exe.into()));
        }
        fn drops(&self, _pid: u32, _messages: u64, _bytes: u64) {}
        fn service(
            &self,
            _host: Option<&str>,
            _remote: SocketAddr,
        ) -> Option<crate::model::Service> {
            None
        }
    }

    fn open(role: u8, conn: u32, local: &str, remote: &str) -> Message {
        let p = encode_open(role, local.parse().unwrap(), remote.parse().unwrap());
        proto::parse(&encode(2, 7, conn, 0, 0, 0, p.len() as u32, &p)).unwrap()
    }

    fn data(conn: u32, dir: u8, offset: u64, b: &[u8]) -> Message {
        proto::parse(&encode(3, 7, conn, dir, 0, offset, b.len() as u32, b)).unwrap()
    }

    fn close(conn: u32, i: u64, o: u64) -> Message {
        let mut p = i.to_le_bytes().to_vec();
        p.extend_from_slice(&o.to_le_bytes());
        proto::parse(&encode(4, 7, conn, 0, 0, 0, 16, &p)).unwrap()
    }

    #[test]
    fn inbound_http_exchange_becomes_a_flow_and_a_connection() {
        let sink = Arc::new(Collect::default());
        let mut d = Decoder::new(sink.clone(), false);
        d.handle(open(1, 1, "127.0.0.1:8000", "127.0.0.1:50000"));
        let req = b"POST /items?token=abc HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer sekrit\r\nContent-Length: 7\r\n\r\n{\"a\":1}";
        d.handle(data(1, 0, 0, &req[..20]));
        d.handle(data(1, 0, 20, &req[20..]));
        let resp = b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok";
        d.handle(data(1, 1, 0, resp));
        d.handle(close(1, req.len() as u64, resp.len() as u64));
        let flows = sink.flows.lock().unwrap().clone();
        assert_eq!(flows.len(), 1, "{flows:#?}");
        let f = &flows[0];
        assert_eq!(f.kind, FlowKind::Http);
        assert!(f.in_process);
        assert_eq!(f.direction, Direction::Inbound);
        assert_eq!(f.connection_id, Some(101));
        assert_eq!(f.pid, Some(7));
        let h = f.http.as_ref().unwrap();
        assert_eq!(h.method.as_deref(), Some("POST"));
        assert!(h.path.as_deref().unwrap().starts_with("/items"));
        assert!(
            !h.path.as_deref().unwrap().contains("abc"),
            "query redacted"
        );
        assert_eq!(h.body_preview.as_deref(), Some("{\"a\":1}"));
        assert!(
            h.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v.contains("redacted"))
        );
        let r = f.response.as_ref().unwrap();
        assert_eq!(r.status, Some(201));
        assert_eq!(r.body_preview.as_deref(), Some("ok"));
        let opened = sink.opened.lock().unwrap().clone();
        assert_eq!(opened[0].3, Direction::Inbound);
        assert_eq!(
            sink.closed.lock().unwrap()[0],
            (101, req.len() as u64, resp.len() as u64)
        );
        assert_eq!(d.open_count(), 0);
    }

    fn writer(conn: u32, thread: u64) -> Message {
        proto::parse(&encode(6, 7, conn, 1, 0, 0, 8, &thread.to_le_bytes())).unwrap()
    }

    #[test]
    fn an_outbound_call_carries_the_thread_that_wrote_it() {
        let sink = Arc::new(Collect::default());
        let mut d = Decoder::new(sink.clone(), false);
        // A keep-alive connection used by one thread, then another.
        d.handle(open(2, 1, "127.0.0.1:50000", "127.0.0.1:9000"));
        let req = b"GET /a HTTP/1.1\r\nHost: x\r\n\r\n";
        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        d.handle(writer(1, 111));
        d.handle(data(1, 1, 0, req));
        d.handle(data(1, 0, 0, resp));
        d.handle(writer(1, 222));
        d.handle(data(1, 1, req.len() as u64, req));
        d.handle(data(1, 0, resp.len() as u64, resp));
        // An inbound call: the thread that writes its response is not the
        // caller's.
        d.handle(open(1, 2, "127.0.0.1:8000", "127.0.0.1:50001"));
        d.handle(data(2, 0, 0, req));
        d.handle(writer(2, 333));
        d.handle(data(2, 1, 0, resp));
        // A thread for a connection never opened is ignored.
        d.handle(writer(9, 444));
        d.finish();
        let flows = sink.flows.lock().unwrap().clone();
        let threads: Vec<(Direction, Option<u64>)> =
            flows.iter().map(|f| (f.direction, f.thread)).collect();
        assert_eq!(
            threads,
            [
                (Direction::Outbound, Some(111)),
                (Direction::Outbound, Some(222)),
                (Direction::Inbound, None),
            ],
            "{flows:#?}"
        );
    }

    #[test]
    fn a_cloned_descriptor_is_the_same_connection() {
        // Rust's `try_clone`: the request is read on the clone (found
        // later, its own offsets), the response written on the original.
        let sink = Arc::new(Collect::default());
        let mut d = Decoder::new(sink.clone(), false);
        d.handle(open(1, 1, "127.0.0.1:8000", "127.0.0.1:50000"));
        let req = b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n";
        d.handle(open(3, 2, "127.0.0.1:8000", "127.0.0.1:50000"));
        d.handle(data(2, 0, 0, req));
        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        d.handle(data(1, 1, 0, &resp[..10]));
        // The clone writes the rest: its first out offset is its own 0.
        d.handle(data(2, 1, 0, &resp[10..]));
        d.handle(close(2, req.len() as u64, (resp.len() - 10) as u64));
        assert_eq!(d.open_count(), 1, "still open on the original");
        d.handle(close(1, 0, 10));
        let flows = sink.flows.lock().unwrap().clone();
        assert_eq!(flows.len(), 1, "{flows:#?}");
        let f = &flows[0];
        assert_eq!(f.http.as_ref().unwrap().path.as_deref(), Some("/health"));
        let r = f.response.as_ref().unwrap();
        assert_eq!(
            (r.status, r.body_preview.as_deref()),
            (Some(200), Some("ok"))
        );
        assert_eq!(sink.opened.lock().unwrap().len(), 1);
        assert_eq!(
            sink.closed.lock().unwrap().clone(),
            vec![(101, req.len() as u64, resp.len() as u64)]
        );
        assert_eq!(d.open_count(), 0);
    }

    #[test]
    fn outbound_tls_gets_its_server_name_and_totals() {
        let sink = Arc::new(Collect::default());
        let mut d = Decoder::new(sink.clone(), false);
        d.handle(open(2, 3, "10.0.0.2:51000", "52.94.0.1:443"));
        let hello = crate::net::tls::fixtures::hello("dynamodb.us-east-1.amazonaws.com");
        d.handle(data(3, 1, 0, &hello));
        d.handle(close(3, 5000, 900));
        let flows = sink.flows.lock().unwrap().clone();
        assert_eq!(flows.len(), 1);
        let f = &flows[0];
        assert_eq!(f.kind, FlowKind::Tls);
        assert_eq!(f.sni.as_deref(), Some("dynamodb.us-east-1.amazonaws.com"));
        assert_eq!((f.bytes_in, f.bytes_out), (5000, 900));
        assert!(f.end_ms.is_some());
        assert_eq!(sink.named.lock().unwrap()[0].2, HostSource::Sni);
    }

    #[test]
    fn gaps_overlaps_skips_and_dead_processes() {
        let sink = Arc::new(Collect {
            skip_remote: Some("127.0.0.1:9999".parse().unwrap()),
            ..Default::default()
        });
        let mut d = Decoder::new(sink.clone(), false);
        // A connection to earwig's own proxy is not shown.
        d.handle(open(2, 1, "127.0.0.1:50001", "127.0.0.1:9999"));
        d.handle(data(1, 1, 0, b"CONNECT x:443 HTTP/1.1\r\n\r\n"));
        d.handle(close(1, 0, 0));
        assert!(sink.flows.lock().unwrap().is_empty());
        assert!(sink.opened.lock().unwrap().is_empty());
        // Outbound keep-alive with a dropped message in the middle.
        d.handle(open(2, 2, "127.0.0.1:50002", "127.0.0.1:8080"));
        let r1 = b"GET /a HTTP/1.1\r\nHost: api.local\r\n\r\n";
        d.handle(data(2, 1, 0, r1));
        // Overlap (resent) is ignored.
        d.handle(data(2, 1, 0, r1));
        let p1 = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nA";
        d.handle(data(2, 0, 0, p1));
        // The next request was lost (offset jumps): a gap.
        d.handle(data(2, 1, r1.len() as u64 + 40, b"GET /c HTTP/1.1\r\n\r\n"));
        // The process died without closing.
        d.reap(|_| false);
        assert_eq!(d.open_count(), 0);
        let flows = sink.flows.lock().unwrap().clone();
        let a = flows
            .iter()
            .find(|f| f.http.as_ref().and_then(|h| h.path.as_deref()) == Some("/a"))
            .expect("first exchange");
        assert_eq!(a.response.as_ref().unwrap().status, Some(200));
        assert_eq!(a.direction, Direction::Outbound);
        assert_eq!(a.host.as_deref(), Some("api.local"));
        assert!(
            sink.named
                .lock()
                .unwrap()
                .iter()
                .any(|(_, h, s)| h == "api.local" && *s == HostSource::HttpHost)
        );
        assert_eq!(sink.closed.lock().unwrap().len(), 1);
    }

    #[test]
    fn found_connection_works_out_the_client_and_non_http_is_one_row() {
        let sink = Arc::new(Collect::default());
        let mut d = Decoder::new(sink.clone(), false);
        d.handle(open(3, 4, "127.0.0.1:8000", "127.0.0.1:50003"));
        d.handle(data(4, 0, 0, b"GET /h HTTP/1.1\r\n\r\n"));
        d.handle(data(4, 1, 0, b"HTTP/1.1 204 No Content\r\n\r\n"));
        d.handle(open(2, 5, "127.0.0.1:50004", "127.0.0.1:5432"));
        d.handle(data(5, 1, 0, b"\x00\x00\x00\x08\x04\xd2\x16\x2f"));
        d.handle(close(5, 1, 8));
        d.finish();
        let flows = sink.flows.lock().unwrap().clone();
        let h = flows.iter().find(|f| f.kind == FlowKind::Http).unwrap();
        assert_eq!(h.direction, Direction::Inbound);
        assert_eq!(h.response.as_ref().unwrap().status, Some(204));
        let t = flows.iter().find(|f| f.kind == FlowKind::Tcp).unwrap();
        assert_eq!((t.bytes_in, t.bytes_out), (1, 8));
        assert!(t.preview.is_some());
        assert_eq!(sink.opened.lock().unwrap().len(), 2);
    }
}
