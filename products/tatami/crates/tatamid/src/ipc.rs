//! The Unix socket server. One listener thread, one thread per connection,
//! std only. A connection thread never touches window-manager state: it
//! parses a frame, hands the request to the main thread through the channel
//! and blocks until the reply comes back. Subscriptions hand over a
//! `Subscriber` instead and the main thread pushes events into it.
//!
//! Nothing here grows with time (`tatami_core::idle`): at most
//! `MAX_CONNS` connections at once, a request connection silent for
//! `IDLE_CONN` is closed, and a subscriber holds at most
//! `SUBSCRIBER_QUEUE` events; one that stops reading is closed.
//!
//! The socket grants control of every window, so the directory is 0700, the
//! socket 0600, and the peer's uid must match ours.

use std::fs;
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::Duration;

use tatami_protocol::{
    FrameError, IpcEvent, PROTOCOL_VERSION, Request, Response, read_frame, write_frame,
};

/// Events waiting for one subscriber, at most. A reader that keeps up
/// never has more than the handful one step sends; one with this many
/// waiting has stopped reading (a hung bar), and is closed rather than
/// queued for without end.
pub const SUBSCRIBER_QUEUE: usize = 512;
/// A request connection that sends nothing for this long is closed and
/// its thread ends. The CLI sends its request at once.
const IDLE_CONN: Duration = Duration::from_secs(60);
/// Connections served at once, requests and subscriptions together; a
/// new one past it is closed at once.
const MAX_CONNS: usize = 64;

#[derive(Debug, Clone, Copy)]
struct Limits {
    queue: usize,
    idle: Duration,
    conns: usize,
}

impl Limits {
    const DEFAULT: Limits = Limits {
        queue: SUBSCRIBER_QUEUE,
        idle: IDLE_CONN,
        conns: MAX_CONNS,
    };
}

/// What a connection thread asks the main thread to do.
pub enum IpcMsg {
    Request {
        req: Request,
        reply: SyncSender<Response>,
    },
    /// `subscribe <topics>`: the main thread keeps `sub` and offers it
    /// every event of its topics (`broadcast`).
    Subscribe {
        ack: SyncSender<Response>,
        sub: Subscriber,
    },
    /// The subscriber's reader hung up, or its socket failed: drop it
    /// now, not at the next event of its topics.
    Unsubscribe(u64),
}

/// One `subscribe` connection, as the main thread holds it.
pub struct Subscriber {
    pub id: u64,
    pub topics: Vec<String>,
    sink: SyncSender<IpcEvent>,
    /// The connection itself, to close it when the reader is dropped.
    conn: UnixStream,
}

impl Subscriber {
    /// End the stream: the reader gets what is already on the wire, then
    /// end of file, and can subscribe again.
    fn close(&self) {
        let _ = self.conn.shutdown(Shutdown::Both);
    }
}

static NEXT_SUBSCRIBER: AtomicU64 = AtomicU64::new(1);

/// Offer `ev` to every subscriber of its topic. One whose reader is gone
/// is dropped; one with `SUBSCRIBER_QUEUE` events already waiting is not
/// reading, and is dropped with its socket closed, so nothing it misses
/// piles up here.
pub fn broadcast(subs: &mut Vec<Subscriber>, ev: &IpcEvent) {
    let topic = ev.topic();
    subs.retain(|s| {
        if !s.topics.iter().any(|t| t == topic) {
            return true;
        }
        match s.sink.try_send(ev.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!(
                    subscriber = s.id,
                    topics = %s.topics.join(","),
                    "a subscriber stopped reading with its queue full; closed (it can subscribe again)"
                );
                s.close();
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                tracing::debug!(subscriber = s.id, "subscriber gone");
                s.close();
                false
            }
        }
    });
}

/// `IpcMsg::Unsubscribe`: the reader hung up.
pub fn unsubscribe(subs: &mut Vec<Subscriber>, id: u64) {
    subs.retain(|s| s.id != id);
}

/// One connection being served: counted while its thread lives.
struct Live(Arc<AtomicUsize>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Pokes the main run loop so it drains the channel; the platform layer
/// supplies the implementation (CFRunLoop wake-up).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct IpcServer {
    path: PathBuf,
    /// A second handle on the listener, for a hot swap to hand across
    /// (Linux; macOS's new daemon is launchd's and binds its own).
    #[cfg(target_os = "linux")]
    listener: UnixListener,
    /// The socket file was given up to the next daemon: not ours to remove.
    released: bool,
}

impl IpcServer {
    /// Bind and start accepting. Fails if another daemon holds the socket.
    pub fn start(path: PathBuf, tx: Sender<crate::MainMsg>, wake: Waker) -> io::Result<IpcServer> {
        Self::start_with(path, tx, wake, Limits::DEFAULT, Arc::default())
    }

    fn start_with(
        path: PathBuf,
        tx: Sender<crate::MainMsg>,
        wake: Waker,
        limits: Limits,
        live: Arc<AtomicUsize>,
    ) -> io::Result<IpcServer> {
        if let Some(dir) = path.parent() {
            tatami_protocol::private::create_dir(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        if path.exists() {
            // Stale socket from a crashed daemon, or a live one. Try to
            // connect: a refusal means stale.
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("another tatamid is listening on {}", path.display()),
                    ));
                }
                Err(_) => fs::remove_file(&path)?,
            }
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Self::serve_on(listener, path, tx, wake, limits, live)
    }

    /// Serve on the listener a previous image handed over as standard
    /// input (a hot swap). It must be the listener for `path`; the socket
    /// file is already there and stays.
    pub fn adopt(path: PathBuf, tx: Sender<crate::MainMsg>, wake: Waker) -> io::Result<IpcServer> {
        use std::os::fd::AsFd;
        let fd = std::io::stdin().as_fd().try_clone_to_owned()?;
        let listener = UnixListener::from(fd);
        let addr = listener.local_addr()?;
        if addr.as_pathname() != Some(path.as_path()) {
            return Err(io::Error::other(format!(
                "standard input is not the listener on {} ({addr:?})",
                path.display()
            )));
        }
        Self::serve_on(listener, path, tx, wake, Limits::DEFAULT, Arc::default())
    }

    /// The listening socket itself, to pass to the next image.
    #[cfg(target_os = "linux")]
    pub fn listener(&self) -> &UnixListener {
        &self.listener
    }

    /// macOS hot swap: unlink the socket so the daemon launchd starts can
    /// bind its own at the same path. The listener thread keeps waiting
    /// on a socket nobody can reach any more.
    #[cfg(not(target_os = "linux"))]
    pub fn release(&mut self) {
        let _ = fs::remove_file(&self.path);
        self.released = true;
    }

    /// After a swap that failed: serve again on a fresh socket. Fails with
    /// `AddrInUse` when the new daemon came up after all and holds it.
    #[cfg(not(target_os = "linux"))]
    pub fn rebind(&mut self, tx: Sender<crate::MainMsg>, wake: Waker) -> io::Result<()> {
        let fresh = IpcServer::start(self.path.clone(), tx, wake)?;
        // The old value drops with `released` set: it leaves the new file.
        drop(std::mem::replace(self, fresh));
        Ok(())
    }

    fn serve_on(
        listener: UnixListener,
        path: PathBuf,
        tx: Sender<crate::MainMsg>,
        wake: Waker,
        limits: Limits,
        live: Arc<AtomicUsize>,
    ) -> io::Result<IpcServer> {
        #[cfg(target_os = "linux")]
        let keep = listener.try_clone()?;
        let my_uid = unsafe_geteuid();
        thread::Builder::new()
            .name("tatami-ipc".into())
            .spawn(move || {
                // Said once per run of refusals, not once per connection.
                let mut refusing = false;
                for conn in listener.incoming() {
                    match conn {
                        Ok(stream) => {
                            if peer_uid(&stream) != Some(my_uid) {
                                tracing::warn!("rejecting socket client with a different uid");
                                continue;
                            }
                            if live.load(Ordering::SeqCst) >= limits.conns {
                                if !std::mem::replace(&mut refusing, true) {
                                    tracing::warn!(
                                        "{} socket connections open at once; closing new ones until some end",
                                        limits.conns
                                    );
                                }
                                continue;
                            }
                            refusing = false;
                            live.fetch_add(1, Ordering::SeqCst);
                            let counted = Live(live.clone());
                            let tx = tx.clone();
                            let wake = wake.clone();
                            let _ = thread::Builder::new().name("tatami-conn".into()).spawn(
                                move || {
                                    let _counted = counted;
                                    serve(stream, tx, wake, limits);
                                },
                            );
                        }
                        Err(e) => {
                            tracing::warn!("accept failed: {e}");
                            thread::sleep(std::time::Duration::from_millis(50));
                        }
                    }
                }
            })?;
        Ok(IpcServer {
            path,
            #[cfg(target_os = "linux")]
            listener: keep,
            released: false,
        })
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if !self.released {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Requests handed to the main thread whose answer is not on the wire
/// yet. `quit` ends the main loop from inside its own request, and the
/// process must not go before the client has heard "ok".
static ANSWERING: AtomicUsize = AtomicUsize::new(0);

struct Answering;

impl Answering {
    fn new() -> Self {
        ANSWERING.fetch_add(1, Ordering::SeqCst);
        Answering
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        ANSWERING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Wait (briefly) for the answers in flight to be written.
pub fn settle(limit: std::time::Duration) {
    let until = std::time::Instant::now() + limit;
    while ANSWERING.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < until {
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn serve(mut stream: UnixStream, tx: Sender<crate::MainMsg>, wake: Waker, limits: Limits) {
    // A request client sends its frame at once and reads the answer; one
    // silent for `idle` either way is gone or stuck, and its thread ends.
    let _ = stream.set_read_timeout(Some(limits.idle));
    let _ = stream.set_write_timeout(Some(limits.idle));
    loop {
        let req: Request = match read_frame(&mut stream) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(FrameError::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                tracing::debug!("socket client idle for {:?}; closed", limits.idle);
                return;
            }
            Err(e) => {
                tracing::debug!("client frame error: {e}");
                return;
            }
        };
        if req.protocol != 0 && req.protocol != PROTOCOL_VERSION {
            let r = Response::err(
                req.id,
                format!(
                    "protocol mismatch: client {} vs daemon {PROTOCOL_VERSION}; reinstall both binaries",
                    req.protocol
                ),
            );
            let _ = write_frame(&mut stream, &r);
            return;
        }
        if req.args.first().map(String::as_str) == Some("subscribe") {
            subscribe(stream, &req, &tx, &wake, limits.queue);
            return;
        }
        let (reply_tx, reply_rx) = sync_channel(1);
        let id = req.id;
        let _answering = Answering::new();
        if tx
            .send(
                IpcMsg::Request {
                    req,
                    reply: reply_tx,
                }
                .into(),
            )
            .is_err()
        {
            return;
        }
        wake();
        let Ok(mut resp) = reply_rx.recv() else {
            return;
        };
        resp.id = id;
        if write_frame(&mut stream, &resp).is_err() {
            return;
        }
    }
}

/// A `subscribe` connection from the request to its end. Events are
/// written by a thread of their own (`pump_events`); this one waits for
/// the reader to hang up, which a subscriber does by closing its end (it
/// sends nothing more), and tells the main thread at once, so a reader
/// that went away is not kept until an event of its topics comes.
fn subscribe(
    mut stream: UnixStream,
    req: &Request,
    tx: &Sender<crate::MainMsg>,
    wake: &Waker,
    queue: usize,
) {
    let mut topics = req.args[1..].to_vec();
    if topics.iter().any(|t| t == "--all") {
        topics = IpcEvent::TOPICS.iter().map(|s| s.to_string()).collect();
    }
    let (Ok(conn), Ok(writer)) = (stream.try_clone(), stream.try_clone()) else {
        return;
    };
    let id = NEXT_SUBSCRIBER.fetch_add(1, Ordering::Relaxed);
    let (ack_tx, ack_rx) = sync_channel(1);
    let (sink, events) = sync_channel(queue);
    let sub = Subscriber {
        id,
        topics,
        sink,
        conn,
    };
    if tx
        .send(IpcMsg::Subscribe { ack: ack_tx, sub }.into())
        .is_err()
    {
        return;
    }
    wake();
    let Ok(mut ack) = ack_rx.recv() else { return };
    ack.id = req.id;
    let ok = ack.ok;
    if write_frame(&mut stream, &ack).is_err() || !ok {
        let _ = tx.send(IpcMsg::Unsubscribe(id).into());
        wake();
        return;
    }
    // From here the stream is held as long as the reader wants it.
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);
    let pump = thread::Builder::new()
        .name("tatami-sub".into())
        .spawn(move || pump_events(writer, events));
    if pump.is_ok() {
        let mut buf = [0u8; 256];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    let _ = tx.send(IpcMsg::Unsubscribe(id).into());
    wake();
}

/// Forward events until the main thread drops the subscriber or a write
/// fails. Either way the socket is shut, which ends the wait in
/// `subscribe` and tells the reader the stream is over.
fn pump_events(mut stream: UnixStream, rx: Receiver<IpcEvent>) {
    for ev in rx {
        if write_frame(&mut stream, &ev).is_err() {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

pub(crate) fn unsafe_geteuid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc_geteuid() }
}

unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
    #[cfg(not(target_os = "linux"))]
    #[link_name = "getpeereid"]
    fn libc_getpeereid(fd: i32, euid: *mut u32, egid: *mut u32) -> i32;
}

/// glibc has no `getpeereid`; `SO_PEERCRED` is the same answer.
#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    rustix::net::sockopt::socket_peercred(stream)
        .ok()
        .map(|c| c.uid.as_raw())
}

#[cfg(not(target_os = "linux"))]
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut uid: u32 = 0;
    let mut gid: u32 = 0;
    // SAFETY: fd is a live socket owned by `stream`; both out-pointers are valid.
    let rc = unsafe { libc_getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn tmp_sock(tag: &str) -> PathBuf {
        // macOS caps socket paths at 104 bytes; keep it short and unique.
        let dir = std::env::temp_dir().join(format!("tt{}{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("sock")
    }

    #[test]
    fn request_round_trip_and_subscribe() {
        let path = tmp_sock("a");
        let (tx, rx) = channel();
        let woke = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w2 = woke.clone();
        let server = IpcServer::start(
            path.clone(),
            tx,
            Arc::new(move || {
                w2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
        )
        .unwrap();

        // Fake main thread.
        let main = thread::spawn(move || {
            let mut sinks = Vec::new();
            for msg in rx {
                let crate::MainMsg::Ipc(msg) = msg else {
                    continue;
                };
                match msg {
                    IpcMsg::Request { req, reply } => {
                        let text = req.args.join(" ");
                        reply.send(Response::ok(0, format!("echo {text}"))).unwrap();
                        if text == "stop" {
                            break;
                        }
                    }
                    IpcMsg::Subscribe { ack, sub } => {
                        ack.send(Response::ok(0, "")).unwrap();
                        sub.sink
                            .send(IpcEvent::ModeChanged {
                                mode: Some(sub.topics.join(",")),
                            })
                            .unwrap();
                        sinks.push(sub);
                    }
                    IpcMsg::Unsubscribe(_) => {}
                }
            }
        });

        let mut c = UnixStream::connect(&path).unwrap();
        write_frame(
            &mut c,
            &Request {
                id: 9,
                args: vec!["ping".into()],
                protocol: PROTOCOL_VERSION,
            },
        )
        .unwrap();
        let r: Response = read_frame(&mut c).unwrap().unwrap();
        assert_eq!(r.id, 9);
        assert_eq!(r.stdout, "echo ping");

        let mut s = UnixStream::connect(&path).unwrap();
        write_frame(
            &mut s,
            &Request {
                id: 1,
                args: vec!["subscribe".into(), "--all".into()],
                protocol: 0,
            },
        )
        .unwrap();
        let ack: Response = read_frame(&mut s).unwrap().unwrap();
        assert!(ack.ok);
        let ev: IpcEvent = read_frame(&mut s).unwrap().unwrap();
        // The fake main thread echoes the topics it was handed: `--all`
        // must have been expanded before it got there.
        assert_eq!(
            ev,
            IpcEvent::ModeChanged {
                mode: Some(IpcEvent::TOPICS.join(","))
            }
        );

        write_frame(
            &mut c,
            &Request {
                id: 2,
                args: vec!["stop".into()],
                protocol: PROTOCOL_VERSION,
            },
        )
        .unwrap();
        let _: Response = read_frame(&mut c).unwrap().unwrap();
        main.join().unwrap();
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        drop(server);
        assert!(!path.exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn protocol_mismatch_is_refused() {
        let path = tmp_sock("b");
        let (tx, _rx) = channel();
        let _server = IpcServer::start(path.clone(), tx, Arc::new(|| {})).unwrap();
        let mut c = UnixStream::connect(&path).unwrap();
        write_frame(
            &mut c,
            &Request {
                id: 1,
                args: vec!["ping".into()],
                protocol: 999,
            },
        )
        .unwrap();
        let r: Response = read_frame(&mut c).unwrap().unwrap();
        assert!(!r.ok);
        assert!(r.error.contains("protocol mismatch"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    const WAIT: Duration = Duration::from_secs(10);

    fn server(
        tag: &str,
        limits: Limits,
    ) -> (
        IpcServer,
        PathBuf,
        Receiver<crate::MainMsg>,
        Arc<AtomicUsize>,
    ) {
        let path = tmp_sock(tag);
        let (tx, rx) = channel();
        let live = Arc::new(AtomicUsize::new(0));
        let s =
            IpcServer::start_with(path.clone(), tx, Arc::new(|| {}), limits, live.clone()).unwrap();
        (s, path, rx, live)
    }

    fn subscribe_to(path: &PathBuf, topic: &str) -> UnixStream {
        let mut s = UnixStream::connect(path).unwrap();
        let req = Request {
            id: 1,
            args: vec!["subscribe".into(), topic.into()],
            protocol: PROTOCOL_VERSION,
        };
        write_frame(&mut s, &req).unwrap();
        s
    }

    /// What the main thread does with a `subscribe`: ack it and keep it.
    fn accept(rx: &Receiver<crate::MainMsg>, subs: &mut Vec<Subscriber>) -> u64 {
        match rx.recv_timeout(WAIT) {
            Ok(crate::MainMsg::Ipc(IpcMsg::Subscribe { ack, sub })) => {
                ack.send(Response::ok(0, "")).unwrap();
                let id = sub.id;
                subs.push(sub);
                id
            }
            _ => panic!("no subscribe reached the main thread"),
        }
    }

    /// The next `Unsubscribe` within `limit`, if one comes.
    fn unsubscribed(rx: &Receiver<crate::MainMsg>, limit: Duration) -> Option<u64> {
        let until = std::time::Instant::now() + limit;
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(crate::MainMsg::Ipc(IpcMsg::Unsubscribe(id))) => return Some(id),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    fn wait_for(cond: impl Fn() -> bool) -> bool {
        let until = std::time::Instant::now() + WAIT;
        while std::time::Instant::now() < until {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        cond()
    }

    /// Resident memory of this process (Linux's `statm`, 4 KiB pages).
    #[cfg(target_os = "linux")]
    fn rss_bytes() -> usize {
        let statm = fs::read_to_string("/proc/self/statm").unwrap();
        let pages: usize = statm.split_whitespace().nth(1).unwrap().parse().unwrap();
        pages * 4096
    }

    #[test]
    fn a_subscriber_that_stops_reading_is_dropped_at_the_bound_and_closed_cleanly() {
        let (_server, path, rx, live) = server("c", Limits::DEFAULT);
        let mut s = subscribe_to(&path, "config");
        let mut subs = Vec::new();
        let id = accept(&rx, &mut subs);
        let ack: Response = read_frame(&mut s).unwrap().unwrap();
        assert!(ack.ok);
        // The reader stops reading (a hung bar) and the daemon keeps
        // sending: it is dropped once its queue is full, and the daemon
        // never holds more than the queue for it.
        let ev = IpcEvent::ConfigReloaded {
            ok: true,
            message: "x".repeat(200),
        };
        #[cfg(target_os = "linux")]
        let rss0 = rss_bytes();
        let mut offered = 0usize;
        while !subs.is_empty() && offered < 1_000_000 {
            broadcast(&mut subs, &ev);
            offered += 1;
        }
        assert!(
            subs.is_empty(),
            "a reader that stopped reading is still kept after {offered} events"
        );
        #[cfg(target_os = "linux")]
        {
            let grew = rss_bytes().saturating_sub(rss0);
            assert!(
                grew < 32 << 20,
                "memory grew {grew} bytes for a reader that stopped"
            );
        }
        // Its end is clean: what was already on the wire, then end of
        // file (a frame cut short counts as the end), which `tatami
        // subscribe` exits on, to be started again.
        s.set_read_timeout(Some(WAIT)).unwrap();
        let mut got = 0usize;
        loop {
            match read_frame::<_, IpcEvent>(&mut s) {
                Ok(Some(e)) => {
                    assert_eq!(e, ev);
                    got += 1;
                }
                Ok(None) => break,
                Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => panic!("the stream did not end: {e}"),
            }
        }
        // Everything offered either reached the socket or waited in the
        // queue (plus the one refused, plus one cut short at the close).
        assert!(
            offered <= got + SUBSCRIBER_QUEUE + 2,
            "offered {offered}, delivered {got}: more than the queue was held"
        );
        assert_eq!(unsubscribed(&rx, WAIT), Some(id));
        assert!(
            wait_for(|| live.load(Ordering::SeqCst) == 0),
            "the connection's thread ended"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_reader_that_keeps_up_loses_nothing() {
        let (_server, path, rx, _live) = server("d", Limits::DEFAULT);
        let mut s = subscribe_to(&path, "restore");
        let mut subs = Vec::new();
        accept(&rx, &mut subs);
        let ack: Response = read_frame(&mut s).unwrap().unwrap();
        assert!(ack.ok);
        // Far more than one step sends (a handful), and within the queue.
        let burst = 200;
        let total = 20 * burst;
        let seen = Arc::new(AtomicUsize::new(0));
        let seen2 = seen.clone();
        let reader = thread::spawn(move || {
            let mut got = Vec::new();
            while let Ok(Some(IpcEvent::Restore { pending, .. })) = read_frame(&mut s) {
                got.push(pending);
                seen2.fetch_add(1, Ordering::SeqCst);
                if got.len() == total {
                    break;
                }
            }
            got
        });
        // Bursts, each read before the next: nothing may be lost or cut off.
        for b in 0..20 {
            for i in 0..burst {
                broadcast(
                    &mut subs,
                    &IpcEvent::Restore {
                        pending: b * burst + i,
                        total,
                    },
                );
            }
            assert_eq!(subs.len(), 1, "a reader keeping up was dropped");
            assert!(wait_for(|| seen.load(Ordering::SeqCst) == (b + 1) * burst));
        }
        assert_eq!(reader.join().unwrap(), (0..total).collect::<Vec<_>>());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_reader_that_hangs_up_is_reaped_without_waiting_for_an_event() {
        let (_server, path, rx, live) = server("e", Limits::DEFAULT);
        let mut s = subscribe_to(&path, "mode");
        let mut subs = Vec::new();
        let id = accept(&rx, &mut subs);
        let ack: Response = read_frame(&mut s).unwrap().unwrap();
        assert!(ack.ok);
        assert_eq!(
            unsubscribed(&rx, Duration::from_millis(200)),
            None,
            "a connected reader was let go"
        );
        drop(s);
        assert_eq!(unsubscribed(&rx, WAIT), Some(id));
        unsubscribe(&mut subs, id);
        assert!(subs.is_empty());
        assert!(wait_for(|| live.load(Ordering::SeqCst) == 0));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_idle_request_connection_is_closed_and_its_thread_ends() {
        let limits = Limits {
            idle: Duration::from_millis(200),
            ..Limits::DEFAULT
        };
        let (_server, path, _rx, live) = server("f", limits);
        let mut c = UnixStream::connect(&path).unwrap();
        assert!(wait_for(|| live.load(Ordering::SeqCst) == 1));
        c.set_read_timeout(Some(WAIT)).unwrap();
        let mut b = [0u8; 1];
        assert_eq!(c.read(&mut b).unwrap(), 0, "closed by the daemon");
        assert!(wait_for(|| live.load(Ordering::SeqCst) == 0));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn connections_past_the_cap_are_closed_at_once() {
        let limits = Limits {
            conns: 2,
            ..Limits::DEFAULT
        };
        let (_server, path, rx, live) = server("g", limits);
        let a = UnixStream::connect(&path).unwrap();
        let _b = UnixStream::connect(&path).unwrap();
        assert!(wait_for(|| live.load(Ordering::SeqCst) == 2));
        let mut c = UnixStream::connect(&path).unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        let mut b = [0u8; 1];
        assert_eq!(c.read(&mut b).unwrap(), 0, "the third was closed");
        // One ends, and a new one is served again.
        drop(a);
        assert!(wait_for(|| live.load(Ordering::SeqCst) == 1));
        let mut d = UnixStream::connect(&path).unwrap();
        let req = Request {
            id: 4,
            args: vec!["ping".into()],
            protocol: PROTOCOL_VERSION,
        };
        write_frame(&mut d, &req).unwrap();
        match rx.recv_timeout(WAIT) {
            Ok(crate::MainMsg::Ipc(IpcMsg::Request { reply, .. })) => {
                reply.send(Response::ok(0, "pong")).unwrap();
            }
            _ => panic!("the request did not reach the main thread"),
        }
        let r: Response = read_frame(&mut d).unwrap().unwrap();
        assert_eq!((r.id, r.stdout.as_str()), (4, "pong"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
