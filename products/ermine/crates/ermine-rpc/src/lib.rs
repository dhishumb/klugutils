//! Ermine's remote protocol: JSON-RPC 2.0, one JSON object per line, over a Unix socket.
//! The browser is the server; scripts, `ermine-cli` and a second `ermine` process are
//! clients. Requests carry an `id`; notifications (events) do not. The browser also sends
//! requests to clients that registered commands (`command.invoke`), so both directions are
//! read with [`Message`].
//!
//! Socket location (replicated by the Python and Node SDKs):
//! 1. `$ERMINE_RPC_SOCKET` if set;
//! 2. else `<runtime>/ermine-<uid>/<hash>.sock`, where `<runtime>` is `$XDG_RUNTIME_DIR`,
//!    else `$TMPDIR`, else `/tmp`; `<hash>` is the FNV-1a 64-bit hash (16 lowercase hex
//!    digits) of the UTF-8 bytes of the Ermine home directory ([`ermine_dir`]:
//!    `$ERMINE_DIR`, else `~/.klugutils/data/ermine`, whether or not it exists). One
//!    socket per home directory, so test profiles never collide; the name changes when
//!    the folder moves, so every client must find the same folder.
//!
//! Error codes: the JSON-RPC standard ones plus `-32000` (a command reported an error;
//! `data.messages` lists what it said), `-32001` (the browser is not ready yet), `-32002`
//! (a prompt was dismissed), `-32003` (no such tab, pane or window).
//!
//! This crate is also the Rust SDK: [`Client`] connects ([`Client::connect`]), calls
//! methods ([`Client::call`], [`Client::run`]) and reads events and `command.invoke`
//! requests ([`Client::next_message`]). `docs/RPC.md` is the method and event reference,
//! `docs/INTERFACES.md` says what is promised, and `docs/dev/ARCHITECTURE.md` describes the
//! server side in the browser.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const PROTOCOL_VERSION: u32 = 1;

pub const ERR_PARSE: i64 = -32700;
pub const ERR_INVALID_REQUEST: i64 = -32600;
pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
pub const ERR_COMMAND: i64 = -32000;
pub const ERR_NOT_READY: i64 = -32001;
pub const ERR_CANCELLED: i64 = -32002;
pub const ERR_NO_SUCH_TAB: i64 = -32003;

/// FNV-1a, 64 bit: tiny, dependency-free and easy to port to the other SDKs.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Ermine's home directory, for the browser and every client alike:
///
/// 1. `$ERMINE_DIR` when set;
/// 2. else `<root>/data/ermine`, whether or not it exists, `<root>` being `$KLUG_HOME`,
///    else `$HOME/.klugutils` (`klug-paths`; `install.sh --migrate` moved `~/.ermine`
///    there). The old `$HOME/.ermine` is never looked at to decide this
///    ([`unmigrated_line`]);
/// 3. a relative `.ermine` with no home at all.
pub fn ermine_dir() -> PathBuf {
    ermine_dir_in(&klug_paths::System)
}

/// The one line the browser logs at start when its files were never moved: `~/.ermine`
/// still holds them and `~/.klugutils/data/ermine` does not exist. `None` with
/// `$ERMINE_DIR` set. Ermine carries on with the new folder; nothing is moved. Ask it
/// before the folder is made.
pub fn unmigrated_line() -> Option<String> {
    unmigrated_line_in(&klug_paths::System)
}

/// [`unmigrated_line`] with the environment given.
pub fn unmigrated_line_in(env: &dyn klug_paths::Env) -> Option<String> {
    if env.var_os("ERMINE_DIR").is_some() {
        return None;
    }
    let old = klug_paths::unmigrated_in(env, klug_paths::Product::Ermine)?;
    Some(format!(
        "ermine: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        old.display()
    ))
}

/// [`ermine_dir`] with the environment given.
pub fn ermine_dir_in(env: &dyn klug_paths::Env) -> PathBuf {
    if let Some(dir) = env.var_os("ERMINE_DIR") {
        return PathBuf::from(dir);
    }
    klug_paths::data_dir_in(env, klug_paths::Product::Ermine)
        .unwrap_or_else(|| PathBuf::from(".ermine"))
}

/// The directory holding the socket (created on demand by the server, mode 0700).
pub fn socket_dir() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .or_else(|| std::env::var_os("TMPDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let uid = unsafe { libc::getuid() };
    runtime.join(format!("ermine-{uid}"))
}

/// The socket path for the Ermine home directory `dir`.
pub fn socket_path_for(dir: &Path) -> PathBuf {
    let hash = fnv1a64(dir.as_os_str().as_encoded_bytes());
    socket_dir().join(format!("{hash:016x}.sock"))
}

/// The socket path for this environment (`$ERMINE_RPC_SOCKET` wins).
pub fn socket_path() -> PathBuf {
    match std::env::var_os("ERMINE_RPC_SOCKET") {
        Some(p) => PathBuf::from(p),
        None => socket_path_for(&ermine_dir()),
    }
}

/// The effective uid of this process: what the kernel reports for us to a peer.
pub fn own_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The effective uid of the process at the other end of a connected Unix socket
/// (`SO_PEERCRED` on Linux, `getpeereid` on macOS and the BSDs).
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: an all-zero ucred is valid; getsockopt writes at most `len` bytes into it.
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: valid out-pointers for one uid_t and one gid_t.
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
}

/// Whether a peer may use the socket: only our own user, and never a peer whose uid could
/// not be read. The socket's 0600 mode and its 0700 directory say the same; this holds
/// even where they do not (a socket path set through `$ERMINE_RPC_SOCKET`, a directory
/// someone else created first).
pub fn peer_allowed(peer: Option<u32>, own: u32) -> bool {
    peer == Some(own)
}

/// Refuse a connection whose peer is another user (both ends call this: the browser for
/// its clients, a client for the browser it reached).
pub fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let peer = peer_uid(stream).ok();
    if peer_allowed(peer, own_uid()) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        match peer {
            Some(uid) => format!("the other end of the socket is uid {uid}, not us"),
            None => "the other end of the socket has no readable uid".to_string(),
        },
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Request {
    pub jsonrpc: String,
    /// Absent for notifications (no reply expected).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Request {
    pub fn new(id: impl Into<Value>, method: &str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id: Some(id.into()),
            method: method.into(),
            params: Some(params),
        }
    }

    pub fn notification(method: &str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id: None,
            method: method.into(),
            params: Some(params),
        }
    }

    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }

    /// The params as an object (an absent `params` is an empty object).
    pub fn params(&self) -> serde_json::Map<String, Value> {
        match &self.params {
            Some(Value::Object(m)) => m.clone(),
            _ => serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::new(ERR_INVALID_PARAMS, msg)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: RpcError) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(error),
        }
    }

    pub fn into_result(self) -> Result<Value, RpcError> {
        match (self.result, self.error) {
            (_, Some(e)) => Err(e),
            (Some(v), None) => Ok(v),
            (None, None) => Ok(Value::Null),
        }
    }
}

/// One line read from the socket, either direction.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request(Request),
    Response(Response),
}

impl Message {
    /// Classify a line: an object with `method` is a request or notification, otherwise a
    /// response. Returns the parse problem for anything else.
    pub fn parse(line: &str) -> Result<Message, String> {
        let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if !v.is_object() {
            return Err("not a JSON object".into());
        }
        if v.get("method").is_some() {
            serde_json::from_value(v)
                .map(Message::Request)
                .map_err(|e| e.to_string())
        } else {
            serde_json::from_value(v)
                .map(Message::Response)
                .map_err(|e| e.to_string())
        }
    }
}

/// Serialize a message as one line (with the newline).
pub fn line<T: Serialize>(msg: &T) -> String {
    let mut s = serde_json::to_string(msg).unwrap_or_default();
    s.push('\n');
    s
}

// --- client --------------------------------------------------------------------------------

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    Rpc(RpcError),
    Protocol(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Io(e) => write!(f, "{e}"),
            ClientError::Rpc(e) => write!(f, "{}", e.message),
            ClientError::Protocol(e) => write!(f, "protocol error: {e}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(e: io::Error) -> Self {
        ClientError::Io(e)
    }
}

impl From<RpcError> for ClientError {
    fn from(e: RpcError) -> Self {
        ClientError::Rpc(e)
    }
}

/// A blocking client: `call` sends a request and waits for its response; requests and
/// notifications the browser sends meanwhile are queued for `next_message`.
pub struct Client {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
    pending: VecDeque<Message>,
}

impl Client {
    /// Connect to the socket for this environment.
    pub fn connect() -> io::Result<Client> {
        Self::connect_to(&socket_path())
    }

    /// Connect to `path`. A socket served by another user is refused: it could be a
    /// stand-in waiting in a shared directory for the URLs and commands we would send.
    pub fn connect_to(path: &Path) -> io::Result<Client> {
        let stream = UnixStream::connect(path)?;
        check_peer(&stream)?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Client {
            writer: stream,
            reader,
            next_id: 1,
            pending: VecDeque::new(),
        })
    }

    pub fn set_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.writer.set_read_timeout(timeout)?;
        self.reader.get_ref().set_read_timeout(timeout)
    }

    pub fn send<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        self.writer.write_all(line(msg).as_bytes())
    }

    /// Read the next line from the browser (EOF is an error).
    pub fn read_message(&mut self) -> Result<Message, ClientError> {
        let mut buf = String::new();
        loop {
            buf.clear();
            let n = self.reader.read_line(&mut buf)?;
            if n == 0 {
                return Err(ClientError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed",
                )));
            }
            let t = buf.trim();
            if t.is_empty() {
                continue;
            }
            return Message::parse(t).map_err(ClientError::Protocol);
        }
    }

    /// The next message: queued ones first, then the socket.
    pub fn next_message(&mut self) -> Result<Message, ClientError> {
        if let Some(m) = self.pending.pop_front() {
            return Ok(m);
        }
        self.read_message()
    }

    /// Send `method` and wait for its result; other traffic is queued.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&Request::new(id, method, params))?;
        loop {
            match self.read_message()? {
                Message::Response(r) if r.id == json!(id) => return Ok(r.into_result()?),
                other => self.pending.push_back(other),
            }
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.send(&Request::notification(method, params))
    }

    /// Answer a request the browser sent us (`command.invoke`).
    pub fn respond(&mut self, id: Value, result: Result<Value, RpcError>) -> io::Result<()> {
        match result {
            Ok(v) => self.send(&Response::ok(id, v)),
            Err(e) => self.send(&Response::err(id, e)),
        }
    }

    // Convenience wrappers for the common methods.

    /// Run a command line as if typed after `:`. Returns the messages it produced.
    pub fn run(&mut self, command: &str) -> Result<Vec<MessageLine>, ClientError> {
        let v = self.call("command.run", json!({"command": command}))?;
        Ok(messages_of(&v))
    }

    pub fn version(&mut self) -> Result<Value, ClientError> {
        self.call("version", json!({}))
    }

    pub fn subscribe(&mut self, types: &[&str]) -> Result<(), ClientError> {
        self.call("events.subscribe", json!({"types": types}))?;
        Ok(())
    }
}

/// A statusbar message a command produced (`level` is `info`, `warning` or `error`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessageLine {
    pub level: String,
    pub text: String,
}

pub fn messages_of(result: &Value) -> Vec<MessageLine> {
    result
        .get("messages")
        .and_then(|m| serde_json::from_value(m.clone()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_directory_rule() {
        let tmp = std::env::temp_dir().join(format!("ermine-rpc-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let home = tmp.join("home");
        let env = klug_paths::MapEnv::new().with_var("HOME", &home);
        let new = home.join(".klugutils/data/ermine");
        // Nothing there: the new folder, nothing to say.
        assert_eq!(ermine_dir_in(&env), new);
        assert_eq!(unmigrated_line_in(&env), None);
        // Only the old folder: still the new one, and the line names the old.
        std::fs::create_dir_all(home.join(".ermine")).unwrap();
        assert_eq!(ermine_dir_in(&env), new);
        assert_eq!(
            unmigrated_line_in(&env),
            Some(format!(
                "ermine: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
                home.join(".ermine").display()
            ))
        );
        // ERMINE_DIR set: nothing to say.
        let own = env.clone().with_var("ERMINE_DIR", tmp.join("own"));
        assert_eq!(unmigrated_line_in(&own), None);
        // Both there: the new folder, nothing to say.
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(ermine_dir_in(&env), new);
        assert_eq!(unmigrated_line_in(&env), None);
        // KLUG_HOME moves the root, made or not; an empty one does not.
        let root = tmp.join("root");
        let moved = env.clone().with_var("KLUG_HOME", &root);
        assert_eq!(ermine_dir_in(&moved), root.join("data/ermine"));
        std::fs::create_dir_all(root.join("data/ermine")).unwrap();
        assert_eq!(ermine_dir_in(&moved), root.join("data/ermine"));
        let empty = env.clone().with_var("KLUG_HOME", "");
        assert_eq!(ermine_dir_in(&empty), home.join(".klugutils/data/ermine"));
        // ERMINE_DIR wins over all of it.
        let set = moved.with_var("ERMINE_DIR", "/somewhere/else");
        assert_eq!(ermine_dir_in(&set), PathBuf::from("/somewhere/else"));
        // No home at all: a relative `.ermine`, as before.
        assert_eq!(
            ermine_dir_in(&klug_paths::MapEnv::new()),
            PathBuf::from(".ermine")
        );
        // The socket's name follows the folder.
        assert_ne!(
            socket_path_for(&home.join(".ermine")),
            socket_path_for(&home.join(".klugutils/data/ermine"))
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn peers() {
        assert!(peer_allowed(Some(501), 501));
        assert!(!peer_allowed(Some(502), 501));
        assert!(!peer_allowed(Some(0), 501), "root is another user too");
        assert!(!peer_allowed(None, 501), "an unreadable peer is refused");
        // A real socket pair: both ends are this process.
        let (a, b) = UnixStream::pair().unwrap();
        assert_eq!(peer_uid(&a).unwrap(), own_uid());
        assert!(check_peer(&b).is_ok());
    }

    #[test]
    fn fnv() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"/home/u/.ermine"), fnv1a64(b"/home/u/.ermine"));
    }

    #[test]
    fn socket_paths() {
        let p = socket_path_for(Path::new("/home/u/.ermine"));
        let name = p.file_name().unwrap().to_str().unwrap();
        assert_eq!(name.len(), 21);
        assert!(name.ends_with(".sock"));
        assert!(
            p.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("ermine-")
        );
    }

    #[test]
    fn messages_round_trip() {
        let r = Request::new(7, "tab.open", json!({"url": "https://x"}));
        let l = line(&r);
        assert!(l.ends_with('\n'));
        assert_eq!(Message::parse(&l).unwrap(), Message::Request(r));
        let n = Request::notification("event", json!({"type": "quit"}));
        assert!(n.is_notification());
        let resp = Response::err(json!(7), RpcError::new(ERR_NO_SUCH_TAB, "no tab 9"));
        match Message::parse(&line(&resp)).unwrap() {
            Message::Response(r) => assert_eq!(r.into_result().unwrap_err().code, ERR_NO_SUCH_TAB),
            _ => panic!(),
        }
        assert!(Message::parse("[1,2]").is_err());
        assert!(Message::parse("nope").is_err());
        assert_eq!(
            Response::ok(json!(1), json!({"a": 1}))
                .into_result()
                .unwrap(),
            json!({"a": 1})
        );
    }

    #[test]
    fn message_lines() {
        let v = json!({"messages": [{"level": "error", "text": "x"}]});
        assert_eq!(messages_of(&v)[0].text, "x");
        assert!(messages_of(&json!({})).is_empty());
    }
}
