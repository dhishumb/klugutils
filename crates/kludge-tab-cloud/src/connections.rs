//! Valkey connections managed in the app: the `cloud/valkey` table, one
//! row per connection (key = the name), entered field by field like the
//! Redis VS Code extension does:
//!
//! ```text
//! { "v": 2, "name": "cache-prod", "auth": "aws", "host": "cache.x.amazonaws.com",
//!   "port": 6379, "user": "app", "tls": true, "timeout_ms": 5000 }
//! { "v": 2, "name": "local", "auth": "manual", "host": "127.0.0.1", "port": 6379,
//!   "user": "u", "password": "pw", "tls": false, "timeout_ms": 5000, "db": 2 }
//! ```
//!
//! (`user`, `password` and `db` are left out when unset.)
//!
//! - **`auth: "manual"`** - user / password typed (both optional), TLS
//!   as the toggle says, `db` a `SELECT` after `AUTH`.
//! - **`auth: "aws"`** - ElastiCache IAM auth: no password (the `AUTH`
//!   token is presigned from the profile's cloud credentials exactly as
//!   for `VALKEY_HOST`), TLS always on. The user is the connection's,
//!   else the profile's `VALKEY_USER`; the cache name is the host's
//!   first label; `VALKEY_SERVERLESS` comes from the profile.
//!
//! **Migration:** a v1 row (`{name, url, auth: "url" | "aws"}`) is read
//! by parsing its URL into the fields ([`ValkeyConn::from_url`]); the
//! next save writes the v2 shape. `auth: "url"` reads as `manual`.
//!
//! A connection is applied as an override of the profile's `VALKEY_*`
//! keys ([`ValkeyConn::apply`]), so the client, `needs_creds` and the
//! checks see one `CloudEnv` and nothing downstream changed. The
//! profile's own `VALKEY_URL` / `VALKEY_HOST` (+ `VALKEY_PORT`,
//! `VALKEY_USER`) is the implicit connection named [`PROFILE_CONN`].
//!
//! Every method of [`ConnStore`] is sync (the Lance backend `block_on`s):
//! call it from a std thread, never inside an async task.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use kludge_storage::{CLOUD_VALKEY_TABLE, KvHandle, is_valid_profile_name};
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
    /// ElastiCache IAM: the token is signed with the profile's AWS creds.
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
    /// `aws`: the IAM user (else the profile's `VALKEY_USER`).
    pub user: Option<String>,
    /// `manual` only.
    pub password: Option<String>,
    /// `aws`: always true.
    pub tls: bool,
    /// Connect and read timeout.
    pub timeout_ms: u32,
    /// `SELECT` after `AUTH` (`manual`; from a v1 URL's `/db` or `--db`).
    pub db: Option<u32>,
}

impl fmt::Debug for ValkeyConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValkeyConn")
            .field("name", &self.name)
            .field("auth", &self.auth)
            .field("at", &self.display())
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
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
    /// password, TLS for `aws` only, 5000 ms); check it with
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
            timeout_ms: DEFAULT_TIMEOUT_MS,
            db: None,
        }
    }

    /// The fields a URL gives (the CLI's and the v1 rows'): `manual` =
    /// `redis[s]://[user[:password]@]host[:port][/db]`; `aws` =
    /// `[rediss://|redis://][user@]host[:port]` (no password; TLS
    /// regardless of the scheme). Checked.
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
            }
        }
        c.checked()
    }

    /// Where it points (the list row), never a secret:
    /// `host:port[/db][ tls]`.
    pub fn display(&self) -> String {
        let mut s = format!("{}:{}", self.host, self.port);
        if let Some(db) = self.db {
            s.push_str(&format!("/{db}"));
        }
        if self.tls {
            s.push_str(" tls");
        }
        s
    }

    /// `self`, valid, or why not: a profile-style alias (stored
    /// lowercase, not [`PROFILE_CONN`]), a host (no scheme, path or
    /// `@`), a port 1..=65535, a timeout in [`TIMEOUT_RANGE`]. An `aws`
    /// one loses any password and keeps TLS on; empty user / password
    /// are none.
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
        if self.auth == ConnAuth::Aws {
            self.password = None;
            self.tls = true;
            self.db = None;
        }
        Ok(self)
    }

    /// The `redis[s]://` URL of a `manual` connection (user and password
    /// percent-encoded; it holds the password - never shown).
    fn url(&self) -> String {
        let scheme = if self.tls { "rediss" } else { "redis" };
        let auth = match (&self.user, &self.password) {
            (Some(u), Some(p)) => format!("{}:{}@", percent_encode(u), percent_encode(p)),
            (None, Some(p)) => format!(":{}@", percent_encode(p)),
            (Some(u), None) => format!("{}@", percent_encode(u)),
            (None, None) => String::new(),
        };
        let db = self.db.map(|d| format!("/{d}")).unwrap_or_default();
        format!("{scheme}://{auth}{}:{}{db}", self.host, self.port)
    }

    /// `env` with this connection in place of the profile's `VALKEY_*`
    /// keys (see the module doc), or why it can't connect. `manual` ->
    /// `VALKEY_URL` built from the fields; `aws` -> `VALKEY_HOST` /
    /// `VALKEY_PORT` / `VALKEY_TLS=true` (+ `VALKEY_USER`). Both set
    /// `VALKEY_TIMEOUT_MS`.
    pub fn apply(&self, env: &CloudEnv) -> Result<CloudEnv, String> {
        let timeout = ("VALKEY_TIMEOUT_MS".to_string(), self.timeout_ms.to_string());
        match self.auth {
            ConnAuth::Manual => Ok(env.with_overrides(
                VALKEY_KEYS,
                vec![("VALKEY_URL".into(), self.url()), timeout],
            )),
            ConnAuth::Aws => {
                let mut add = vec![
                    ("VALKEY_HOST".into(), self.host.clone()),
                    ("VALKEY_PORT".into(), self.port.to_string()),
                    ("VALKEY_TLS".into(), "true".into()),
                    timeout,
                ];
                let mut keep_user = true;
                if let Some(u) = &self.user {
                    add.push(("VALKEY_USER".into(), u.clone()));
                    keep_user = false;
                } else if env.get("VALKEY_USER").is_none() {
                    return Err(format!(
                        "connection `{}`: aws auth needs a user - set it on the connection (e), or VALKEY_USER in the profile",
                        self.name
                    ));
                }
                let drop: Vec<&str> = VALKEY_KEYS
                    .iter()
                    .copied()
                    .filter(|k| !(*k == "VALKEY_SERVERLESS" || keep_user && *k == "VALKEY_USER"))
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
        v
    }

    /// Parse a row (`None` when it is not one). A v1 row (`url`, no
    /// `host`) is migrated by parsing its URL.
    pub fn from_json(v: &Value) -> Option<Self> {
        let name = v.get("name")?.as_str()?;
        let auth = ConnAuth::parse(v.get("auth").and_then(Value::as_str).unwrap_or("manual"))?;
        let Some(host) = v.get("host").and_then(Value::as_str) else {
            let url = v.get("url")?.as_str()?;
            return Self::from_url(name, url, auth).ok();
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        Some(Self {
            name: name.to_string(),
            auth,
            host: host.to_string(),
            port: n("port")
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(DEFAULT_PORT),
            user: s("user"),
            password: if auth == ConnAuth::Aws {
                None
            } else {
                s("password")
            },
            tls: auth == ConnAuth::Aws || v.get("tls").and_then(Value::as_bool).unwrap_or(false),
            timeout_ms: n("timeout_ms")
                .and_then(|t| u32::try_from(t).ok())
                .unwrap_or(DEFAULT_TIMEOUT_MS),
            db: n("db").and_then(|d| u32::try_from(d).ok()),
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
}

/// `[rediss://|redis://][user@]host[:port]` for an `aws` connection.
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
    let (user, hostport) = match rest.rsplit_once('@') {
        Some((u, _)) if u.contains(':') => {
            return Err(format!(
                "aws connection: no password in the url (the token is signed): {}",
                mask_url(url)
            ));
        }
        Some((u, h)) => ((!u.is_empty()).then(|| u.to_string()), h),
        None => (None, rest),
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

    #[test]
    fn crud_round_trip() {
        let store = ConnStore::new(Arc::new(MemStore::default()));
        assert!(store.list().unwrap().is_empty());
        let a = ValkeyConn::from_url("Local", "redis://u:pw@127.0.0.1:7000/2", ConnAuth::Manual)
            .unwrap();
        assert_eq!(a.name, "local", "names are lowercase");
        let b = ValkeyConn::from_url("prod", "rediss://app@cache.x:6380", ConnAuth::Aws).unwrap();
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
        assert!(ValkeyConn::from_url("x", "rediss://u:pw@h:1", Aws).is_err());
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
        // aws: no password, TLS on, whatever was given.
        let a = ValkeyConn {
            password: Some("pw".into()),
            tls: false,
            db: Some(3),
            user: Some("  ".into()),
            ..ValkeyConn::new("A", Aws, " cache-1.x ")
        }
        .checked()
        .unwrap();
        assert_eq!(
            (
                a.name.as_str(),
                a.host.as_str(),
                a.tls,
                a.password,
                a.db,
                a.user
            ),
            ("a", "cache-1.x", true, None, None, None)
        );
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

        let old =
            json!({"v": 1, "name": "prod", "url": "cache-1.x.cache.amazonaws.com", "auth": "aws"});
        let a = ValkeyConn::from_json(&old).unwrap();
        assert_eq!(
            (a.auth, a.host.as_str(), a.port, a.tls, a.user.clone()),
            (
                ConnAuth::Aws,
                "cache-1.x.cache.amazonaws.com",
                6379,
                true,
                None
            )
        );
        assert_eq!(ValkeyConn::from_json(&a.to_json()), Some(a.clone()));
        assert!(a.to_json().get("password").is_none() && a.to_json().get("user").is_none());
        // A v1 aws row on `redis://`: TLS anyway (IAM needs it).
        let old = json!({"name": "p2", "url": "redis://svc@h2:6379", "auth": "aws"});
        let a = ValkeyConn::from_json(&old).unwrap();
        assert!(a.tls && a.user.as_deref() == Some("svc"));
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

        let aws = ValkeyConn::from_url(
            "a",
            "cache-1.abc.use1.cache.amazonaws.com:6380",
            ConnAuth::Aws,
        )
        .unwrap();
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

        let aws = ValkeyConn::from_url("a", "redis://svc@h2:6379", ConnAuth::Aws).unwrap();
        let t = crate::valkey::target_from_env(&aws.apply(&base).unwrap()).unwrap();
        assert_eq!(t.user.as_deref(), Some("svc"));
        assert!(t.tls, "aws: TLS always on");

        // No user anywhere: said so.
        let err = aws.apply(&env(&[])).map(|_| ());
        assert!(err.is_ok(), "the connection's user is enough");
        let bare = ValkeyConn::from_url("b", "h3:6379", ConnAuth::Aws).unwrap();
        let err = bare.apply(&env(&[])).unwrap_err();
        assert!(err.contains("needs a user"), "{err}");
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
}
