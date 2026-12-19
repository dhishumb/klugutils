//! Valkey (Redis-compatible) over RESP: a hand-rolled encoder / decoder,
//! a TCP / TLS connection, and the [`KvBrowser`] surface the view uses.
//!
//! Where to connect ([`target_from_env`]): `VALKEY_URL` (`redis://` or
//! `rediss://`, optional `user:password@`, optional `/db`) wins; else
//! `VALKEY_HOST` / `VALKEY_PORT` (6379) / `VALKEY_USER` with an
//! ElastiCache IAM auth token as the password (SigV4-presigned from the
//! profile's AWS credentials; the cache name is `VALKEY_CACHE`, else the
//! host's first label; `VALKEY_SERVERLESS=true` for a serverless cache).
//! IAM auth requires TLS, so host mode uses TLS unless `VALKEY_TLS=false`.
//! Either way `VALKEY_TIMEOUT_MS` (default 5000) bounds the connect (TCP
//! + TLS handshake) and every read.
//!
//! [`RealValkey`] is a pool: one entry per connection fingerprint (the
//! target, its auth, the credentials' key id), each with two slots - the
//! key list's (`SCAN`, the badges) and the detail's - so a detail read
//! never waits behind a screenful of badges. Commands go out
//! **pipelined** where the replies don't depend on each other
//! ([`Conn::pipeline`]: one write, the replies read in order): the
//! badges of a screenful (`TYPE` + `TTL` per key) are one round trip, the
//! typed detail two (`TYPE TTL OBJECT ENCODING MEMORY USAGE`, then the
//! length and the value). An entry idle for [`POOL_IDLE`] is dropped on
//! the next use.
//!
//! **Cluster mode.** An entry asks its seed `CLUSTER SLOTS` once (`ERR
//! ... cluster support disabled` = standalone, as before; `NOPERM` / an
//! unknown command = "no topology": the seed takes every command and
//! `MOVED` / `ASK` are followed and learned, `SCAN` lists the seed with
//! a note - never worse than 6.3.1; any other refusal is an error). On a cluster - an ElastiCache configuration
//! endpoint - each command with a key goes to the primary owning its
//! slot ([`cluster`]), a pipeline is split per node and its replies put
//! back in order, `MOVED` / `ASK` are followed (at most
//! [`cluster::MAX_REDIRECTS`]), every node has its own list / detail
//! connections, and `SCAN` walks every primary ([`ScanCursor`]). The
//! topology is kept [`cluster::TOPOLOGY_TTL`], in memory only.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub mod cluster;
#[cfg(test)]
pub(crate) mod cluster_fake;
#[cfg(test)]
mod cluster_tests;

use cluster::{MAX_REDIRECTS, Node, Redirect, TOPOLOGY_TTL, Topology, parse_redirect, parse_slots};

use crate::auth::sigv4::{self, AmzTime};
use crate::auth::{BoxFut, CloudEnv};
use crate::aws::{Access, CloudResult};

// ---------------------------------------------------------------- RESP

/// One RESP value (RESP2, plus the RESP3 null / bool / double / map /
/// set replies a server may send, folded into these).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resp {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Vec<u8>),
    Null,
    Array(Vec<Resp>),
}

impl Resp {
    /// The bytes of a bulk / simple string.
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Resp::Bulk(b) => Some(b),
            Resp::Simple(s) => Some(s.as_bytes()),
            _ => None,
        }
    }

    /// Text (lossy) of a bulk / simple string.
    pub fn text(&self) -> Option<String> {
        self.bytes()
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// A command as a RESP array of bulk strings.
pub fn encode_command(args: &[&[u8]]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        out.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        out.extend_from_slice(a);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Any value, RESP2 form (the fake server's replies; round-trip tests).
pub fn encode(v: &Resp) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(v, &mut out);
    out
}

fn encode_into(v: &Resp, out: &mut Vec<u8>) {
    match v {
        Resp::Simple(s) => out.extend_from_slice(format!("+{s}\r\n").as_bytes()),
        Resp::Error(s) => out.extend_from_slice(format!("-{s}\r\n").as_bytes()),
        Resp::Int(i) => out.extend_from_slice(format!(":{i}\r\n").as_bytes()),
        Resp::Bulk(b) => {
            out.extend_from_slice(format!("${}\r\n", b.len()).as_bytes());
            out.extend_from_slice(b);
            out.extend_from_slice(b"\r\n");
        }
        Resp::Null => out.extend_from_slice(b"$-1\r\n"),
        Resp::Array(items) => {
            out.extend_from_slice(format!("*{}\r\n", items.len()).as_bytes());
            for i in items {
                encode_into(i, out);
            }
        }
    }
}

/// Values nested deeper than this are refused (a hostile reply can't
/// recurse the worker's stack away).
const MAX_DEPTH: usize = 32;

/// Decode one value from the front of `buf`: `Ok(None)` when more bytes
/// are needed, else the value and how many bytes it took.
pub fn decode(buf: &[u8]) -> Result<Option<(Resp, usize)>, String> {
    decode_at(buf, 0, 0)
}

fn line(buf: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let rest = buf.get(at..)?;
    let i = rest.windows(2).position(|w| w == b"\r\n")?;
    Some((&rest[..i], at + i + 2))
}

fn int(b: &[u8]) -> Result<i64, String> {
    std::str::from_utf8(b)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("resp: bad integer `{}`", String::from_utf8_lossy(b)))
}

fn decode_at(buf: &[u8], at: usize, depth: usize) -> Result<Option<(Resp, usize)>, String> {
    if depth > MAX_DEPTH {
        return Err("resp: nested too deep".into());
    }
    let Some(&tag) = buf.get(at) else {
        return Ok(None);
    };
    let Some((body, next)) = line(buf, at + 1) else {
        return Ok(None);
    };
    let text = || String::from_utf8_lossy(body).into_owned();
    Ok(Some(match tag {
        b'+' => (Resp::Simple(text()), next),
        b'-' => (Resp::Error(text()), next),
        b':' => (Resp::Int(int(body)?), next),
        b'_' => (Resp::Null, next),
        b'#' => (Resp::Int(i64::from(body == b"t")), next),
        b',' | b'(' => (Resp::Simple(text()), next),
        b'$' | b'=' | b'!' => {
            let n = int(body)?;
            if n < 0 {
                return Ok(Some((Resp::Null, next)));
            }
            let n = n as usize;
            if buf.len() < next + n + 2 {
                return Ok(None);
            }
            if &buf[next + n..next + n + 2] != b"\r\n" {
                return Err("resp: bulk string without CRLF".into());
            }
            let data = buf[next..next + n].to_vec();
            let v = if tag == b'!' {
                Resp::Error(String::from_utf8_lossy(&data).into_owned())
            } else {
                Resp::Bulk(data)
            };
            (v, next + n + 2)
        }
        b'*' | b'~' | b'>' | b'%' => {
            let n = int(body)?;
            if n < 0 {
                return Ok(Some((Resp::Null, next)));
            }
            // A map has two values per entry; flattened.
            let count = if tag == b'%' {
                n as usize * 2
            } else {
                n as usize
            };
            let mut items = Vec::with_capacity(count.min(4096));
            let mut pos = next;
            for _ in 0..count {
                match decode_at(buf, pos, depth + 1)? {
                    Some((v, p)) => {
                        items.push(v);
                        pos = p;
                    }
                    None => return Ok(None),
                }
            }
            (Resp::Array(items), pos)
        }
        other => return Err(format!("resp: unknown type byte {other:#04x}")),
    }))
}

// ---------------------------------------------------------------- target

/// Where and how to connect. No `Debug`: it holds the password.
#[derive(Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub user: Option<String>,
    pub password: Option<String>,
    pub db: Option<u32>,
    /// IAM auth: `(cache name, serverless)`; the password is minted from
    /// the credentials at connect time.
    pub iam: Option<(String, bool)>,
    /// Connect (TCP + TLS) and read timeout.
    pub timeout: Duration,
}

/// The timeout when `VALKEY_TIMEOUT_MS` is unset.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(5000);

/// `VALKEY_TIMEOUT_MS` (100..=120000), else [`DEFAULT_TIMEOUT`].
fn timeout_from_env(env: &CloudEnv) -> CloudResult<Duration> {
    match env.get("VALKEY_TIMEOUT_MS") {
        None => Ok(DEFAULT_TIMEOUT),
        Some(t) => match t.trim().parse::<u64>() {
            Ok(ms) if (100..=120_000).contains(&ms) => Ok(Duration::from_millis(ms)),
            _ => Err(format!("VALKEY_TIMEOUT_MS `{t}`: 100..120000")),
        },
    }
}

impl Target {
    /// The node this target names (an IPv6 host's brackets dropped).
    pub fn node(&self) -> Node {
        Node {
            host: self
                .host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string(),
            port: self.port,
        }
    }

    /// The same target on another node of its cluster: only the host and
    /// port change - TLS (verifying that node's name), timeout, user,
    /// password, database and the IAM cache name are kept.
    pub fn on(&self, n: &Node) -> Target {
        Target {
            host: n.host.clone(),
            port: n.port,
            ..self.clone()
        }
    }

    /// `host:port` plus the auth mode, for the view's title (no secret).
    pub fn label(&self) -> String {
        let scheme = if self.tls { "rediss" } else { "redis" };
        let auth = match (&self.iam, &self.user) {
            (Some(_), _) => " (iam)",
            (None, Some(_)) => " (acl)",
            (None, None) if self.password.is_some() => " (password)",
            _ => "",
        };
        format!("{scheme}://{}:{}{auth}", self.host, self.port)
    }
}

/// Does connecting need AWS credentials (host mode, IAM auth)?
pub fn needs_creds(env: &CloudEnv) -> bool {
    env.get("VALKEY_URL").is_none() && env.get("VALKEY_HOST").is_some()
}

/// Parse `redis://[user[:password]@]host[:port][/db]` (`rediss://` = TLS).
pub fn parse_url(url: &str) -> CloudResult<Target> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("rediss://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("redis://") {
        (false, r)
    } else {
        return Err("VALKEY_URL: want redis:// or rediss://".into());
    };
    let (auth, hostpart) = match rest.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, rest),
    };
    let (hostport, db) = match hostpart.split_once('/') {
        Some((h, d)) if !d.is_empty() => (
            h,
            Some(
                d.parse::<u32>()
                    .map_err(|_| "VALKEY_URL: bad db number".to_string())?,
            ),
        ),
        Some((h, _)) => (h, None),
        None => (hostpart, None),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .map_err(|_| "VALKEY_URL: bad port".to_string())?,
        ),
        None => (hostport, 6379),
    };
    if host.is_empty() {
        return Err("VALKEY_URL: no host".into());
    }
    let (user, password) = match auth {
        None => (None, None),
        Some(a) => match a.split_once(':') {
            Some((u, p)) => (
                (!u.is_empty()).then(|| percent_decode(u)),
                (!p.is_empty()).then(|| percent_decode(p)),
            ),
            // `redis://secret@host`: a bare password.
            None => (None, Some(percent_decode(a))),
        },
    };
    Ok(Target {
        host: host.into(),
        port,
        tls,
        user,
        password,
        db,
        iam: None,
        timeout: DEFAULT_TIMEOUT,
    })
}

pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The target the profile describes, or what to set.
pub fn target_from_env(env: &CloudEnv) -> CloudResult<Target> {
    let timeout = timeout_from_env(env)?;
    if let Some(url) = env.get("VALKEY_URL") {
        return parse_url(url).map(|t| Target { timeout, ..t });
    }
    let Some(host) = env.get("VALKEY_HOST") else {
        return Err("set VALKEY_URL, or VALKEY_HOST (+ VALKEY_PORT, VALKEY_USER)".into());
    };
    let port = match env.get("VALKEY_PORT") {
        Some(p) => p
            .parse::<u16>()
            .map_err(|_| format!("VALKEY_PORT `{p}` is not a port"))?,
        None => 6379,
    };
    let user = env
        .get("VALKEY_USER")
        .ok_or("set VALKEY_USER (the IAM-enabled user id)")?;
    let cache = env
        .get("VALKEY_CACHE")
        .map(str::to_string)
        .unwrap_or_else(|| host.split('.').next().unwrap_or(host).to_string());
    Ok(Target {
        host: host.into(),
        port,
        tls: env.flag("VALKEY_TLS").unwrap_or(true),
        user: Some(user.into()),
        password: None,
        db: None,
        iam: Some((cache, env.flag("VALKEY_SERVERLESS").unwrap_or(false))),
        timeout,
    })
}

// ---------------------------------------------------------------- browser

/// Where a `SCAN` listing continues - opaque to the callers. On one
/// server it is that server's cursor; on a cluster it is a primary (by
/// index into the primaries sorted by `host:port`) and that primary's
/// cursor, with the primary list's fingerprint (`epoch`) to notice the
/// list changing under the listing (restarted once, then an error).
/// [`ScanCursor::START`] is both the start and the end, as `0` was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScanCursor {
    node: u32,
    at: u64,
    epoch: u64,
    restarted: bool,
}

impl ScanCursor {
    /// A new listing; also what a finished one answers.
    pub const START: ScanCursor = ScanCursor {
        node: 0,
        at: 0,
        epoch: 0,
        restarted: false,
    };

    /// One server's own cursor (standalone, the mocks).
    pub fn single(at: u64) -> ScanCursor {
        ScanCursor {
            at,
            ..ScanCursor::START
        }
    }

    /// The server cursor inside (the mocks' offset).
    pub fn server(&self) -> u64 {
        self.at
    }

    /// More pages follow (not the start / end).
    pub fn more(&self) -> bool {
        *self != ScanCursor::START
    }

    /// The listing was started again once because the primaries changed.
    pub fn restarted(&self) -> bool {
        self.restarted
    }
}

/// One server's cursor as the number it is (`SCAN 0 *` in the mocks'
/// logs); a cluster's as `primary/cursor`.
impl std::fmt::Display for ScanCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.epoch == 0 && self.node == 0 {
            write!(f, "{}", self.at)
        } else {
            write!(f, "{}/{}", self.node, self.at)
        }
    }
}

/// One page of `SCAN`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanPage {
    /// [`ScanCursor::START`] = the listing is complete.
    pub cursor: ScanCursor,
    pub keys: Vec<String>,
    /// Why the listing covers less than the server holds (a cluster whose
    /// topology is not readable: [`limited_note`]).
    pub note: Option<String>,
}

/// What the view shows for one key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyDetail {
    pub key: String,
    /// `string` / `hash` / `list` / `set` / `zset` / `stream` / `none`.
    pub kind: String,
    /// Seconds; `-1` no expiry, `-2` gone.
    pub ttl: i64,
    /// The value as display text (`field = value` rows for a hash, ...).
    pub body: String,
}

/// `HGETALL`'s `(field, value)` pairs.
pub type Pairs = Vec<(Vec<u8>, Vec<u8>)>;
/// `ZRANGE ... WITHSCORES`'s `(member, score)` pairs.
pub type Scored = Vec<(Vec<u8>, String)>;

/// Collection reads are capped at this many elements.
pub const RANGE_CAP: i64 = 1000;

/// The Valkey operations the view uses. Every call opens (or reuses) a
/// connection for `a`'s target.
pub trait KvBrowser: Send + Sync {
    /// `SCAN cursor MATCH pattern COUNT count` (on a cluster, across
    /// every primary: [`ScanCursor`]).
    fn scan<'a>(
        &'a self,
        a: &'a Access,
        cursor: ScanCursor,
        pattern: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<ScanPage>>;
    /// `TYPE key`.
    fn key_type<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<String>>;
    /// `TTL key`.
    fn ttl<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<i64>>;
    /// `GET key`.
    fn get<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>>;
    /// `HGETALL key`.
    fn hgetall<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Pairs>>;
    /// `HGET key field` (`None`: no such field, or no such key). The
    /// default reads the whole hash (`Down`, older mocks).
    fn hget<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        field: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        Box::pin(async move {
            Ok(self
                .hgetall(a, key)
                .await?
                .into_iter()
                .find(|(f, _)| f == field.as_bytes())
                .map(|(_, v)| v))
        })
    }
    /// `LRANGE key start stop`.
    fn lrange<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>>;
    /// `SMEMBERS key`.
    fn smembers<'a>(&'a self, a: &'a Access, key: &'a str)
    -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>>;
    /// `ZRANGE key start stop WITHSCORES`: `(member, score)`.
    fn zrange<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Scored>>;
    /// `INFO` (the server section text).
    fn info<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<String>>;
    /// `PING`: the reply (`PONG`).
    fn ping<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<String>>;
    /// `OBJECT ENCODING key` (`listpack`, `hashtable`, ...). A server
    /// that refuses it answers an error the detail skips.
    fn object_encoding<'a>(
        &'a self,
        _a: &'a Access,
        _key: &'a str,
    ) -> BoxFut<'a, CloudResult<String>> {
        Box::pin(async { Err("valkey: OBJECT ENCODING not supported".to_string()) })
    }
    /// `MEMORY USAGE key`, in bytes.
    fn memory_usage<'a>(&'a self, _a: &'a Access, _key: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        Box::pin(async { Err("valkey: MEMORY USAGE not supported".to_string()) })
    }
    /// The element count for `kind` (`HLEN` / `LLEN` / `SCARD` / `ZCARD`
    /// / `XLEN`; `STRLEN` for a string).
    fn len<'a>(
        &'a self,
        _a: &'a Access,
        _key: &'a str,
        _kind: &'a str,
    ) -> BoxFut<'a, CloudResult<i64>> {
        Box::pin(async { Err("valkey: length not supported".to_string()) })
    }
    /// `SSCAN key cursor COUNT count`: the next cursor and members.
    fn sscan<'a>(
        &'a self,
        _a: &'a Access,
        _key: &'a str,
        _cursor: u64,
        _count: u32,
    ) -> BoxFut<'a, CloudResult<(u64, Vec<Vec<u8>>)>> {
        Box::pin(async { Err("valkey: SSCAN not supported".to_string()) })
    }
    /// `XREVRANGE key + - COUNT count`: the newest entries first.
    fn xrevrange<'a>(
        &'a self,
        _a: &'a Access,
        _key: &'a str,
        _count: u32,
    ) -> BoxFut<'a, CloudResult<Vec<StreamEntry>>> {
        Box::pin(async { Err("valkey: XREVRANGE not supported".to_string()) })
    }
    /// The typed detail in as few round trips as the client can
    /// (`RealValkey`: two pipelines on the detail's own connection);
    /// `None` = not supported here, [`inspect_typed`] asks call by call.
    fn typed_fast<'a>(
        &'a self,
        _a: &'a Access,
        _key: &'a str,
    ) -> BoxFut<'a, Option<CloudResult<Typed>>> {
        Box::pin(async { None })
    }
    /// `TYPE` + `TTL` of every key in one round trip (`RealValkey`: one
    /// pipeline); `None` = not supported, [`meta_batch`] asks per key.
    fn meta_fast<'a>(
        &'a self,
        _a: &'a Access,
        _keys: &'a [String],
    ) -> BoxFut<'a, Option<CloudResult<Badges>>> {
        Box::pin(async { None })
    }
}

/// `(type, ttl)` per key, in the order asked.
pub type Badges = Vec<(String, i64)>;

/// `TYPE` + `TTL` of `keys` (the key list's badges): one pipeline when
/// the client can, else two calls per key.
pub async fn meta_batch(
    kv: &dyn KvBrowser,
    a: &Access,
    keys: &[String],
) -> CloudResult<Vec<(String, String, i64)>> {
    if let Some(r) = kv.meta_fast(a, keys).await {
        return Ok(keys
            .iter()
            .cloned()
            .zip(r?)
            .map(|(k, (t, ttl))| (k, t, ttl))
            .collect());
    }
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        let t = kv.key_type(a, k).await?;
        let ttl = kv.ttl(a, k).await?;
        out.push((k.clone(), t, ttl));
    }
    Ok(out)
}

/// One stream entry: its id and `(field, value)` pairs.
pub type StreamEntry = (String, Pairs);

/// Collection pages of the typed detail (`LRANGE` / `SSCAN` / `ZRANGE`).
pub const TYPED_PAGE: i64 = 200;
/// The typed detail shows a stream's last this many entries.
pub const STREAM_LAST: u32 = 100;

/// A key's value in its shape (the detail's typed view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    /// A string, as stored (the detail pretty-prints JSON).
    Text(String),
    /// `(field, value)`.
    Hash(Vec<(String, String)>),
    /// Elements from index `start`.
    List { start: i64, items: Vec<String> },
    /// Members as `SSCAN` gave them.
    Set(Vec<String>),
    /// `(member, score)` from rank `start`.
    Zset {
        start: i64,
        items: Vec<(String, String)>,
    },
    /// The newest entries first.
    Stream(Vec<(String, Vec<(String, String)>)>),
    /// Nothing to tabulate: `(the key is gone)`, an unknown type.
    Other(String),
}

/// Where `m` continues a collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageAt {
    List(i64),
    Set(u64),
    Zset(i64),
}

/// A key read for the typed detail: the header facts and the first page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub key: String,
    pub kind: String,
    pub ttl: i64,
    /// `OBJECT ENCODING`, when the server allows it.
    pub encoding: Option<String>,
    /// `MEMORY USAGE` in bytes, when the server allows it.
    pub memory: Option<i64>,
    /// Elements (string: bytes), when known.
    pub len: Option<i64>,
    pub shape: Shape,
    /// The next page, when there is more.
    pub next: Option<PageAt>,
}

/// The list / zset page from `start`, and where the next one starts.
fn next_rank(start: i64, got: usize, len: Option<i64>) -> Option<i64> {
    let end = start + got as i64;
    let more = got as i64 >= TYPED_PAGE && len.is_none_or(|n| end < n);
    more.then_some(end)
}

/// Read one page of a collection at `at`: the rows' shape and the next
/// page.
pub async fn typed_page(
    kv: &dyn KvBrowser,
    a: &Access,
    key: &str,
    at: &PageAt,
    len: Option<i64>,
) -> CloudResult<(Shape, Option<PageAt>)> {
    Ok(match *at {
        PageAt::List(start) => {
            let items: Vec<String> = kv
                .lrange(a, key, start, start + TYPED_PAGE - 1)
                .await?
                .iter()
                .map(|v| show(v))
                .collect();
            let next = next_rank(start, items.len(), len).map(PageAt::List);
            (Shape::List { start, items }, next)
        }
        PageAt::Zset(start) => {
            let items: Vec<(String, String)> = kv
                .zrange(a, key, start, start + TYPED_PAGE - 1)
                .await?
                .into_iter()
                .map(|(m, s)| (show(&m), s))
                .collect();
            let next = next_rank(start, items.len(), len).map(PageAt::Zset);
            (Shape::Zset { start, items }, next)
        }
        PageAt::Set(cursor) => {
            // `COUNT` is a hint: a few calls fill a page.
            let mut members = Vec::new();
            let mut cur = cursor;
            for _ in 0..10 {
                let (next, m) = kv.sscan(a, key, cur, TYPED_PAGE as u32).await?;
                members.extend(m.iter().map(|v| show(v)));
                cur = next;
                if cur == 0 || members.len() as i64 >= TYPED_PAGE {
                    break;
                }
            }
            (Shape::Set(members), (cur != 0).then_some(PageAt::Set(cur)))
        }
    })
}

/// `TYPE` + `TTL` + what the server says about the value (`OBJECT
/// ENCODING`, `MEMORY USAGE`, the length - each skipped on an error),
/// then the first page in the type's shape: a string as stored, a hash's
/// fields (`HGETALL`), a list / zset from rank 0 and a set by `SSCAN`
/// ([`TYPED_PAGE`] at a time), a stream's last [`STREAM_LAST`] entries.
pub async fn inspect_typed(kv: &dyn KvBrowser, a: &Access, key: &str) -> CloudResult<Typed> {
    if let Some(t) = kv.typed_fast(a, key).await {
        return t;
    }
    inspect_typed_serial(kv, a, key).await
}

/// [`inspect_typed`] call by call (a client without pipelines; the
/// probe's "before").
pub async fn inspect_typed_serial(kv: &dyn KvBrowser, a: &Access, key: &str) -> CloudResult<Typed> {
    let kind = kv.key_type(a, key).await?;
    let ttl = kv.ttl(a, key).await?;
    let mut t = Typed {
        key: key.to_string(),
        kind: kind.clone(),
        ttl,
        encoding: None,
        memory: None,
        len: None,
        shape: Shape::Other(String::new()),
        next: None,
    };
    if kind == "none" {
        t.shape = Shape::Other("(the key is gone)".into());
        return Ok(t);
    }
    t.encoding = kv.object_encoding(a, key).await.ok();
    t.memory = kv.memory_usage(a, key).await.ok();
    t.len = kv.len(a, key, &kind).await.ok();
    let first = match kind.as_str() {
        "list" => Some(PageAt::List(0)),
        "set" => Some(PageAt::Set(0)),
        "zset" => Some(PageAt::Zset(0)),
        _ => None,
    };
    if let Some(at) = first {
        let (shape, next) = typed_page(kv, a, key, &at, t.len).await?;
        t.shape = shape;
        t.next = next;
        return Ok(t);
    }
    t.shape = match kind.as_str() {
        "string" => Shape::Text(kv.get(a, key).await?.map(|b| show(&b)).unwrap_or_default()),
        "hash" => Shape::Hash(
            kv.hgetall(a, key)
                .await?
                .iter()
                .map(|(f, v)| (show(f), show(v)))
                .collect(),
        ),
        "stream" => Shape::Stream(
            kv.xrevrange(a, key, STREAM_LAST)
                .await?
                .into_iter()
                .map(|(id, fv)| (id, fv.iter().map(|(f, v)| (show(f), show(v))).collect()))
                .collect(),
        ),
        other => Shape::Other(format!("({other}: not shown yet)")),
    };
    Ok(t)
}

/// The type badge in the key list: `str hash list set zset strm`.
pub fn badge(kind: &str) -> &str {
    match kind {
        "string" => "str",
        "stream" => "strm",
        "none" => "gone",
        k => k,
    }
}

fn show(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A JSON string literal.
fn js(b: &[u8]) -> String {
    serde_json::to_string(&show(b)).unwrap_or_else(|_| "\"\"".into())
}

/// `TYPE` + `TTL` + the read that fits the type, as one detail. A string
/// is its text; a collection is JSON in the server's order (a hash an
/// object, a list an array, a set a sorted array, a zset an array of
/// `{"member", "score"}`), so the detail viewer folds and filters it.
pub async fn inspect(kv: &dyn KvBrowser, a: &Access, key: &str) -> CloudResult<KeyDetail> {
    let kind = kv.key_type(a, key).await?;
    let ttl = kv.ttl(a, key).await?;
    let array = |items: Vec<String>| format!("[{}]", items.join(","));
    let body = match kind.as_str() {
        "string" => kv.get(a, key).await?.map(|b| show(&b)).unwrap_or_default(),
        "hash" => {
            let pairs: Vec<String> = kv
                .hgetall(a, key)
                .await?
                .iter()
                .map(|(f, v)| format!("{}:{}", js(f), js(v)))
                .collect();
            format!("{{{}}}", pairs.join(","))
        }
        "list" => array(
            kv.lrange(a, key, 0, RANGE_CAP - 1)
                .await?
                .iter()
                .map(|v| js(v))
                .collect(),
        ),
        "set" => {
            let mut m: Vec<Vec<u8>> = kv.smembers(a, key).await?;
            m.sort();
            array(m.iter().map(|v| js(v)).collect())
        }
        "zset" => array(
            kv.zrange(a, key, 0, RANGE_CAP - 1)
                .await?
                .iter()
                .map(|(m, s)| {
                    // A JSON number as written, else a string (`inf`).
                    let score = match serde_json::from_str::<serde_json::Number>(s) {
                        Ok(_) => s.clone(),
                        Err(_) => serde_json::to_string(s).unwrap_or_default(),
                    };
                    format!("{{\"member\":{},\"score\":{score}}}", js(m))
                })
                .collect(),
        ),
        "none" => "(the key is gone)".into(),
        other => format!("({other}: not shown yet)"),
    };
    Ok(KeyDetail {
        key: key.into(),
        kind,
        ttl,
        body,
    })
}

// ---------------------------------------------------------------- client

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

struct Conn {
    stream: Box<dyn Stream>,
    buf: Vec<u8>,
    timeout: Duration,
    /// The server answered `OBJECT ENCODING` / `MEMORY USAGE` with an
    /// error once: not asked again on this connection.
    no_encoding: bool,
    no_memory: bool,
    /// The database `SELECT`ed on this connection (standalone only).
    db: Option<u32>,
}

impl Conn {
    /// Send one command and read its reply. An `Err` is an I/O or
    /// protocol failure (the connection is spent); a server error reply
    /// is `Ok(Resp::Error)`.
    async fn call(&mut self, args: &[&[u8]]) -> CloudResult<Resp> {
        let mut v = self.pipeline(&[args]).await?;
        v.pop().ok_or_else(|| "valkey: no reply".to_string())
    }

    /// Send every command in one write and read their replies in order
    /// (RESP replies come back in request order): one round trip.
    async fn pipeline(&mut self, cmds: &[&[&[u8]]]) -> CloudResult<Vec<Resp>> {
        let mut out = Vec::new();
        for c in cmds {
            out.extend_from_slice(&encode_command(c));
        }
        self.stream
            .write_all(&out)
            .await
            .map_err(|e| format!("valkey write: {e}"))?;
        let mut replies = Vec::with_capacity(cmds.len());
        while replies.len() < cmds.len() {
            replies.push(self.read_one().await?);
        }
        Ok(replies)
    }

    async fn read_one(&mut self) -> CloudResult<Resp> {
        loop {
            if let Some((v, used)) = decode(&self.buf)? {
                self.buf.drain(..used);
                return Ok(v);
            }
            let mut chunk = [0u8; 16 * 1024];
            let n = tokio::time::timeout(self.timeout, self.stream.read(&mut chunk))
                .await
                .map_err(|_| "valkey: timed out".to_string())?
                .map_err(|e| format!("valkey read: {e}"))?;
            if n == 0 {
                return Err("valkey: connection closed".into());
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// The TLS client config (webpki roots, the ring provider rustls already
/// uses here), built once.
fn tls_config() -> CloudResult<Arc<tokio_rustls::rustls::ClientConfig>> {
    use std::sync::OnceLock;
    use tokio_rustls::rustls;
    static CFG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CFG.get_or_init(|| {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map(|b| Arc::new(b.with_root_certificates(roots).with_no_client_auth()))
            .map_err(|e| format!("valkey: tls config: {e}"))
    })
    .clone()
}

/// Open a connection to `t` and authenticate it (a password / ACL user,
/// or an ElastiCache IAM token minted now for `t`'s cache and user).
/// No `SELECT` here: the pool selects the database on a standalone
/// server once it knows the server is one.
async fn connect(t: &Target, a: &Access) -> CloudResult<Conn> {
    let node = t.node();
    let addr = node.addr();
    let tcp = tokio::time::timeout(t.timeout, tokio::net::TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("valkey: connect to {addr} timed out"))?
        .map_err(|e| format!("valkey: connect to {addr}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let stream: Box<dyn Stream> = if t.tls {
        // The name verified is this node's (a redirected node's own).
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(node.host.clone())
            .map_err(|e| format!("valkey: tls name {}: {e}", node.host))?;
        let tls = tokio::time::timeout(
            t.timeout,
            tokio_rustls::TlsConnector::from(tls_config()?).connect(name, tcp),
        )
        .await
        .map_err(|_| format!("valkey: tls handshake with {addr} timed out"))?
        .map_err(|e| format!("valkey: tls: {e}"))?;
        Box::new(tls)
    } else {
        Box::new(tcp)
    };
    let mut c = Conn {
        stream,
        buf: Vec::new(),
        timeout: t.timeout,
        no_encoding: false,
        no_memory: false,
        db: None,
    };
    let password = match &t.iam {
        Some((cache, serverless)) => {
            let creds = a.creds()?;
            Some(sigv4::elasticache_token(
                creds.key(),
                a.region(),
                cache,
                t.user.as_deref().unwrap_or(""),
                *serverless,
                &AmzTime::at(SystemTime::now()),
            ))
        }
        None => t.password.clone(),
    };
    if let Some(pw) = password {
        let r = match &t.user {
            Some(u) => c.call(&[b"AUTH", u.as_bytes(), pw.as_bytes()]).await?,
            None => c.call(&[b"AUTH", pw.as_bytes()]).await?,
        };
        if let Resp::Error(e) = r {
            return Err(format!("valkey: AUTH: {e}"));
        }
    }
    Ok(c)
}

/// A pool entry idle this long is dropped on the next use of the pool.
pub const POOL_IDLE: Duration = Duration::from_secs(10 * 60);

/// Which of a node's two connections a command runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The key list: `SCAN`, the badges, value search, exports.
    List,
    /// The detail pane's typed read.
    Detail,
}

/// One physical node's two connections.
#[derive(Default)]
struct NodeConns {
    list: tokio::sync::Mutex<Option<Conn>>,
    detail: tokio::sync::Mutex<Option<Conn>>,
}

impl NodeConns {
    fn slot(&self, s: Slot) -> &tokio::sync::Mutex<Option<Conn>> {
        match s {
            Slot::List => &self.list,
            Slot::Detail => &self.detail,
        }
    }
}

/// What the seed said it is: `CLUSTER SLOTS` answered `ERR ... cluster
/// support disabled` (standalone), a topology, or a refusal that leaves
/// the topology unreadable (`NOPERM`, an unknown command: a restricted
/// ACL user, a proxy) - then the seed takes every command, as on one
/// server, and redirects are followed and learned as they come.
#[derive(Clone)]
enum Mode {
    Standalone,
    Cluster(Arc<Topology>),
    Limited(Arc<Learned>),
}

/// "No topology" mode: why, and the slot owners `MOVED` replies taught.
#[derive(Clone)]
struct Learned {
    /// `NOPERM` / `unknown command`.
    why: &'static str,
    owners: HashMap<u16, Node>,
}

/// The note a listing in "no topology" mode carries.
pub fn limited_note(why: &str) -> String {
    format!("cluster topology not readable ({why}): listing one node only")
}

/// `CLUSTER SLOTS` refused in a way that says nothing about the server
/// being a cluster: `NOPERM`, or an unknown command / subcommand.
fn unreadable(err: &str) -> Option<&'static str> {
    let lower = err.to_ascii_lowercase();
    if err.starts_with("NOPERM") {
        Some("NOPERM")
    } else if lower.contains("unknown command") || lower.contains("unknown subcommand") {
        Some("unknown command")
    } else {
        None
    }
}

#[derive(Default)]
struct ModeState {
    mode: Option<Mode>,
    /// Ask `CLUSTER SLOTS` again before the next use (a redirect that
    /// disagreed with the map, an I/O error on a cluster node).
    stale: bool,
}

/// One connection fingerprint: its nodes' connections (the seed's
/// included, keyed by `host:port`) and what the seed is.
#[derive(Default)]
struct Entry {
    nodes: std::sync::Mutex<HashMap<String, Arc<NodeConns>>>,
    mode: std::sync::Mutex<ModeState>,
    /// One discovery at a time; never held with a connection's lock.
    discover: tokio::sync::Mutex<()>,
    used: std::sync::Mutex<Option<Instant>>,
}

impl Entry {
    fn conns(&self, node: &Node) -> Arc<NodeConns> {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(node.addr())
            .or_default()
            .clone()
    }

    /// The mode while it can be trusted: standalone until a redirect
    /// says otherwise, a topology for [`TOPOLOGY_TTL`].
    fn fresh(&self, now: Instant) -> Option<Mode> {
        let s = self.mode.lock().unwrap_or_else(|e| e.into_inner());
        if s.stale {
            return None;
        }
        match &s.mode {
            Some(Mode::Cluster(t)) if now.saturating_duration_since(t.at) >= TOPOLOGY_TTL => None,
            m => m.clone(),
        }
    }

    fn set_mode(&self, m: Mode) {
        let mut s = self.mode.lock().unwrap_or_else(|e| e.into_inner());
        s.mode = Some(m);
        s.stale = false;
    }

    fn mark_stale(&self) {
        self.mode.lock().unwrap_or_else(|e| e.into_inner()).stale = true;
    }

    fn is_cluster(&self) -> bool {
        matches!(
            self.mode.lock().unwrap_or_else(|e| e.into_inner()).mode,
            Some(Mode::Cluster(_))
        )
    }

    /// A `MOVED` named `node` for `slot`: the cached map says so now (a
    /// refresh follows the command).
    fn moved(&self, slot: u16, node: &Node) {
        let mut s = self.mode.lock().unwrap_or_else(|e| e.into_inner());
        match &mut s.mode {
            Some(Mode::Cluster(t)) => Arc::make_mut(t).moved(slot, node),
            Some(Mode::Limited(l)) => {
                Arc::make_mut(l).owners.insert(slot, node.clone());
            }
            _ => {}
        }
    }
}

/// The real client: a pool of connections keyed by what they were
/// opened with (target, auth, credentials). One pool serves every
/// session (the [`crate::hub::CloudHub`]'s): two sessions on the same
/// connection share it. Each entry knows whether its server is a
/// **cluster** (`CLUSTER SLOTS`, asked once on the first use and again
/// after [`TOPOLOGY_TTL`] or a redirect) and keeps two connections
/// ([`Slot`]) per physical node it reached. A connection is reopened
/// after an I/O error (a server error reply, a redirect included, keeps
/// it); a fingerprint that changes (a new IAM token, an edited
/// connection) opens a new entry - topology too -, the old one dropped
/// once idle for [`POOL_IDLE`].
#[derive(Default)]
pub struct RealValkey {
    pool: std::sync::Mutex<HashMap<String, Arc<Entry>>>,
    connects: AtomicUsize,
}

/// Replies with the index of the command each answers.
type Placed = Vec<(usize, Resp)>;

/// A batch of a caller's commands bound for one node: `(index, asking)`
/// - `ASKING` goes before the command on the same connection.
struct Hop {
    node: Node,
    items: Vec<(usize, bool)>,
}

/// Poll every future to the end, the results in order (the per-node
/// pipelines run at once, each on its own node's connection).
async fn join_all<T>(futs: Vec<BoxFut<'_, T>>) -> Vec<T> {
    use std::task::Poll;
    let mut futs: Vec<Option<BoxFut<'_, T>>> = futs.into_iter().map(Some).collect();
    let mut out: Vec<Option<T>> = futs.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (f, o) in futs.iter_mut().zip(out.iter_mut()) {
            if let Some(fut) = f {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(v) => {
                        *o = Some(v);
                        *f = None;
                    }
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// Does the database apply (`SELECT`)? On one server and in "no
/// topology" mode, as in 6.3.1; never on a known cluster (db 0 only).
fn one_db(m: &Mode) -> bool {
    matches!(m, Mode::Standalone | Mode::Limited(_))
}

/// The error a command gets when its redirects ran out or looped (no
/// credentials: a slot and a `host:port`).
fn exhausted(slot: u16, last: &Node, looped: bool) -> String {
    if looped {
        format!(
            "cluster redirect handling exhausted for slot {slot}: a redirect loop back to {last}"
        )
    } else {
        format!(
            "cluster redirect handling exhausted for slot {slot} after {MAX_REDIRECTS} redirects (last {last})"
        )
    }
}

/// `SCAN`'s reply: the next cursor and the keys.
fn scan_reply(v: Resp) -> CloudResult<(u64, Vec<String>)> {
    if let Resp::Error(e) = v {
        return Err(format!("valkey: {e}"));
    }
    let mut parts = want_array(v)?.into_iter();
    let cursor = parts
        .next()
        .and_then(|c| c.text())
        .and_then(|c| c.parse().ok())
        .ok_or("valkey: SCAN reply without a cursor")?;
    let keys = parts
        .next()
        .map(bulk_list)
        .transpose()?
        .unwrap_or_default()
        .iter()
        .map(|k| show(k))
        .collect();
    Ok((cursor, keys))
}

impl RealValkey {
    /// How many connections this pool opened (tests, the probe).
    pub fn connects(&self) -> usize {
        self.connects.load(Ordering::Relaxed)
    }

    /// Entries in the pool (tests).
    pub fn entries(&self) -> usize {
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Age every cached topology by `by` (tests drive the TTL; never a
    /// sleep).
    #[cfg(test)]
    pub(crate) fn age_topologies(&self, by: Duration) {
        for e in self.pool.lock().unwrap_or_else(|e| e.into_inner()).values() {
            let mut s = e.mode.lock().unwrap_or_else(|x| x.into_inner());
            if let Some(Mode::Cluster(t)) = &mut s.mode {
                let t = Arc::make_mut(t);
                t.at = t.at.checked_sub(by).unwrap_or(t.at);
            }
        }
    }

    /// The fingerprint of `a`'s target (in memory only, never logged).
    fn print(t: &Target, a: &Access) -> String {
        sigv4::sha256_hex(
            format!(
                "{}|{:?}|{:?}|{:?}|{:?}|{}|{:?}",
                t.label(),
                t.user,
                t.password,
                t.db,
                a.creds.as_ref().map(|c| &c.access_key_id),
                t.tls,
                t.timeout
            )
            .as_bytes(),
        )
    }

    /// In use, or used within [`POOL_IDLE`] of `now`.
    fn keep(e: &Arc<Entry>, now: Instant) -> bool {
        Arc::strong_count(e) > 1
            || e.used
                .lock()
                .unwrap_or_else(|x| x.into_inner())
                .is_none_or(|t| now.saturating_duration_since(t) < POOL_IDLE)
    }

    /// Close the connections idle past [`POOL_IDLE`] (an entry not in
    /// use) without waiting for the next lookup - the server's sweep, so
    /// an idle server holds no socket (nor the credentials' fingerprint)
    /// for long. The next call connects again. How many entries went.
    pub fn sweep_idle(&self) -> usize {
        self.sweep_idle_at(Instant::now())
    }

    /// [`RealValkey::sweep_idle`] as of `now` (tests move it).
    pub fn sweep_idle_at(&self, now: Instant) -> usize {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        let before = pool.len();
        pool.retain(|_, e| Self::keep(e, now));
        before - pool.len()
    }

    /// The entry for `print` (made on first use); entries idle past
    /// [`POOL_IDLE`] and not in use are swept first. The pool lock is
    /// never held across an await.
    fn entry(&self, print: &str) -> Arc<Entry> {
        let now = Instant::now();
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        pool.retain(|k, e| k == print || Self::keep(e, now));
        let e = pool.entry(print.to_string()).or_default().clone();
        *e.used.lock().unwrap_or_else(|x| x.into_inner()) = Some(now);
        e
    }

    /// Make `g` a live connection to `node` (connect and authenticate on
    /// first use), on database `db` when one is asked (standalone only).
    async fn prepare(
        &self,
        g: &mut Option<Conn>,
        t: &Target,
        a: &Access,
        node: &Node,
        db: Option<u32>,
    ) -> CloudResult<()> {
        if g.is_none() {
            *g = Some(connect(&t.on(node), a).await?);
            self.connects.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(d) = db
            && let Some(conn) = g.as_mut()
            && conn.db != Some(d)
        {
            match conn.call(&[b"SELECT", d.to_string().as_bytes()]).await {
                Ok(Resp::Error(e)) => return Err(format!("valkey: SELECT {d}: {e}")),
                Ok(_) => conn.db = Some(d),
                Err(e) => {
                    *g = None;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Run `cmds` as one pipeline on `node`'s `slot` connection. An I/O
    /// failure drops that one connection.
    #[allow(clippy::too_many_arguments)]
    async fn on_node(
        &self,
        e: &Entry,
        t: &Target,
        a: &Access,
        node: &Node,
        slot: Slot,
        db: Option<u32>,
        cmds: &[&[&[u8]]],
    ) -> CloudResult<Vec<Resp>> {
        let nc = e.conns(node);
        let mut g = nc.slot(slot).lock().await;
        self.prepare(&mut g, t, a, node, db).await?;
        let Some(conn) = g.as_mut() else {
            return Err("valkey: not connected".into());
        };
        match conn.pipeline(cmds).await {
            Ok(v) => Ok(v),
            Err(err) => {
                // An I/O failure leaves the stream in an unknown state.
                *g = None;
                Err(err)
            }
        }
    }

    /// The seed's mode: cached, else `CLUSTER SLOTS` on the seed's `slot`
    /// connection (so discovery opens no connection of its own). A
    /// cluster with a database other than 0 is refused.
    async fn mode(&self, e: &Entry, t: &Target, a: &Access, slot: Slot) -> CloudResult<Mode> {
        let m = match e.fresh(Instant::now()) {
            Some(m) => m,
            None => {
                let _one = e.discover.lock().await;
                match e.fresh(Instant::now()) {
                    Some(m) => m,
                    None => self.discover(e, t, a, slot).await?,
                }
            }
        };
        if let (Mode::Cluster(_), Some(db)) = (&m, t.db)
            && db != 0
        {
            return Err(format!(
                "valkey: this is a cluster, which has database 0 only (the connection asks for db {db})"
            ));
        }
        Ok(m)
    }

    async fn discover(&self, e: &Entry, t: &Target, a: &Access, slot: Slot) -> CloudResult<Mode> {
        let seed = t.node();
        let reply = self
            .on_node(e, t, a, &seed, slot, None, &[&[b"CLUSTER", b"SLOTS"]])
            .await?
            .pop()
            .ok_or("valkey: no reply")?;
        let m = match reply {
            Resp::Error(err)
                if err
                    .to_ascii_lowercase()
                    .contains("cluster support disabled") =>
            {
                Mode::Standalone
            }
            Resp::Error(err) => match unreadable(&err) {
                Some(why) => Mode::Limited(Arc::new(Learned {
                    why,
                    owners: HashMap::new(),
                })),
                None => {
                    return Err(format!("valkey: cluster discovery (CLUSTER SLOTS): {err}"));
                }
            },
            v => Mode::Cluster(Arc::new(parse_slots(v, &seed.host, Instant::now())?)),
        };
        e.set_mode(m.clone());
        Ok(m)
    }

    /// Ask `CLUSTER SLOTS` again now.
    async fn refresh(&self, e: &Entry, t: &Target, a: &Access, slot: Slot) -> CloudResult<Mode> {
        e.mark_stale();
        self.mode(e, t, a, slot).await
    }

    /// Run each hop's commands as one pipeline on its node, every hop at
    /// once: `(index, reply)` per item (an `ASKING` reply dropped).
    #[allow(clippy::too_many_arguments)]
    async fn fan_out(
        &self,
        e: &Entry,
        t: &Target,
        a: &Access,
        slot: Slot,
        db: Option<u32>,
        hops: Vec<Hop>,
        cmds: &[&[&[u8]]],
    ) -> CloudResult<Placed> {
        const ASKING: &[&[u8]] = &[b"ASKING"];
        let futs: Vec<BoxFut<'_, CloudResult<Placed>>> = hops
            .into_iter()
            .map(|hop| {
                Box::pin(async move {
                    let mut batch: Vec<&[&[u8]]> = Vec::new();
                    for &(i, asking) in &hop.items {
                        if asking {
                            batch.push(ASKING);
                        }
                        batch.push(cmds[i]);
                    }
                    let mut replies = self
                        .on_node(e, t, a, &hop.node, slot, db, &batch)
                        .await?
                        .into_iter();
                    let mut out = Vec::with_capacity(hop.items.len());
                    for &(i, asking) in &hop.items {
                        if asking {
                            replies.next();
                        }
                        let r = replies
                            .next()
                            .unwrap_or_else(|| Resp::Error("no reply".into()));
                        out.push((i, r));
                    }
                    Ok(out)
                }) as BoxFut<'_, _>
            })
            .collect();
        let mut out = Vec::new();
        for r in join_all(futs).await {
            match r {
                Ok(v) => out.extend(v),
                Err(err) => {
                    if e.is_cluster() {
                        e.mark_stale();
                    }
                    return Err(err);
                }
            }
        }
        Ok(out)
    }

    /// Run `cmds` on `slot` of `a`'s target: the replies in the caller's
    /// order (server errors as `Resp::Error`).
    ///
    /// On a cluster each command with a key ([`cluster::key_of`]) goes to
    /// the primary owning its slot, the rest to the seed; the commands
    /// bound for one node are one pipeline there, and the replies are put
    /// back in the caller's order. A `MOVED` is retried on the named node
    /// (the map updated, `CLUSTER SLOTS` asked again afterwards), an `ASK`
    /// after `ASKING` on the same connection (the owner kept), at most
    /// [`MAX_REDIRECTS`] per command; only the redirected command is
    /// retried, the other replies are kept.
    ///
    /// **Invariant:** a caller's pipeline is independent commands - the
    /// badges, the detail's reads - never an atomic multi-key operation;
    /// splitting it by node changes nothing a caller relies on. An atomic
    /// need gets its own API that refuses keys in different slots.
    async fn run(&self, slot: Slot, a: &Access, cmds: &[&[&[u8]]]) -> CloudResult<Vec<Resp>> {
        let t = target_from_env(&a.env)?;
        let e = self.entry(&Self::print(&t, a));
        let mut mode = self.mode(&e, &t, a, slot).await?;
        let seed = t.node();
        let mut hops: Vec<Hop> = Vec::new();
        for (i, c) in cmds.iter().enumerate() {
            let node = match (&mode, cluster::key_of(c)) {
                (Mode::Cluster(topo), Some(k)) => topo.route(k).clone(),
                (Mode::Limited(l), Some(k)) => l
                    .owners
                    .get(&cluster::key_slot(k))
                    .cloned()
                    .unwrap_or_else(|| seed.clone()),
                _ => seed.clone(),
            };
            match hops.iter_mut().find(|h| h.node == node) {
                Some(h) => h.items.push((i, false)),
                None => hops.push(Hop {
                    node,
                    items: vec![(i, false)],
                }),
            }
        }
        let mut first: Vec<Node> = vec![seed.clone(); cmds.len()];
        for h in &hops {
            for &(i, _) in &h.items {
                first[i] = h.node.clone();
            }
        }
        let db = |m: &Mode| one_db(m).then_some(t.db).flatten();
        let mut replies: Vec<Option<Resp>> = vec![None; cmds.len()];
        let mut pending: Vec<(usize, Redirect)> = Vec::new();
        let take = |got: Vec<(usize, Resp)>,
                    replies: &mut Vec<Option<Resp>>,
                    pending: &mut Vec<(usize, Redirect)>| {
            for (i, r) in got {
                match &r {
                    Resp::Error(err) => match parse_redirect(err) {
                        Some(red) => pending.push((i, red)),
                        None => replies[i] = Some(r),
                    },
                    _ => replies[i] = Some(r),
                }
            }
        };
        let got = self.fan_out(&e, &t, a, slot, db(&mode), hops, cmds).await?;
        take(got, &mut replies, &mut pending);
        // Redirects: per command, the hops taken and the nodes seen.
        let mut track: HashMap<usize, (usize, Vec<Node>)> = HashMap::new();
        let mut moved = false;
        while !pending.is_empty() {
            if matches!(mode, Mode::Standalone)
                && pending
                    .iter()
                    .any(|(_, r)| matches!(r, Redirect::Moved { .. }))
            {
                // A redirect from a "standalone" server: ask again.
                mode = self.refresh(&e, &t, a, slot).await?;
            }
            if matches!(mode, Mode::Standalone) {
                for (i, r) in pending.drain(..) {
                    let (s, n) = r.parts();
                    let word = if matches!(r, Redirect::Moved { .. }) {
                        "MOVED"
                    } else {
                        "ASK"
                    };
                    replies[i] = Some(Resp::Error(format!("{word} {s} {n}")));
                }
                break;
            }
            let mut next: Vec<Hop> = Vec::new();
            for (i, r) in pending.drain(..) {
                let (s, to) = r.parts();
                let (taken, seen) = track
                    .entry(i)
                    .or_insert_with(|| (0, vec![first[i].clone()]));
                let is_moved = matches!(r, Redirect::Moved { .. });
                let looped = is_moved && seen.contains(to);
                if looped || *taken >= MAX_REDIRECTS {
                    replies[i] = Some(Resp::Error(exhausted(s, to, looped)));
                    continue;
                }
                *taken += 1;
                seen.push(to.clone());
                if is_moved {
                    e.moved(s, to);
                    moved = true;
                }
                match next.iter_mut().find(|h| h.node == *to) {
                    Some(h) => h.items.push((i, !is_moved)),
                    None => next.push(Hop {
                        node: to.clone(),
                        items: vec![(i, !is_moved)],
                    }),
                }
            }
            if next.is_empty() {
                break;
            }
            let got = self.fan_out(&e, &t, a, slot, db(&mode), next, cmds).await?;
            take(got, &mut replies, &mut pending);
        }
        if moved && matches!(mode, Mode::Cluster(_)) {
            // Best effort: the replies are in hand; a failed refresh
            // leaves the map stale and the next call asks again. (No
            // topology: the learned owner is all there is.)
            let _ = self.refresh(&e, &t, a, slot).await;
        }
        Ok(replies
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Resp::Error("no reply".into())))
            .collect())
    }

    /// Run one command on `a`'s target (the list's connection).
    pub async fn command(&self, a: &Access, args: &[&[u8]]) -> CloudResult<Resp> {
        self.command_on(Slot::List, a, args).await
    }

    /// Run one command on `slot` (routed by its key on a cluster).
    pub async fn command_on(&self, slot: Slot, a: &Access, args: &[&[u8]]) -> CloudResult<Resp> {
        match self.run(slot, a, &[args]).await?.pop() {
            Some(Resp::Error(e)) => Err(format!("valkey: {e}")),
            Some(v) => Ok(v),
            None => Err("valkey: no reply".into()),
        }
    }

    /// Run `cmds` as one pipeline per node on `slot` (tests, the probe).
    pub async fn pipeline(
        &self,
        slot: Slot,
        a: &Access,
        cmds: &[&[&[u8]]],
    ) -> CloudResult<Vec<Resp>> {
        self.run(slot, a, cmds).await
    }

    /// One `SCAN` page: the seed's on a standalone server; on a cluster
    /// the primaries in `host:port` order, each to its cursor's end, empty
    /// pages skipped until a key or the end ([`ScanCursor`]).
    async fn scan_page(
        &self,
        a: &Access,
        cursor: ScanCursor,
        pattern: &str,
        count: u32,
    ) -> CloudResult<ScanPage> {
        let t = target_from_env(&a.env)?;
        let e = self.entry(&Self::print(&t, a));
        let n = count.to_string();
        let topo = match self.mode(&e, &t, a, Slot::List).await? {
            m @ (Mode::Standalone | Mode::Limited(_)) => {
                let note = match &m {
                    Mode::Limited(l) => Some(limited_note(l.why)),
                    _ => None,
                };
                let cur = cursor.at.to_string();
                let cmd: &[&[u8]] = &[
                    b"SCAN",
                    cur.as_bytes(),
                    b"MATCH",
                    pattern.as_bytes(),
                    b"COUNT",
                    n.as_bytes(),
                ];
                let v = self
                    .on_node(&e, &t, a, &t.node(), Slot::List, t.db, &[cmd])
                    .await?
                    .pop()
                    .ok_or("valkey: no reply")?;
                let (next, keys) = scan_reply(v)?;
                return Ok(ScanPage {
                    cursor: ScanCursor::single(next),
                    keys,
                    note,
                });
            }
            Mode::Cluster(topo) => topo,
        };
        let mut c = cursor;
        if !c.more() {
            c.epoch = topo.epoch;
        } else if c.epoch != topo.epoch {
            // The primaries changed under this listing: start it again,
            // once (the caller drops the keys it has already).
            if c.restarted {
                return Err(
                    "valkey: the cluster's primaries changed twice during one SCAN - list the keys again"
                        .into(),
                );
            }
            c = ScanCursor {
                node: 0,
                at: 0,
                epoch: topo.epoch,
                restarted: true,
            };
        }
        loop {
            let Some(node) = topo.primaries.get(c.node as usize) else {
                return Err("valkey: SCAN cursor past the cluster's primaries".into());
            };
            let cur = c.at.to_string();
            let cmd: &[&[u8]] = &[
                b"SCAN",
                cur.as_bytes(),
                b"MATCH",
                pattern.as_bytes(),
                b"COUNT",
                n.as_bytes(),
            ];
            let v = match self
                .on_node(&e, &t, a, node, Slot::List, None, &[cmd])
                .await
            {
                Ok(mut v) => v.pop().ok_or("valkey: no reply")?,
                Err(err) => {
                    e.mark_stale();
                    return Err(err);
                }
            };
            let (next, keys) = scan_reply(v)?;
            if next != 0 {
                c.at = next;
            } else if c.node as usize + 1 < topo.primaries.len() {
                c.node += 1;
                c.at = 0;
            } else {
                return Ok(ScanPage {
                    cursor: ScanCursor::START,
                    keys,
                    note: None,
                });
            }
            if !keys.is_empty() {
                return Ok(ScanPage {
                    cursor: c,
                    keys,
                    note: None,
                });
            }
        }
    }

    /// The typed detail in two round trips on the key's node's detail
    /// connection: `TYPE TTL [OBJECT ENCODING] [MEMORY USAGE]`, then the
    /// length and the value's first page (a set's `SSCAN` may take more to
    /// fill a page). `OBJECT ENCODING` / `MEMORY USAGE` refused once are
    /// not asked again on that connection. A `MOVED` moves the read to the
    /// named node (bounded as [`RealValkey::run`]); an `ASK` reads call by
    /// call ([`inspect_typed_serial`]), each command after `ASKING`.
    async fn typed_pipelined(&self, a: &Access, key: &str) -> CloudResult<Typed> {
        let t = target_from_env(&a.env)?;
        let e = self.entry(&Self::print(&t, a));
        let mut mode = self.mode(&e, &t, a, Slot::Detail).await?;
        let mut node = match &mode {
            Mode::Standalone => t.node(),
            Mode::Cluster(topo) => topo.route(key.as_bytes()).clone(),
            Mode::Limited(l) => l
                .owners
                .get(&cluster::key_slot(key.as_bytes()))
                .cloned()
                .unwrap_or_else(|| t.node()),
        };
        let mut seen = vec![node.clone()];
        let mut moved = false;
        loop {
            let db = one_db(&mode).then_some(t.db).flatten();
            let r = {
                let nc = e.conns(&node);
                let mut g = nc.detail.lock().await;
                if let Err(err) = self.prepare(&mut g, &t, a, &node, db).await {
                    if e.is_cluster() {
                        e.mark_stale();
                    }
                    return Err(err);
                }
                let Some(conn) = g.as_mut() else {
                    return Err("valkey: not connected".into());
                };
                let r = typed_on(conn, key).await;
                if let Err(TypedErr::Io(_)) = &r {
                    // The connection is spent.
                    *g = None;
                }
                r
            };
            match r {
                Ok(typed) => {
                    if moved && matches!(mode, Mode::Cluster(_)) {
                        let _ = self.refresh(&e, &t, a, Slot::Detail).await;
                    }
                    return Ok(typed);
                }
                Err(TypedErr::Io(err)) => {
                    if e.is_cluster() {
                        e.mark_stale();
                    }
                    return Err(err);
                }
                Err(TypedErr::Server(err)) => return Err(err),
                Err(TypedErr::Redirect(Redirect::Ask { .. })) => {
                    return inspect_typed_serial(self, a, key).await;
                }
                Err(TypedErr::Redirect(Redirect::Moved { slot, node: to })) => {
                    if matches!(mode, Mode::Standalone) {
                        mode = self.refresh(&e, &t, a, Slot::Detail).await?;
                        if matches!(mode, Mode::Standalone) {
                            return Err(format!("valkey: MOVED {slot} {to}"));
                        }
                    }
                    let looped = seen.contains(&to);
                    if looped || seen.len() > MAX_REDIRECTS {
                        return Err(format!("valkey: {}", exhausted(slot, &to, looped)));
                    }
                    seen.push(to.clone());
                    e.moved(slot, &to);
                    moved = true;
                    node = to;
                }
            }
        }
    }
}

enum TypedErr {
    /// The connection is spent.
    Io(String),
    /// A server error reply (the connection is fine).
    Server(String),
    /// A cluster redirect (the connection is fine).
    Redirect(Redirect),
}

/// A server error reply in the typed read: a redirect, or the error.
fn server_reply(e: &str) -> TypedErr {
    match parse_redirect(e) {
        Some(r) => TypedErr::Redirect(r),
        None => TypedErr::Server(format!("valkey: {e}")),
    }
}

async fn typed_on(conn: &mut Conn, key: &str) -> Result<Typed, TypedErr> {
    let k = key.as_bytes();
    let type_cmd: [&[u8]; 2] = [b"TYPE", k];
    let ttl_cmd: [&[u8]; 2] = [b"TTL", k];
    let mut first: Vec<&[&[u8]]> = vec![&type_cmd, &ttl_cmd];
    let enc_cmd: [&[u8]; 3] = [b"OBJECT", b"ENCODING", k];
    let mem_cmd: [&[u8]; 3] = [b"MEMORY", b"USAGE", k];
    let (ask_enc, ask_mem) = (!conn.no_encoding, !conn.no_memory);
    if ask_enc {
        first.push(&enc_cmd);
    }
    if ask_mem {
        first.push(&mem_cmd);
    }
    let mut r = conn
        .pipeline(&first)
        .await
        .map_err(TypedErr::Io)?
        .into_iter();
    let kind = match r.next() {
        Some(Resp::Error(e)) => return Err(server_reply(&e)),
        Some(v) => v
            .text()
            .ok_or_else(|| TypedErr::Server("valkey: TYPE reply".into()))?,
        None => return Err(TypedErr::Io("valkey: no reply".into())),
    };
    let ttl = match r.next() {
        Some(Resp::Int(i)) => i,
        Some(Resp::Error(e)) => return Err(server_reply(&e)),
        _ => return Err(TypedErr::Server("valkey: TTL reply".into())),
    };
    let mut t = Typed {
        key: key.to_string(),
        kind: kind.clone(),
        ttl,
        encoding: None,
        memory: None,
        len: None,
        shape: Shape::Other(String::new()),
        next: None,
    };
    if ask_enc {
        match r.next() {
            Some(Resp::Error(_)) => conn.no_encoding = true,
            Some(v) => t.encoding = v.text(),
            None => {}
        }
    }
    if ask_mem {
        match r.next() {
            Some(Resp::Error(_)) => conn.no_memory = true,
            Some(Resp::Int(i)) => t.memory = Some(i),
            _ => {}
        }
    }
    let page = TYPED_PAGE.to_string();
    let last = (TYPED_PAGE - 1).to_string();
    let stream_n = STREAM_LAST.to_string();
    let (len_cmd, value): (&[u8], Vec<&[u8]>) = match kind.as_str() {
        "none" => {
            t.shape = Shape::Other("(the key is gone)".into());
            return Ok(t);
        }
        "string" => (b"STRLEN", vec![b"GET", k]),
        "hash" => (b"HLEN", vec![b"HGETALL", k]),
        "list" => (b"LLEN", vec![b"LRANGE", k, b"0", last.as_bytes()]),
        "zset" => (
            b"ZCARD",
            vec![b"ZRANGE", k, b"0", last.as_bytes(), b"WITHSCORES"],
        ),
        "set" => (b"SCARD", vec![b"SSCAN", k, b"0", b"COUNT", page.as_bytes()]),
        "stream" => (
            b"XLEN",
            vec![b"XREVRANGE", k, b"+", b"-", b"COUNT", stream_n.as_bytes()],
        ),
        other => {
            t.shape = Shape::Other(format!("({other}: not shown yet)"));
            return Ok(t);
        }
    };
    let second: [&[&[u8]]; 2] = [&[len_cmd, k], &value];
    let mut r = conn
        .pipeline(&second)
        .await
        .map_err(TypedErr::Io)?
        .into_iter();
    t.len = match r.next() {
        Some(Resp::Int(i)) => Some(i),
        _ => None,
    };
    let v = match r.next() {
        Some(Resp::Error(e)) => return Err(server_reply(&e)),
        Some(v) => v,
        None => return Err(TypedErr::Io("valkey: no reply".into())),
    };
    let server = |e: String| TypedErr::Server(e);
    match kind.as_str() {
        "string" => {
            t.shape = Shape::Text(match v {
                Resp::Null => String::new(),
                v => v.bytes().map(show).unwrap_or_default(),
            })
        }
        "hash" => {
            t.shape = Shape::Hash(
                pairs(v)
                    .map_err(server)?
                    .iter()
                    .map(|(f, v)| (show(f), show(v)))
                    .collect(),
            )
        }
        "list" => {
            let items: Vec<String> = bulk_list(v)
                .map_err(server)?
                .iter()
                .map(|x| show(x))
                .collect();
            t.next = next_rank(0, items.len(), t.len).map(PageAt::List);
            t.shape = Shape::List { start: 0, items };
        }
        "zset" => {
            let items: Vec<(String, String)> = pairs(v)
                .map_err(server)?
                .into_iter()
                .map(|(m, s)| (show(&m), show(&s)))
                .collect();
            t.next = next_rank(0, items.len(), t.len).map(PageAt::Zset);
            t.shape = Shape::Zset { start: 0, items };
        }
        "set" => {
            let mut parts = want_array(v).map_err(server)?.into_iter();
            let mut cur: u64 = parts
                .next()
                .and_then(|c| c.text())
                .and_then(|c| c.parse().ok())
                .ok_or_else(|| server("valkey: SSCAN reply without a cursor".into()))?;
            let mut members: Vec<String> = parts
                .next()
                .map(bulk_list)
                .transpose()
                .map_err(server)?
                .unwrap_or_default()
                .iter()
                .map(|x| show(x))
                .collect();
            // `COUNT` is a hint: a few more calls fill a page.
            for _ in 0..9 {
                if cur == 0 || members.len() as i64 >= TYPED_PAGE {
                    break;
                }
                let c = cur.to_string();
                let more = conn
                    .call(&[b"SSCAN", k, c.as_bytes(), b"COUNT", page.as_bytes()])
                    .await
                    .map_err(TypedErr::Io)?;
                let mut parts = want_array(more).map_err(server)?.into_iter();
                cur = parts
                    .next()
                    .and_then(|c| c.text())
                    .and_then(|c| c.parse().ok())
                    .ok_or_else(|| server("valkey: SSCAN reply without a cursor".into()))?;
                members.extend(
                    parts
                        .next()
                        .map(bulk_list)
                        .transpose()
                        .map_err(server)?
                        .unwrap_or_default()
                        .iter()
                        .map(|x| show(x)),
                );
            }
            t.next = (cur != 0).then_some(PageAt::Set(cur));
            t.shape = Shape::Set(members);
        }
        "stream" => {
            let mut out = Vec::new();
            for e in want_array(v).map_err(server)? {
                let mut parts = want_array(e).map_err(server)?.into_iter();
                let id = parts
                    .next()
                    .and_then(|i| i.text())
                    .ok_or_else(|| server("valkey: XREVRANGE entry without an id".into()))?;
                let fields = parts
                    .next()
                    .map(pairs)
                    .transpose()
                    .map_err(server)?
                    .unwrap_or_default();
                out.push((id, fields.iter().map(|(f, v)| (show(f), show(v))).collect()));
            }
            t.shape = Shape::Stream(out);
        }
        _ => {}
    }
    Ok(t)
}

fn want_array(v: Resp) -> CloudResult<Vec<Resp>> {
    match v {
        Resp::Array(a) => Ok(a),
        Resp::Null => Ok(Vec::new()),
        other => Err(format!("valkey: expected an array, got {other:?}")),
    }
}

fn want_int(v: Resp) -> CloudResult<i64> {
    match v {
        Resp::Int(i) => Ok(i),
        other => Err(format!("valkey: expected an integer, got {other:?}")),
    }
}

fn bulk_list(v: Resp) -> CloudResult<Vec<Vec<u8>>> {
    Ok(want_array(v)?
        .into_iter()
        .filter_map(|r| r.bytes().map(<[u8]>::to_vec))
        .collect())
}

fn pairs(v: Resp) -> CloudResult<Pairs> {
    let flat = bulk_list(v)?;
    Ok(flat
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| (c[0].clone(), c[1].clone()))
        .collect())
}

impl KvBrowser for RealValkey {
    fn scan<'a>(
        &'a self,
        a: &'a Access,
        cursor: ScanCursor,
        pattern: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<ScanPage>> {
        Box::pin(self.scan_page(a, cursor, pattern, count))
    }

    fn key_type<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<String>> {
        Box::pin(async move {
            let v = self.command(a, &[b"TYPE", key.as_bytes()]).await?;
            v.text().ok_or_else(|| "valkey: TYPE reply".to_string())
        })
    }

    fn ttl<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        Box::pin(async move { want_int(self.command(a, &[b"TTL", key.as_bytes()]).await?) })
    }

    fn get<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        Box::pin(async move {
            Ok(match self.command(a, &[b"GET", key.as_bytes()]).await? {
                Resp::Null => None,
                v => v.bytes().map(<[u8]>::to_vec),
            })
        })
    }

    fn hgetall<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<Pairs>> {
        Box::pin(async move { pairs(self.command(a, &[b"HGETALL", key.as_bytes()]).await?) })
    }

    fn hget<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        field: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Vec<u8>>>> {
        Box::pin(async move {
            Ok(
                match self
                    .command(a, &[b"HGET", key.as_bytes(), field.as_bytes()])
                    .await?
                {
                    Resp::Null => None,
                    v => v.bytes().map(<[u8]>::to_vec),
                },
            )
        })
    }

    fn lrange<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        Box::pin(async move {
            let (s, e) = (start.to_string(), stop.to_string());
            bulk_list(
                self.command(a, &[b"LRANGE", key.as_bytes(), s.as_bytes(), e.as_bytes()])
                    .await?,
            )
        })
    }

    fn smembers<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<Vec<Vec<u8>>>> {
        Box::pin(async move { bulk_list(self.command(a, &[b"SMEMBERS", key.as_bytes()]).await?) })
    }

    fn zrange<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        start: i64,
        stop: i64,
    ) -> BoxFut<'a, CloudResult<Scored>> {
        Box::pin(async move {
            let (s, e) = (start.to_string(), stop.to_string());
            let v = self
                .command(
                    a,
                    &[
                        b"ZRANGE",
                        key.as_bytes(),
                        s.as_bytes(),
                        e.as_bytes(),
                        b"WITHSCORES",
                    ],
                )
                .await?;
            Ok(pairs(v)?.into_iter().map(|(m, s)| (m, show(&s))).collect())
        })
    }

    fn info<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        Box::pin(async move {
            let v = self.command(a, &[b"INFO", b"server"]).await?;
            v.text().ok_or_else(|| "valkey: INFO reply".to_string())
        })
    }

    fn ping<'a>(&'a self, a: &'a Access) -> BoxFut<'a, CloudResult<String>> {
        Box::pin(async move {
            let v = self.command(a, &[b"PING"]).await?;
            v.text().ok_or_else(|| "valkey: PING reply".to_string())
        })
    }

    fn object_encoding<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
    ) -> BoxFut<'a, CloudResult<String>> {
        Box::pin(async move {
            let v = self
                .command(a, &[b"OBJECT", b"ENCODING", key.as_bytes()])
                .await?;
            v.text()
                .ok_or_else(|| "valkey: OBJECT ENCODING reply".to_string())
        })
    }

    fn memory_usage<'a>(&'a self, a: &'a Access, key: &'a str) -> BoxFut<'a, CloudResult<i64>> {
        Box::pin(async move {
            want_int(
                self.command(a, &[b"MEMORY", b"USAGE", key.as_bytes()])
                    .await?,
            )
        })
    }

    fn len<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        kind: &'a str,
    ) -> BoxFut<'a, CloudResult<i64>> {
        Box::pin(async move {
            let cmd: &[u8] = match kind {
                "hash" => b"HLEN",
                "list" => b"LLEN",
                "set" => b"SCARD",
                "zset" => b"ZCARD",
                "stream" => b"XLEN",
                "string" => b"STRLEN",
                other => return Err(format!("valkey: no length for {other}")),
            };
            want_int(self.command(a, &[cmd, key.as_bytes()]).await?)
        })
    }

    fn sscan<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        cursor: u64,
        count: u32,
    ) -> BoxFut<'a, CloudResult<(u64, Vec<Vec<u8>>)>> {
        Box::pin(async move {
            let (cur, n) = (cursor.to_string(), count.to_string());
            let v = self
                .command(
                    a,
                    &[
                        b"SSCAN",
                        key.as_bytes(),
                        cur.as_bytes(),
                        b"COUNT",
                        n.as_bytes(),
                    ],
                )
                .await?;
            let mut parts = want_array(v)?.into_iter();
            let next = parts
                .next()
                .and_then(|c| c.text())
                .and_then(|c| c.parse().ok())
                .ok_or("valkey: SSCAN reply without a cursor")?;
            let members = parts.next().map(bulk_list).transpose()?.unwrap_or_default();
            Ok((next, members))
        })
    }

    fn xrevrange<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<Vec<StreamEntry>>> {
        Box::pin(async move {
            let n = count.to_string();
            let v = self
                .command(
                    a,
                    &[
                        b"XREVRANGE",
                        key.as_bytes(),
                        b"+",
                        b"-",
                        b"COUNT",
                        n.as_bytes(),
                    ],
                )
                .await?;
            let mut out = Vec::new();
            for e in want_array(v)? {
                let mut parts = want_array(e)?.into_iter();
                let id = parts
                    .next()
                    .and_then(|i| i.text())
                    .ok_or("valkey: XREVRANGE entry without an id")?;
                let fields = parts.next().map(pairs).transpose()?.unwrap_or_default();
                out.push((id, fields));
            }
            Ok(out)
        })
    }

    fn typed_fast<'a>(
        &'a self,
        a: &'a Access,
        key: &'a str,
    ) -> BoxFut<'a, Option<CloudResult<Typed>>> {
        Box::pin(async move { Some(self.typed_pipelined(a, key).await) })
    }

    fn meta_fast<'a>(
        &'a self,
        a: &'a Access,
        keys: &'a [String],
    ) -> BoxFut<'a, Option<CloudResult<Badges>>> {
        Box::pin(async move {
            let cmds: Vec<[&[u8]; 2]> = keys
                .iter()
                .flat_map(|k| [[b"TYPE" as &[u8], k.as_bytes()], [b"TTL", k.as_bytes()]])
                .collect();
            let refs: Vec<&[&[u8]]> = cmds.iter().map(|c| c.as_slice()).collect();
            let r = match self.run(Slot::List, a, &refs).await {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            let mut out = Vec::with_capacity(keys.len());
            for pair in r.chunks(2) {
                let kind = match &pair[0] {
                    Resp::Error(e) => return Some(Err(format!("valkey: {e}"))),
                    v => v.text().unwrap_or_else(|| "?".into()),
                };
                let ttl = match pair.get(1) {
                    Some(Resp::Int(i)) => *i,
                    _ => -2,
                };
                out.push((kind, ttl));
            }
            Some(Ok(out))
        })
    }
}

/// `*` / `?` glob match (the mock's `SCAN MATCH`).
pub fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// A loopback fake Valkey for the typed-view tests: every connection
/// served, a keyspace of every type, `MEMORY USAGE` refused (the detail
/// skips it), everything sent recorded.
#[cfg(test)]
pub(crate) mod fake {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{Resp, decode, encode, glob};

    /// A value in the fake's keyspace.
    #[derive(Clone, Debug)]
    pub enum Val {
        Str(String),
        Hash(Vec<(String, String)>),
        List(Vec<String>),
        Set(Vec<String>),
        Zset(Vec<(String, f64)>),
        Stream(Vec<(String, Vec<(String, String)>)>),
    }

    /// `(value, ttl)` by key.
    pub type Keys = BTreeMap<String, (Val, i64)>;

    fn bulk(s: &str) -> Resp {
        Resp::Bulk(s.as_bytes().to_vec())
    }

    fn range(n: usize, start: i64, stop: i64) -> std::ops::Range<usize> {
        let at = |i: i64| {
            if i < 0 {
                (n as i64 + i).max(0) as usize
            } else {
                (i as usize).min(n)
            }
        };
        let (s, e) = (at(start), at(stop).saturating_add(1).min(n));
        s..e.max(s)
    }

    pub(crate) fn reply(keys: &Keys, args: &[String]) -> Resp {
        let val = |k: &str| keys.get(k).map(|(v, _)| v);
        let n = |i: usize| args.get(i).and_then(|a| a.parse::<i64>().ok()).unwrap_or(0);
        match args[0].to_ascii_uppercase().as_str() {
            "AUTH" => Resp::Simple("OK".into()),
            "CLUSTER" => Resp::Error("ERR This instance has cluster support disabled".into()),
            "SELECT" => Resp::Simple("OK".into()),
            "PING" => Resp::Simple("PONG".into()),
            "SCAN" => {
                let all: Vec<&String> = keys.keys().collect();
                let from = n(1) as usize;
                let page: Vec<Resp> = all
                    .iter()
                    .skip(from)
                    .take(10)
                    .filter(|k| glob(&args[3], k))
                    .map(|k| bulk(k))
                    .collect();
                let next = if from + 10 >= all.len() { 0 } else { from + 10 };
                Resp::Array(vec![bulk(&next.to_string()), Resp::Array(page)])
            }
            "TYPE" => Resp::Simple(
                match val(&args[1]) {
                    Some(Val::Str(_)) => "string",
                    Some(Val::Hash(_)) => "hash",
                    Some(Val::List(_)) => "list",
                    Some(Val::Set(_)) => "set",
                    Some(Val::Zset(_)) => "zset",
                    Some(Val::Stream(_)) => "stream",
                    None => "none",
                }
                .into(),
            ),
            "TTL" => Resp::Int(keys.get(&args[1]).map_or(-2, |(_, t)| *t)),
            "OBJECT" => match val(&args[2]) {
                Some(Val::Str(_)) => bulk("embstr"),
                Some(Val::Stream(_)) => bulk("stream"),
                Some(_) => bulk("listpack"),
                None => Resp::Null,
            },
            "MEMORY" => Resp::Error("ERR MEMORY is disabled here".into()),
            "STRLEN" | "HLEN" | "LLEN" | "SCARD" | "ZCARD" | "XLEN" => {
                Resp::Int(match val(&args[1]) {
                    Some(Val::Str(s)) => s.len(),
                    Some(Val::Hash(h)) => h.len(),
                    Some(Val::List(l) | Val::Set(l)) => l.len(),
                    Some(Val::Zset(z)) => z.len(),
                    Some(Val::Stream(s)) => s.len(),
                    None => 0,
                } as i64)
            }
            "GET" => match val(&args[1]) {
                Some(Val::Str(s)) => bulk(s),
                _ => Resp::Null,
            },
            "HGETALL" => match val(&args[1]) {
                Some(Val::Hash(h)) => {
                    Resp::Array(h.iter().flat_map(|(f, v)| [bulk(f), bulk(v)]).collect())
                }
                _ => Resp::Array(vec![]),
            },
            "LRANGE" => match val(&args[1]) {
                Some(Val::List(l)) => Resp::Array(
                    l[range(l.len(), n(2), n(3))]
                        .iter()
                        .map(|v| bulk(v))
                        .collect(),
                ),
                _ => Resp::Array(vec![]),
            },
            "SSCAN" => match val(&args[1]) {
                Some(Val::Set(l)) => {
                    let from = n(2) as usize;
                    let count = n(4).max(1) as usize;
                    let to = (from + count).min(l.len());
                    let next = if to >= l.len() { 0 } else { to };
                    Resp::Array(vec![
                        bulk(&next.to_string()),
                        Resp::Array(l[from.min(to)..to].iter().map(|v| bulk(v)).collect()),
                    ])
                }
                _ => Resp::Array(vec![bulk("0"), Resp::Array(vec![])]),
            },
            "ZRANGE" => match val(&args[1]) {
                Some(Val::Zset(z)) => Resp::Array(
                    z[range(z.len(), n(2), n(3))]
                        .iter()
                        .flat_map(|(m, s)| [bulk(m), bulk(&s.to_string())])
                        .collect(),
                ),
                _ => Resp::Array(vec![]),
            },
            "XREVRANGE" => match val(&args[1]) {
                Some(Val::Stream(s)) => Resp::Array(
                    s.iter()
                        .rev()
                        .take(n(5).max(0) as usize)
                        .map(|(id, fv)| {
                            Resp::Array(vec![
                                bulk(id),
                                Resp::Array(
                                    fv.iter().flat_map(|(f, v)| [bulk(f), bulk(v)]).collect(),
                                ),
                            ])
                        })
                        .collect(),
                ),
                _ => Resp::Array(vec![]),
            },
            _ => Resp::Error("ERR unknown command".into()),
        }
    }

    /// A running fake: its port, every command (`TYPE k`, ...), each
    /// batch it answered in one go (one client write, read at once), the
    /// connections it accepted.
    pub struct Fake {
        pub port: u16,
        pub log: Arc<Mutex<Vec<String>>>,
        pub batches: Arc<Mutex<Vec<Vec<String>>>>,
        pub accepts: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Fake {
        /// The batches answered so far.
        pub fn batches(&self) -> Vec<Vec<String>> {
            self.batches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
        /// The commands answered so far.
        pub fn log(&self) -> Vec<String> {
            self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
        /// Connections accepted so far.
        pub fn accepts(&self) -> usize {
            self.accepts.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    /// Serve `keys` on a loopback port (call inside a runtime): the port
    /// and the command log.
    pub async fn serve(keys: Keys) -> (u16, Arc<Mutex<Vec<String>>>) {
        let f = serve_with(keys, std::time::Duration::ZERO).await;
        (f.port, f.log)
    }

    /// [`serve`] answering each batch after `latency` (a far-away
    /// server's round trip: the pipeline probe and tests).
    pub async fn serve_with(keys: Keys, latency: std::time::Duration) -> Fake {
        serve_full(keys, latency, None).await
    }

    /// [`serve`] answering `CLUSTER` with the error `cluster` instead of
    /// a standalone server's `cluster support disabled` (a restricted ACL
    /// user's `NOPERM`, a proxy's unknown command).
    pub async fn serve_refusing(keys: Keys, cluster: &str) -> Fake {
        serve_full(keys, std::time::Duration::ZERO, Some(cluster.to_string())).await
    }

    async fn serve_full(keys: Keys, latency: std::time::Duration, cluster: Option<String>) -> Fake {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let batches = Arc::new(Mutex::new(Vec::new()));
        let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let keys = Arc::new(keys);
        let (seen, groups, accepted) = (log.clone(), batches.clone(), accepts.clone());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                accepted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let keys = keys.clone();
                let seen = seen.clone();
                let groups = groups.clone();
                let cluster = cluster.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    loop {
                        let mut chunk = vec![0u8; 256 * 1024];
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let mut batch = Vec::new();
                        let mut out = Vec::new();
                        while let Ok(Some((cmd, used))) = decode(&buf) {
                            buf.drain(..used);
                            let Resp::Array(parts) = cmd else {
                                return;
                            };
                            let args: Vec<String> = parts.iter().filter_map(|p| p.text()).collect();
                            seen.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(args.join(" "));
                            batch.push(args.join(" "));
                            let r = match &cluster {
                                Some(e) if args[0].eq_ignore_ascii_case("CLUSTER") => {
                                    Resp::Error(e.clone())
                                }
                                _ => reply(&keys, &args),
                            };
                            out.extend_from_slice(&encode(&r));
                        }
                        if batch.is_empty() {
                            continue;
                        }
                        groups.lock().unwrap_or_else(|e| e.into_inner()).push(batch);
                        if !latency.is_zero() {
                            tokio::time::sleep(latency).await;
                        }
                        if s.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Fake {
            port,
            log,
            batches,
            accepts,
        }
    }

    /// One key of each type; `queue` / `tags` / `board` have 450
    /// elements (three pages of the typed view).
    pub fn sample() -> Keys {
        let mut k = Keys::new();
        k.insert(
            "user:1".into(),
            (Val::Str(r#"{"name":"Ada","tags":["a","b"]}"#.into()), -1),
        );
        k.insert("plain".into(), (Val::Str("just text".into()), 120));
        k.insert(
            "profile:1".into(),
            (
                Val::Hash(vec![
                    ("name".into(), "Ada".into()),
                    ("role".into(), "admin".into()),
                    ("prefs".into(), r#"{"theme":"dark","size":12}"#.into()),
                    ("note".into(), "n".repeat(200)),
                ]),
                -1,
            ),
        );
        k.insert(
            "queue".into(),
            (
                Val::List((0..450).map(|i| format!("job-{i:03}")).collect()),
                -1,
            ),
        );
        k.insert(
            "tags".into(),
            (Val::Set((0..450).map(|i| format!("m{i:03}")).collect()), -1),
        );
        k.insert(
            "board".into(),
            (
                Val::Zset((0..450).map(|i| (format!("p{i:03}"), i as f64)).collect()),
                300,
            ),
        );
        k.insert(
            "events".into(),
            (
                Val::Stream(
                    (0..3)
                        .map(|i| {
                            (
                                format!("170000000000{i}-0"),
                                vec![
                                    ("type".into(), ["login", "view", "logout"][i].into()),
                                    ("user".into(), "ada".into()),
                                ],
                            )
                        })
                        .collect(),
                ),
                -1,
            ),
        );
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::net::TcpListener;

    fn roundtrip(v: Resp) {
        let bytes = encode(&v);
        assert_eq!(decode(&bytes).unwrap(), Some((v, bytes.len())));
        // Every strict prefix needs more bytes.
        for cut in 0..bytes.len() {
            assert_eq!(decode(&bytes[..cut]).unwrap(), None, "cut at {cut}");
        }
    }

    /// Plan test 3 (the codec half).
    #[test]
    fn resp_round_trips() {
        roundtrip(Resp::Simple("OK".into()));
        roundtrip(Resp::Error("ERR unknown command".into()));
        roundtrip(Resp::Int(-42));
        roundtrip(Resp::Bulk(b"a\r\nb".to_vec()));
        roundtrip(Resp::Bulk(Vec::new()));
        roundtrip(Resp::Null);
        roundtrip(Resp::Array(vec![]));
        roundtrip(Resp::Array(vec![
            Resp::Bulk(b"0".to_vec()),
            Resp::Array(vec![Resp::Bulk(b"k1".to_vec()), Resp::Null, Resp::Int(3)]),
            Resp::Error("WRONGTYPE".into()),
        ]));
        assert_eq!(decode(b"*-1\r\n").unwrap(), Some((Resp::Null, 5)));
        assert_eq!(decode(b"_\r\n").unwrap(), Some((Resp::Null, 3)));
        assert_eq!(
            decode(b"%1\r\n+a\r\n:1\r\n").unwrap().unwrap().0,
            Resp::Array(vec![Resp::Simple("a".into()), Resp::Int(1)])
        );
        assert!(decode(b"?x\r\n").is_err());
        assert!(decode(b"$3\r\nabcX\r\n").is_err());
        let deep = "*1\r\n".repeat(40) + ":1\r\n";
        assert!(decode(deep.as_bytes()).is_err());
        assert_eq!(
            encode_command(&[b"GET", b"k"]),
            b"*2\r\n$3\r\nGET\r\n$1\r\nk\r\n".to_vec()
        );
    }

    #[test]
    fn urls_and_targets() {
        let t = parse_url("rediss://app:p%40ss@cache.example:6380/2").unwrap();
        assert!(t.tls);
        assert_eq!(
            (t.host.as_str(), t.port, t.db),
            ("cache.example", 6380, Some(2))
        );
        assert_eq!(t.user.as_deref(), Some("app"));
        assert_eq!(t.password.as_deref(), Some("p@ss"));
        assert_eq!(t.label(), "rediss://cache.example:6380 (acl)");
        let t = parse_url("redis://localhost").unwrap();
        assert_eq!((t.port, t.tls, t.password.is_none()), (6379, false, true));
        let t = parse_url("redis://:secret@h:1").unwrap();
        assert_eq!((t.user, t.password.as_deref()), (None, Some("secret")));
        assert!(parse_url("http://x").is_err());

        let env = CloudEnv::new(
            "dev",
            vec![
                (
                    "VALKEY_HOST".into(),
                    "my-cache.abc.use1.cache.amazonaws.com".into(),
                ),
                ("VALKEY_USER".into(), "app".into()),
            ],
            vec![],
        );
        assert!(needs_creds(&env));
        let t = target_from_env(&env).unwrap();
        assert_eq!(t.iam, Some(("my-cache".into(), false)));
        assert!(t.tls);
        assert_eq!(
            t.label(),
            "rediss://my-cache.abc.use1.cache.amazonaws.com:6379 (iam)"
        );
        // The URL wins.
        let both = CloudEnv::new(
            "dev",
            vec![
                ("VALKEY_URL".into(), "redis://127.0.0.1:7000".into()),
                ("VALKEY_HOST".into(), "x".into()),
            ],
            vec![],
        );
        assert!(!needs_creds(&both));
        assert_eq!(target_from_env(&both).unwrap().port, 7000);
        assert!(
            target_from_env(&CloudEnv::default())
                .err()
                .unwrap()
                .contains("VALKEY_URL")
        );
        // VALKEY_TIMEOUT_MS, on either path; out of range is refused.
        assert_eq!(target_from_env(&both).unwrap().timeout, DEFAULT_TIMEOUT);
        let with = |t: &str| {
            CloudEnv::new(
                "dev",
                vec![
                    ("VALKEY_URL".into(), "redis://h:1".into()),
                    ("VALKEY_TIMEOUT_MS".into(), t.into()),
                ],
                vec![],
            )
        };
        assert_eq!(
            target_from_env(&with("750")).unwrap().timeout,
            Duration::from_millis(750)
        );
        for bad in ["99", "120001", "x"] {
            let err = target_from_env(&with(bad)).err().unwrap();
            assert!(err.contains("VALKEY_TIMEOUT_MS"), "{err}");
        }
    }

    /// A server that accepts and never answers: the read gives up after
    /// `VALKEY_TIMEOUT_MS`, not the old fixed 15 s.
    #[test]
    fn a_silent_server_times_out_at_the_connections_timeout() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let held = tokio::spawn(async move {
                let (s, _) = l.accept().await.unwrap();
                tokio::time::sleep(Duration::from_secs(10)).await;
                drop(s);
            });
            let a = Access {
                env: CloudEnv::new(
                    "dev",
                    vec![
                        ("VALKEY_URL".into(), format!("redis://127.0.0.1:{port}")),
                        ("VALKEY_TIMEOUT_MS".into(), "200".into()),
                    ],
                    vec![],
                ),
                creds: None,
            };
            let t0 = std::time::Instant::now();
            let err = RealValkey::default().ping(&a).await.unwrap_err();
            let took = t0.elapsed();
            assert!(err.contains("timed out"), "{err}");
            assert!(took < Duration::from_secs(3), "{took:?}");
            held.abort();
        });
    }

    #[test]
    fn globs() {
        assert!(glob("*", "anything"));
        assert!(glob("user:*", "user:1"));
        assert!(!glob("user:*", "session:1"));
        assert!(glob("a?c*", "abcdef"));
        assert!(!glob("a?c", "ac"));
    }

    /// A loopback fake Valkey: decodes commands with [`decode`], answers
    /// AUTH / SCAN / TYPE / TTL / GET / HGETALL from a small keyspace,
    /// and records what it was sent.
    async fn fake_server() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut strings = BTreeMap::new();
            for i in 0..25 {
                strings.insert(format!("user:{i:02}"), format!("{{\"id\":{i}}}"));
            }
            let mut buf = Vec::new();
            loop {
                let mut chunk = [0u8; 4096];
                let n = s.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Some((cmd, used)) = decode(&buf).unwrap() {
                    buf.drain(..used);
                    let Resp::Array(parts) = cmd else {
                        panic!("not a command")
                    };
                    let args: Vec<String> = parts.iter().map(|p| p.text().unwrap()).collect();
                    seen.lock().unwrap().push(args.join(" "));
                    let reply = match args[0].as_str() {
                        "AUTH" => Resp::Simple("OK".into()),
                        "CLUSTER" => {
                            Resp::Error("ERR This instance has cluster support disabled".into())
                        }
                        "SCAN" => {
                            // Pages of 10 over the sorted keys + the hash.
                            let mut all: Vec<String> = strings.keys().cloned().collect();
                            all.push("profile:1".into());
                            let from: usize = args[1].parse().unwrap();
                            let page: Vec<Resp> = all
                                .iter()
                                .skip(from)
                                .take(10)
                                .filter(|k| glob(&args[3], k))
                                .map(|k| Resp::Bulk(k.clone().into_bytes()))
                                .collect();
                            let next = if from + 10 >= all.len() { 0 } else { from + 10 };
                            Resp::Array(vec![
                                Resp::Bulk(next.to_string().into_bytes()),
                                Resp::Array(page),
                            ])
                        }
                        "TYPE" if args[1] == "profile:1" => Resp::Simple("hash".into()),
                        "TYPE" if strings.contains_key(&args[1]) => Resp::Simple("string".into()),
                        "TYPE" => Resp::Simple("none".into()),
                        "TTL" => Resp::Int(if args[1] == "user:03" { 120 } else { -1 }),
                        "GET" => strings
                            .get(&args[1])
                            .map(|v| Resp::Bulk(v.clone().into_bytes()))
                            .unwrap_or(Resp::Null),
                        "HGETALL" => Resp::Array(vec![
                            Resp::Bulk(b"name".to_vec()),
                            Resp::Bulk(b"Ada".to_vec()),
                            Resp::Bulk(b"lang".to_vec()),
                            Resp::Bulk(b"en".to_vec()),
                        ]),
                        _ => Resp::Error("ERR unknown command".into()),
                    };
                    s.write_all(&encode(&reply)).await.unwrap();
                }
            }
        });
        (port, log)
    }

    /// Plan test 3 (the wire half): the real client against the fake
    /// server over loopback - AUTH from the URL, a full SCAN, GET and
    /// HGETALL through `inspect`, one connection throughout.
    #[test]
    fn real_client_against_a_fake_server() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (port, log) = fake_server().await;
            let a = Access {
                env: CloudEnv::new(
                    "dev",
                    vec![(
                        "VALKEY_URL".into(),
                        format!("redis://app:pw@127.0.0.1:{port}"),
                    )],
                    vec![],
                ),
                creds: None,
            };
            let kv = RealValkey::default();
            let mut keys = Vec::new();
            let mut cursor = ScanCursor::START;
            loop {
                let page = kv.scan(&a, cursor, "*", 10).await.unwrap();
                keys.extend(page.keys);
                cursor = page.cursor;
                if !cursor.more() {
                    break;
                }
            }
            assert_eq!(keys.len(), 26);
            let only = kv.scan(&a, ScanCursor::START, "user:0*", 10).await.unwrap();
            assert_eq!(only.keys.len(), 10);

            let d = inspect(&kv, &a, "user:03").await.unwrap();
            assert_eq!((d.kind.as_str(), d.ttl), ("string", 120));
            assert_eq!(d.body, "{\"id\":3}");
            let h = inspect(&kv, &a, "profile:1").await.unwrap();
            assert_eq!(h.kind, "hash");
            assert_eq!(h.body, r#"{"name":"Ada","lang":"en"}"#);
            let e = kv.info(&a).await.unwrap_err();
            assert!(e.contains("ERR unknown command"), "{e}");
            // Still usable after a server error reply.
            assert_eq!(kv.ttl(&a, "user:01").await.unwrap(), -1);

            let log = log.lock().unwrap();
            assert_eq!(log[0], "AUTH app pw");
            assert_eq!(log.iter().filter(|c| c.starts_with("AUTH")).count(), 1);
            assert!(log.iter().any(|c| c == "HGETALL profile:1"));
        });
    }
}

/// Pipelining, the two slots and the pool against the loopback fake.
#[cfg(test)]
mod pipeline_tests {
    use std::time::{Duration, Instant};

    use super::fake::{self, Keys, Val};
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    fn access(port: u16) -> Access {
        Access {
            env: CloudEnv::new(
                "dev",
                vec![("VALKEY_URL".into(), format!("redis://127.0.0.1:{port}"))],
                vec![],
            ),
            creds: None,
        }
    }

    fn keys(n: usize) -> Keys {
        let mut k = fake::sample();
        for i in 0..n {
            k.insert(format!("row:{i:03}"), (Val::Str(format!("v{i}")), 60));
        }
        k
    }

    /// The memory rule: an entry idle past POOL_IDLE is closed by the
    /// sweep, not on the next lookup; a later call connects again.
    #[test]
    fn the_sweep_closes_an_idle_pool_entry_and_the_next_call_reconnects() {
        rt().block_on(async {
            let f = fake::serve_with(keys(2), Duration::ZERO).await;
            let a = access(f.port);
            let kv = RealValkey::default();
            kv.command(&a, &[b"PING"]).await.unwrap();
            assert_eq!(kv.entries(), 1);
            assert_eq!(kv.sweep_idle(), 0, "just used");
            let later = Instant::now() + POOL_IDLE + Duration::from_secs(1);
            assert_eq!(kv.sweep_idle_at(later), 1);
            assert_eq!(kv.entries(), 0);
            let before = kv.connects();
            kv.command(&a, &[b"PING"]).await.unwrap();
            assert_eq!(kv.connects(), before + 1, "a new connection");
        });
    }

    /// One write, N replies in order: the fake answered one batch.
    #[test]
    fn a_pipeline_round_trips_in_one_write() {
        rt().block_on(async {
            let f = fake::serve_with(keys(5), Duration::ZERO).await;
            let a = access(f.port);
            let kv = RealValkey::default();
            kv.command(&a, &[b"PING"]).await.unwrap();
            let before = f.batches().len();
            let cmds: Vec<Vec<Vec<u8>>> = (0..10)
                .map(|i| vec![b"TTL".to_vec(), format!("row:{:03}", i % 5).into_bytes()])
                .collect();
            let c: Vec<Vec<&[u8]>> = cmds
                .iter()
                .map(|c| c.iter().map(|x| x.as_slice()).collect())
                .collect();
            let refs: Vec<&[&[u8]]> = c.iter().map(|x| x.as_slice()).collect();
            let r = kv.pipeline(Slot::List, &a, &refs).await.unwrap();
            assert_eq!(r.len(), 10);
            assert!(r.iter().all(|x| *x == Resp::Int(60)), "{r:?}");
            let b = f.batches();
            assert_eq!(b.len(), before + 1, "one write: {b:?}");
            assert_eq!(b.last().unwrap().len(), 10);
            // The badges of a screenful: one batch of TYPE + TTL each.
            let ks: Vec<String> = (0..5).map(|i| format!("row:{i:03}")).collect();
            let m = meta_batch(&kv, &a, &ks).await.unwrap();
            assert_eq!(m.len(), 5);
            assert!(m.iter().all(|(_, t, ttl)| t == "string" && *ttl == 60));
            let last = f.batches().last().unwrap().clone();
            assert_eq!(last.len(), 10);
            assert_eq!(last[0], "TYPE row:000");
            assert_eq!(last[1], "TTL row:000");
        });
    }

    /// The typed detail is two round trips on its own connection; a
    /// refused `MEMORY USAGE` is not asked again on that connection.
    #[test]
    fn the_detail_has_its_own_connection_and_skips_what_was_refused() {
        rt().block_on(async {
            let f = fake::serve_with(keys(3), Duration::ZERO).await;
            let a = access(f.port);
            let kv = RealValkey::default();
            kv.scan(&a, ScanCursor::START, "*", 10).await.unwrap();
            assert_eq!((f.accepts(), kv.connects()), (1, 1));
            let n = f.batches().len();
            let t = inspect_typed(&kv, &a, "profile:1").await.unwrap();
            assert_eq!(t.kind, "hash");
            assert_eq!(t.encoding.as_deref(), Some("listpack"));
            assert_eq!(t.memory, None, "the fake refuses MEMORY");
            assert_eq!(t.len, Some(4));
            assert!(matches!(&t.shape, Shape::Hash(h) if h.len() == 4));
            assert_eq!(f.accepts(), 2, "the detail's own connection");
            let b = f.batches();
            assert_eq!(b.len(), n + 2, "two round trips: {:?}", &b[n..]);
            assert_eq!(
                b[n],
                [
                    "TYPE profile:1",
                    "TTL profile:1",
                    "OBJECT ENCODING profile:1",
                    "MEMORY USAGE profile:1"
                ]
            );
            assert_eq!(b[n + 1], ["HLEN profile:1", "HGETALL profile:1"]);
            // Again: MEMORY is not asked any more on this connection.
            let t = inspect_typed(&kv, &a, "queue").await.unwrap();
            assert!(matches!(&t.shape, Shape::List { items, .. } if items.len() == 200));
            assert!(matches!(t.next, Some(PageAt::List(200))));
            let memory = f.log().iter().filter(|c| c.starts_with("MEMORY")).count();
            assert_eq!(memory, 1, "{:?}", f.log());
            // A set fills its page over more SSCANs; a gone key stops early.
            let t = inspect_typed(&kv, &a, "tags").await.unwrap();
            assert!(
                matches!(&t.shape, Shape::Set(m) if m.len() == 200),
                "{:?}",
                t.shape
            );
            let gone = inspect_typed(&kv, &a, "nope").await.unwrap();
            assert_eq!(gone.kind, "none");
            // Two connections for this target, one pool entry.
            assert_eq!((kv.connects(), kv.entries()), (2, 1));
        });
    }

    /// The probe: a 40-row screen's badges and one detail over a fake
    /// with 20 ms per round trip - call by call on one connection (the
    /// v3.29 client), then pipelined on the two slots.
    #[test]
    #[ignore]
    fn measure_pipelined_badges_and_detail() {
        rt().block_on(async {
            let f = fake::serve_with(keys(60), Duration::from_millis(20)).await;
            let a = access(f.port);
            let rows: Vec<String> = (0..40).map(|i| format!("row:{i:03}")).collect();
            // Before: one connection, TYPE + TTL per row, then the
            // detail's five calls (all serial).
            let kv = RealValkey::default();
            kv.command(&a, &[b"PING"]).await.unwrap();
            let t0 = Instant::now();
            for k in &rows {
                kv.key_type(&a, k).await.unwrap();
                kv.ttl(&a, k).await.unwrap();
            }
            inspect_typed_serial(&kv, &a, "profile:1").await.unwrap();
            let before = t0.elapsed();
            // After: one pipeline for the badges, the detail in two on its
            // own connection, at the same time.
            let kv = RealValkey::default();
            kv.command(&a, &[b"PING"]).await.unwrap();
            kv.command_on(Slot::Detail, &a, &[b"PING"]).await.unwrap();
            let t0 = Instant::now();
            let (m, d) = tokio::join!(
                meta_batch(&kv, &a, &rows),
                inspect_typed(&kv, &a, "profile:1")
            );
            let after = t0.elapsed();
            assert_eq!(m.unwrap().len(), 40);
            assert_eq!(d.unwrap().kind, "hash");
            eprintln!(
                "PIPELINE 40-row screen + detail at 20 ms per round trip: before {:.0} ms, after {:.0} ms",
                before.as_secs_f64() * 1000.0,
                after.as_secs_f64() * 1000.0
            );
        });
    }
}
