//! Valkey connections managed in the app: the `cloud/valkey` table, one
//! row per connection (key = the name), entered field by field like the
//! Redis VS Code extension does:
//!
//! ```text
//! { "v": 2, "name": "cache-prod", "auth": "aws", "host": "cache.x.amazonaws.com",
//!   "port": 6379, "password": "tok", "tls": true, "iam": false, "timeout_ms": 5000 }
//! { "v": 2, "name": "local", "auth": "manual", "host": "127.0.0.1", "port": 6379,
//!   "user": "u", "password": "pw", "tls": false, "timeout_ms": 5000, "db": 2 }
//! ```
//!
//! (`user`, `password`, `db` and `cache` are left out when unset; `iam`
//! is written for `aws` rows only, `cache` and `serverless` (written
//! when true) for `aws` + `iam` only - a row without them reads `None` /
//! `false`.)
//!
//! - **`auth: "manual"`** - user / password typed (both optional), TLS
//!   as the toggle says, `db` a `SELECT` after `AUTH`.
//! - **`auth: "aws"`** - an ElastiCache cluster: TLS always on. By
//!   default (`iam: false`) a plain `AUTH` with the typed password (the
//!   cluster's auth token) and the optional user - no AWS credentials
//!   are needed. With `iam: true` there is no password: the `AUTH` token
//!   is presigned from the profile's cloud credentials exactly as for
//!   `VALKEY_HOST`; the user is the connection's, else the profile's
//!   `VALKEY_USER`; the cache name is the connection's `cache` (applied
//!   as `VALKEY_CACHE`), else the host's first label;
//!   `serverless: true` signs the token with `ResourceType=ServerlessCache`
//!   (applied as `VALKEY_SERVERLESS=true`); without it the profile's
//!   `VALKEY_SERVERLESS` still counts (old setups).
//!
//! **Migration:** a v1 row (`{name, url, auth: "url" | "aws"}`) is read
//! by parsing its URL into the fields ([`ValkeyConn::from_url`]); the
//! next save writes the v2 shape. `auth: "url"` reads as `manual`. A v1
//! `aws` row is what minted an IAM token before, so it reads as `iam:
//! true` when it has a user and no password, else `iam: false`; a v2
//! row without `iam` reads `iam: false`.
//!
//! A connection is applied as an override of the profile's `VALKEY_*`
//! keys ([`ValkeyConn::apply`]), so the client, `needs_creds` and the
//! checks see one `CloudEnv` and nothing downstream changed. The
//! profile's own `VALKEY_URL` / `VALKEY_HOST` (+ `VALKEY_PORT`,
//! `VALKEY_USER`) is the implicit connection named [`PROFILE_CONN`].
//!
//! Every method of [`ConnStore`] is sync (blocking file I/O):
//! call it from a std thread, never inside an async task.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use kludge_storage::{CLOUD_VALKEY_AWS_TABLE, CLOUD_VALKEY_TABLE, KvHandle, is_valid_profile_name};
use serde_json::{Value, json};

use crate::auth::CloudEnv;

/// The table (`cloud/valkey`).
pub const TABLE: &str = CLOUD_VALKEY_TABLE;

/// The implicit connection the profile's own `VALKEY_*` keys describe.
pub const PROFILE_CONN: &str = "profile";

/// The default port.
pub const DEFAULT_PORT: u16 = 6379;

/// The default connect / read timeout, in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u32 = 5000;

/// The timeouts a connection may set, in milliseconds.
pub const TIMEOUT_RANGE: std::ops::RangeInclusive<u32> = 100..=120_000;

/// What the edit form shows for a stored password: left as is, the
/// password is kept (the profile grid's rule).
pub const PASSWORD_KEPT: &str = "********";

/// How a connection authenticates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnAuth {
    /// User / password typed (or none).
    Manual,
    /// An ElastiCache cluster: TLS always; a password (auth token), or
    /// with [`ValkeyConn::iam`] the token signed with the profile's creds.
    Aws,
}

impl ConnAuth {
    /// `manual` / `aws` (what the row stores).
    pub fn as_str(self) -> &'static str {
        self.section()
    }

    /// Parse `manual` / `url` (the v1 name) / `aws` / `iam` (any case).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "url" | "manual" => Some(ConnAuth::Manual),
            "aws" | "iam" => Some(ConnAuth::Aws),
            _ => None,
        }
    }

    /// The Valkey view's section: `aws` / `manual`.
    pub fn section(self) -> &'static str {
        match self {
            ConnAuth::Manual => "manual",
            ConnAuth::Aws => "aws",
        }
    }

    /// The sections in the order the Valkey view lists them.
    pub const SECTIONS: [ConnAuth; 2] = [ConnAuth::Aws, ConnAuth::Manual];

    /// The section a URL implies when none was picked: `user:password@`
    /// in it, or a `redis[s]://` URL with no user, is `manual`; a bare
    /// `host[:port]` or `rediss://user@host` (the IAM user) is `aws`.
    pub fn infer(url: &str) -> Self {
        let url = url.trim();
        let Some((_, rest)) = url.split_once("://") else {
            return ConnAuth::Aws;
        };
        match rest.rsplit_once('@') {
            Some((auth, _)) if auth.contains(':') => ConnAuth::Manual,
            Some(_) => ConnAuth::Aws,
            None => ConnAuth::Manual,
        }
    }
}

/// One stored connection. `Debug` never shows the password.
#[derive(Clone, PartialEq, Eq)]
pub struct ValkeyConn {
    /// The alias (lowercase; the row key).
    pub name: String,
    pub auth: ConnAuth,
    pub host: String,
    pub port: u16,
    /// The ACL user (`aws` + `iam`: the IAM user, else the profile's
    /// `VALKEY_USER`).
    pub user: Option<String>,
    /// The `AUTH` password (none for `aws` + `iam`: the token is signed).
    pub password: Option<String>,
    /// `aws`: always true.
    pub tls: bool,
    /// `aws` only: ElastiCache IAM auth (the token presigned with the
    /// profile's cloud credentials) instead of the password.
    pub iam: bool,
    /// Connect and read timeout.
    pub timeout_ms: u32,
    /// `SELECT` after `AUTH` (`manual`; from a v1 URL's `/db` or `--db`).
    pub db: Option<u32>,
    /// `aws` + `iam` only: the ElastiCache cache (replication group /
    /// serverless cache) name the IAM token is signed for, applied as
    /// `VALKEY_CACHE`; `None` = the endpoint's first hostname label.
    pub cache: Option<String>,
    /// `aws` + `iam` only: an ElastiCache Serverless cache (the token is
    /// signed with `ResourceType=ServerlessCache`; applied as
    /// `VALKEY_SERVERLESS=true`). Off: the profile's `VALKEY_SERVERLESS`.
    pub serverless: bool,
}

impl fmt::Debug for ValkeyConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValkeyConn")
            .field("name", &self.name)
            .field("auth", &self.auth)
            .field("at", &self.display())
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("iam", &self.iam)
            .field("cache", &self.cache)
            .field("serverless", &self.serverless)
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

/// `scheme://user:password@rest` with the password as `***`.
pub fn mask_url(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (format!("{s}://"), r),
        None => (String::new(), url),
    };
    match rest.rsplit_once('@') {
        Some((auth, host)) => {
            let auth = match auth.split_once(':') {
                Some((u, _)) => format!("{u}:***"),
                // `redis://secret@host`: a bare password.
                None if scheme.starts_with("redis") => "***".into(),
                None => auth.to_string(),
            };
            format!("{scheme}{auth}@{host}")
        }
        None => url.to_string(),
    }
}

/// Percent-encode a URL's userinfo part (all but the unreserved set).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn nonempty(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl ValkeyConn {
    /// A connection to `host` with the defaults (port 6379, no user, no
    /// password, TLS for `aws` only, no IAM, 5000 ms); check it with
    /// [`ValkeyConn::checked`].
    pub fn new(name: &str, auth: ConnAuth, host: &str) -> Self {
        Self {
            name: name.to_string(),
            auth,
            host: host.to_string(),
            port: DEFAULT_PORT,
            user: None,
            password: None,
            tls: auth == ConnAuth::Aws,
            iam: false,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            db: None,
            cache: None,
            serverless: false,
        }
    }

    /// The fields a URL gives (the CLI's and the v1 rows'): `manual` =
    /// `redis[s]://[user[:password]@]host[:port][/db]`; `aws` =
    /// `[rediss://|redis://][user[:password]@]host[:port]` (TLS regardless
    /// of the scheme; `iam` off - set it after). Checked.
    pub fn from_url(name: &str, url: &str, auth: ConnAuth) -> Result<Self, String> {
        let url = url.trim();
        if url.is_empty() {
            return Err("a connection needs a host".into());
        }
        let mut c = Self::new(name, auth, "");
        match auth {
            ConnAuth::Manual => {
                let t = crate::valkey::parse_url(url)?;
                c.host = t.host;
                c.port = t.port;
                c.tls = t.tls;
                c.user = t.user;
                c.password = t.password;
                c.db = t.db;
            }
            ConnAuth::Aws => {
                let p = aws_parts(url)?;
                c.host = p.host;
                c.port = p.port;
                c.user = p.user;
                c.password = p.password;
            }
        }
        c.checked()
    }

    /// Where it points (the list row), never a secret:
    /// `host:port[/db][ tls][ iam][ cache <name>][ serverless]`.
    pub fn display(&self) -> String {
        let mut s = format!("{}:{}", self.host, self.port);
        if let Some(db) = self.db {
            s.push_str(&format!("/{db}"));
        }
        if self.tls {
            s.push_str(" tls");
        }
        if self.iam {
            s.push_str(" iam");
        }
        if let Some(c) = &self.cache {
            s.push_str(&format!(" cache {c}"));
        }
        if self.serverless {
            s.push_str(" serverless");
        }
        s
    }

    /// `self`, valid, or why not: a profile-style alias (stored
    /// lowercase, not [`PROFILE_CONN`]), a host (no scheme, path or
    /// `@`), a port 1..=65535, a timeout in [`TIMEOUT_RANGE`]. An `aws`
    /// one keeps TLS on and has no db; with `iam` it loses any password;
    /// a `manual` one has no `iam`; empty user / password / cache are
    /// none; a cache name is kept for `aws` + `iam` only (one word).
    pub fn checked(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_ascii_lowercase();
        if self.name.is_empty() {
            return Err("a connection needs an alias".into());
        }
        if !is_valid_profile_name(&self.name) {
            return Err(format!(
                "bad alias `{}` (letters, digits, - _ . only)",
                self.name
            ));
        }
        if self.name == PROFILE_CONN {
            return Err(
                "`profile` is the profile's own VALKEY_* connection: pick another alias".into(),
            );
        }
        self.host = self.host.trim().to_string();
        if self.host.is_empty() {
            return Err("a connection needs a host".into());
        }
        if self.host.contains("://")
            || self.host.contains(['/', '@'])
            || self.host.contains(char::is_whitespace)
        {
            return Err(format!(
                "host: just the name or address (no scheme, user or path): `{}`",
                self.host
            ));
        }
        if self.port == 0 {
            return Err("port: 1..65535".into());
        }
        if !TIMEOUT_RANGE.contains(&self.timeout_ms) {
            return Err(format!(
                "timeout: {}..{} ms",
                TIMEOUT_RANGE.start(),
                TIMEOUT_RANGE.end()
            ));
        }
        self.user = nonempty(self.user.as_deref());
        self.password = self.password.filter(|p| !p.is_empty());
        self.cache = nonempty(self.cache.as_deref());
        if let Some(c) = &self.cache
            && (c.contains(['/', '@', ':']) || c.contains(char::is_whitespace))
        {
            return Err(format!(
                "cache name: just the ElastiCache cache name (no scheme, host or port): `{c}`"
            ));
        }
        match self.auth {
            ConnAuth::Aws => {
                self.tls = true;
                self.db = None;
                if self.iam {
                    self.password = None;
                }
            }
            ConnAuth::Manual => self.iam = false,
        }
        if !self.iam {
            self.cache = None;
            self.serverless = false;
        }
        Ok(self)
    }

    /// The `redis[s]://` URL of a password connection (`manual`, or `aws`
    /// without `iam`; user and password percent-encoded; it holds the
    /// password - never shown).
    fn url(&self) -> String {
        let scheme = if self.tls { "rediss" } else { "redis" };
        let auth = match (&self.user, &self.password) {
            (Some(u), Some(p)) => format!("{}:{}@", percent_encode(u), percent_encode(p)),
            (None, Some(p)) => format!(":{}@", percent_encode(p)),
            // `u:@`, not `u@`: a lone userinfo is a bare password in a
            // URL. With no password there is no `AUTH` (it needs one).
            (Some(u), None) => format!("{}:@", percent_encode(u)),
            (None, None) => String::new(),
        };
        let db = self.db.map(|d| format!("/{d}")).unwrap_or_default();
        format!("{scheme}://{auth}{}:{}{db}", self.host, self.port)
    }

    /// `env` with this connection in place of the profile's `VALKEY_*`
    /// keys (see the module doc), or why it can't connect. `manual`, and
    /// `aws` without `iam` -> `VALKEY_URL` built from the fields (`aws`:
    /// `rediss://` always; no AWS credentials); `aws` + `iam` ->
    /// `VALKEY_HOST` / `VALKEY_PORT` / `VALKEY_TLS=true` (+
    /// `VALKEY_USER`, + `VALKEY_CACHE` from `cache`). All set
    /// `VALKEY_TIMEOUT_MS`.
    pub fn apply(&self, env: &CloudEnv) -> Result<CloudEnv, String> {
        let timeout = ("VALKEY_TIMEOUT_MS".to_string(), self.timeout_ms.to_string());
        match (self.auth, self.iam) {
            (ConnAuth::Manual, _) => Ok(env.with_overrides(
                VALKEY_KEYS,
                vec![("VALKEY_URL".into(), self.url()), timeout],
            )),
            (ConnAuth::Aws, false) => {
                let tls = Self {
                    tls: true,
                    db: None,
                    ..self.clone()
                };
                Ok(
                    env.with_overrides(
                        VALKEY_KEYS,
                        vec![("VALKEY_URL".into(), tls.url()), timeout],
                    ),
                )
            }
            (ConnAuth::Aws, true) => {
                let mut add = vec![
                    ("VALKEY_HOST".into(), self.host.clone()),
                    ("VALKEY_PORT".into(), self.port.to_string()),
                    ("VALKEY_TLS".into(), "true".into()),
                    timeout,
                ];
                // The profile's VALKEY_CACHE is dropped either way: the
                // connection's name, else the host's first label.
                if let Some(c) = &self.cache {
                    add.push(("VALKEY_CACHE".into(), c.clone()));
                }
                // The connection's serverless flag; else the profile's
                // VALKEY_SERVERLESS is kept (the fallback for old setups).
                if self.serverless {
                    add.push(("VALKEY_SERVERLESS".into(), "true".into()));
                }
                let serverless = self.serverless;
                let mut keep_user = true;
                if let Some(u) = &self.user {
                    add.push(("VALKEY_USER".into(), u.clone()));
                    keep_user = false;
                } else if env.get("VALKEY_USER").is_none() {
                    return Err(format!(
                        "connection `{}`: aws IAM auth needs a user - set it on the connection (e), or VALKEY_USER in the profile",
                        self.name
                    ));
                }
                let drop: Vec<&str> = VALKEY_KEYS
                    .iter()
                    .copied()
                    .filter(|k| {
                        !(*k == "VALKEY_SERVERLESS" && !serverless
                            || keep_user && *k == "VALKEY_USER")
                    })
                    .collect();
                Ok(env.with_overrides(&drop, add))
            }
        }
    }

    /// The row's JSON (v2: the fields).
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "v": 2,
            "name": self.name,
            "auth": self.auth.as_str(),
            "host": self.host,
            "port": self.port,
            "tls": self.tls,
            "timeout_ms": self.timeout_ms,
        });
        if let Some(u) = &self.user {
            v["user"] = json!(u);
        }
        if let Some(p) = &self.password {
            v["password"] = json!(p);
        }
        if let Some(d) = self.db {
            v["db"] = json!(d);
        }
        if self.auth == ConnAuth::Aws {
            v["iam"] = json!(self.iam);
        }
        if let Some(c) = self.cache.as_ref().filter(|_| self.iam) {
            v["cache"] = json!(c);
        }
        if self.iam && self.serverless {
            v["serverless"] = json!(true);
        }
        v
    }

    /// Parse a row (`None` when it is not one). A v1 row (`url`, no
    /// `host`) is migrated by parsing its URL; a v1 `aws` row minted an
    /// IAM token, so it reads `iam = true` when it has a user and no
    /// password (else `false`). A v2 row without `iam` reads `false`.
    pub fn from_json(v: &Value) -> Option<Self> {
        let name = v.get("name")?.as_str()?;
        let auth = ConnAuth::parse(v.get("auth").and_then(Value::as_str).unwrap_or("manual"))?;
        let Some(host) = v.get("host").and_then(Value::as_str) else {
            let url = v.get("url")?.as_str()?;
            let mut c = Self::from_url(name, url, auth).ok()?;
            c.iam = auth == ConnAuth::Aws && c.user.is_some() && c.password.is_none();
            return Some(c);
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        let iam = auth == ConnAuth::Aws && v.get("iam").and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            name: name.to_string(),
            auth,
            host: host.to_string(),
            port: n("port")
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(DEFAULT_PORT),
            user: s("user"),
            password: if iam { None } else { s("password") },
            tls: auth == ConnAuth::Aws || v.get("tls").and_then(Value::as_bool).unwrap_or(false),
            iam,
            timeout_ms: n("timeout_ms")
                .and_then(|t| u32::try_from(t).ok())
                .unwrap_or(DEFAULT_TIMEOUT_MS),
            db: n("db").and_then(|d| u32::try_from(d).ok()),
            cache: if iam {
                nonempty(s("cache").as_deref())
            } else {
                None
            },
            serverless: iam
                && v.get("serverless")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
        })
    }
}

/// Every key a connection replaces.
const VALKEY_KEYS: &[&str] = &[
    "VALKEY_URL",
    "VALKEY_HOST",
    "VALKEY_PORT",
    "VALKEY_USER",
    "VALKEY_CACHE",
    "VALKEY_SERVERLESS",
    "VALKEY_TLS",
    "VALKEY_TIMEOUT_MS",
];

struct AwsParts {
    host: String,
    port: u16,
    user: Option<String>,
    password: Option<String>,
}

/// `[rediss://|redis://][user[:password]@]host[:port]` for an `aws`
/// connection (user and password percent-decoded).
fn aws_parts(url: &str) -> Result<AwsParts, String> {
    let rest = if let Some(r) = url.strip_prefix("rediss://") {
        r
    } else if let Some(r) = url.strip_prefix("redis://") {
        r
    } else if url.contains("://") {
        return Err("aws connection: want host:port or rediss://host:port".into());
    } else {
        url
    };
    let rest = rest.trim_end_matches('/');
    let dec = crate::valkey::percent_decode;
    let (user, password, hostport) = match rest.rsplit_once('@') {
        Some((a, h)) => match a.split_once(':') {
            Some((u, p)) => (
                (!u.is_empty()).then(|| dec(u)),
                (!p.is_empty()).then(|| dec(p)),
                h,
            ),
            None => ((!a.is_empty()).then(|| dec(a)), None, h),
        },
        None => (None, None, rest),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .map_err(|_| format!("aws connection: bad port `{p}`"))?,
        ),
        None => (hostport, DEFAULT_PORT),
    };
    if host.is_empty() || host.contains('/') {
        return Err("aws connection: no host".into());
    }
    Ok(AwsParts {
        host: host.to_string(),
        port,
        user,
        password,
    })
}

/// What the Valkey view's left pane lists: the profile's own connection
/// (legacy: only when it sets `VALKEY_URL` or `VALKEY_HOST`), then the
/// stored ones. The view groups them by `auth` into `[aws]` / `[manual]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnEntry {
    pub name: String,
    /// The section: `Aws` = `[aws]`, `Manual` = `[manual]`.
    pub auth: ConnAuth,
    /// What is shown: `host:port[ tls]`, or `VALKEY_URL` (masked) /
    /// `VALKEY_HOST`.
    pub shown: String,
    /// The implicit [`PROFILE_CONN`] entry.
    pub implicit: bool,
}

/// Does the profile name a Valkey of its own?
pub fn profile_names_one(env: &CloudEnv) -> bool {
    env.get("VALKEY_URL").is_some() || env.get("VALKEY_HOST").is_some()
}

/// The left pane's rows for `env` and the stored `conns`.
pub fn entries(env: &CloudEnv, conns: &[ValkeyConn]) -> Vec<ConnEntry> {
    let mut out = Vec::new();
    if let Some(u) = env.get("VALKEY_URL") {
        out.push(ConnEntry {
            name: PROFILE_CONN.into(),
            auth: ConnAuth::Manual,
            shown: format!("VALKEY_URL {}", mask_url(u)),
            implicit: true,
        });
    } else if let Some(h) = env.get("VALKEY_HOST") {
        out.push(ConnEntry {
            name: PROFILE_CONN.into(),
            auth: ConnAuth::Aws,
            shown: format!("VALKEY_HOST {h}"),
            implicit: true,
        });
    }
    out.extend(conns.iter().map(|c| ConnEntry {
        name: c.name.clone(),
        auth: c.auth,
        shown: c.display(),
        implicit: false,
    }));
    out
}

/// `env` for connection `name` (`PROFILE_CONN` = the profile as is), or
/// why not; `None` when there is no such connection.
pub fn resolve(
    env: &CloudEnv,
    conns: &[ValkeyConn],
    name: &str,
) -> Option<Result<CloudEnv, String>> {
    if name == PROFILE_CONN {
        return Some(Ok(env.clone()));
    }
    conns.iter().find(|c| c.name == name).map(|c| c.apply(env))
}

/// The `cloud/valkey` row that says the typed `[aws]` rows were
/// converted ([`convert_aws_rows`]); not a connection (no `name`).
pub const CONVERTED_MARKER: &str = "valkey_aws_converted_v1";

/// What [`convert_aws_rows`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conversion {
    /// IAM rows now `ELASTICACHE_CACHES` entries of the `shared` profile.
    pub to_profile: usize,
    /// Password rows now `[manual]` rows (TLS on, same alias).
    pub to_manual: usize,
    /// The user written as `shared`'s `VALKEY_USER`.
    pub user_set: Option<String>,
    /// Users of converted rows not kept (`VALKEY_USER` was taken).
    pub users_dropped: Vec<String>,
}

impl Conversion {
    /// The one-time status line (no secret: names and counts).
    pub fn note(&self) -> String {
        let mut s = format!(
            "valkey: converted {} aws connection(s) into ELASTICACHE_CACHES (shared), {} into [manual]",
            self.to_profile, self.to_manual
        );
        if let Some(u) = &self.user_set {
            s.push_str(&format!("; VALKEY_USER {u} set in shared"));
        }
        if !self.users_dropped.is_empty() {
            s.push_str(&format!(
                "; user(s) {} dropped (VALKEY_USER is set)",
                self.users_dropped.join(", ")
            ));
        }
        s
    }
}

/// Once ever (the [`CONVERTED_MARKER`] row): every stored `aws` row goes.
/// An IAM one becomes an `ELASTICACHE_CACHES` entry `[name=]host:port`
/// of the `shared` profile (made when missing; repeated endpoints once;
/// `name=` its cache-name field when that differs from the name the
/// host implies, [`crate::elasticache::derive_name`]), and its user
/// `shared`'s `VALKEY_USER` when `shared` has none (else it is dropped,
/// and said); a password one becomes a `[manual]` row with TLS on under
/// the same alias. `None`: nothing to do (the marker was there, or no
/// `aws` row - then nothing is written). Sync: a std thread.
pub fn convert_aws_rows(
    conns: &ConnStore,
    envs: &kludge_storage::EnvStore,
) -> Result<Option<Conversion>, String> {
    use crate::elasticache::{CacheEntry, derive_name, set_stored_entries, stored_entries};
    use kludge_storage::{EnvProfile, SHARED_PROFILE, Section};
    if conns.kv.get(TABLE, CONVERTED_MARKER.as_bytes())?.is_some() {
        return Ok(None);
    }
    let aws: Vec<ValkeyConn> = conns
        .list()?
        .into_iter()
        .filter(|c| c.auth == ConnAuth::Aws)
        .collect();
    if aws.is_empty() {
        // Nothing to do, and nothing written (the next start looks again).
        return Ok(None);
    }
    let mut done = Conversion::default();
    let (iam, password): (Vec<_>, Vec<_>) = aws.into_iter().partition(|c| c.iam);
    if !iam.is_empty() {
        let mut shared = envs
            .load(SHARED_PROFILE)?
            .unwrap_or_else(|| EnvProfile::new(SHARED_PROFILE));
        let mut entries = stored_entries(&shared);
        let has_user = [Section::Env, Section::Http]
            .into_iter()
            .filter_map(|s| shared.get(s, "VALKEY_USER"))
            .any(|v| !v.value.trim().is_empty());
        for c in &iam {
            let derived = derive_name(&c.host);
            let e = CacheEntry {
                name: c.cache.clone().filter(|n| *n != derived),
                host: c.host.clone(),
                port: c.port,
            };
            if !entries.iter().any(|x| x.endpoint() == e.endpoint()) {
                entries.push(e);
            }
            if let Some(u) = &c.user {
                if !has_user && done.user_set.is_none() {
                    done.user_set = Some(u.clone());
                } else if done.user_set.as_ref() != Some(u) && !done.users_dropped.contains(u) {
                    done.users_dropped.push(u.clone());
                }
            }
            done.to_profile += 1;
        }
        set_stored_entries(&mut shared, &entries);
        if let Some(u) = &done.user_set {
            shared.set(Section::Env, "VALKEY_USER", u);
        }
        envs.save(&shared)?;
    }
    for c in password {
        let m = ValkeyConn {
            auth: ConnAuth::Manual,
            tls: true,
            iam: false,
            cache: None,
            serverless: false,
            ..c
        };
        conns.save(&m)?;
        done.to_manual += 1;
    }
    for c in &iam {
        conns.remove(&c.name)?;
    }
    conns
        .kv
        .put(TABLE, CONVERTED_MARKER.as_bytes(), br#"{"marker":1}"#)?;
    Ok((done.to_profile + done.to_manual > 0).then_some(done))
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Bumped by every connection write in this process: sessions re-read
/// the list when it moved (a CLI write from another process shows on the
/// next `R` in the Valkey view or the next entry of the view).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// The connections over any [`KvHandle`].
#[derive(Clone)]
pub struct ConnStore {
    kv: KvHandle,
}

impl ConnStore {
    /// Wrap `kv`; the table is created on the first write.
    pub fn new(kv: KvHandle) -> Self {
        Self { kv }
    }

    /// Remove the rows of `cloud/valkey_aws`, the removed ElastiCache
    /// discovery's cache, when it has any. Returns whether it had. Sync:
    /// a std thread.
    pub fn clear_obsolete_aws_lists(&self) -> Result<bool, String> {
        if self.kv.len(CLOUD_VALKEY_AWS_TABLE)? == 0 {
            return Ok(false);
        }
        self.kv.clear(CLOUD_VALKEY_AWS_TABLE)?;
        Ok(true)
    }

    /// Every stored connection, by name. Rows that don't parse are skipped.
    pub fn list(&self) -> Result<Vec<ValkeyConn>, String> {
        let mut out: Vec<ValkeyConn> = self
            .kv
            .iter(TABLE, 0, usize::MAX)?
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice::<Value>(&v).ok())
            .filter_map(|v| ValkeyConn::from_json(&v))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// The connection called `name`.
    pub fn get(&self, name: &str) -> Result<Option<ValkeyConn>, String> {
        let name = name.trim().to_ascii_lowercase();
        Ok(self
            .kv
            .get(TABLE, name.as_bytes())?
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| ValkeyConn::from_json(&v)))
    }

    /// Add or replace `c` (by name).
    pub fn save(&self, c: &ValkeyConn) -> Result<(), String> {
        self.kv
            .put(TABLE, c.name.as_bytes(), c.to_json().to_string().as_bytes())?;
        GENERATION.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Remove `name`; whether there was one.
    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let name = name.trim().to_ascii_lowercase();
        let had = self.kv.get(TABLE, name.as_bytes())?.is_some();
        if had {
            self.kv.delete(TABLE, name.as_bytes())?;
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
        Ok(had)
    }

    /// `old` renamed / edited to `c`: save `c`, then remove `old` when the
    /// name changed.
    pub fn replace(&self, old: &str, c: &ValkeyConn) -> Result<(), String> {
        self.save(c)?;
        if old != c.name {
            self.remove(old)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MemStore;
    use std::sync::Arc;

    fn env(pairs: &[(&str, &str)]) -> CloudEnv {
        CloudEnv::new(
            "dev",
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            vec![],
        )
    }

    /// Third addendum: the one-time conversion. Two IAM rows (one whose
    /// cache name differs from the host's, one not), a password row and an
    /// existing `ELASTICACHE_CACHES` in `shared`: the IAM rows become
    /// entries after the existing one (`name=` only where needed), the
    /// first user `shared`'s `VALKEY_USER` (the second dropped, said), the
    /// password row a `[manual]` TLS row; then never again.
    #[test]
    fn typed_aws_rows_convert_once() {
        use kludge_storage::{EnvProfile, EnvStore, SHARED_PROFILE, Section};
        let kv: KvHandle = Arc::new(MemStore::default());
        let conns = ConnStore::new(kv.clone());
        let envs = EnvStore::new(kv.clone());
        let mut shared = EnvProfile::new(SHARED_PROFILE);
        shared.set(Section::Http, "ELASTICACHE_CACHES", "existing=h0.x");
        envs.save(&shared).unwrap();
        for c in [
            ValkeyConn {
                iam: true,
                user: Some("app".into()),
                cache: Some("prod".into()),
                ..ValkeyConn::new(
                    "prod",
                    ConnAuth::Aws,
                    "master.prod.abc.use1.cache.amazonaws.com",
                )
            },
            ValkeyConn {
                iam: true,
                user: Some("svc".into()),
                cache: Some("sessions".into()),
                serverless: true,
                port: 6380,
                ..ValkeyConn::new(
                    "sess",
                    ConnAuth::Aws,
                    "sess-x1.serverless.use1.cache.amazonaws.com",
                )
            },
            ValkeyConn {
                password: Some("AUTH-TOK".into()),
                user: Some("ops".into()),
                ..ValkeyConn::new("tok", ConnAuth::Aws, "cache-3.x")
            },
            ValkeyConn::from_url("local", "redis://127.0.0.1:7000", ConnAuth::Manual).unwrap(),
        ] {
            conns.save(&c).unwrap();
        }
        let done = convert_aws_rows(&conns, &envs).unwrap().expect("converted");
        assert_eq!(
            done.note(),
            "valkey: converted 2 aws connection(s) into ELASTICACHE_CACHES (shared), 1 into [manual]; VALKEY_USER app set in shared; user(s) svc dropped (VALKEY_USER is set)"
        );
        let sh = envs.load(SHARED_PROFILE).unwrap().unwrap();
        assert_eq!(
            sh.get(Section::Env, "ELASTICACHE_CACHES")
                .map(|v| v.value.as_str()),
            Some(
                "existing=h0.x,master.prod.abc.use1.cache.amazonaws.com,sessions=sess-x1.serverless.use1.cache.amazonaws.com:6380"
            )
        );
        assert!(
            sh.get(Section::Http, "ELASTICACHE_CACHES").is_none(),
            "moved to env"
        );
        assert_eq!(
            sh.get(Section::Env, "VALKEY_USER")
                .map(|v| v.value.as_str()),
            Some("app")
        );
        let list = conns.list().unwrap();
        let names: Vec<(&str, ConnAuth)> = list.iter().map(|c| (c.name.as_str(), c.auth)).collect();
        assert_eq!(
            names,
            [("local", ConnAuth::Manual), ("tok", ConnAuth::Manual)]
        );
        let tok = conns.get("tok").unwrap().unwrap();
        assert_eq!(
            (
                tok.tls,
                tok.user.as_deref(),
                tok.password.as_deref(),
                tok.iam
            ),
            (true, Some("ops"), Some("AUTH-TOK"), false)
        );
        // The entries read back as the caches the rows were.
        let entries = crate::elasticache::parse_entries(
            &sh.get(Section::Env, "ELASTICACHE_CACHES").unwrap().value,
        );
        let names: Vec<(String, bool)> = entries
            .iter()
            .map(|e| (e.cache_name(), e.serverless()))
            .collect();
        assert_eq!(
            names,
            [
                ("existing".to_string(), false),
                ("prod".to_string(), false),
                ("sessions".to_string(), true)
            ]
        );
        // Once: a new aws row after it is not converted; the marker stays.
        conns
            .save(&ValkeyConn {
                iam: true,
                ..ValkeyConn::new("late", ConnAuth::Aws, "late.x")
            })
            .unwrap();
        assert_eq!(convert_aws_rows(&conns, &envs).unwrap(), None);
        assert!(conns.get("late").unwrap().is_some());
        assert!(
            kv.get(TABLE, CONVERTED_MARKER.as_bytes())
                .unwrap()
                .is_some()
        );
        assert_eq!(
            conns.list().unwrap().len(),
            3,
            "the marker is no connection"
        );
        // Nothing to convert: no marker written, nothing changed.
        let kv2: KvHandle = Arc::new(MemStore::default());
        assert_eq!(
            convert_aws_rows(&ConnStore::new(kv2.clone()), &EnvStore::new(kv2.clone())).unwrap(),
            None
        );
        assert!(
            kv2.get(TABLE, CONVERTED_MARKER.as_bytes())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn crud_round_trip() {
        let store = ConnStore::new(Arc::new(MemStore::default()));
        assert!(store.list().unwrap().is_empty());
        let a = ValkeyConn::from_url("Local", "redis://u:pw@127.0.0.1:7000/2", ConnAuth::Manual)
            .unwrap();
        assert_eq!(a.name, "local", "names are lowercase");
        let b = ValkeyConn {
            iam: true,
            ..ValkeyConn::from_url("prod", "rediss://app@cache.x:6380", ConnAuth::Aws).unwrap()
        };
        let g = generation();
        store.save(&b).unwrap();
        store.save(&a).unwrap();
        assert!(generation() >= g + 2);
        assert_eq!(store.list().unwrap(), [a.clone(), b.clone()], "by name");
        assert_eq!(store.get("LOCAL").unwrap(), Some(a.clone()));
        let edited = ValkeyConn::from_url("local2", "redis://h:1", ConnAuth::Manual).unwrap();
        store.replace("local", &edited).unwrap();
        assert_eq!(store.list().unwrap(), [edited, b.clone()]);
        assert!(store.remove("local2").unwrap());
        assert!(!store.remove("local2").unwrap());
        assert_eq!(store.list().unwrap(), [b]);
    }

    #[test]
    fn checks_and_masking() {
        use ConnAuth::*;
        assert!(ValkeyConn::from_url("profile", "redis://h", Manual).is_err());
        assert!(ValkeyConn::from_url("a b", "redis://h", Manual).is_err());
        assert!(ValkeyConn::from_url("x", "", Manual).is_err());
        assert!(ValkeyConn::from_url("x", "http://h", Manual).is_err());
        assert!(ValkeyConn::from_url("x", "http://h", Aws).is_err());
        // aws: a password in the url is the auth token now.
        let tok = ValkeyConn::from_url("x", "rediss://u:p%40w@h:1", Aws).unwrap();
        assert_eq!(
            (tok.user.as_deref(), tok.password.as_deref(), tok.iam),
            (Some("u"), Some("p@w"), false)
        );
        assert!(ValkeyConn::from_url("x", "h:notaport", Aws).is_err());
        assert_eq!(mask_url("redis://u:secret@h:1/0"), "redis://u:***@h:1/0");
        assert_eq!(mask_url("redis://secret@h"), "redis://***@h");
        assert_eq!(mask_url("rediss://h:6379"), "rediss://h:6379");
        let aws = ValkeyConn::from_url("a", "rediss://app@h", Aws).unwrap();
        assert_eq!(aws.display(), "h:6379 tls");
        let c = ValkeyConn::from_url("x", "redis://u:secret@h:1/4", Manual).unwrap();
        assert_eq!(c.display(), "h:1/4", "never the password");
        assert!(!format!("{c:?}").contains("secret"));
        assert_eq!(ValkeyConn::from_json(&c.to_json()), Some(c));

        // The field checks.
        let ok = ValkeyConn::new("ok", Manual, "h");
        assert!(ok.clone().checked().is_ok());
        for (bad, want) in [
            (ValkeyConn::new("", Manual, "h"), "alias"),
            (ValkeyConn::new("x", Manual, " "), "host"),
            (ValkeyConn::new("x", Manual, "redis://h"), "host"),
            (ValkeyConn::new("x", Manual, "u@h"), "host"),
            (
                ValkeyConn {
                    port: 0,
                    ..ok.clone()
                },
                "port",
            ),
            (
                ValkeyConn {
                    timeout_ms: 99,
                    ..ok.clone()
                },
                "timeout",
            ),
            (
                ValkeyConn {
                    timeout_ms: 120_001,
                    ..ok.clone()
                },
                "timeout",
            ),
        ] {
            let err = bad.checked().unwrap_err();
            assert!(err.contains(want), "{err}");
        }
        // aws: TLS on and no db whatever was given; the password stays
        // (the auth token) unless it is IAM.
        let given = ValkeyConn {
            password: Some("pw".into()),
            tls: false,
            db: Some(3),
            user: Some("  ".into()),
            ..ValkeyConn::new("A", Aws, " cache-1.x ")
        };
        let a = given.clone().checked().unwrap();
        assert_eq!(
            (
                a.name.as_str(),
                a.host.as_str(),
                a.tls,
                a.password.as_deref(),
                a.db,
                a.user
            ),
            ("a", "cache-1.x", true, Some("pw"), None, None)
        );
        let a = ValkeyConn { iam: true, ..given }.checked().unwrap();
        assert!(a.iam && a.password.is_none() && a.tls);
        assert_eq!(a.display(), "cache-1.x:6379 tls iam");
        // manual: never IAM.
        let m = ValkeyConn {
            iam: true,
            ..ValkeyConn::new("m", Manual, "h")
        }
        .checked()
        .unwrap();
        assert!(!m.iam);
    }

    /// v1 rows (`url`) migrate into the fields; the v2 shape round-trips.
    #[test]
    fn v1_rows_migrate_into_fields() {
        let old = json!({"name": "x", "url": "rediss://u:p@h:6380/2", "auth": "url"});
        let c = ValkeyConn::from_json(&old).unwrap();
        assert_eq!(c.auth, ConnAuth::Manual);
        assert_eq!(
            (
                c.host.as_str(),
                c.port,
                c.tls,
                c.user.as_deref(),
                c.password.as_deref(),
                c.db
            ),
            ("h", 6380, true, Some("u"), Some("p"), Some(2))
        );
        assert_eq!(c.timeout_ms, DEFAULT_TIMEOUT_MS);
        let v2 = c.to_json();
        assert_eq!(
            v2,
            json!({"v": 2, "name": "x", "auth": "manual", "host": "h", "port": 6380,
                   "user": "u", "password": "p", "tls": true, "timeout_ms": 5000, "db": 2})
        );
        assert_eq!(ValkeyConn::from_json(&v2), Some(c));

        // A v1 aws row with no user: it could never have minted a token
        // (no user), so it reads as a password connection (none set).
        let old =
            json!({"v": 1, "name": "prod", "url": "cache-1.x.cache.amazonaws.com", "auth": "aws"});
        let a = ValkeyConn::from_json(&old).unwrap();
        assert_eq!(
            (
                a.auth,
                a.host.as_str(),
                a.port,
                a.tls,
                a.user.clone(),
                a.iam
            ),
            (
                ConnAuth::Aws,
                "cache-1.x.cache.amazonaws.com",
                6379,
                true,
                None,
                false
            )
        );
        assert_eq!(ValkeyConn::from_json(&a.to_json()), Some(a.clone()));
        assert!(a.to_json().get("password").is_none() && a.to_json().get("user").is_none());
        assert_eq!(a.to_json()["iam"], false, "aws rows say iam");
        // A v1 aws row with a user and no password: what minted the IAM
        // token before, so `iam = true`; on `redis://`: TLS anyway.
        let old = json!({"name": "p2", "url": "redis://svc@h2:6379", "auth": "aws"});
        let a = ValkeyConn::from_json(&old).unwrap();
        assert!(a.tls && a.user.as_deref() == Some("svc") && a.iam);
        assert_eq!(a.to_json()["iam"], true);
        assert_eq!(ValkeyConn::from_json(&a.to_json()), Some(a.clone()));
        // A v1 aws url with a user and a password: a password connection.
        let old = json!({"name": "p3", "url": "rediss://svc:tok@h3", "auth": "aws"});
        let a = ValkeyConn::from_json(&old).unwrap();
        assert!(!a.iam && a.password.as_deref() == Some("tok"));
        // A v2 aws row without `iam` (written before v3.22): `iam = false`,
        // its password kept; with `iam: true` a stray password is dropped.
        let v2 = json!({"v": 2, "name": "q", "auth": "aws", "host": "h", "port": 6379,
                        "user": "app", "password": "tok", "tls": true, "timeout_ms": 5000});
        let q = ValkeyConn::from_json(&v2).unwrap();
        assert!(!q.iam && q.password.as_deref() == Some("tok"));
        let mut v2 = v2;
        v2["iam"] = true.into();
        let q = ValkeyConn::from_json(&v2).unwrap();
        assert!(q.iam && q.password.is_none());
        // A manual row never reads as IAM, and writes no `iam`.
        let m = json!({"v": 2, "name": "m", "auth": "manual", "host": "h", "iam": true});
        let m = ValkeyConn::from_json(&m).unwrap();
        assert!(!m.iam && m.to_json().get("iam").is_none());
        // Through the store: an old row lists, and a save rewrites it.
        let kv: KvHandle = std::sync::Arc::new(crate::mock::MemStore::default());
        kv.put(
            TABLE,
            b"x",
            json!({"name": "x", "url": "redis://h:1", "auth": "url"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let store = ConnStore::new(kv.clone());
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        store.save(&listed[0]).unwrap();
        let raw: Value = serde_json::from_slice(&kv.get(TABLE, b"x").unwrap().unwrap()).unwrap();
        assert_eq!(raw["v"], 2);
        assert_eq!(raw["host"], "h");
        assert!(raw.get("url").is_none());
        // Not a row at all.
        assert!(ValkeyConn::from_json(&json!({"name": "x"})).is_none());
        assert!(ValkeyConn::from_json(&json!({"name": "x", "url": "http://h"})).is_none());
    }

    /// The right auth path per mode: a `manual` connection is a URL built
    /// from the fields (no IAM, no AWS creds needed); an `aws` one is the
    /// IAM target with the connection's (or the profile's) user and TLS.
    #[test]
    fn apply_picks_the_auth_path_per_mode() {
        let base = env(&[
            ("VALKEY_HOST", "old.host"),
            ("VALKEY_USER", "profile-user"),
            ("VALKEY_CACHE", "oldcache"),
            ("AWS_REGION", "eu-west-1"),
        ]);
        let url =
            ValkeyConn::from_url("u", "redis://me:pw@10.0.0.1:7000/3", ConnAuth::Manual).unwrap();
        let e = url.apply(&base).unwrap();
        let t = crate::valkey::target_from_env(&e).unwrap();
        assert!(t.iam.is_none() && !crate::valkey::needs_creds(&e));
        assert_eq!((t.host.as_str(), t.port, t.db), ("10.0.0.1", 7000, Some(3)));
        assert_eq!(t.password.as_deref(), Some("pw"));
        assert!(!t.tls);
        assert_eq!(e.get("AWS_REGION"), Some("eu-west-1"), "the rest stays");
        assert_eq!(t.timeout, std::time::Duration::from_millis(5000));

        // Manual with TLS, a user and a password that needs encoding,
        // and its own timeout.
        let tls = ValkeyConn {
            user: Some("app user".into()),
            password: Some("p@ss:w/rd%".into()),
            tls: true,
            timeout_ms: 1500,
            port: 6380,
            ..ValkeyConn::new("t", ConnAuth::Manual, "cache.local")
        }
        .checked()
        .unwrap();
        let t = crate::valkey::target_from_env(&tls.apply(&base).unwrap()).unwrap();
        assert!(t.tls && t.iam.is_none());
        assert_eq!((t.host.as_str(), t.port, t.db), ("cache.local", 6380, None));
        assert_eq!(t.user.as_deref(), Some("app user"));
        assert_eq!(t.password.as_deref(), Some("p@ss:w/rd%"));
        assert_eq!(t.timeout, std::time::Duration::from_millis(1500));
        // Manual, plain, nothing typed: no AUTH at all.
        let plain = ValkeyConn::new("p", ConnAuth::Manual, "127.0.0.1")
            .checked()
            .unwrap();
        let t = crate::valkey::target_from_env(&plain.apply(&base).unwrap()).unwrap();
        assert!(!t.tls && t.user.is_none() && t.password.is_none() && t.port == 6379);
        // A password with no user.
        let pw = ValkeyConn {
            password: Some("only".into()),
            ..plain.clone()
        };
        let t = crate::valkey::target_from_env(&pw.apply(&base).unwrap()).unwrap();
        assert!(t.user.is_none() && t.password.as_deref() == Some("only"));

        let iam = |c: ValkeyConn| ValkeyConn { iam: true, ..c };
        let aws = iam(ValkeyConn::from_url(
            "a",
            "cache-1.abc.use1.cache.amazonaws.com:6380",
            ConnAuth::Aws,
        )
        .unwrap());
        let e = aws.apply(&base).unwrap();
        let t = crate::valkey::target_from_env(&e).unwrap();
        assert!(crate::valkey::needs_creds(&e));
        assert_eq!(
            t.iam,
            Some(("cache-1".to_string(), false)),
            "the host's cache, not the old one"
        );
        assert_eq!(t.user.as_deref(), Some("profile-user"));
        assert!(t.tls && t.port == 6380 && t.password.is_none());

        let aws = iam(ValkeyConn::from_url("a", "redis://svc@h2:6379", ConnAuth::Aws).unwrap());
        let t = crate::valkey::target_from_env(&aws.apply(&base).unwrap()).unwrap();
        assert_eq!(t.user.as_deref(), Some("svc"));
        assert!(t.tls, "aws: TLS always on");

        // IAM with no user anywhere: said so.
        let err = aws.apply(&env(&[])).map(|_| ());
        assert!(err.is_ok(), "the connection's user is enough");
        let bare = iam(ValkeyConn::from_url("b", "h3:6379", ConnAuth::Aws).unwrap());
        let err = bare.apply(&env(&[])).unwrap_err();
        assert!(err.contains("needs a user"), "{err}");
    }

    /// `aws` without IAM (the default): a plain `AUTH` over TLS with the
    /// typed password (the ElastiCache auth token), the user optional, no
    /// AWS credentials needed - and nothing typed connects with no AUTH.
    #[test]
    fn aws_without_iam_authenticates_with_the_password() {
        let base = env(&[
            ("VALKEY_HOST", "old.host"),
            ("VALKEY_USER", "profile-user"),
            ("AWS_REGION", "eu-west-1"),
        ]);
        let target = |c: &ValkeyConn| {
            let e = c.apply(&base).unwrap();
            assert!(!crate::valkey::needs_creds(&e), "no AWS credentials");
            crate::valkey::target_from_env(&e).unwrap()
        };
        let host = "cache-1.abc.use1.cache.amazonaws.com";
        // A password, no user: `AUTH <password>`.
        let pw = ValkeyConn {
            password: Some("tok:en/1".into()),
            ..ValkeyConn::new("p", ConnAuth::Aws, host)
        }
        .checked()
        .unwrap();
        let t = target(&pw);
        assert!(t.iam.is_none() && t.tls, "TLS forced, no IAM");
        assert_eq!(
            (
                t.host.as_str(),
                t.port,
                t.user.as_deref(),
                t.password.as_deref()
            ),
            (host, 6379, None, Some("tok:en/1")),
            "not the profile's VALKEY_USER"
        );
        // A user and a password: `AUTH <user> <password>`.
        let up = ValkeyConn {
            user: Some("app".into()),
            ..pw.clone()
        };
        let t = target(&up);
        assert_eq!(
            (t.user.as_deref(), t.password.as_deref()),
            (Some("app"), Some("tok:en/1"))
        );
        // A user and no password: no AUTH (it needs a password), and the
        // user is not taken for one.
        let u = ValkeyConn {
            user: Some("app".into()),
            ..ValkeyConn::new("u", ConnAuth::Aws, host)
        }
        .checked()
        .unwrap();
        let t = target(&u);
        assert_eq!(
            (t.user.as_deref(), t.password.as_deref()),
            (Some("app"), None)
        );
        // Nothing typed: TLS, no AUTH at all.
        let none = ValkeyConn::new("n", ConnAuth::Aws, host).checked().unwrap();
        let t = target(&none);
        assert!(t.tls && t.user.is_none() && t.password.is_none() && t.iam.is_none());
        // Even a hand-built one with TLS off connects over TLS.
        let off = ValkeyConn {
            tls: false,
            ..none.clone()
        };
        assert!(target(&off).tls);
        // The same row with `iam` on: the IAM target, the password gone.
        let iam = ValkeyConn {
            iam: true,
            ..up.clone()
        }
        .checked()
        .unwrap();
        let e = iam.apply(&base).unwrap();
        let t = crate::valkey::target_from_env(&e).unwrap();
        assert!(crate::valkey::needs_creds(&e));
        assert_eq!(t.iam, Some(("cache-1".to_string(), false)));
        assert!(t.password.is_none() && t.user.as_deref() == Some("app"));
    }

    #[test]
    fn the_profile_entry_comes_first() {
        let stored = [ValkeyConn::from_url("z", "redis://h:1", ConnAuth::Manual).unwrap()];
        let e = entries(&env(&[("VALKEY_URL", "redis://u:pw@h:1")]), &stored);
        assert_eq!(e.len(), 2);
        assert!(e[0].implicit && e[0].name == "profile" && e[0].auth == ConnAuth::Manual);
        assert!(!e[0].shown.contains("pw"), "{}", e[0].shown);
        let e = entries(&env(&[("VALKEY_HOST", "h"), ("VALKEY_USER", "u")]), &stored);
        assert_eq!(
            (e[0].auth, e[0].shown.as_str()),
            (ConnAuth::Aws, "VALKEY_HOST h")
        );
        assert_eq!(entries(&env(&[]), &stored).len(), 1, "no profile entry");
        assert_eq!(
            entries(&env(&[("VALKEY_URL", ""), ("VALKEY_HOST", " ")]), &stored).len(),
            1,
            "an empty legacy key is no profile entry"
        );
        assert!(resolve(&env(&[]), &stored, "nope").is_none());
        assert!(resolve(&env(&[]), &stored, "z").unwrap().is_ok());
    }

    /// No section picked: the URL decides.
    #[test]
    fn the_section_is_inferred_from_the_url() {
        use ConnAuth::*;
        for (url, want) in [
            ("cache-1.x.cache.amazonaws.com:6379", Aws),
            ("rediss://app@cache-1.x:6380", Aws),
            ("redis://u:pw@127.0.0.1:7000", Manual),
            ("redis://127.0.0.1:6379/2", Manual),
        ] {
            assert_eq!(ConnAuth::infer(url), want, "{url}");
        }
        assert_eq!(ConnAuth::parse("Manual"), Some(Manual));
        assert_eq!(ConnAuth::parse("url"), Some(Manual), "the v1 name");
        assert_eq!((Aws.section(), Manual.section()), ("aws", "manual"));
    }

    /// `cache`: an `aws` + `iam` connection's cache name is applied as
    /// `VALKEY_CACHE` and is what the IAM token is signed for (not the
    /// endpoint's first label); a row without it - every row before the
    /// field - falls back to the first label; it is dropped elsewhere.
    #[test]
    fn the_cache_name_reaches_the_iam_token() {
        use crate::auth::sigv4::{self, AmzTime, Key};
        let host = "master.prod-cache-abc123.xyzabc.use1.cache.amazonaws.com";
        let base = env(&[
            ("AWS_REGION", "us-east-1"),
            ("VALKEY_CACHE", "from-profile"),
        ]);
        let c = ValkeyConn {
            iam: true,
            user: Some("app".into()),
            cache: Some(" prod-cache ".into()),
            ..ValkeyConn::new("prod", ConnAuth::Aws, host)
        }
        .checked()
        .unwrap();
        assert_eq!(c.cache.as_deref(), Some("prod-cache"));
        assert_eq!(c.display(), format!("{host}:6379 tls iam cache prod-cache"));
        let row = c.to_json();
        assert_eq!(row["cache"], "prod-cache");
        assert_eq!(ValkeyConn::from_json(&row), Some(c.clone()));
        let e = c.apply(&base).unwrap();
        assert_eq!(e.get("VALKEY_CACHE"), Some("prod-cache"));
        let t = crate::valkey::target_from_env(&e).unwrap();
        let (cache, serverless) = t.iam.clone().unwrap();
        assert_eq!((cache.as_str(), serverless), ("prod-cache", false));
        let key = Key {
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            session_token: None,
        };
        let at = AmzTime::parse("20150830T123600Z").unwrap();
        let tok = sigv4::elasticache_token(key, "us-east-1", &cache, "app", false, &at);
        assert!(
            tok.starts_with("prod-cache/?Action=connect&User=app&X-Amz-Algorithm="),
            "{tok}"
        );
        let by_label = sigv4::elasticache_token(key, "us-east-1", "master", "app", false, &at);
        assert_ne!(
            tok.rsplit("X-Amz-Signature=").next(),
            by_label.rsplit("X-Amz-Signature=").next(),
            "the cache name is what is signed"
        );

        // An old row (no `cache`): the endpoint's first label, the
        // profile's VALKEY_CACHE dropped as before.
        let old = json!({"v": 2, "name": "prod", "auth": "aws", "host": host, "port": 6379,
            "tls": true, "iam": true, "user": "app", "timeout_ms": 5000});
        let o = ValkeyConn::from_json(&old).unwrap();
        assert_eq!(o.cache, None);
        assert!(o.to_json().get("cache").is_none());
        let t = crate::valkey::target_from_env(&o.apply(&base).unwrap()).unwrap();
        assert_eq!(t.iam, Some(("master".to_string(), false)));

        // Only aws + iam keeps it; a bad name is refused.
        let no_iam = ValkeyConn {
            iam: false,
            ..c.clone()
        }
        .checked()
        .unwrap();
        assert_eq!(no_iam.cache, None);
        let manual = ValkeyConn {
            cache: Some("x".into()),
            ..ValkeyConn::new("m", ConnAuth::Manual, "h")
        }
        .checked()
        .unwrap();
        assert_eq!(manual.cache, None);
        for bad in ["a b", "x:6379", "rediss://x", "h/x"] {
            let e = ValkeyConn {
                cache: Some(bad.into()),
                ..c.clone()
            }
            .checked()
            .unwrap_err();
            assert!(e.starts_with("cache name:"), "{bad}: {e}");
        }
        let blank = ValkeyConn {
            cache: Some("  ".into()),
            ..c.clone()
        }
        .checked()
        .unwrap();
        assert_eq!(blank.cache, None);
    }

    /// Plan test 4: `serverless` on an `aws` + `iam` connection - the
    /// JSON round trip (absent = false), `VALKEY_SERVERLESS=true` applied,
    /// the IAM token signed with `ResourceType=ServerlessCache`; without
    /// the flag the profile's `VALKEY_SERVERLESS` still counts; a non-IAM
    /// row drops it.
    #[test]
    fn serverless_signs_a_serverless_token() {
        use crate::auth::sigv4::{self, AmzTime, Key};
        let host = "my-cache-x1y2z3.serverless.use1.cache.amazonaws.com";
        let base = env(&[("AWS_REGION", "us-east-1")]);
        let c = ValkeyConn {
            iam: true,
            serverless: true,
            user: Some("app".into()),
            ..ValkeyConn::new("sls", ConnAuth::Aws, host)
        }
        .checked()
        .unwrap();
        assert_eq!(c.display(), format!("{host}:6379 tls iam serverless"));
        let row = c.to_json();
        assert_eq!(row["serverless"], true);
        assert_eq!(ValkeyConn::from_json(&row), Some(c.clone()));
        let mut old = row.clone();
        old.as_object_mut().unwrap().remove("serverless");
        assert!(
            !ValkeyConn::from_json(&old).unwrap().serverless,
            "absent = false"
        );
        let e = c.apply(&base).unwrap();
        assert_eq!(e.get("VALKEY_SERVERLESS"), Some("true"));
        let t = crate::valkey::target_from_env(&e).unwrap();
        let (cache, serverless) = t.iam.clone().unwrap();
        assert_eq!((cache.as_str(), serverless), ("my-cache-x1y2z3", true));
        let key = Key {
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            session_token: None,
        };
        let at = AmzTime::parse("20150830T123600Z").unwrap();
        let tok = sigv4::elasticache_token(key, "us-east-1", &cache, "app", serverless, &at);
        assert!(tok.contains("ResourceType=ServerlessCache"), "{tok}");
        // The profile key is the fallback for a connection without it.
        let plain = ValkeyConn {
            serverless: false,
            ..c.clone()
        };
        assert!(plain.to_json().get("serverless").is_none());
        let legacy = env(&[("AWS_REGION", "us-east-1"), ("VALKEY_SERVERLESS", "true")]);
        let t = crate::valkey::target_from_env(&plain.apply(&legacy).unwrap()).unwrap();
        assert!(t.iam.unwrap().1, "the profile's VALKEY_SERVERLESS");
        let t = crate::valkey::target_from_env(&plain.apply(&base).unwrap()).unwrap();
        assert!(!t.iam.unwrap().1);
        // Not IAM: no serverless.
        let pw = ValkeyConn {
            iam: false,
            password: Some("tok".into()),
            ..c.clone()
        }
        .checked()
        .unwrap();
        assert!(!pw.serverless && pw.to_json().get("serverless").is_none());
    }
}
