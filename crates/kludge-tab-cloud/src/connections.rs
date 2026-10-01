//! Valkey connections managed in the app: the `cloud/valkey` table, one
//! row per connection (key = the name):
//!
//! ```text
//! { "v": 1, "name": "cache-prod", "url": "rediss://app@cache.x.amazonaws.com:6379", "auth": "aws" }
//! ```
//!
//! - **`auth: "url"`** - the URL says it all: `redis://` / `rediss://`,
//!   `user:password@`, `/db` (what `VALKEY_URL` takes).
//! - **`auth: "aws"`** - ElastiCache IAM auth: `url` is `host:port`,
//!   `rediss://host:port` or `redis://host:port` (TLS unless `redis://`),
//!   optionally `user@` first; the `AUTH` token is presigned from the
//!   profile's cloud credentials exactly as for `VALKEY_HOST`. The user
//!   is the URL's, else the profile's `VALKEY_USER`; the cache name is the
//!   host's first label; `VALKEY_SERVERLESS` comes from the profile.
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

/// How a connection authenticates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnAuth {
    /// Credentials (if any) are in the URL.
    Url,
    /// ElastiCache IAM: the token is signed with the profile's AWS creds.
    Aws,
}

impl ConnAuth {
    /// `url` / `aws`.
    pub fn as_str(self) -> &'static str {
        match self {
            ConnAuth::Url => "url",
            ConnAuth::Aws => "aws",
        }
    }

    /// Parse `url` / `manual` / `aws` (any case).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "url" | "manual" => Some(ConnAuth::Url),
            "aws" | "iam" => Some(ConnAuth::Aws),
            _ => None,
        }
    }

    /// The Valkey view's section: `aws` / `manual`.
    pub fn section(self) -> &'static str {
        match self {
            ConnAuth::Url => "manual",
            ConnAuth::Aws => "aws",
        }
    }

    /// The sections in the order the Valkey view lists them.
    pub const SECTIONS: [ConnAuth; 2] = [ConnAuth::Aws, ConnAuth::Url];

    /// The section a URL implies when none was picked: `user:password@`
    /// in it, or a `redis[s]://` URL with no user, is `manual`; a bare
    /// `host[:port]` or `rediss://user@host` (the IAM user) is `aws`.
    pub fn infer(url: &str) -> Self {
        let url = url.trim();
        let Some((_, rest)) = url.split_once("://") else {
            return ConnAuth::Aws;
        };
        match rest.rsplit_once('@') {
            Some((auth, _)) if auth.contains(':') => ConnAuth::Url,
            Some(_) => ConnAuth::Aws,
            None => ConnAuth::Url,
        }
    }
}

/// One stored connection. `Debug` masks the URL's password.
#[derive(Clone, PartialEq, Eq)]
pub struct ValkeyConn {
    pub name: String,
    pub url: String,
    pub auth: ConnAuth,
}

impl fmt::Debug for ValkeyConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValkeyConn")
            .field("name", &self.name)
            .field("url", &self.display_url())
            .field("auth", &self.auth)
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

/// Does `url` carry a password (`user:pass@` or a bare `secret@`)?
pub fn url_has_password(url: &str) -> bool {
    mask_url(url) != url
}

impl ValkeyConn {
    /// The URL as shown: the password masked (an `aws` URL has none: its
    /// `user@` is the IAM user).
    pub fn display_url(&self) -> String {
        match self.auth {
            ConnAuth::Url => mask_url(&self.url),
            ConnAuth::Aws => self.url.clone(),
        }
    }

    /// A valid connection, or why not: a profile-style name (stored
    /// lowercase, not [`PROFILE_CONN`]), a URL the mode can parse.
    pub fn checked(name: &str, url: &str, auth: ConnAuth) -> Result<Self, String> {
        let name = name.trim().to_ascii_lowercase();
        if !is_valid_profile_name(&name) {
            return Err(format!(
                "bad connection name `{name}` (letters, digits, - _ . only)"
            ));
        }
        if name == PROFILE_CONN {
            return Err(
                "`profile` is the profile's own VALKEY_* connection: pick another name".into(),
            );
        }
        let c = Self {
            name,
            url: url.trim().to_string(),
            auth,
        };
        if c.url.is_empty() {
            return Err("a connection needs a url".into());
        }
        match auth {
            ConnAuth::Url => crate::valkey::parse_url(&c.url).map(|_| ()),
            ConnAuth::Aws => aws_parts(&c.url).map(|_| ()),
        }?;
        Ok(c)
    }

    /// `env` with this connection in place of the profile's `VALKEY_*`
    /// keys (see the module doc), or why it can't connect.
    pub fn apply(&self, env: &CloudEnv) -> Result<CloudEnv, String> {
        match self.auth {
            ConnAuth::Url => {
                crate::valkey::parse_url(&self.url)?;
                Ok(env.with_overrides(VALKEY_KEYS, vec![("VALKEY_URL".into(), self.url.clone())]))
            }
            ConnAuth::Aws => {
                let p = aws_parts(&self.url)?;
                let mut add = vec![
                    ("VALKEY_HOST".into(), p.host),
                    ("VALKEY_PORT".into(), p.port.to_string()),
                    ("VALKEY_TLS".into(), p.tls.to_string()),
                ];
                let mut keep_user = true;
                if let Some(u) = p.user {
                    add.push(("VALKEY_USER".into(), u));
                    keep_user = false;
                } else if env.get("VALKEY_USER").is_none() {
                    return Err(format!(
                        "connection `{}`: aws auth needs a user - rediss://user@host:port, or VALKEY_USER in the profile",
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

    /// The row's JSON.
    pub fn to_json(&self) -> Value {
        json!({ "v": 1, "name": self.name, "url": self.url, "auth": self.auth.as_str() })
    }

    /// Parse a row (`None` when it is not one).
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            name: v.get("name")?.as_str()?.to_string(),
            url: v.get("url")?.as_str()?.to_string(),
            auth: ConnAuth::parse(v.get("auth").and_then(Value::as_str).unwrap_or("url"))?,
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
];

struct AwsParts {
    host: String,
    port: u16,
    tls: bool,
    user: Option<String>,
}

/// `[rediss://|redis://][user@]host[:port]` for an `aws` connection.
fn aws_parts(url: &str) -> Result<AwsParts, String> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("rediss://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("redis://") {
        (false, r)
    } else if url.contains("://") {
        return Err("aws connection: want host:port or rediss://host:port".into());
    } else {
        (true, url)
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
        None => (hostport, 6379),
    };
    if host.is_empty() || host.contains('/') {
        return Err("aws connection: no host".into());
    }
    Ok(AwsParts {
        host: host.to_string(),
        port,
        tls,
        user,
    })
}

/// What the Valkey view's left pane lists: the profile's own connection
/// (legacy: only when it sets `VALKEY_URL` or `VALKEY_HOST`), then the
/// stored ones. The view groups them by `auth` into `[aws]` / `[manual]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnEntry {
    pub name: String,
    /// The section: `Aws` = `[aws]`, `Url` = `[manual]`.
    pub auth: ConnAuth,
    /// What is shown: the masked URL, or `VALKEY_URL` / `VALKEY_HOST`.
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
            auth: ConnAuth::Url,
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
        shown: c.display_url(),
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
        let a =
            ValkeyConn::checked("Local", "redis://u:pw@127.0.0.1:7000/2", ConnAuth::Url).unwrap();
        assert_eq!(a.name, "local", "names are lowercase");
        let b = ValkeyConn::checked("prod", "rediss://app@cache.x:6380", ConnAuth::Aws).unwrap();
        let g = generation();
        store.save(&b).unwrap();
        store.save(&a).unwrap();
        assert!(generation() >= g + 2);
        assert_eq!(store.list().unwrap(), [a.clone(), b.clone()], "by name");
        assert_eq!(store.get("LOCAL").unwrap(), Some(a.clone()));
        let edited = ValkeyConn::checked("local2", "redis://h:1", ConnAuth::Url).unwrap();
        store.replace("local", &edited).unwrap();
        assert_eq!(store.list().unwrap(), [edited, b.clone()]);
        assert!(store.remove("local2").unwrap());
        assert!(!store.remove("local2").unwrap());
        assert_eq!(store.list().unwrap(), [b]);
    }

    #[test]
    fn checks_and_masking() {
        assert!(ValkeyConn::checked("profile", "redis://h", ConnAuth::Url).is_err());
        assert!(ValkeyConn::checked("a b", "redis://h", ConnAuth::Url).is_err());
        assert!(ValkeyConn::checked("x", "", ConnAuth::Url).is_err());
        assert!(ValkeyConn::checked("x", "http://h", ConnAuth::Url).is_err());
        assert!(ValkeyConn::checked("x", "http://h", ConnAuth::Aws).is_err());
        assert!(ValkeyConn::checked("x", "rediss://u:pw@h:1", ConnAuth::Aws).is_err());
        assert!(ValkeyConn::checked("x", "h:notaport", ConnAuth::Aws).is_err());
        assert_eq!(mask_url("redis://u:secret@h:1/0"), "redis://u:***@h:1/0");
        assert_eq!(mask_url("redis://secret@h"), "redis://***@h");
        assert_eq!(mask_url("rediss://h:6379"), "rediss://h:6379");
        assert!(url_has_password("redis://u:p@h") && !url_has_password("rediss://h:1"));
        let aws = ValkeyConn::checked("a", "rediss://app@h", ConnAuth::Aws).unwrap();
        assert_eq!(
            aws.display_url(),
            "rediss://app@h",
            "an aws url's user@ is no password"
        );
        let c = ValkeyConn::checked("x", "redis://u:secret@h:1", ConnAuth::Url).unwrap();
        assert!(!format!("{c:?}").contains("secret"));
        assert_eq!(ValkeyConn::from_json(&c.to_json()), Some(c));
    }

    /// The right auth path per mode: a `url` connection is the URL alone
    /// (no IAM, no AWS creds needed); an `aws` one is the IAM target with
    /// the URL's (or the profile's) user and TLS.
    #[test]
    fn apply_picks_the_auth_path_per_mode() {
        let base = env(&[
            ("VALKEY_HOST", "old.host"),
            ("VALKEY_USER", "profile-user"),
            ("VALKEY_CACHE", "oldcache"),
            ("AWS_REGION", "eu-west-1"),
        ]);
        let url = ValkeyConn::checked("u", "redis://me:pw@10.0.0.1:7000/3", ConnAuth::Url).unwrap();
        let e = url.apply(&base).unwrap();
        let t = crate::valkey::target_from_env(&e).unwrap();
        assert!(t.iam.is_none() && !crate::valkey::needs_creds(&e));
        assert_eq!((t.host.as_str(), t.port, t.db), ("10.0.0.1", 7000, Some(3)));
        assert_eq!(t.password.as_deref(), Some("pw"));
        assert_eq!(e.get("AWS_REGION"), Some("eu-west-1"), "the rest stays");

        let aws = ValkeyConn::checked(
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

        let aws = ValkeyConn::checked("a", "redis://svc@h2:6379", ConnAuth::Aws).unwrap();
        let t = crate::valkey::target_from_env(&aws.apply(&base).unwrap()).unwrap();
        assert_eq!(t.user.as_deref(), Some("svc"));
        assert!(!t.tls, "redis:// turns TLS off");

        // No user anywhere: said so.
        let err = aws.apply(&env(&[])).map(|_| ());
        assert!(err.is_ok(), "the URL's user is enough");
        let bare = ValkeyConn::checked("b", "h3:6379", ConnAuth::Aws).unwrap();
        let err = bare.apply(&env(&[])).unwrap_err();
        assert!(err.contains("needs a user"), "{err}");
    }

    #[test]
    fn the_profile_entry_comes_first() {
        let stored = [ValkeyConn::checked("z", "redis://h:1", ConnAuth::Url).unwrap()];
        let e = entries(&env(&[("VALKEY_URL", "redis://u:pw@h:1")]), &stored);
        assert_eq!(e.len(), 2);
        assert!(e[0].implicit && e[0].name == "profile" && e[0].auth == ConnAuth::Url);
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
            ("redis://u:pw@127.0.0.1:7000", Url),
            ("redis://127.0.0.1:6379/2", Url),
        ] {
            assert_eq!(ConnAuth::infer(url), want, "{url}");
        }
        assert_eq!(ConnAuth::parse("Manual"), Some(Url));
        assert_eq!((Aws.section(), Url.section()), ("aws", "manual"));
    }
}
