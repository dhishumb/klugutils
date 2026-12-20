//! earwig's side of the Python agent: a unix stream socket each agent
//! connects to (one connection per Python process), and requests sent to
//! all of them.
//!
//! Newline-delimited JSON both ways. The agent starts with a `hello`
//! ([`AgentHello`]); earwig sends `{"t":"profile","id":N,"interval_ms":5,
//! "seconds":3,"times":true}` (`times`: also when each sampling round
//! was taken and which stacks it saw, for a call's profile),
//! `{"t":"heap","id":N,"top":40,"frames":10}` or
//! `{"t":"heap_stop","id":N}`; each reply carries the same `t` and `id`
//! (or `"t":"error"` with `error`). See [`crate::profile::python`] for the
//! replies' shape.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::AgentHello;

/// A reply line longer than this drops the agent (a broken agent must
/// not exhaust memory).
const MAX_LINE: usize = 64 << 20;

pub(crate) type OnChange = Box<dyn Fn(Vec<AgentHello>) + Send + Sync>;

struct Agent {
    hello: AgentHello,
    writer: Mutex<UnixStream>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    alive: AtomicBool,
}

struct Shared {
    agents: Mutex<Vec<Arc<Agent>>>,
    next_id: AtomicU64,
    on_change: OnChange,
    /// Held while a change is reported, so reports never overtake each
    /// other: the last one always carries the current list.
    notify: Mutex<()>,
    stop: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn changed(&self) {
        let _one_at_a_time = lock(&self.notify);
        let list: Vec<AgentHello> = lock(&self.agents)
            .iter()
            .filter(|a| a.alive.load(Ordering::SeqCst))
            .map(|a| a.hello.clone())
            .collect();
        (self.on_change)(list);
    }
}

/// The listening socket and its connected agents.
pub(crate) struct AgentServer {
    path: PathBuf,
    shared: Arc<Shared>,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl AgentServer {
    pub(crate) fn start(path: &Path, on_change: OnChange) -> std::io::Result<AgentServer> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            agents: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            on_change,
            notify: Mutex::new(()),
            stop: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        });
        let s2 = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("earwig-agents".into())
            .spawn(move || accept_loop(listener, s2))?;
        Ok(AgentServer {
            path: path.to_path_buf(),
            shared,
            accept: Mutex::new(Some(accept)),
        })
    }

    /// The connected agents.
    pub(crate) fn agents(&self) -> Vec<AgentHello> {
        lock(&self.shared.agents)
            .iter()
            .filter(|a| a.alive.load(Ordering::SeqCst))
            .map(|a| a.hello.clone())
            .collect()
    }

    /// Send a request to every connected agent and wait (up to
    /// `timeout`) for their replies. `make` builds the request from its id.
    pub(crate) fn request_all(
        &self,
        make: impl Fn(u64) -> Value,
        timeout: Duration,
    ) -> Vec<(AgentHello, Result<Value, String>)> {
        let agents: Vec<Arc<Agent>> = lock(&self.shared.agents)
            .iter()
            .filter(|a| a.alive.load(Ordering::SeqCst))
            .cloned()
            .collect();
        let mut waiting = Vec::new();
        for a in agents {
            let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel();
            lock(&a.pending).insert(id, tx);
            let mut line = make(id).to_string();
            line.push('\n');
            let sent = lock(&a.writer).write_all(line.as_bytes());
            match sent {
                Ok(()) => waiting.push((a, id, Some(rx))),
                Err(e) => {
                    lock(&a.pending).remove(&id);
                    waiting.push((a, id, None));
                    let _ = e;
                }
            }
        }
        let deadline = Instant::now() + timeout;
        let mut out = Vec::new();
        for (a, id, rx) in waiting {
            let res = match rx {
                None => Err("the agent's connection is closed".to_string()),
                Some(rx) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(left) {
                        Ok(v) if v.get("t").and_then(Value::as_str) == Some("error") => Err(v
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("the agent failed")
                            .to_string()),
                        Ok(v) => Ok(v),
                        Err(_) => {
                            lock(&a.pending).remove(&id);
                            Err(if a.alive.load(Ordering::SeqCst) {
                                "the agent did not answer in time".to_string()
                            } else {
                                "the process ended".to_string()
                            })
                        }
                    }
                }
            };
            out.push((a.hello.clone(), res));
        }
        out
    }

    /// Stop accepting, disconnect every agent (they go quiet) and
    /// remove the socket. Idempotent.
    pub(crate) fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        for a in lock(&self.shared.agents).iter() {
            let _ = lock(&a.writer).shutdown(std::net::Shutdown::Both);
        }
        let accept = lock(&self.accept).take();
        if let Some(t) = accept {
            let _ = t.join();
        }
        let threads: Vec<JoinHandle<()>> = lock(&self.shared.threads).drain(..).collect();
        for t in threads {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for AgentServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(listener: UnixListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let s = Arc::clone(&shared);
                if let Ok(h) = std::thread::Builder::new()
                    .name("earwig-agent".into())
                    .spawn(move || serve(stream, s))
                {
                    let mut t = lock(&shared.threads);
                    t.retain(|h| !h.is_finished());
                    t.push(h);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Read one line (bounded); `Ok(None)` on timeout.
fn read_line(r: &mut BufReader<UnixStream>, buf: &mut Vec<u8>) -> std::io::Result<Option<usize>> {
    loop {
        let avail = match r.fill_buf() {
            Ok(b) => b,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if avail.is_empty() {
            return Ok(Some(0));
        }
        match avail.iter().position(|&b| b == b'\n') {
            Some(i) => {
                buf.extend_from_slice(&avail[..i]);
                r.consume(i + 1);
                return Ok(Some(buf.len() + 1));
            }
            None => {
                let n = avail.len();
                buf.extend_from_slice(avail);
                r.consume(n);
                if buf.len() > MAX_LINE {
                    return Err(std::io::Error::other("line too long"));
                }
            }
        }
    }
}

/// Empty `buf` for the next line, and give back the memory a big reply
/// (a heap snapshot can be megabytes) took: an agent stays connected for
/// as long as its program runs.
fn release_line(buf: &mut Vec<u8>) {
    buf.clear();
    if buf.capacity() > KEEP_BUF {
        *buf = Vec::new();
    }
}

/// Reply buffer kept between lines.
const KEEP_BUF: usize = 256 * 1024;

fn serve(stream: UnixStream, shared: Arc<Shared>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let _ = writer.set_write_timeout(Some(Duration::from_secs(5)));
    let mut r = BufReader::with_capacity(256 * 1024, stream);
    let mut buf = Vec::new();
    // The hello first, within a few seconds.
    let started = Instant::now();
    let hello: AgentHello = loop {
        if shared.stop.load(Ordering::SeqCst) || started.elapsed() > Duration::from_secs(5) {
            return;
        }
        match read_line(&mut r, &mut buf) {
            Ok(None) => continue,
            Ok(Some(0)) | Err(_) => return,
            Ok(Some(_)) => {
                let h = serde_json::from_slice::<AgentHello>(&buf);
                buf.clear();
                match h {
                    Ok(h) => break h,
                    Err(_) => return,
                }
            }
        }
    };
    let agent = Arc::new(Agent {
        hello,
        writer: Mutex::new(writer),
        pending: Mutex::new(HashMap::new()),
        alive: AtomicBool::new(true),
    });
    {
        let mut list = lock(&shared.agents);
        list.retain(|a| a.alive.load(Ordering::SeqCst));
        list.push(Arc::clone(&agent));
    }
    shared.changed();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        match read_line(&mut r, &mut buf) {
            Ok(None) => continue,
            Ok(Some(0)) | Err(_) => break,
            Ok(Some(_)) => {
                if let Ok(v) = serde_json::from_slice::<Value>(&buf)
                    && let Some(id) = v.get("id").and_then(Value::as_u64)
                    && let Some(tx) = lock(&agent.pending).remove(&id)
                {
                    let _ = tx.send(v);
                }
                release_line(&mut buf);
            }
        }
    }
    agent.alive.store(false, Ordering::SeqCst);
    lock(&agent.pending).clear();
    lock(&shared.agents).retain(|a| !Arc::ptr_eq(a, &agent));
    if !shared.stop.load(Ordering::SeqCst) {
        shared.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_big_reply_does_not_keep_its_buffer() {
        let mut buf = vec![0u8; 8 << 20];
        release_line(&mut buf);
        assert!(buf.is_empty() && buf.capacity() <= KEEP_BUF);
        let mut small = Vec::with_capacity(1024);
        small.extend_from_slice(b"{}");
        release_line(&mut small);
        assert_eq!(small.capacity(), 1024, "a small buffer is reused");
    }

    #[test]
    fn hello_request_reply_and_disconnect() {
        let dir = std::env::temp_dir().join(format!(
            "ew-agent-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("py.sock");
        let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
        let s2 = Arc::clone(&seen);
        let server = AgentServer::start(&path, Box::new(move |l| lock(&s2).push(l.len()))).unwrap();
        let mut c = UnixStream::connect(&path).unwrap();
        c.write_all(b"{\"t\":\"hello\",\"v\":1,\"pid\":4242,\"python\":\"3.13.5\"}\n")
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while server.agents().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.agents()[0].pid, 4242);
        // Answer the request from a thread, as an agent would.
        let mut c2 = c.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let mut got = Vec::new();
            let mut b = [0u8; 1];
            while c2.read(&mut b).unwrap() == 1 && b[0] != b'\n' {
                got.push(b[0]);
            }
            let v: Value = serde_json::from_slice(&got).unwrap();
            let id = v["id"].as_u64().unwrap();
            c2.write_all(format!("{{\"t\":\"pong\",\"id\":{id}}}\n").as_bytes())
                .unwrap();
        });
        let r = server.request_all(
            |id| serde_json::json!({"t": "ping", "id": id}),
            Duration::from_secs(5),
        );
        t.join().unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1.as_ref().unwrap()["t"], "pong");
        drop(c);
        // The list empties first, then the change is reported: wait for
        // the report, not the list.
        let until = Instant::now() + Duration::from_secs(5);
        while lock(&seen).len() < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(server.agents().is_empty());
        assert_eq!(*lock(&seen), vec![1, 0]);
        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
