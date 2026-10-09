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

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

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

/// One page of `SCAN`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanPage {
    /// `0` = the scan is complete.
    pub cursor: u64,
    pub keys: Vec<String>,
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
    /// `SCAN cursor MATCH pattern COUNT count`.
    fn scan<'a>(
        &'a self,
        a: &'a Access,
        cursor: u64,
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

async fn connect(t: &Target, a: &Access) -> CloudResult<Conn> {
    let addr = format!("{}:{}", t.host, t.port);
    let tcp = tokio::time::timeout(t.timeout, tokio::net::TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("valkey: connect to {addr} timed out"))?
        .map_err(|e| format!("valkey: connect to {addr}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let stream: Box<dyn Stream> = if t.tls {
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(t.host.clone())
            .map_err(|e| format!("valkey: tls name {}: {e}", t.host))?;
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
    if let Some(db) = t.db
        && let Resp::Error(e) = c.call(&[b"SELECT", db.to_string().as_bytes()]).await?
    {
        return Err(format!("valkey: SELECT {db}: {e}"));
    }
    Ok(c)
}

/// A pool entry idle this long is dropped on the next use of the pool.
pub const POOL_IDLE: Duration = Duration::from_secs(10 * 60);

/// Which of an entry's two connections a command runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The key list: `SCAN`, the badges, value search, exports.
    List,
    /// The detail pane's typed read.
    Detail,
}

/// One connection fingerprint's two connections.
#[derive(Default)]
struct Entry {
    list: tokio::sync::Mutex<Option<Conn>>,
    detail: tokio::sync::Mutex<Option<Conn>>,
    used: std::sync::Mutex<Option<Instant>>,
}

/// The real client: a pool of connections keyed by what they were
/// opened with (target, auth, credentials), two per key ([`Slot`]). One
/// pool serves every session (the [`crate::hub::CloudHub`]'s): two
/// sessions on the same connection share it. A connection is reopened
/// after an I/O error (a server error reply keeps it); a fingerprint that
/// changes (a new IAM token, an edited connection) opens a new entry, the
/// old one dropped once idle for [`POOL_IDLE`].
#[derive(Default)]
pub struct RealValkey {
    pool: std::sync::Mutex<HashMap<String, Arc<Entry>>>,
    connects: AtomicUsize,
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

    /// The entry for `print` (made on first use); entries idle past
    /// [`POOL_IDLE`] and not in use are swept first. The pool lock is
    /// never held across an await.
    fn entry(&self, print: &str) -> Arc<Entry> {
        let now = Instant::now();
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        pool.retain(|k, e| {
            k == print
                || Arc::strong_count(e) > 1
                || e.used
                    .lock()
                    .unwrap_or_else(|x| x.into_inner())
                    .is_none_or(|t| now.duration_since(t) < POOL_IDLE)
        });
        let e = pool.entry(print.to_string()).or_default().clone();
        *e.used.lock().unwrap_or_else(|x| x.into_inner()) = Some(now);
        e
    }

    /// Run `cmds` as one pipeline on `slot` of `a`'s target: the replies
    /// in order (server errors as `Resp::Error`).
    async fn run(&self, slot: Slot, a: &Access, cmds: &[&[&[u8]]]) -> CloudResult<Vec<Resp>> {
        let t = target_from_env(&a.env)?;
        let e = self.entry(&Self::print(&t, a));
        let m = match slot {
            Slot::List => &e.list,
            Slot::Detail => &e.detail,
        };
        let mut g = m.lock().await;
        if g.is_none() {
            *g = Some(connect(&t, a).await?);
            self.connects.fetch_add(1, Ordering::Relaxed);
        }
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

    /// Run one command on `a`'s target (the list's connection).
    pub async fn command(&self, a: &Access, args: &[&[u8]]) -> CloudResult<Resp> {
        self.command_on(Slot::List, a, args).await
    }

    /// Run one command on `slot`.
    pub async fn command_on(&self, slot: Slot, a: &Access, args: &[&[u8]]) -> CloudResult<Resp> {
        match self.run(slot, a, &[args]).await?.pop() {
            Some(Resp::Error(e)) => Err(format!("valkey: {e}")),
            Some(v) => Ok(v),
            None => Err("valkey: no reply".into()),
        }
    }

    /// Run `cmds` as one pipeline on `slot` (tests, the probe).
    pub async fn pipeline(
        &self,
        slot: Slot,
        a: &Access,
        cmds: &[&[&[u8]]],
    ) -> CloudResult<Vec<Resp>> {
        self.run(slot, a, cmds).await
    }

    /// The typed detail in two round trips on the detail's connection:
    /// `TYPE TTL [OBJECT ENCODING] [MEMORY USAGE]`, then the length and
    /// the value's first page (a set's `SSCAN` may take more to fill a
    /// page). `OBJECT ENCODING` / `MEMORY USAGE` refused once are not
    /// asked again on that connection.
    async fn typed_pipelined(&self, a: &Access, key: &str) -> CloudResult<Typed> {
        let t = target_from_env(&a.env)?;
        let e = self.entry(&Self::print(&t, a));
        let mut g = e.detail.lock().await;
        if g.is_none() {
            *g = Some(connect(&t, a).await?);
            self.connects.fetch_add(1, Ordering::Relaxed);
        }
        let Some(conn) = g.as_mut() else {
            return Err("valkey: not connected".into());
        };
        // A server error reply keeps the connection; an I/O one drops it.
        match typed_on(conn, key).await {
            Err(TypedErr::Io(err)) => {
                *g = None;
                Err(err)
            }
            Err(TypedErr::Server(err)) => Err(err),
            Ok(t) => Ok(t),
        }
    }
}

enum TypedErr {
    /// The connection is spent.
    Io(String),
    /// A server error reply (the connection is fine).
    Server(String),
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
        Some(Resp::Error(e)) => return Err(TypedErr::Server(format!("valkey: {e}"))),
        Some(v) => v
            .text()
            .ok_or_else(|| TypedErr::Server("valkey: TYPE reply".into()))?,
        None => return Err(TypedErr::Io("valkey: no reply".into())),
    };
    let ttl = match r.next() {
        Some(Resp::Int(i)) => i,
        Some(Resp::Error(e)) => return Err(TypedErr::Server(format!("valkey: {e}"))),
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
        Some(Resp::Error(e)) => return Err(TypedErr::Server(format!("valkey: {e}"))),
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
        cursor: u64,
        pattern: &'a str,
        count: u32,
    ) -> BoxFut<'a, CloudResult<ScanPage>> {
        Box::pin(async move {
            let cur = cursor.to_string();
            let n = count.to_string();
            let v = self
                .command(
                    a,
                    &[
                        b"SCAN",
                        cur.as_bytes(),
                        b"MATCH",
                        pattern.as_bytes(),
                        b"COUNT",
                        n.as_bytes(),
                    ],
                )
                .await?;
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
            Ok(ScanPage { cursor, keys })
        })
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

    fn reply(keys: &Keys, args: &[String]) -> Resp {
        let val = |k: &str| keys.get(k).map(|(v, _)| v);
        let n = |i: usize| args.get(i).and_then(|a| a.parse::<i64>().ok()).unwrap_or(0);
        match args[0].to_ascii_uppercase().as_str() {
            "AUTH" => Resp::Simple("OK".into()),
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
                            out.extend_from_slice(&encode(&reply(&keys, &args)));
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
            let mut cursor = 0;
            loop {
                let page = kv.scan(&a, cursor, "*", 10).await.unwrap();
                keys.extend(page.keys);
                cursor = page.cursor;
                if cursor == 0 {
                    break;
                }
            }
            assert_eq!(keys.len(), 26);
            let only = kv.scan(&a, 0, "user:0*", 10).await.unwrap();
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
            kv.scan(&a, 0, "*", 10).await.unwrap();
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
