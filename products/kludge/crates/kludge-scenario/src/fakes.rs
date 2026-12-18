//! Stand-ins for the programs Kludge talks to: an Issei that writes a
//! scripted launch, and a debug adapter (DAP over TCP, as `debugpy
//! --listen` serves it) that answers every request.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// A fake `issei` (a `/bin/sh` script, for [`crate::Scratch::install`]):
/// `--version` says 7.3.0, `list` / `profile` / `project` print `[]`, and
/// `launch ... --events <file>` appends `events` (JSON lines) to the file,
/// then waits for SIGTERM, on which it writes `stopping` and `down` - as
/// Issei does - and exits. It never runs anything.
pub fn issei_script(events: &[Value]) -> String {
    let lines: Vec<String> = events.iter().map(|e| e.to_string()).collect();
    format!(
        r#"#!/bin/sh
case "$1" in
  --version) echo "issei 7.3.0"; exit 0 ;;
  list|profile|project) echo '[]'; exit 0 ;;
esac
ev=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--events" ]; then ev="$2"; fi
  shift
done
[ -n "$ev" ] || exit 2
stop() {{
  echo '{{"type":"stopping","signal":"SIGTERM"}}' >> "$ev"
  echo '{{"type":"down","restored":[],"errors":[]}}' >> "$ev"
  exit 0
}}
trap stop TERM
cat >> "$ev" <<'EVENTS'
{}
EVENTS
# Wait for the signal (a minute at most): `wait` on a short sleep lets
# the trap run at once.
i=0
while [ $i -lt 600 ]; do
  sleep 0.1 &
  wait $!
  i=$((i+1))
done
"#,
        lines.join("\n")
    )
}

type Conn = Arc<Mutex<TcpStream>>;

/// A debug adapter on `127.0.0.1:<port>`: every request succeeds (with
/// the body a client needs for `initialize`, `threads`,
/// `setBreakpoints`), `initialized` follows `initialize`, and right after
/// `initialize` it sends the `output` events given (debugpy sends its
/// telemetry there). [`Self::output`] sends one later, when the scenario
/// says. Records the commands it was sent.
pub struct FakeDap {
    pub port: u16,
    commands: Arc<Mutex<Vec<String>>>,
    conns: Arc<Mutex<Vec<Conn>>>,
    seq: Arc<AtomicU64>,
}

impl FakeDap {
    /// Listening at once; `outputs` are `output` event bodies (`category`,
    /// `output`).
    pub fn start(outputs: Vec<Value>) -> FakeDap {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fake adapter");
        let port = listener.local_addr().expect("its port").port();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let conns: Arc<Mutex<Vec<Conn>>> = Arc::new(Mutex::new(Vec::new()));
        let seq = Arc::new(AtomicU64::new(1));
        let (seen, all, n) = (commands.clone(), conns.clone(), seq.clone());
        std::thread::Builder::new()
            .name("fake-dap".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let Ok(w) = stream.try_clone() else { continue };
                    let w = Arc::new(Mutex::new(w));
                    lock(&all).push(w.clone());
                    let (seen, outputs, n) = (seen.clone(), outputs.clone(), n.clone());
                    std::thread::spawn(move || serve(stream, &w, &outputs, &seen, &n));
                }
            })
            .expect("fake adapter thread");
        FakeDap {
            port,
            commands,
            conns,
            seq,
        }
    }

    /// The commands received so far, in order.
    pub fn commands(&self) -> Vec<String> {
        lock(&self.commands).clone()
    }

    /// Send an `output` event with `body` on every connection.
    pub fn output(&self, body: Value) {
        for c in lock(&self.conns).iter() {
            send(
                c,
                &self.seq,
                json!({"type": "event", "event": "output", "body": body}),
            );
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn send(out: &Conn, seq: &AtomicU64, mut msg: Value) -> bool {
    msg["seq"] = json!(seq.fetch_add(1, Ordering::SeqCst));
    let body = msg.to_string();
    lock(out)
        .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .is_ok()
}

fn serve(
    stream: TcpStream,
    out: &Conn,
    outputs: &[Value],
    seen: &Mutex<Vec<String>>,
    seq: &AtomicU64,
) {
    let mut rd = BufReader::new(stream);
    loop {
        let Some(req) = read_message(&mut rd) else {
            return;
        };
        let command = req["command"].as_str().unwrap_or("").to_string();
        lock(seen).push(command.clone());
        let body = match command.as_str() {
            "initialize" => json!({"supportsConfigurationDoneRequest": true}),
            "threads" => json!({"threads": [{"id": 1, "name": "MainThread"}]}),
            "setBreakpoints" => {
                let n = req["arguments"]["breakpoints"]
                    .as_array()
                    .map_or(0, Vec::len);
                json!({"breakpoints": vec![json!({"verified": true}); n]})
            }
            "stackTrace" => json!({"stackFrames": [], "totalFrames": 0}),
            "scopes" => json!({"scopes": []}),
            "variables" => json!({"variables": []}),
            _ => json!({}),
        };
        let resp = json!({
            "type": "response", "request_seq": req["seq"], "success": true,
            "command": command, "body": body,
        });
        if !send(out, seq, resp) {
            return;
        }
        if command == "initialize" {
            let events = std::iter::once(json!({"type": "event", "event": "initialized"})).chain(
                outputs
                    .iter()
                    .map(|o| json!({"type": "event", "event": "output", "body": o})),
            );
            for e in events {
                if !send(out, seq, e) {
                    return;
                }
            }
        }
        if command == "disconnect" {
            return;
        }
    }
}

/// One `Content-Length:` framed message; `None` at the end of the stream.
fn read_message(rd: &mut BufReader<TcpStream>) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if rd.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0u8; len?];
    rd.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}
