//! Credentials: where they come from ([`CredentialSource`]), how long
//! they last ([`Creds::expires_at`]) and the per-session cache that
//! refreshes them before use ([`CredCache`]).
//!
//! The active profile's **env** part supplies the inputs (its `http`
//! part is the fallback for a key the env part lacks): `AWS_REGION`,
//! then either static keys (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
//! `AWS_SESSION_TOKEN`) -> [`StaticKeys`], or a login command
//! (`CLOUD_LOGIN_CMD`, the AWS credential-process contract, filled from
//! `CLOUD_USER` / `CLOUD_PASSWORD` / `CLOUD_ROLE` / `CLOUD_ACCOUNT`) ->
//! [`AccountLogin`] over [`CommandExchange`]. Credentials live in memory
//! only: never in the store, never on screen (`Debug` is redacted).

pub mod account_login;
pub mod command;
pub mod sigv4;
pub mod static_keys;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub use account_login::{AccountLogin, TokenExchange};
pub use command::CommandExchange;
pub use static_keys::StaticKeys;

/// A boxed, sendable future: what the client and source traits return
/// (they are used as `dyn`, so no `async fn` in the trait).
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The keys this tab reads from a profile, for "not configured" screens
/// and the docs.
pub const PROFILE_KEYS: &[&str] = &[
    "AWS_REGION",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "CLOUD_LOGIN_CMD",
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
    "CLOUD_TOKEN_TTL_MIN",
    "VALKEY_URL",
    "VALKEY_HOST",
    "VALKEY_PORT",
    "VALKEY_USER",
    "VALKEY_CACHE",
    "VALKEY_SERVERLESS",
    "VALKEY_TLS",
    "S3_ENDPOINT",
    "DYNAMODB_ENDPOINT",
];

/// The profile's variables as this tab sees them: the `env` part, then
/// the `http` part for keys the env part doesn't set.
#[derive(Clone, Default)]
pub struct CloudEnv {
    pub profile: String,
    env: Vec<(String, String)>,
    http: Vec<(String, String)>,
}

impl fmt::Debug for CloudEnv {
    // Values can be secrets: name the keys only.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self
            .env
            .iter()
            .chain(&self.http)
            .map(|(k, _)| k.as_str())
            .collect();
        f.debug_struct("CloudEnv")
            .field("profile", &self.profile)
            .field("keys", &keys)
            .finish()
    }
}

impl CloudEnv {
    /// `profile`'s `env` and `http` parts as pairs.
    pub fn new(
        profile: impl Into<String>,
        env: Vec<(String, String)>,
        http: Vec<(String, String)>,
    ) -> Self {
        Self {
            profile: profile.into(),
            env,
            http,
        }
    }

    /// From a stored profile.
    pub fn from_profile(p: &kludge_storage::EnvProfile) -> Self {
        let pairs = |v: &[kludge_storage::EnvVar]| {
            v.iter()
                .map(|e| (e.key.clone(), e.value.clone()))
                .collect::<Vec<_>>()
        };
        Self::new(p.name.clone(), pairs(&p.env), pairs(&p.http))
    }

    /// The `env` part as pairs, in order: what a child the session
    /// spawns gets ([`kludge_tab_api::apply_env`]; an empty value unsets).
    pub fn env_part(&self) -> &[(String, String)] {
        &self.env
    }

    /// `key`'s value: the env part's, else the http part's. Empty = unset.
    pub fn get(&self, key: &str) -> Option<&str> {
        fn find<'a>(v: &'a [(String, String)], key: &str) -> Option<&'a str> {
            v.iter()
                .rev()
                .find(|(k, val)| k == key && !val.trim().is_empty())
                .map(|(_, val)| val.trim())
        }
        find(&self.env, key).or_else(|| find(&self.http, key))
    }

    /// `AWS_REGION` (else `AWS_DEFAULT_REGION`).
    pub fn region(&self) -> Option<&str> {
        self.get("AWS_REGION")
            .or_else(|| self.get("AWS_DEFAULT_REGION"))
    }

    /// A true-ish value (`1`, `true`, `yes`, `on`).
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.get(key)
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
    }

    /// The keys in `keys` that are unset.
    pub fn missing<'k>(&self, keys: &[&'k str]) -> Vec<&'k str> {
        keys.iter()
            .copied()
            .filter(|k| self.get(k).is_none())
            .collect()
    }

    /// A fingerprint of the values of `keys` (in memory only), so a
    /// profile edit invalidates what was cached from the old values.
    pub fn fingerprint(&self, keys: &[&str]) -> String {
        let mut text = String::new();
        for k in keys {
            text.push_str(k);
            text.push('=');
            text.push_str(self.get(k).unwrap_or(""));
            text.push('\n');
        }
        sigv4::sha256_hex(text.as_bytes())
    }
}

/// How a set of credentials was obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredKind {
    /// Keys straight from the profile.
    Static,
    /// Temporary keys from the account login.
    Token,
}

/// AWS credentials for one profile.
#[derive(Clone)]
pub struct Creds {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: String,
    /// `None` = never expires (static keys).
    pub expires_at: Option<SystemTime>,
    pub kind: CredKind,
}

impl fmt::Debug for Creds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Creds")
            .field("kind", &self.kind)
            .field("region", &self.region)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Creds {
    /// The signing key view.
    pub fn key(&self) -> sigv4::Key<'_> {
        sigv4::Key {
            access_key_id: &self.access_key_id,
            secret_access_key: &self.secret_access_key,
            session_token: self.session_token.as_deref(),
        }
    }

    /// What the status row may show: the kind and expiry, no secret.
    pub fn info(&self) -> CredInfo {
        CredInfo {
            kind: self.kind,
            expires_at: self.expires_at,
        }
    }
}

/// The screen-safe part of [`Creds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CredInfo {
    pub kind: CredKind,
    pub expires_at: Option<SystemTime>,
}

impl CredInfo {
    /// `static` / `token 42m left` / `token expired`.
    pub fn label(&self, now: SystemTime) -> String {
        match (self.kind, self.expires_at) {
            (CredKind::Static, _) | (CredKind::Token, None) => "static".into(),
            (CredKind::Token, Some(at)) => match at.duration_since(now) {
                Ok(left) if left.as_secs() >= 60 => format!("token {}m left", left.as_secs() / 60),
                Ok(left) => format!("token {}s left", left.as_secs()),
                Err(_) => "token expired".into(),
            },
        }
    }
}

/// Why no credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Inputs are missing or the flow isn't there: the message says what
    /// to set.
    NotConfigured(String),
    /// The source was asked and failed.
    Failed(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthError::NotConfigured(m) => write!(f, "not configured: {m}"),
            AuthError::Failed(m) => write!(f, "credentials: {m}"),
        }
    }
}

/// Turns a profile's variables into AWS credentials.
pub trait CredentialSource: Send + Sync {
    /// `static` / `account login`, for the status row.
    fn name(&self) -> &'static str;
    /// The keys whose values determine the result (the cache key).
    fn inputs(&self) -> &'static [&'static str];
    /// The cache key for `env` (in memory only): by default a hash of
    /// [`CredentialSource::inputs`]' values.
    fn fingerprint(&self, env: &CloudEnv) -> String {
        env.fingerprint(self.inputs())
    }
    /// Credentials for `env` (may call out: runs on a worker).
    fn credentials<'a>(&'a self, env: &'a CloudEnv) -> BoxFut<'a, Result<Creds, AuthError>>;
}

/// The source `env` calls for: static keys when `AWS_ACCESS_KEY_ID` is
/// set, else the login command when `CLOUD_LOGIN_CMD` is, else none
/// (the caller names [`SOURCE_KEYS`]).
pub fn source_for(env: &CloudEnv) -> Option<Arc<dyn CredentialSource>> {
    if env.get("AWS_ACCESS_KEY_ID").is_some() {
        Some(Arc::new(StaticKeys))
    } else if env.get(command::LOGIN_CMD).is_some() {
        Some(Arc::new(AccountLogin::new()))
    } else {
        None
    }
}

/// [`source_for`], with a login command run in `cwd` (the session's
/// directory: under the daemon the process cwd is the server's).
pub fn source_in(env: &CloudEnv, cwd: &std::path::Path) -> Option<Arc<dyn CredentialSource>> {
    if env.get("AWS_ACCESS_KEY_ID").is_none() && env.get(command::LOGIN_CMD).is_some() {
        return Some(Arc::new(AccountLogin::with_exchange(Arc::new(
            CommandExchange::new().in_dir(cwd.to_path_buf()),
        ))));
    }
    source_for(env)
}

/// What to set when [`source_for`] finds no source.
pub const SOURCE_KEYS: &str =
    "AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY (static keys) or CLOUD_LOGIN_CMD (a login command)";

/// Refresh credentials this long before they expire.
pub const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

/// The clock the cache reads (tests move it).
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// Per-session credentials, keyed by profile and a fingerprint of the
/// source's inputs. [`CredCache::get`] returns a cached set while it is
/// valid for more than [`REFRESH_MARGIN`], else asks the source (holding
/// the lock across the fetch: concurrent jobs wait for one refresh
/// rather than each running the login). A failure is not cached.
pub struct CredCache {
    entries: tokio::sync::Mutex<HashMap<String, (String, Creds)>>,
    clock: Clock,
}

impl Default for CredCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CredCache {
    /// A cache on the system clock.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemTime::now))
    }

    /// A cache on `clock`.
    pub fn with_clock(clock: Clock) -> Self {
        Self {
            entries: tokio::sync::Mutex::new(HashMap::new()),
            clock,
        }
    }

    fn fresh(&self, c: &Creds) -> bool {
        match c.expires_at {
            None => true,
            Some(at) => at > (self.clock)() + REFRESH_MARGIN,
        }
    }

    /// Credentials for `env` from `source`: cached, or refreshed first.
    pub async fn get(
        &self,
        env: &CloudEnv,
        source: &dyn CredentialSource,
    ) -> Result<Creds, AuthError> {
        let print = format!("{}:{}", source.name(), source.fingerprint(env));
        let mut map = self.entries.lock().await;
        if let Some((p, c)) = map.get(&env.profile)
            && *p == print
            && self.fresh(c)
        {
            return Ok(c.clone());
        }
        map.remove(&env.profile);
        let c = source.credentials(env).await?;
        map.insert(env.profile.clone(), (print, c.clone()));
        Ok(c)
    }

    /// The screen-safe state of `profile`'s cached set, if any (never
    /// blocks: `None` while a refresh holds the lock).
    pub fn peek(&self, profile: &str) -> Option<CredInfo> {
        let map = self.entries.try_lock().ok()?;
        map.get(profile).map(|(_, c)| c.info())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    /// A fake account-login endpoint: counts exchanges, hands out keys
    /// that live `life`, fails while `fail` is set.
    struct FakeEndpoint {
        calls: AtomicUsize,
        life: Duration,
        now: Arc<AtomicU64>,
        fail: Mutex<bool>,
        seen: Mutex<Vec<(String, String, String)>>,
    }

    impl TokenExchange for FakeEndpoint {
        fn name(&self) -> &'static str {
            "fake login"
        }

        fn inputs(&self) -> &'static [&'static str] {
            &["CLOUD_USER", "CLOUD_PASSWORD", "AWS_REGION"]
        }

        fn exchange<'a>(
            &'a self,
            env: &'a CloudEnv,
            region: &'a str,
        ) -> BoxFut<'a, Result<Creds, AuthError>> {
            Box::pin(async move {
                let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
                let get = |k| env.get(k).unwrap_or_default().to_string();
                self.seen.lock().unwrap().push((
                    get("CLOUD_USER"),
                    get("CLOUD_PASSWORD"),
                    region.into(),
                ));
                if *self.fail.lock().unwrap() {
                    return Err(AuthError::Failed("401 from the fake".into()));
                }
                let now =
                    SystemTime::UNIX_EPOCH + Duration::from_secs(self.now.load(Ordering::SeqCst));
                Ok(Creds {
                    access_key_id: format!("ASIA{n}"),
                    secret_access_key: "s".into(),
                    session_token: Some(format!("tok{n}")),
                    region: region.into(),
                    expires_at: Some(now + self.life),
                    kind: CredKind::Token,
                })
            })
        }
    }

    fn env(profile: &str, pw: &str) -> CloudEnv {
        CloudEnv::new(
            profile,
            vec![
                ("CLOUD_USER".into(), "me".into()),
                ("CLOUD_PASSWORD".into(), pw.into()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        )
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// Plan test 2 (the cache half): one exchange while the token is
    /// fresh, a refresh once it is within the margin, a failure not
    /// cached, profiles and password edits keyed apart.
    #[test]
    fn account_login_cache_expiry_and_refresh() {
        let now = Arc::new(AtomicU64::new(1_000_000));
        let fake = Arc::new(FakeEndpoint {
            calls: AtomicUsize::new(0),
            life: Duration::from_secs(3600),
            now: now.clone(),
            fail: Mutex::new(false),
            seen: Mutex::new(Vec::new()),
        });
        let clock_now = now.clone();
        let cache = CredCache::with_clock(Arc::new(move || {
            SystemTime::UNIX_EPOCH + Duration::from_secs(clock_now.load(Ordering::SeqCst))
        }));
        let src = AccountLogin::with_exchange(fake.clone());
        let rt = rt();
        let dev = env("dev", "pw1");

        let a = rt.block_on(cache.get(&dev, &src)).unwrap();
        assert_eq!(a.access_key_id, "ASIA1");
        assert_eq!(
            fake.seen.lock().unwrap()[0],
            ("me".into(), "pw1".into(), "eu-west-1".into())
        );
        // 50 minutes on: 10 left, over the 5-minute margin -> cached.
        now.fetch_add(50 * 60, Ordering::SeqCst);
        let b = rt.block_on(cache.get(&dev, &src)).unwrap();
        assert_eq!(b.access_key_id, "ASIA1");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        let info = cache.peek("dev").unwrap();
        let clock = SystemTime::UNIX_EPOCH + Duration::from_secs(now.load(Ordering::SeqCst));
        assert_eq!(info.label(clock), "token 10m left");
        // 6 more: 4 left, inside the margin -> refreshed before use.
        now.fetch_add(6 * 60, Ordering::SeqCst);
        let c = rt.block_on(cache.get(&dev, &src)).unwrap();
        assert_eq!(c.access_key_id, "ASIA2");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);

        // Another profile has its own entry.
        let qa = env("qa", "pw1");
        assert_eq!(
            rt.block_on(cache.get(&qa, &src)).unwrap().access_key_id,
            "ASIA3"
        );
        assert_eq!(
            rt.block_on(cache.get(&dev, &src)).unwrap().access_key_id,
            "ASIA2"
        );

        // A password edit in the profile is a new login.
        let dev2 = env("dev", "pw2");
        assert_eq!(
            rt.block_on(cache.get(&dev2, &src)).unwrap().access_key_id,
            "ASIA4"
        );

        // A failure is reported and not cached; the next try asks again.
        now.fetch_add(3600, Ordering::SeqCst);
        *fake.fail.lock().unwrap() = true;
        let e = rt.block_on(cache.get(&dev2, &src)).unwrap_err();
        assert_eq!(e, AuthError::Failed("401 from the fake".into()));
        assert!(cache.peek("dev").is_none(), "an expired set is dropped");
        *fake.fail.lock().unwrap() = false;
        assert_eq!(
            rt.block_on(cache.get(&dev2, &src)).unwrap().access_key_id,
            "ASIA6"
        );
    }

    /// The account login asks for a region before running anything.
    #[test]
    fn account_login_needs_a_region() {
        let rt = rt();
        let src = AccountLogin::new();
        let partial = CloudEnv::new(
            "dev",
            vec![("CLOUD_LOGIN_CMD".into(), "true".into())],
            vec![],
        );
        let e = rt.block_on(src.credentials(&partial)).unwrap_err();
        assert_eq!(
            e,
            AuthError::NotConfigured("set AWS_REGION in the profile".into())
        );
    }

    #[test]
    fn static_keys_come_from_env_then_http() {
        let rt = rt();
        let p = CloudEnv::new(
            "dev",
            vec![
                ("AWS_ACCESS_KEY_ID".into(), "AKIAENV".into()),
                ("AWS_REGION".into(), "us-west-2".into()),
                // Empty in env: the http part's value is used.
                ("AWS_SECRET_ACCESS_KEY".into(), "".into()),
            ],
            vec![
                ("AWS_ACCESS_KEY_ID".into(), "AKIAHTTP".into()),
                ("AWS_SECRET_ACCESS_KEY".into(), "from-http".into()),
                ("AWS_SESSION_TOKEN".into(), "sess".into()),
            ],
        );
        let c = rt.block_on(StaticKeys.credentials(&p)).unwrap();
        assert_eq!(c.access_key_id, "AKIAENV");
        assert_eq!(c.secret_access_key, "from-http");
        assert_eq!(c.session_token.as_deref(), Some("sess"));
        assert_eq!(c.region, "us-west-2");
        assert_eq!(c.kind, CredKind::Static);
        assert_eq!(c.expires_at, None);
        let dbg = format!("{c:?} {p:?}");
        assert!(
            !dbg.contains("from-http") && !dbg.contains("sess\""),
            "{dbg}"
        );

        let none = CloudEnv::new(
            "dev",
            vec![("AWS_ACCESS_KEY_ID".into(), "A".into())],
            vec![],
        );
        assert_eq!(
            rt.block_on(StaticKeys.credentials(&none)).unwrap_err(),
            AuthError::NotConfigured("set AWS_SECRET_ACCESS_KEY, AWS_REGION in the profile".into())
        );
        assert!(source_for(&p).is_some_and(|s| s.name() == "static"));
        // CLOUD_USER alone is no source any more: CLOUD_LOGIN_CMD is.
        assert!(source_for(&env("dev", "x")).is_none());
        let mut cmd = env("dev", "x");
        cmd.env
            .push(("CLOUD_LOGIN_CMD".into(), "login {user}".into()));
        assert!(source_for(&cmd).is_some_and(|s| s.name() == "login command"));
        // Static keys win over a login command.
        cmd.env.push(("AWS_ACCESS_KEY_ID".into(), "AKIA".into()));
        assert!(source_for(&cmd).is_some_and(|s| s.name() == "static"));
        assert!(source_for(&CloudEnv::default()).is_none());
    }

    #[test]
    fn static_keys_are_cached_forever() {
        let rt = rt();
        let cache = CredCache::new();
        let p = CloudEnv::new(
            "dev",
            vec![
                ("AWS_ACCESS_KEY_ID".into(), "A".into()),
                ("AWS_SECRET_ACCESS_KEY".into(), "S".into()),
                ("AWS_REGION".into(), "r".into()),
            ],
            vec![],
        );
        rt.block_on(cache.get(&p, &StaticKeys)).unwrap();
        assert_eq!(
            cache.peek("dev").unwrap().label(SystemTime::now()),
            "static"
        );
    }
}
