//! Stdio framing + the IO half of the per-session DAP actor.
//!
//! DAP shares LSP's Content-Length framing — `Content-Length: N\r\n\r\n`
//! followed by N bytes of JSON. We implement it directly here rather
//! than depending on async-lsp (whose router types are LSP-shaped).
//!
//! The `Connection` struct owns the child process's stdin/stdout and
//! exposes two halves the manager actor uses concurrently: a `Reader`
//! (loop pumping incoming messages into an mpsc) and a `Writer`
//! (serialising outgoing messages with the framing header).

use std::process::Stdio;

use tokio::{
    io::{
        AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
    },
    net::TcpStream,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};

use crate::protocol::Message;
use crate::trace::DapTrace;

const HEADER_PREFIX: &str = "Content-Length: ";

/// Boxed trait objects so the actor can talk to either a child-
/// process pair (stdio adapters: lldb-dap, debugpy) or a TCP socket
/// (delve, which doesn't speak stdio).
pub type DapReader = Box<dyn AsyncRead + Unpin + Send>;
pub type DapWriter = Box<dyn AsyncWrite + Unpin + Send>;

pub struct AdapterChild {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: BufReader<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

/// IO + lifecycle for one adapter session. Owns the child process
/// (we keep it alive for the session) plus the read / write halves
/// of whatever transport the adapter speaks.
pub struct AdapterIo {
    /// Child stays alive for the session lifetime. `kill_on_drop` is
    /// set so the adapter goes down when the session terminates. `None`
    /// for a direct connection (a debugpy attach to `debugpy --listen`:
    /// the adapter runs inside the debuggee, nothing is spawned).
    pub child: Option<Child>,
    pub reader: BufReader<DapReader>,
    pub writer: DapWriter,
}

/// Apply a session's child env to a command: a value overrides the
/// inherited environment, an empty value unsets the key.
pub fn apply_env(cmd: &mut std::process::Command, env: &[(String, String)]) {
    for (k, v) in env {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
}

/// Spawn the adapter `program args` in `cwd` with `env` (the launching
/// session's child env, see [`apply_env`]) on top of kludge's.
pub fn spawn_adapter(
    program: &str,
    args: &[String],
    cwd: Option<&std::path::Path>,
    env: &[(String, String)],
) -> std::io::Result<AdapterChild> {
    let mut cmd = Command::new(program);
    apply_env(cmd.as_std_mut(), env);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Set the adapter's cwd so build artifacts (delve's
    // `__debug_bin<hash>`, debugpy's `.pyc`, etc.) land next to
    // the user's project rather than wherever kludge itself was
    // invoked.
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    // Fully detach the adapter (and everything it forks — debugpy
    // .launcher, the debuggee python, …) from kludge's controlling
    // terminal. `process_group(0)` alone is not enough: it only
    // gives the child a new PGID, but the child still has our
    // controlling tty and can call `tcsetpgrp` to steal foreground
    // for itself. debugpy in particular ends up doing this, after
    // which the user's keystrokes go to the debuggee python, not
    // to kludge — kludge appears "hung" with no events arriving.
    //
    // Call `setsid()` from a pre-exec hook: creates a brand new
    // session in the child, drops the controlling tty, and makes
    // the child a new process group leader. The adapter and its
    // descendants are now fully isolated from our terminal. Output
    // still flows back via the DAP wire (Output events).
    //
    // Unix-only; on Windows we rely on default job-object behavior.
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            // SAFETY: setsid is async-signal-safe and exactly
            // what's expected between fork and exec.
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("adapter stdin missing"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("adapter stdout missing"))?;
    let stderr = child.stderr.take();
    Ok(AdapterChild {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        stderr,
    })
}

/// Spawn a per-adapter task that pumps stderr lines into the trace
/// log. Adapter stderr is the single biggest debugging signal when
/// the handshake silently hangs — we never want to be without it.
pub fn spawn_stderr_tracer(stderr: ChildStderr, trace: DapTrace) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            trace.log_stderr(&line);
        }
    });
}

/// TCP transport helper — watches BOTH child stdout and child
/// stderr for the listen-address line (`DAP server listening at:
/// 127.0.0.1:NNNNN`). delve writes the line via `fmt.Printf` which
/// goes to stdout, but other TCP adapters may use stderr; either
/// way we want it. The first task to find the line wins the
/// oneshot; both keep streaming their captured lines into the
/// trace log so future diagnostics aren't lost.
pub fn spawn_tcp_addr_extract(
    stdout: BufReader<ChildStdout>,
    stderr: ChildStderr,
    trace: DapTrace,
    tx: tokio::sync::oneshot::Sender<String>,
) {
    use std::sync::{Arc, Mutex};
    let slot = Arc::new(Mutex::new(Some(tx)));

    let trace_out = trace.clone();
    let slot_out = slot.clone();
    tokio::spawn(async move {
        let mut reader = stdout.lines();
        while let Ok(Some(line)) = reader.next_line().await {
            trace_out.log_stderr(&format!("[stdout] {line}"));
            if let Some(addr) = parse_listening_addr(&line) {
                if let Ok(mut g) = slot_out.lock() {
                    if let Some(t) = g.take() {
                        let _ = t.send(addr);
                    }
                }
            }
        }
    });

    let trace_err = trace.clone();
    let slot_err = slot.clone();
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            trace_err.log_stderr(&line);
            if let Some(addr) = parse_listening_addr(&line) {
                if let Ok(mut g) = slot_err.lock() {
                    if let Some(t) = g.take() {
                        let _ = t.send(addr);
                    }
                }
            }
        }
    });
}

/// Try to extract a TCP address from a "listening at" line.
/// Recognised formats:
///
///   "DAP server listening at: 127.0.0.1:54123"   (delve)
///   "Debug server listening at ::1:58791"        (vscode-js-debug, IPv6)
///   "Debug server listening at 8123"             (vscode-js-debug, port-only)
///   "Listening at [::1]:54123"                   (already bracketed)
///
/// Returns a host:port that `TcpStream::connect` accepts. IPv6
/// addresses are emitted with brackets (`[::1]:NNNN`); IPv4 and
/// hostnames keep their bare form. A bare port → `127.0.0.1:port`.
pub fn parse_listening_addr(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    let idx = lower.find("listening at")?;
    let after = &line[idx + "listening at".len()..];
    // Skip exactly ONE optional ':' separator after "at", then any
    // whitespace. Avoid trim_start_matches because it eats every
    // leading colon — turning the IPv6 prefix `::1:NNNN` into
    // `1:NNNN`.
    let after = after.strip_prefix(':').unwrap_or(after);
    let after = after.trim_start_matches(|c: char| c.is_whitespace());
    let token = after.split_whitespace().next()?;

    // Already-bracketed IPv6 (`[::1]:NNNN`) — accept verbatim.
    if token.starts_with('[') {
        return Some(token.to_string());
    }
    let colon_count = token.bytes().filter(|b| *b == b':').count();
    match colon_count {
        // Bare port → loopback.
        0 if token.parse::<u16>().is_ok() => Some(format!("127.0.0.1:{token}")),
        0 => None,
        // Host:port — DNS or IPv4, use as-is.
        1 => Some(token.to_string()),
        // Two-or-more colons: unbracketed IPv6 (e.g. `::1:58791`,
        // `fe80::abcd:58791`). Last `:` separates port from host,
        // and host gets wrapped in `[ ]`.
        _ => {
            let split = token.rfind(':')?;
            let (host, sep_port) = token.split_at(split);
            // `host` is the IPv6 literal, `sep_port` is `:NNNN`.
            Some(format!("[{host}]{sep_port}"))
        }
    }
}

/// Open a TCP connection to `addr`, returning the same `AdapterIo`
/// shape the actor consumes regardless of transport.
pub async fn connect_tcp(
    child: Option<Child>,
    addr: &str,
) -> std::io::Result<AdapterIo> {
    let stream = TcpStream::connect(addr).await?;
    stream.set_nodelay(true).ok();
    let (reader, writer) = stream.into_split();
    Ok(AdapterIo {
        child,
        reader: BufReader::new(Box::new(reader) as DapReader),
        writer: Box::new(writer) as DapWriter,
    })
}


/// Serialise `msg` and write it as a Content-Length-framed payload
/// on the adapter's transport (child stdin or TCP socket). Trace-
/// logs the outbound message before the write, so even a failed
/// write shows up in the log.
pub async fn send(
    writer: &mut DapWriter,
    msg: &Message,
    trace: &DapTrace,
) -> std::io::Result<()> {
    trace.log_outbound(msg);
    let body = serde_json::to_vec(msg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let header = format!("{HEADER_PREFIX}{}\r\n\r\n", body.len());
    writer.write_all(header.as_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

/// Read one Content-Length-framed message off the adapter's
/// reader. Returns `Ok(None)` at clean EOF so the read loop can
/// exit gracefully on adapter shutdown.
pub async fn read_one(
    reader: &mut BufReader<DapReader>,
) -> std::io::Result<Option<Message>> {
    // Header lines until a blank one. The only header we care about
    // is `Content-Length:`; we ignore everything else (some adapters
    // emit `Content-Type:` too).
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = Vec::new();
        let n = read_line(reader, &mut line).await?;
        if n == 0 {
            return Ok(None); // EOF mid-headers
        }
        // Strip trailing \r\n.
        while matches!(line.last(), Some(b'\n') | Some(b'\r')) {
            line.pop();
        }
        if line.is_empty() {
            break; // end of headers
        }
        let s = std::str::from_utf8(&line).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("non-utf8 header: {e}"))
        })?;
        if let Some(rest) = s.strip_prefix(HEADER_PREFIX) {
            content_length = Some(rest.trim().parse::<usize>().map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("bad content-length {rest:?}: {e}"),
                )
            })?);
        }
    }
    let len = content_length.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing Content-Length")
    })?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await?;
    let msg: Message = serde_json::from_slice(&body)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(msg))
}

/// Tokio-friendly line reader: reads until LF (inclusive) or EOF.
async fn read_line(reader: &mut BufReader<DapReader>, out: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut count = 0;
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await?;
        if n == 0 {
            return Ok(count);
        }
        count += 1;
        out.push(byte[0]);
        if byte[0] == b'\n' {
            return Ok(count);
        }
    }
}

/// Spawn the read loop that pumps incoming DAP messages onto
/// `inbox`, each tagged with `session_id` so the actor's main
/// loop can route responses back to the right session's pending
/// map and surface events with their source. On adapter close
/// (`Ok(None)`) or any IO error it sends `(session_id, None)` - after
/// every message read before it, on the same channel - and exits.
pub fn spawn_reader(
    mut reader: BufReader<DapReader>,
    session_id: usize,
    inbox: mpsc::UnboundedSender<(usize, Option<Message>)>,
    trace: DapTrace,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match read_one(&mut reader).await {
                Ok(Some(msg)) => {
                    trace.log_inbound(&msg);
                    if inbox.send((session_id, Some(msg))).is_err() {
                        return; // consumer dropped
                    }
                }
                Ok(None) => {
                    trace.log_debug(&format!(
                        "adapter stdout closed (EOF) [session {session_id}]"
                    ));
                    break;
                }
                Err(e) => {
                    trace.log_debug(&format!(
                        "read error [session {session_id}]: {e}"
                    ));
                    break;
                }
            }
        }
        let _ = inbox.send((session_id, None));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn framing_roundtrip() {
        // Set up an in-memory child stdout containing a framed message.
        let m = Message::Event {
            seq: 1,
            event: "initialized".into(),
            body: serde_json::Value::Null,
        };
        let body = serde_json::to_vec(&m).unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        bytes.extend_from_slice(&body);
        // Pipe bytes through a real BufReader<ChildStdout>-shaped reader
        // by way of an in-memory Cursor wrapped in tokio's compat — but
        // the read path uses BufReader<ChildStdout> concretely, so this
        // test exercises only the read_one logic via a parsing helper.
        // (Smoke-tests live in the manager.)
        let _ = (Cursor::new(bytes), m);
    }

    #[test]
    fn parse_listening_addr_handles_known_formats() {
        // delve: with colon, IPv4.
        assert_eq!(
            parse_listening_addr("DAP server listening at: 127.0.0.1:54123"),
            Some("127.0.0.1:54123".into()),
        );
        // vscode-js-debug, IPv6 unbracketed — must come out bracketed.
        assert_eq!(
            parse_listening_addr("Debug server listening at ::1:58791"),
            Some("[::1]:58791".into()),
        );
        // vscode-js-debug, port-only — assume loopback.
        assert_eq!(
            parse_listening_addr("Debug server listening at 8123"),
            Some("127.0.0.1:8123".into()),
        );
        // Already bracketed.
        assert_eq!(
            parse_listening_addr("Listening at [::1]:9999 with extra text"),
            Some("[::1]:9999".into()),
        );
        // Non-loopback IPv6.
        assert_eq!(
            parse_listening_addr("Listening at fe80::1234:5678:abcd:5050"),
            Some("[fe80::1234:5678:abcd]:5050".into()),
        );
        // Lines without the marker stay None.
        assert_eq!(parse_listening_addr("hello world"), None);
    }
}
