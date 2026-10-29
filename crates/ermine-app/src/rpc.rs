//! The RPC server's thread side: a Unix socket listener, one reader thread and one writer
//! thread per connection. Every request becomes a `call_on_main` closure, so the shell
//! handles it on the main thread (`shell/rpc.rs`); answers travel back through the
//! connection's channel. Protocol and socket location: the `ermine-rpc` crate.

use ermine_rpc::{Message, Request, Response, RpcError};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

static SOCKET: OnceLock<PathBuf> = OnceLock::new();
static NEXT_CONN: AtomicU64 = AtomicU64::new(1);
/// Connection ids whose writer is still alive, with the sender to it.
static WRITERS: Mutex<Vec<(u64, Sender<String>)>> = Mutex::new(Vec::new());

/// Answers one request; may be used from any thread, now or later.
pub struct Responder {
    conn: u64,
    id: Value,
    tx: Sender<String>,
}

impl Responder {
    pub fn ok(self, result: Value) {
        let _ = self
            .tx
            .send(ermine_rpc::line(&Response::ok(self.id, result)));
    }

    pub fn err(self, error: RpcError) {
        let _ = self
            .tx
            .send(ermine_rpc::line(&Response::err(self.id, error)));
    }

    pub fn conn(&self) -> u64 {
        self.conn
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
    std::thread::Builder::new()
        .name("rpc-accept".into())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    // Only our own user may drive the browser (`ermine_rpc::peer_allowed`).
                    Ok(s) => match ermine_rpc::check_peer(&s) {
                        Ok(()) => connection(s),
                        Err(e) => tracing::warn!("rpc: connection refused: {e}"),
                    },
                    Err(e) => {
                        tracing::warn!("rpc accept: {e}");
                        break;
                    }
                }
            }
        })?;
    tracing::info!("rpc listening on {}", path.display());
    Ok(path)
}

/// Remove the socket file (on quit).
pub fn shutdown() {
    if let Some(p) = SOCKET.get() {
        let _ = std::fs::remove_file(p);
    }
}

/// Connections whose writer is still registered (`ermine://version`).
pub fn writers() -> usize {
    WRITERS.lock().map(|w| w.len()).unwrap_or(0)
}

pub fn socket() -> Option<&'static PathBuf> {
    SOCKET.get()
}

/// Send a line to connection `conn` (an event or a request to a client); false if gone.
pub fn send_to(conn: u64, line: String) -> bool {
    let writers = WRITERS.lock().unwrap();
    match writers.iter().find(|(c, _)| *c == conn) {
        Some((_, tx)) => tx.send(line).is_ok(),
        None => false,
    }
}

fn connection(stream: UnixStream) {
    let conn = NEXT_CONN.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<String>();
    WRITERS.lock().unwrap().push((conn, tx.clone()));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("rpc: {e}");
            return;
        }
    };
    let _ = std::thread::Builder::new()
        .name(format!("rpc-write-{conn}"))
        .spawn(move || {
            for line in rx {
                if writer.write_all(line.as_bytes()).is_err() {
                    break;
                }
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
    let _ = std::thread::Builder::new()
        .name(format!("rpc-read-{conn}"))
        .spawn(move || {
            tracing::debug!(conn, "rpc client connected");
            crate::shell::call_on_main(move |s| s.rpc_connected(conn));
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                match Message::parse(text) {
                    Ok(Message::Request(req)) => {
                        let responder = req.id.clone().map(|id| Responder {
                            conn,
                            id,
                            tx: tx.clone(),
                        });
                        crate::shell::call_on_main(move |s| s.rpc_request(conn, req, responder));
                    }
                    Ok(Message::Response(resp)) => {
                        crate::shell::call_on_main(move |s| s.rpc_response(conn, resp));
                    }
                    Err(e) => {
                        // qutebrowser's IPC JSON (`{"args": [...], "protocol_version": 1}`)
                        // is accepted too, so tools written for it keep working.
                        if let Some(req) = legacy_request(text) {
                            crate::shell::call_on_main(move |s| s.rpc_request(conn, req, None));
                        } else {
                            let _ = tx.send(ermine_rpc::line(&Response::err(
                                Value::Null,
                                RpcError::new(ermine_rpc::ERR_PARSE, e),
                            )));
                        }
                    }
                }
            }
            tracing::debug!(conn, "rpc client disconnected");
            WRITERS.lock().unwrap().retain(|(c, _)| *c != conn);
            crate::shell::call_on_main(move |s| s.rpc_disconnected(conn));
        });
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
