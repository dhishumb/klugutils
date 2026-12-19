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
//! [`AccountLogin`] over [`CommandExchange`], or a Ping SSO URL
//! (`CLOUD_LOGIN_URL`, with the same four fields) -> [`AccountLogin`]
//! over [`PingSamlExchange`]. Credentials are never on
//! screen (`Debug` is redacted); generated (temporary) ones are kept in
//! the store until they expire ([`store::CredStore`], `cloud/creds`), so
//! every session and a restart reuse one login.

pub mod account_login;
pub mod command;
pub mod ping;
pub mod saml;
pub mod sigv4;
pub mod static_keys;
pub mod store;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub use account_login::{AccountLogin, TokenExchange};
pub use command::CommandExchange;
pub use ping::PingSamlExchange;
pub use static_keys::StaticKeys;
pub use store::CredStore;

/// A boxed, sendable future: what the client and source traits return
/// (they are used as `dyn`, so no `async fn` in the trait).
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The keys this tab reads from a profile, for "not configured" screens
/// and the docs.
pub const PROFILE_KEYS: &[&str] = &[
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "AWS_S3_REGION",
    "AWS_DYNAMODB_REGION",
    "AWS_LAMBDA_REGION",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "CLOUD_LOGIN_URL",
    "CLOUD_LOGIN_CMD",
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
    "CLOUD_TOKEN_TTL_MIN",
    "STS_ENDPOINT",
    "VALKEY_URL",
    "VALKEY_HOST",
    "VALKEY_PORT",
    "VALKEY_USER",
    "VALKEY_CACHE",
    "VALKEY_SERVERLESS",
    "VALKEY_TLS",
    "S3_ENDPOINT",
    "DYNAMODB_ENDPOINT",
    "S3_BUCKETS",
    "AWS_S3_BUCKET_PREFIXES",
    "AWS_S3_ACCOUNT",
    "AWS_SAML_ACCOUNT",
    "DYNAMODB_TABLES",
    "AWS_DYNAMODB_TABLES",
    // The Adapt view's optional overrides (`adapt::PROFILE_KEYS`).
    "ADAPT_PROVIDER_TABLE",
    "ADAPT_RBAC_TABLE",
    "ADAPT_INSTALL_TABLE",
    "ADAPT_RUNTIME_TABLE",
    "ADAPT_USER_TABLE",
    "ADAPT_INDEX_INSTALL",
    // The Vault view's (`vault::PROFILE_KEYS`): the address, and the
    // overrides odd deployments need.
    "VAULT_ADDRESS",
    "VAULT_MOUNT",
    "VAULT_KV_MOUNT",
    "VAULT_ROLE",
    "VAULT_IAM_SERVER_ID",
    "VAULT_NAMESPACE",
    "VAULT_CACERT",
    "AWS_STS_REGION",
    // The Lambda view's (`lambda::PROFILE_KEYS`): the functions a role
    // may read without `ListFunctions`, and the endpoints LocalStack /
    // tests point at.
    "LAMBDA_FUNCTIONS",
    "LAMBDA_ENDPOINT",
    "LOGS_ENDPOINT",
];

/// The keys the `shared` profile backs for every other profile in this
/// tab ([`CloudEnv::with_shared`]): `VALKEY_USER` is a fallback (the
/// active profile's wins), `ELASTICACHE_CACHES` adds to the active one's
/// (`elasticache::profile_caches`, tagged `(shared)`). Nothing else of
/// `shared` is read - its credentials never leak into another profile.
pub const SHARED_KEYS: &[&str] = &["VALKEY_USER", "ELASTICACHE_CACHES"];

/// The profile's variables as this tab sees them: the `env` part, then
/// the `http` part for keys the env part doesn't set (then, for
/// [`SHARED_KEYS`]' `VALKEY_USER`, the `shared` profile's).
#[derive(Clone, Default)]
pub struct CloudEnv {
    pub profile: String,
    env: Vec<(String, String)>,
    http: Vec<(String, String)>,
    /// The `shared` profile's [`SHARED_KEYS`] (env part, then http),
    /// when it is not the active one.
    shared: Vec<(String, String)>,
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
            shared: Vec::new(),
        }
    }

    /// `self` backed by the `shared` profile `p` for [`SHARED_KEYS`]
    /// (nothing when `p` is the active profile itself, or none).
    pub fn with_shared(mut self, p: Option<&kludge_storage::EnvProfile>) -> Self {
        self.shared = match p {
            Some(p) if p.name != self.profile => p
                .env
                .iter()
                .chain(&p.http)
                .filter(|v| SHARED_KEYS.contains(&v.key.as_str()) && !v.value.trim().is_empty())
                .map(|v| (v.key.clone(), v.value.trim().to_string()))
                .collect(),
            _ => Vec::new(),
        };
        self
    }

    /// The `shared` profile's value of `key` (one of [`SHARED_KEYS`]).
    pub fn shared_get(&self, key: &str) -> Option<&str> {
        self.shared
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// `key`'s value in the active profile only (no `shared` fallback).
    pub fn own(&self, key: &str) -> Option<&str> {
        fn find<'a>(v: &'a [(String, String)], key: &str) -> Option<&'a str> {
            v.iter()
                .rev()
                .find(|(k, val)| k == key && !val.trim().is_empty())
                .map(|(_, val)| val.trim())
        }
        find(&self.env, key).or_else(|| find(&self.http, key))
    }

    /// From a stored profile.
    pub fn from_profile(p: &kludge_storage::EnvProfile) -> Self {
        // A placeholder (a key created in another profile, not filled
        // here) is no value: left out, so it never reaches `env_part`.
        let pairs = |v: &[kludge_storage::EnvVar]| {
            v.iter()
                .filter(|e| !e.placeholder)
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

    /// `key`'s value: the env part's, else the http part's (else, for
    /// `VALKEY_USER`, the `shared` profile's). Empty = unset.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.own(key).or_else(|| {
            (key == "VALKEY_USER")
                .then(|| self.shared_get(key))
                .flatten()
        })
    }

    /// A copy with every key in `drop` removed from both parts and `add`
    /// appended to the env part (a Valkey connection over the profile's
    /// `VALKEY_*` keys).
    pub fn with_overrides(&self, drop: &[&str], add: Vec<(String, String)>) -> CloudEnv {
        let keep = |v: &[(String, String)]| {
            v.iter()
                .filter(|(k, _)| !drop.contains(&k.as_str()))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut env = keep(&self.env);
        env.extend(add);
        CloudEnv {
            profile: self.profile.clone(),
            env,
            http: keep(&self.http),
            shared: keep(&self.shared),
        }
    }

    /// `AWS_REGION` (else `AWS_DEFAULT_REGION`).
    pub fn region(&self) -> Option<&str> {
        self.get("AWS_REGION")
            .or_else(|| self.get("AWS_DEFAULT_REGION"))
    }

    /// The per-service region override: `AWS_S3_REGION` for `s3`,
    /// `AWS_DYNAMODB_REGION` for `dynamodb`, `AWS_LAMBDA_REGION` for
    /// `lambda` and `logs`; none for anything else.
    pub fn service_region(&self, service: &str) -> Option<&str> {
        match service {
            "s3" => self.get("AWS_S3_REGION"),
            "dynamodb" => self.get("AWS_DYNAMODB_REGION"),
            // A function's logs live in its region.
            "lambda" | "logs" => self.get("AWS_LAMBDA_REGION"),
            _ => None,
        }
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
    /// Read back from the store (`cloud/creds`) rather than made by this
    /// session's source.
    pub stored: bool,
}

impl fmt::Debug for Creds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Creds")
            .field("kind", &self.kind)
            .field("region", &self.region)
            .field("expires_at", &self.expires_at)
            .field("stored", &self.stored)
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
            stored: self.stored,
        }
    }
}

/// The screen-safe part of [`Creds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CredInfo {
    pub kind: CredKind,
    pub expires_at: Option<SystemTime>,
    /// Came from the store, not from running the source.
    pub stored: bool,
}

impl CredInfo {
    /// `54m left` / `40s left` / `expired`; `None` for static keys.
    pub fn left(&self, now: SystemTime) -> Option<String> {
        match (self.kind, self.expires_at) {
            (CredKind::Static, _) | (CredKind::Token, None) => None,
            (CredKind::Token, Some(at)) => Some(match at.duration_since(now) {
                Ok(left) if left.as_secs() >= 60 => format!("{}m left", left.as_secs() / 60),
                Ok(left) => format!("{}s left", left.as_secs()),
                Err(_) => "expired".into(),
            }),
        }
    }

    /// `static` / `token 42m left` / `token 42m left (stored)` /
    /// `token expired`.
    pub fn label(&self, now: SystemTime) -> String {
        match self.left(now) {
            None => "static".into(),
            Some(l) if self.stored => format!("token {l} (stored)"),
            Some(l) => format!("token {l}"),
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
    /// `static` / `login command` / `ping`, for the status row.
    fn name(&self) -> &'static str;
    /// What `kludge cloud check` prints for it: the name, or more
    /// (`ping (CLOUD_LOGIN_URL)`).
    fn label(&self) -> String {
        self.name().to_string()
    }
    /// What a login runs, for the status row's `logging in (..)...`:
    /// `None` for a source that does no login (static keys).
    fn origin(&self) -> Option<&'static str> {
        None
    }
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
/// set, else the login command when `CLOUD_LOGIN_CMD` is (an explicit
/// override), else the Ping login when `CLOUD_LOGIN_URL` is, else none
/// (the caller names [`SOURCE_KEYS`]).
pub fn source_for(env: &CloudEnv) -> Option<Arc<dyn CredentialSource>> {
    if env.get("AWS_ACCESS_KEY_ID").is_some() {
        Some(Arc::new(StaticKeys))
    } else if env.get(command::LOGIN_CMD).is_some() {
        Some(Arc::new(AccountLogin::new()))
    } else if env.get(ping::LOGIN_URL).is_some() {
        Some(Arc::new(PingSamlExchange::source()))
    } else {
        None
    }
}

/// [`source_for`], with a login command run in `cwd` (the session's
/// directory: under the daemon the process cwd is the server's).
pub fn source_in(env: &CloudEnv, cwd: &std::path::Path) -> Option<Arc<dyn CredentialSource>> {
    source_timed(env, cwd, command::LOGIN_TIMEOUT)
}

/// [`source_in`] with the login command's timeout `timeout` (tests give
/// a short one; everything else [`command::LOGIN_TIMEOUT`]).
pub fn source_timed(
    env: &CloudEnv,
    cwd: &std::path::Path,
    timeout: std::time::Duration,
) -> Option<Arc<dyn CredentialSource>> {
    if env.get("AWS_ACCESS_KEY_ID").is_none() && env.get(command::LOGIN_CMD).is_some() {
        return Some(Arc::new(AccountLogin::with_exchange(Arc::new(
            CommandExchange::with(timeout, Arc::new(SystemTime::now)).in_dir(cwd.to_path_buf()),
        ))));
    }
    source_for(env)
}

/// What to set when [`source_for`] finds no source.
pub const SOURCE_KEYS: &str = "CLOUD_LOGIN_URL (your Ping SSO URL) + CLOUD_USER + \
     CLOUD_PASSWORD, or CLOUD_LOGIN_CMD (a login command), or AWS_ACCESS_KEY_ID + \
     AWS_SECRET_ACCESS_KEY (static keys)";

/// The account fields a login command template fills (`{user}` ...).
const ACCOUNT_KEYS: &[&str] = &[
    "CLOUD_USER",
    "CLOUD_PASSWORD",
    "CLOUD_ROLE",
    "CLOUD_ACCOUNT",
];

/// Where the keys go, appended to every [`not_configured_reason`].
const WHERE_KEYS_GO: &str =
    "(keys go in the [env] part of the active app profile; [http] is read too)";

/// Why `env` can't reach AWS, naming the case: account fields without a
/// login (`CLOUD_LOGIN_URL` / `CLOUD_LOGIN_CMD`), a Ping URL without its
/// user or password, a key id without its secret, no region, or nothing
/// set at all ([`SOURCE_KEYS`]). Names keys, never values. Empty when
/// nothing is missing. Used by the Cloud tab's status and "not
/// configured" screen and by `kludge cloud check`.
pub fn not_configured_reason(env: &CloudEnv) -> String {
    let set = |k: &str| env.get(k).is_some();
    let key_id = set("AWS_ACCESS_KEY_ID");
    let login = set(command::LOGIN_CMD);
    let url = set(ping::LOGIN_URL);
    let account: Vec<&str> = ACCOUNT_KEYS.iter().copied().filter(|k| set(k)).collect();
    let no_region = env.region().is_none();
    let ping_missing = env.missing(&["CLOUD_USER", "CLOUD_PASSWORD"]);
    let reason = if !key_id && !login && !url && account.is_empty() {
        return format!("not configured: set {SOURCE_KEYS}, and AWS_REGION {WHERE_KEYS_GO}");
    } else if !key_id && !login && !url {
        format!(
            "{} {} set but no login is: set CLOUD_LOGIN_URL (your Ping SSO URL) or \
             CLOUD_LOGIN_CMD (a login command), or AWS_ACCESS_KEY_ID + \
             AWS_SECRET_ACCESS_KEY for static keys",
            account.join("/"),
            if account.len() == 1 { "is" } else { "are" }
        )
    } else if key_id && !set("AWS_SECRET_ACCESS_KEY") {
        "AWS_ACCESS_KEY_ID is set but AWS_SECRET_ACCESS_KEY is empty: set it too \
         (static keys), or clear AWS_ACCESS_KEY_ID to use CLOUD_LOGIN_URL or CLOUD_LOGIN_CMD"
            .to_string()
    } else if !key_id && !login && !ping_missing.is_empty() {
        format!(
            "CLOUD_LOGIN_URL is set but {} {} empty: set {} (your Ping login)",
            ping_missing.join(" and "),
            if ping_missing.len() == 1 { "is" } else { "are" },
            if ping_missing.len() == 1 {
                "it"
            } else {
                "them"
            }
        )
    } else if no_region {
        return format!("AWS_REGION is empty: set it (e.g. us-east-1) {WHERE_KEYS_GO}");
    } else {
        return String::new();
    };
    // The first gap is named; a missing region rides along.
    let region = if no_region {
        "; AWS_REGION is empty too"
    } else {
        ""
    };
    format!("{reason}{region} {WHERE_KEYS_GO}")
}

/// Refresh credentials this long before they expire.
pub const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

/// The clock the cache reads (tests move it).
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// Per-session credentials, keyed by profile and a fingerprint of the
/// source's inputs, over the shared store. [`CredCache::get`] looks in
/// memory, then in the store ([`CredStore`]: what another session or an
/// earlier run logged in), then asks the source - holding the lock across
/// the fetch, so concurrent jobs wait for one refresh rather than each
/// running the login. A set is used while it is valid for more than
/// [`REFRESH_MARGIN`]; a fresh token is written back to the store. A
/// failure is not cached.
pub struct CredCache {
    entries: tokio::sync::Mutex<HashMap<String, Entry>>,
    clock: Clock,
    store: Option<CredStore>,
    /// The logout counter: [`kludge_storage::cloud_creds_generation`]
    /// (process-wide), or a test's own.
    generation: fn() -> u64,
}

struct Entry {
    print: String,
    creds: Creds,
    /// [`kludge_storage::cloud_creds_generation`] when it was taken: a
    /// logout since then drops it.
    generation: u64,
    /// When [`CredCache::get`] last answered with it (the sweep's age).
    used: SystemTime,
}

impl Default for CredCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CredCache {
    /// A memory-only cache on the system clock.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemTime::now))
    }

    /// A memory-only cache on `clock`.
    pub fn with_clock(clock: Clock) -> Self {
        Self {
            entries: tokio::sync::Mutex::new(HashMap::new()),
            clock,
            store: None,
            generation: kludge_storage::cloud_creds_generation,
        }
    }

    /// Tests: read the logout counter from `generation` instead of the
    /// process-wide one, so a logout another test makes (they share the
    /// process) can't invalidate this cache's sets mid-test.
    #[doc(hidden)]
    pub fn with_generation(mut self, generation: fn() -> u64) -> Self {
        self.generation = generation;
        self
    }

    /// The logout counter this cache compares (normally
    /// [`kludge_storage::cloud_creds_generation`]).
    pub fn generation(&self) -> u64 {
        (self.generation)()
    }

    /// This cache, backed by `store` (memory first, then the store).
    pub fn with_store(mut self, store: CredStore) -> Self {
        self.store = Some(store);
        self
    }

    /// The same store and clock, nothing in memory (a restart, in tests).
    pub fn fresh_copy(&self) -> Self {
        Self {
            entries: tokio::sync::Mutex::new(HashMap::new()),
            clock: self.clock.clone(),
            store: self.store.clone(),
            generation: self.generation,
        }
    }

    /// The cache's clock.
    pub fn now(&self) -> SystemTime {
        (self.clock)()
    }

    /// The key `source` gives `env`'s inputs (in memory; the store keeps
    /// it salted and stretched).
    pub fn print(env: &CloudEnv, source: &dyn CredentialSource) -> String {
        format!("{}:{}", source.name(), source.fingerprint(env))
    }

    /// Not undone by a logout since it was taken (only a cache over the
    /// store has anything a logout removes).
    fn current(&self, e: &Entry, generation: u64) -> bool {
        self.store.is_none() || e.generation == generation
    }

    fn fresh(&self, c: &Creds) -> bool {
        match c.expires_at {
            None => true,
            Some(at) => at > self.now() + REFRESH_MARGIN,
        }
    }

    /// Credentials for `env` from `source`: from memory, from the store,
    /// or refreshed first.
    pub async fn get(
        &self,
        env: &CloudEnv,
        source: &dyn CredentialSource,
    ) -> Result<Creds, AuthError> {
        let print = Self::print(env, source);
        let generation = self.generation();
        let mut map = self.entries.lock().await;
        if let Some(e) = map.get_mut(&env.profile)
            && e.print == print
            && self.current(e, generation)
            && self.fresh(&e.creds)
        {
            e.used = self.now();
            return Ok(e.creds.clone());
        }
        map.remove(&env.profile);
        let now = self.now();
        if let Some(store) = self.store.clone() {
            let (profile, p) = (env.profile.clone(), print.clone());
            let hit = tokio::task::spawn_blocking(move || store.load(&profile, &p, now))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            if let Some(c) = hit {
                map.insert(
                    env.profile.clone(),
                    Entry {
                        print,
                        creds: c.clone(),
                        generation,
                        used: now,
                    },
                );
                return Ok(c);
            }
        }
        let c = source.credentials(env).await?;
        if let Some(store) = self.store.clone()
            && c.kind == CredKind::Token
        {
            let (profile, p, saved) = (env.profile.clone(), print.clone(), c.clone());
            // A failed write only costs the next session a login.
            let _ =
                tokio::task::spawn_blocking(move || store.save(&profile, &p, &saved, now)).await;
        }
        map.insert(
            env.profile.clone(),
            Entry {
                print,
                creds: c.clone(),
                generation,
                used: now,
            },
        );
        Ok(c)
    }

    /// Drop the sets in memory that can no longer be used - expired, or
    /// voided by a logout - and any unused for
    /// [`kludge_idle::MAX_IDLE`]: a token set is still in the store
    /// (`cloud/creds`) and static keys come from the profile, so the next
    /// [`CredCache::get`] finds them again without a login. Run every
    /// few minutes by the server's sweep; skipped while a refresh holds
    /// the lock. How many went. (`Creds` holds plain `String`s: nothing
    /// to zeroize with.)
    pub fn sweep_expired(&self) -> usize {
        let now = self.now();
        let generation = self.generation();
        let Ok(mut map) = self.entries.try_lock() else {
            return 0;
        };
        let before = map.len();
        map.retain(|_, e| {
            let expired = e.creds.expires_at.is_some_and(|at| at <= now);
            let idle = now
                .duration_since(e.used)
                .is_ok_and(|age| age >= kludge_idle::MAX_IDLE);
            !expired && !idle && self.current(e, generation)
        });
        before - map.len()
    }

    /// Sets held in memory (tests).
    pub fn held(&self) -> usize {
        self.entries.try_lock().map(|m| m.len()).unwrap_or(0)
    }

    /// The screen-safe state of `profile`'s cached set, if any (never
    /// blocks: `None` while a refresh holds the lock).
    pub fn peek(&self, profile: &str) -> Option<CredInfo> {
        let map = self.entries.try_lock().ok()?;
        map.get(profile).map(|e| e.creds.info())
    }

    /// `profile`'s set when it is in memory for the inputs `print` names
    /// and valid past the refresh margin - what [`CredCache::get`] would
    /// answer without calling out. Never blocks (`None` while the lock
    /// is held). The tab's `poll` logs in when this is `None`.
    pub fn resident(&self, profile: &str, print: &str) -> Option<CredInfo> {
        let map = self.entries.try_lock().ok()?;
        map.get(profile)
            .filter(|e| {
                e.print == print && self.current(e, self.generation()) && self.fresh(&e.creds)
            })
            .map(|e| e.creds.info())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ce(env: &[(&str, &str)], http: &[(&str, &str)]) -> CloudEnv {
        let v = |p: &[(&str, &str)]| {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Vec<_>>()
        };
        CloudEnv::new("work", v(env), v(http))
    }

    /// Each "not configured" case names itself, in ASCII, never a value.
    #[test]
    fn not_configured_reason_names_the_case() {
        let ascii = |s: &str| s.is_ascii() && !s.contains("hunter2") && !s.contains("AKIA9");
        let tail = "(keys go in the [env] part of the active app profile; [http] is read too)";

        // Account fields, no login command, no static keys.
        let r = not_configured_reason(&ce(
            &[
                ("CLOUD_USER", "me"),
                ("CLOUD_PASSWORD", "hunter2"),
                ("CLOUD_ROLE", "dev"),
                ("CLOUD_ACCOUNT", "123"),
                ("AWS_REGION", "us-east-1"),
            ],
            &[],
        ));
        assert_eq!(
            r,
            format!(
                "CLOUD_USER/CLOUD_PASSWORD/CLOUD_ROLE/CLOUD_ACCOUNT are set but no login is: \
                 set CLOUD_LOGIN_URL (your Ping SSO URL) or CLOUD_LOGIN_CMD (a login command), \
                 or AWS_ACCESS_KEY_ID + AWS_SECRET_ACCESS_KEY for static keys {tail}"
            )
        );
        assert!(ascii(&r));
        // One field, from the http part, and no region.
        let r = not_configured_reason(&ce(&[], &[("CLOUD_USER", "me")]));
        assert!(r.starts_with("CLOUD_USER is set but no login is"), "{r}");
        assert!(r.contains("; AWS_REGION is empty too"), "{r}");

        // A Ping URL without its user / password.
        let r = not_configured_reason(&ce(
            &[
                ("CLOUD_LOGIN_URL", "https://sso.example/idp"),
                ("CLOUD_USER", "me"),
                ("AWS_REGION", "us-east-1"),
            ],
            &[],
        ));
        assert_eq!(
            r,
            format!(
                "CLOUD_LOGIN_URL is set but CLOUD_PASSWORD is empty: set it (your Ping login) \
                 {tail}"
            )
        );
        let r = not_configured_reason(&ce(&[("CLOUD_LOGIN_URL", "https://sso.example")], &[]));
        assert_eq!(
            r,
            format!(
                "CLOUD_LOGIN_URL is set but CLOUD_USER and CLOUD_PASSWORD are empty: set them \
                 (your Ping login); AWS_REGION is empty too {tail}"
            )
        );
        assert!(ascii(&r));
        // Complete: nothing to say.
        assert_eq!(
            not_configured_reason(&ce(
                &[
                    ("CLOUD_LOGIN_URL", "https://sso.example"),
                    ("CLOUD_USER", "me"),
                    ("CLOUD_PASSWORD", "hunter2"),
                    ("AWS_REGION", "us-east-1"),
                ],
                &[],
            )),
            ""
        );

        // A key id without its secret.
        let r = not_configured_reason(&ce(
            &[("AWS_ACCESS_KEY_ID", "AKIA9"), ("AWS_REGION", "eu-west-1")],
            &[],
        ));
        assert_eq!(
            r,
            format!(
                "AWS_ACCESS_KEY_ID is set but AWS_SECRET_ACCESS_KEY is empty: set it too \
                 (static keys), or clear AWS_ACCESS_KEY_ID to use CLOUD_LOGIN_URL or \
                 CLOUD_LOGIN_CMD {tail}"
            )
        );
        assert!(ascii(&r));

        // Credentials present, no region.
        for env in [
            ce(
                &[
                    ("AWS_ACCESS_KEY_ID", "AKIA9"),
                    ("AWS_SECRET_ACCESS_KEY", "hunter2"),
                ],
                &[],
            ),
            ce(
                &[("CLOUD_LOGIN_CMD", "login {user}"), ("CLOUD_USER", "me")],
                &[],
            ),
        ] {
            let r = not_configured_reason(&env);
            assert_eq!(
                r,
                format!("AWS_REGION is empty: set it (e.g. us-east-1) {tail}")
            );
            assert!(ascii(&r));
        }

        // Nothing set: the old sentence.
        let r = not_configured_reason(&ce(&[("AWS_ACCESS_KEY_ID", "  ")], &[]));
        assert_eq!(
            r,
            format!("not configured: set {SOURCE_KEYS}, and AWS_REGION {tail}")
        );

        // Configured: nothing to say.
        assert_eq!(
            not_configured_reason(&ce(
                &[
                    ("AWS_ACCESS_KEY_ID", "AKIA9"),
                    ("AWS_SECRET_ACCESS_KEY", "hunter2"),
                    ("AWS_REGION", "us-east-1"),
                ],
                &[],
            )),
            ""
        );
    }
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
                    stored: false,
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

    /// The memory rule: the sweep drops expired sets and ones unused
    /// for a day, keeps one in use, and a dropped set comes back on use.
    #[test]
    fn sweep_drops_expired_and_day_unused_sets_and_keeps_a_used_one() {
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
        }))
        .with_generation(|| 0);
        let src = AccountLogin::with_exchange(fake.clone());
        let rt = rt();
        rt.block_on(cache.get(&env("dev", "pw1"), &src)).unwrap();
        rt.block_on(cache.get(&env("qa", "pw1"), &src)).unwrap();
        assert_eq!(cache.sweep_expired(), 0, "both valid and fresh");
        assert_eq!(cache.held(), 2);
        // An hour and a bit: both tokens expired - dropped by the sweep,
        // not left for the next `get`.
        now.fetch_add(3601, Ordering::SeqCst);
        assert_eq!(cache.sweep_expired(), 2);
        assert_eq!(cache.held(), 0);

        // A set that never expires (static keys): kept while used, gone
        // a day after its last use.
        let keys = StaticKeys;
        let st = CloudEnv::new(
            "st",
            vec![
                ("AWS_ACCESS_KEY_ID".into(), "AKIAFAKE".into()),
                ("AWS_SECRET_ACCESS_KEY".into(), "fake-secret".into()),
                ("AWS_REGION".into(), "eu-west-1".into()),
            ],
            vec![],
        );
        rt.block_on(cache.get(&st, &keys)).unwrap();
        now.fetch_add(23 * 3600, Ordering::SeqCst);
        rt.block_on(cache.get(&st, &keys)).unwrap();
        now.fetch_add(23 * 3600, Ordering::SeqCst);
        assert_eq!(cache.sweep_expired(), 0, "used 23 h ago");
        now.fetch_add(3600, Ordering::SeqCst);
        assert_eq!(cache.sweep_expired(), 1, "unused for a day");
        // It comes back on use.
        assert!(rt.block_on(cache.get(&st, &keys)).is_ok());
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
            AuthError::NotConfigured(not_configured_reason(&none))
        );
        assert!(not_configured_reason(&none).contains("AWS_REGION is empty too"));
        assert!(source_for(&p).is_some_and(|s| s.name() == "static"));
        // CLOUD_USER alone is no source any more: CLOUD_LOGIN_CMD is.
        assert!(source_for(&env("dev", "x")).is_none());
        let mut cmd = env("dev", "x");
        cmd.env
            .push(("CLOUD_LOGIN_CMD".into(), "login {user}".into()));
        assert!(source_for(&cmd).is_some_and(|s| s.name() == "login command"));
        // A Ping URL alone is the Ping login; a login command overrides
        // it; static keys win over both.
        let mut ping = env("dev", "x");
        ping.env
            .push(("CLOUD_LOGIN_URL".into(), "https://sso.example/idp".into()));
        let src = source_for(&ping).unwrap();
        assert_eq!(
            (src.name(), src.label(), src.origin()),
            (
                "ping",
                "ping (CLOUD_LOGIN_URL)".to_string(),
                Some("CLOUD_LOGIN_URL")
            )
        );
        assert_eq!(
            src.inputs(),
            [
                "CLOUD_LOGIN_URL",
                "CLOUD_USER",
                "CLOUD_PASSWORD",
                "AWS_REGION",
                "AWS_DEFAULT_REGION",
                "CLOUD_ROLE",
                "CLOUD_ACCOUNT",
                "CLOUD_TOKEN_TTL_MIN",
                "STS_ENDPOINT",
            ]
        );
        // The URL is in the cache key: another IdP is another login.
        let mut other = ping.clone();
        other
            .env
            .push(("CLOUD_LOGIN_URL".into(), "https://sso2.example/idp".into()));
        assert_ne!(src.fingerprint(&ping), src.fingerprint(&other));
        assert!(source_in(&ping, std::path::Path::new("/")).is_some_and(|s| s.name() == "ping"));
        ping.env
            .push(("CLOUD_LOGIN_CMD".into(), "login {user}".into()));
        assert!(source_for(&ping).is_some_and(|s| s.name() == "login command"));
        assert!(
            source_in(&ping, std::path::Path::new("/"))
                .is_some_and(|s| s.name() == "login command")
        );
        ping.env.push(("AWS_ACCESS_KEY_ID".into(), "AKIA".into()));
        assert!(source_for(&ping).is_some_and(|s| s.name() == "static"));
        // Static keys win over a login command.
        cmd.env.push(("AWS_ACCESS_KEY_ID".into(), "AKIA".into()));
        assert!(source_for(&cmd).is_some_and(|s| s.name() == "static"));
        assert!(source_for(&CloudEnv::default()).is_none());
    }

    fn fake(now: &Arc<AtomicU64>, life: Duration) -> Arc<FakeEndpoint> {
        Arc::new(FakeEndpoint {
            calls: AtomicUsize::new(0),
            life,
            now: now.clone(),
            fail: Mutex::new(false),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn moving_clock(now: &Arc<AtomicU64>) -> Clock {
        let now = now.clone();
        Arc::new(move || SystemTime::UNIX_EPOCH + Duration::from_secs(now.load(Ordering::SeqCst)))
    }

    fn stored_row(kv: &kludge_storage::KvHandle, profile: &str) -> Option<serde_json::Value> {
        kv.get(store::TABLE, profile.as_bytes())
            .unwrap()
            .map(|b| serde_json::from_slice(&b).unwrap())
    }

    /// PBKDF2-HMAC-SHA256 (the stored fingerprint) against the published
    /// vectors for "password" / "salt".
    #[test]
    fn stored_fingerprint_is_pbkdf2() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        for (rounds, want) in [
            (
                1,
                "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            ),
            (
                2,
                "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43",
            ),
            (
                4096,
                "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
            ),
        ] {
            assert_eq!(
                hex(store::pbkdf2_for_tests(b"password", b"salt", rounds)),
                want
            );
        }
    }

    /// Memory, then the store, then the source: a second session and a
    /// restart (new caches over one store) reuse the first login without
    /// running it again; the row holds the set but neither the password
    /// nor the in-memory fingerprint.
    ///
    /// The caches read this test's own logout counter (`with_generation`):
    /// every other test here that removes a stored row bumps the
    /// process-wide `cloud_creds_generation`, and one landing between a
    /// `get` and the `resident` after it voided the memory entry - the
    /// `restarted.resident(..).is_some()` flake.
    #[test]
    fn stored_credentials_are_shared_and_survive_a_restart() {
        static GEN: AtomicU64 = AtomicU64::new(0);
        fn generation() -> u64 {
            GEN.load(Ordering::SeqCst)
        }
        let now = Arc::new(AtomicU64::new(1_000_000));
        let fake = fake(&now, Duration::from_secs(3600));
        let src = AccountLogin::with_exchange(fake.clone());
        let kv = crate::mock::MemStore::handle();
        let first = CredCache::with_clock(moving_clock(&now))
            .with_store(CredStore::new(kv.clone()))
            .with_generation(generation);
        let rt = rt();
        let dev = env("dev", "pw-on-disk-never");

        let a = rt.block_on(first.get(&dev, &src)).unwrap();
        assert_eq!((a.access_key_id.as_str(), a.stored), ("ASIA1", false));
        let row = stored_row(&kv, "dev").expect("written");
        assert_eq!(row["access_key_id"], "ASIA1");
        assert_eq!(row["session_token"], "tok1");
        assert_eq!(row["kind"], "token");
        assert_eq!(row["expires_at"], 1_000_000 + 3600);
        assert_eq!(row["obtained_at"], 1_000_000);
        let raw = String::from_utf8(kv.get(store::TABLE, b"dev").unwrap().unwrap()).unwrap();
        let print = CredCache::print(&dev, &src);
        let bare = print.split(':').next_back().unwrap();
        assert!(
            !raw.contains("pw-on-disk-never") && !raw.contains(bare),
            "{raw}"
        );

        // A second session: its own memory, the same store.
        let second = CredCache::with_clock(moving_clock(&now))
            .with_store(CredStore::new(kv.clone()))
            .with_generation(generation);
        now.fetch_add(6 * 60, Ordering::SeqCst);
        let b = rt.block_on(second.get(&dev, &src)).unwrap();
        assert_eq!((b.access_key_id.as_str(), b.stored), ("ASIA1", true));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1, "no second login");
        let clock = SystemTime::UNIX_EPOCH + Duration::from_secs(now.load(Ordering::SeqCst));
        assert_eq!(
            second.peek("dev").unwrap().label(clock),
            "token 54m left (stored)"
        );
        // A restart: nothing in memory.
        let restarted = first.fresh_copy();
        assert!(restarted.resident("dev", &print).is_none());
        assert_eq!(
            rt.block_on(restarted.get(&dev, &src))
                .unwrap()
                .access_key_id,
            "ASIA1"
        );
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert!(restarted.resident("dev", &print).is_some());

        // Inside the margin: the source runs again and the row is replaced.
        now.fetch_add(50 * 60, Ordering::SeqCst); // 4 min left
        assert!(
            restarted.resident("dev", &print).is_none(),
            "due for refresh"
        );
        let c = rt.block_on(first.fresh_copy().get(&dev, &src)).unwrap();
        assert_eq!((c.access_key_id.as_str(), c.stored), ("ASIA2", false));
        assert_eq!(stored_row(&kv, "dev").unwrap()["access_key_id"], "ASIA2");
        assert_eq!(kv.len(store::TABLE).unwrap(), 1, "replaced, not added");

        // A profile edit (a new password): the old row no longer matches
        // and is removed on lookup; the new login replaces it.
        let store = CredStore::new(kv.clone());
        let edited = env("dev", "pw2");
        let now_t = clock + Duration::from_secs(50 * 60);
        assert!(
            store
                .load("dev", &CredCache::print(&edited, &src), now_t)
                .unwrap()
                .is_none()
        );
        assert!(
            stored_row(&kv, "dev").is_none(),
            "a mismatched row is removed"
        );
        let d = rt.block_on(first.fresh_copy().get(&edited, &src)).unwrap();
        assert_eq!(d.access_key_id, "ASIA3");
        assert_eq!(stored_row(&kv, "dev").unwrap()["access_key_id"], "ASIA3");

        // Logout: the row goes, and a cache that held it in memory logs
        // in again rather than using its copy.
        let holder = first.fresh_copy();
        rt.block_on(holder.get(&edited, &src)).unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 3);
        // `remove` moves the process-wide counter (other tests only add
        // to it, so "moved" holds whatever they do); a logout's bump is
        // what this cache's own counter stands for.
        let before = kludge_storage::cloud_creds_generation();
        assert_eq!(store.remove("dev").unwrap(), 1);
        assert!(kludge_storage::cloud_creds_generation() > before);
        GEN.fetch_add(1, Ordering::SeqCst);
        assert!(stored_row(&kv, "dev").is_none());
        assert!(
            holder
                .resident("dev", &CredCache::print(&edited, &src))
                .is_none()
        );
        assert_eq!(
            rt.block_on(holder.get(&edited, &src))
                .unwrap()
                .access_key_id,
            "ASIA4"
        );
        // `--all`.
        let qa = env("qa", "pw1");
        rt.block_on(holder.get(&qa, &src)).unwrap();
        assert_eq!(kv.len(store::TABLE).unwrap(), 2);
        assert_eq!(store.remove_all().unwrap(), 2);
        assert_eq!(kv.len(store::TABLE).unwrap(), 0);
    }

    /// Static keys are never written; expired rows are pruned at startup
    /// (`store::prepare`), live ones kept.
    #[test]
    fn static_keys_are_not_stored_and_expired_rows_are_pruned() {
        let rt = rt();
        let kv = crate::mock::MemStore::handle();
        let cache = CredCache::new().with_store(CredStore::new(kv.clone()));
        let p = CloudEnv::new(
            "dev",
            vec![
                ("AWS_ACCESS_KEY_ID".into(), "A".into()),
                ("AWS_SECRET_ACCESS_KEY".into(), "S".into()),
                ("AWS_REGION".into(), "r".into()),
            ],
            vec![],
        );
        assert!(!rt.block_on(cache.get(&p, &StaticKeys)).unwrap().stored);
        assert_eq!(
            kv.len(store::TABLE).unwrap(),
            0,
            "static keys stay in the profile"
        );

        let now = Arc::new(AtomicU64::new(5_000_000));
        let src = AccountLogin::with_exchange(fake(&now, Duration::from_secs(600)));
        let c = CredCache::with_clock(moving_clock(&now)).with_store(CredStore::new(kv.clone()));
        rt.block_on(c.get(&env("old", "x"), &src)).unwrap();
        now.fetch_add(3600, Ordering::SeqCst);
        rt.block_on(c.get(&env("live", "x"), &src)).unwrap();
        kv.put(store::TABLE, b"junk", b"not json").unwrap();
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(now.load(Ordering::SeqCst));
        assert_eq!(
            store::prepare(&kv, t),
            vec!["removed 2 expired cloud credential set(s)".to_string()]
        );
        let left: Vec<String> = CredStore::new(kv.clone())
            .list()
            .unwrap()
            .into_iter()
            .map(|i| i.profile)
            .collect();
        assert_eq!(left, vec!["live".to_string()]);
        assert!(store::prepare(&kv, t).is_empty(), "nothing more to do");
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
