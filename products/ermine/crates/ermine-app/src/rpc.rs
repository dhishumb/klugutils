//! The RPC server's thread side: one thread (`rpc-io`) accepts connections and reads and
//! writes all of them, waiting in `poll`. Every request becomes a `call_on_main` closure,
//! so the shell handles it on the main thread (`shell/rpc.rs`); answers and events from any
//! thread are queued in `QUEUE` and a byte on the wake-up socket makes the thread write
//! them. Protocol and socket location: the `ermine-rpc` crate.

use ermine_rpc::{Message, Request, Response, RpcError};
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static SOCKET: OnceLock<PathBuf> = OnceLock::new();
static NEXT_CONN: AtomicU64 = AtomicU64::new(1);
static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    lines: Vec::new(),
    live: Vec::new(),
    responders: Vec::new(),
});
/// The write end of the I/O thread's wake-up socket (non-blocking).
static WAKE: OnceLock<UnixStream> = OnceLock::new();

/// What other threads hand the I/O thread.
struct Queue {
    /// Lines to write, by connection, in order.
    lines: Vec<(u64, String)>,
    /// Connections still reading: events and requests go to these (`send_to`).
    live: Vec<u64>,
    /// Unanswered `Responder`s per connection: a connection whose client stopped sending
    /// stays open until they have answered.
    responders: Vec<(u64, usize)>,
}

fn queue_line(conn: u64, line: String) {
    QUEUE.lock().unwrap().lines.push((conn, line));
    wake();
}

fn wake() {
    if let Some(mut w) = WAKE.get() {
        let _ = w.write(&[1]); // a full buffer already wakes the thread
    }
}

/// Answers one request; may be used from any thread, now or later.
pub struct Responder {
    conn: u64,
    id: Value,
}

impl Responder {
    fn new(conn: u64, id: Value) -> Self {
        let mut q = QUEUE.lock().unwrap();
        match q.responders.iter_mut().find(|(c, _)| *c == conn) {
            Some((_, n)) => *n += 1,
            None => q.responders.push((conn, 1)),
        }
        Self { conn, id }
    }

    pub fn ok(self, result: Value) {
        queue_line(
            self.conn,
            ermine_rpc::line(&Response::ok(self.id.clone(), result)),
        );
    }

    pub fn err(self, error: RpcError) {
        queue_line(
            self.conn,
            ermine_rpc::line(&Response::err(self.id.clone(), error)),
        );
    }

    pub fn conn(&self) -> u64 {
        self.conn
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        let mut q = QUEUE.lock().unwrap();
        if let Some(i) = q.responders.iter().position(|(c, _)| *c == self.conn) {
            q.responders[i].1 -= 1;
            if q.responders[i].1 == 0 {
                q.responders.swap_remove(i);
            }
        }
        drop(q);
        wake();
    }
}

/// Bind the socket and start accepting. A stale socket file (no listener behind it) is
/// replaced; a live one means another Ermine owns this home directory.
pub fn serve() -> std::io::Result<PathBuf> {
    let path = ermine_rpc::socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        // A directory someone else made first (`/tmp/ermine-<uid>` when there is no
        // `$XDG_RUNTIME_DIR`), or a symlink planted there, is not ours to serve from.
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.uid() != ermine_rpc::own_uid() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "{} is not a directory owned by this user; not serving there",
                    dir.display()
                ),
            ));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                format!("another Ermine is listening on {}", path.display()),
            ));
        }
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    SOCKET.set(path.clone()).ok();
    listener.set_nonblocking(true)?;
    let (wake_rx, wake_tx) = UnixStream::pair()?;
    wake_rx.set_nonblocking(true)?;
    wake_tx.set_nonblocking(true)?;
    let _ = WAKE.set(wake_tx);
    std::thread::Builder::new()
        .name("rpc-io".into())
        .spawn(move || io_loop(listener, wake_rx))?;
    tracing::info!("rpc listening on {}", path.display());
    Ok(path)
}

/// Remove the socket file (on quit).
pub fn shutdown() {
    if let Some(p) = SOCKET.get() {
        let _ = std::fs::remove_file(p);
    }
}

/// Connections still open for events and requests (`ermine://version`).
pub fn writers() -> usize {
    QUEUE.lock().map(|q| q.live.len()).unwrap_or(0)
}

pub fn socket() -> Option<&'static PathBuf> {
    SOCKET.get()
}

/// Send a line to connection `conn` (an event or a request to a client); false if gone.
pub fn send_to(conn: u64, line: String) -> bool {
    let mut q = QUEUE.lock().unwrap();
    if !q.live.contains(&conn) {
        return false;
    }
    q.lines.push((conn, line));
    drop(q);
    wake();
    true
}

/// Bytes queued for a client that does not read (answers, and events it subscribed to)
/// past which its connection is dropped: a stuck client must not grow Ermine without end.
/// Clients reconnect (the SDKs on their next call, Pluck and ermine-extras by themselves).
const MAX_OUTPUT: usize = 64 << 20;
/// The longest line a client may send (a request) before its connection is dropped.
const MAX_LINE: usize = 16 << 20;

/// One connection, as the I/O thread holds it.
struct Conn {
    id: u64,
    stream: UnixStream,
    /// Bytes read that are not a whole line yet (at most `max_line`).
    input: Vec<u8>,
    /// How much of `input` is known to hold no newline.
    scanned: usize,
    /// Bytes queued that are not written yet (at most `max_output`).
    output: Vec<u8>,
    max_output: usize,
    max_line: usize,
    /// The client has not closed its end: it is in `Queue::live`.
    reading: bool,
    /// Broken (a read or write failed): dropped at once.
    dead: bool,
}

impl Conn {
    /// The client is gone for requests and events (its end closed, or the socket broke).
    fn stop_reading(&mut self) {
        if !self.reading {
            return;
        }
        self.reading = false;
        let id = self.id;
        QUEUE.lock().unwrap().live.retain(|c| *c != id);
        tracing::debug!(conn = id, "rpc client disconnected");
        crate::shell::call_on_main(move |s| s.rpc_disconnected(id));
    }

    fn new(id: u64, stream: UnixStream) -> Self {
        Self {
            id,
            stream,
            input: Vec::new(),
            scanned: 0,
            output: Vec::new(),
            max_output: MAX_OUTPUT,
            max_line: MAX_LINE,
            reading: true,
            dead: false,
        }
    }

    /// Queue `bytes` for the client; past `max_output` unwritten the connection is dropped.
    fn queue(&mut self, bytes: &[u8]) {
        if self.dead {
            return;
        }
        if self.output.len() + bytes.len() > self.max_output {
            tracing::warn!(
                conn = self.id,
                queued = self.output.len(),
                "rpc client reads nothing; dropping its connection"
            );
            self.output = Vec::new();
            self.dead = true;
            return;
        }
        self.output.extend_from_slice(bytes);
    }

    fn read(&mut self, buf: &mut [u8]) {
        loop {
            match self.stream.read(buf) {
                Ok(0) => {
                    self.stop_reading();
                    break;
                }
                Ok(n) => {
                    self.input.extend_from_slice(&buf[..n]);
                    self.take_lines();
                    if self.dead {
                        return;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => {
                    self.dead = true;
                    break;
                }
            }
        }
        // The client closed its end after a last line without a newline.
        if !self.reading && !self.input.is_empty() {
            let line = std::mem::take(&mut self.input);
            self.scanned = 0;
            self.handle(&line);
        }
    }

    /// Hand on every whole line read so far. What is left is part of a line: past
    /// `max_line` the connection is dropped (a client that sends no newline must not
    /// grow Ermine without end). `scanned` keeps a long line from being searched again.
    fn take_lines(&mut self) {
        while let Some(end) = self.input[self.scanned..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| i + self.scanned)
        {
            let line: Vec<u8> = self.input.drain(..=end).collect();
            self.scanned = 0;
            self.handle(&line);
        }
        self.scanned = self.input.len();
        if self.input.len() > self.max_line {
            tracing::warn!(
                conn = self.id,
                bytes = self.input.len(),
                "rpc client sent a line without end; dropping its connection"
            );
            self.input = Vec::new();
            self.scanned = 0;
            self.dead = true;
        }
    }

    fn handle(&mut self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        if let Some(answer) = message(self.id, text.trim()) {
            self.queue(answer.as_bytes());
        }
    }

    fn flush(&mut self) {
        while !self.output.is_empty() {
            match self.stream.write(&self.output) {
                Ok(0) => self.dead = true,
                Ok(n) => {
                    self.output.drain(..n);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => self.dead = true,
            }
            break;
        }
    }
}

/// The `rpc-io` thread: accept, read and write every connection; sleeps in `poll` while
/// nothing happens. A connection stays open after its client closed its end until the
/// requests it sent are answered (`Queue::responders`) and written.
fn io_loop(listener: UnixListener, mut wake: UnixStream) {
    let mut conns: Vec<Conn> = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        {
            let mut q = QUEUE.lock().unwrap();
            for (id, line) in q.lines.drain(..) {
                if let Some(c) = conns.iter_mut().find(|c| c.id == id && !c.dead) {
                    c.queue(line.as_bytes());
                }
            }
        }
        for c in &mut conns {
            c.flush();
        }
        for c in conns.iter_mut().filter(|c| c.dead) {
            c.stop_reading();
        }
        {
            let q = QUEUE.lock().unwrap();
            conns.retain(|c| {
                !c.dead
                    && (c.reading
                        || !c.output.is_empty()
                        || q.responders.iter().any(|(id, _)| *id == c.id))
            });
        }
        let pfd = |fd: i32, events: i16| libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let mut fds = vec![
            pfd(wake.as_raw_fd(), libc::POLLIN),
            pfd(listener.as_raw_fd(), libc::POLLIN),
        ];
        // Connections with nothing to wait for (closed by the client, answers pending) are
        // left out: a hung-up socket would report POLLHUP at once, over and over.
        let mut polled = Vec::new();
        for (i, c) in conns.iter().enumerate() {
            let mut events = 0;
            if c.reading {
                events |= libc::POLLIN;
            }
            if !c.output.is_empty() {
                events |= libc::POLLOUT;
            }
            if events != 0 {
                fds.push(pfd(c.stream.as_raw_fd(), events));
                polled.push(i);
            }
        }
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd structs for the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            tracing::warn!("rpc poll: {e}");
            return;
        }
        if fds[0].revents != 0 {
            while matches!(wake.read(&mut buf), Ok(n) if n > 0) {}
        }
        if fds[1].revents != 0 {
            accept(&listener, &mut conns);
        }
        for (k, &i) in polled.iter().enumerate() {
            let revents = fds[2 + k].revents;
            if revents == 0 {
                continue;
            }
            let c = &mut conns[i];
            if revents & libc::POLLNVAL != 0 {
                c.dead = true;
            } else if c.reading && revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
                c.read(&mut buf);
            } else if revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                c.dead = true;
            }
        }
    }
}

fn accept(listener: &UnixListener, conns: &mut Vec<Conn>) {
    loop {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                tracing::warn!("rpc accept: {e}");
                return;
            }
        };
        // Only our own user may drive the browser (`ermine_rpc::peer_allowed`).
        if let Err(e) = ermine_rpc::check_peer(&stream) {
            tracing::warn!("rpc: connection refused: {e}");
            continue;
        }
        if let Err(e) = stream.set_nonblocking(true) {
            tracing::warn!("rpc: {e}");
            continue;
        }
        let id = NEXT_CONN.fetch_add(1, Ordering::Relaxed);
        QUEUE.lock().unwrap().live.push(id);
        tracing::debug!(conn = id, "rpc client connected");
        crate::shell::call_on_main(move |s| s.rpc_connected(id));
        conns.push(Conn::new(id, stream));
    }
}

/// One line from connection `conn`: hand it to the main thread; a line that is not a
/// message is answered at once (the returned line).
fn message(conn: u64, text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    match Message::parse(text) {
        Ok(Message::Request(req)) => {
            let responder = req.id.clone().map(|id| Responder::new(conn, id));
            crate::shell::call_on_main(move |s| s.rpc_request(conn, req, responder));
        }
        Ok(Message::Response(resp)) => {
            crate::shell::call_on_main(move |s| s.rpc_response(conn, resp));
        }
        Err(e) => {
            // qutebrowser's IPC JSON (`{"args": [...], "protocol_version": 1}`) is accepted
            // too, so tools written for it keep working.
            if let Some(req) = legacy_request(text) {
                crate::shell::call_on_main(move |s| s.rpc_request(conn, req, None));
            } else {
                return Some(ermine_rpc::line(&Response::err(
                    Value::Null,
                    RpcError::new(ermine_rpc::ERR_PARSE, e),
                )));
            }
        }
    }
    None
}

/// qutebrowser IPC message -> `instance.open` notification.
fn legacy_request(text: &str) -> Option<Request> {
    let v: Value = serde_json::from_str(text).ok()?;
    let obj = v.as_object()?;
    if !obj.contains_key("protocol_version") || !obj.contains_key("args") {
        return None;
    }
    let args: Vec<String> = obj
        .get("args")?
        .as_array()?
        .iter()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect();
    let (commands, urls): (Vec<String>, Vec<String>) =
        args.into_iter().partition(|a| a.starts_with(':'));
    let mut params = serde_json::json!({"urls": urls, "commands": commands});
    if let Some(cwd) = obj.get("cwd") {
        params["cwd"] = cwd.clone();
    }
    if let Some(t) = obj.get("target_arg").and_then(|t| t.as_str()) {
        params["target"] = Value::String(t.to_string());
    }
    Some(Request::notification("instance.open", params))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    /// The one I/O thread: events reach a live connection, a bad line is answered at once,
    /// and a request's answer still reaches a client that closed its end after sending.
    #[test]
    fn io_thread() {
        let path = PathBuf::from(format!("/tmp/ermine-rpc-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (wake_rx, wake_tx) = UnixStream::pair().unwrap();
        wake_rx.set_nonblocking(true).unwrap();
        wake_tx.set_nonblocking(true).unwrap();
        WAKE.set(wake_tx).unwrap();
        std::thread::spawn(move || io_loop(listener, wake_rx));

        let client = UnixStream::connect(&path).unwrap();
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap());
        let mut line = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let id = loop {
            if let Some(&id) = QUEUE.lock().unwrap().live.first() {
                break id;
            }
            assert!(std::time::Instant::now() < deadline, "never accepted");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(writers(), 1);
        assert!(send_to(id, "event\n".into()));
        lines.read_line(&mut line).unwrap();
        assert_eq!(line, "event\n");

        (&client).write_all(b"garbage\n").unwrap();
        line.clear();
        lines.read_line(&mut line).unwrap();
        assert!(line.contains("\"error\""), "{line}");

        let pending = Responder::new(id, Value::from(7));
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while writers() != 0 {
            assert!(std::time::Instant::now() < deadline, "still live after EOF");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!send_to(id, "late event\n".into()));
        pending.ok(Value::from(1));
        line.clear();
        lines.read_line(&mut line).unwrap();
        assert!(line.contains("\"id\":7"), "{line}");
        line.clear();
        assert_eq!(
            lines.read_line(&mut line).unwrap(),
            0,
            "connection not closed"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// A client that reads nothing, or sends a line without end, is dropped past the cap
    /// instead of growing the queue; under it nothing changes.
    #[test]
    fn stuck_client_is_dropped_past_the_cap() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut c = Conn::new(u64::MAX, ours);
        c.max_output = 1000;
        c.max_line = 1000;
        for _ in 0..9 {
            c.queue(&[b'x'; 100]);
        }
        assert!(!c.dead && c.output.len() == 900);
        c.queue(&[b'x'; 101]);
        assert!(c.dead && c.output.is_empty(), "the cap held nothing back");
        // Nothing more is queued for it.
        c.queue(b"event\n");
        assert!(c.output.is_empty());

        let (ours, theirs2) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut c = Conn::new(u64::MAX - 1, ours);
        c.max_line = 1000;
        let mut buf = vec![0u8; 64 * 1024];
        (&theirs2).write_all(&[b'y'; 900]).unwrap();
        c.read(&mut buf);
        assert!(!c.dead && c.input.len() == 900);
        (&theirs2).write_all(&[b'y'; 200]).unwrap();
        c.read(&mut buf);
        assert!(c.dead && c.input.is_empty());
        drop(theirs);
    }

    #[test]
    fn legacy() {
        let r = legacy_request(
            r#"{"args": ["https://a", ":open -t b"], "target_arg": "window", "version": "2.5", "protocol_version": 1, "cwd": "/x"}"#,
        )
        .unwrap();
        assert_eq!(r.method, "instance.open");
        let p = r.params.unwrap();
        assert_eq!(p["urls"], serde_json::json!(["https://a"]));
        assert_eq!(p["commands"], serde_json::json!([":open -t b"]));
        assert_eq!(p["target"], "window");
        assert_eq!(p["cwd"], "/x");
        assert!(legacy_request(r#"{"x": 1}"#).is_none());
        assert!(legacy_request("garbage").is_none());
    }
}
