//! HashiCorp Vault for the Vault view: the AWS IAM login (`POST
//! /v1/auth/<mount>/login` carrying a SigV4-signed STS
//! `GetCallerIdentity` request that Vault replays to STS - it is never
//! sent to AWS from here), the token cache every session shares through
//! the [`crate::hub::CloudHub`] ([`VaultHub`]), and the KV v2 reads:
//! `LIST <kv>/metadata/<path>` (sent as `GET ?list=true`, as Vault's own
//! client does), `GET <kv>/data/<path>[?version=N]`, `GET
//! <kv>/metadata/<path>`, and `POST /v1/auth/token/renew-self`.
//!
//! Read-only: nothing here writes to Vault, and nothing from Vault is
//! written anywhere - the token and the values live in memory only;
//! `Debug` names keys, never a token or a value; an error is Vault's
//! `errors` array (which never echoes credentials), the status, the
//! request and the role.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine;
use serde_json::{Map, Value, json};

use crate::auth::sigv4::{self, AmzTime};
use crate::auth::{Clock, CloudEnv, Creds};
use crate::aws::Access;

/// The one profile key the view needs.
pub const ADDRESS: &str = "VAULT_ADDRESS";

/// Every profile key the Vault view reads (the overrides are never
/// asked for; they exist for odd deployments).
pub const PROFILE_KEYS: &[&str] = &[
    ADDRESS,
    "VAULT_MOUNT",
    "VAULT_KV_MOUNT",
    "VAULT_ROLE",
    "VAULT_IAM_SERVER_ID",
    "VAULT_NAMESPACE",
    "VAULT_CACERT",
    "AWS_STS_REGION",
];

/// The AWS auth method's mount (`VAULT_MOUNT` overrides).
pub const DEFAULT_MOUNT: &str = "aws";
/// The KV v2 mount (`VAULT_KV_MOUNT` overrides).
pub const DEFAULT_KV: &str = "kv2";
/// A token is used until this long before its lease ends.
pub const LEASE_MARGIN: Duration = Duration::from_secs(60);
/// The STS request Vault replays.
pub const STS_BODY: &str = "Action=GetCallerIdentity&Version=2011-06-15";
/// Its content type.
pub const STS_CONTENT_TYPE: &str = "application/x-www-form-urlencoded; charset=utf-8";
/// The header a mount with `iam_server_id_header_value` requires, signed.
pub const SERVER_ID_HEADER: &str = "X-Vault-AWS-IAM-Server-ID";
/// What one Vault answer may be at most.
const BODY_LIMIT: usize = 16 * 1024 * 1024;

/// Where and how to log in, from the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultConfig {
    /// `VAULT_ADDRESS` without a trailing `/` (or `/v1`).
    pub address: String,
    /// The AWS auth mount (`aws`).
    pub mount: String,
    /// The KV v2 mount (`kv2`).
    pub kv: String,
    /// The Vault role, or why it can't be derived.
    pub role: Result<String, String>,
    pub server_id: Option<String>,
    pub namespace: Option<String>,
    /// A PEM file of the CA that signed Vault's certificate.
    pub cacert: Option<String>,
    /// The region the STS request is signed for (`AWS_STS_REGION`, else
    /// `AWS_REGION`, else `us-east-1`; `global` = `sts.amazonaws.com`).
    pub sts_region: String,
}

impl VaultConfig {
    /// The config `env` names: `None` when `VAULT_ADDRESS` is unset, an
    /// error when it is not an `http(s)://` URL.
    pub fn from_env(env: &CloudEnv) -> Option<Result<Self, String>> {
        let raw = env.get(ADDRESS)?;
        Some(Self::build(env, raw))
    }

    fn build(env: &CloudEnv, raw: &str) -> Result<Self, String> {
        let mut address = raw.trim().trim_end_matches('/').to_string();
        if let Some(a) = address.strip_suffix("/v1") {
            address = a.to_string();
        }
        crate::aws::split_endpoint(&address).map_err(|e| format!("{ADDRESS}: {e}"))?;
        let mount = |key: &str, default: &str| {
            env.get(key)
                .map(|m| m.trim_matches('/').to_string())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        Ok(Self {
            address,
            mount: mount("VAULT_MOUNT", DEFAULT_MOUNT),
            kv: mount("VAULT_KV_MOUNT", DEFAULT_KV),
            role: derive_role(env),
            server_id: env.get("VAULT_IAM_SERVER_ID").map(str::to_string),
            namespace: env.get("VAULT_NAMESPACE").map(str::to_string),
            cacert: env.get("VAULT_CACERT").map(str::to_string),
            sts_region: env
                .get("AWS_STS_REGION")
                .or_else(|| env.region())
                .unwrap_or("us-east-1")
                .to_string(),
        })
    }

    /// The role, `-` when there is none (titles, errors).
    pub fn role_label(&self) -> &str {
        self.role.as_deref().unwrap_or("-")
    }
}

/// `<account>_<role name>` from a role ARN
/// (`arn:aws:iam::<account>:role[/<path>]/<name>`) or an assumed-role
/// one (`arn:aws:sts::<account>:assumed-role/<name>/<session>`).
pub fn role_from_arn(arn: &str) -> Option<String> {
    let rest = arn.trim().strip_prefix("arn:")?;
    let parts: Vec<&str> = rest.splitn(5, ':').collect();
    let [_, _, _, account, resource] = parts.as_slice() else {
        return None;
    };
    let name = match resource.strip_prefix("role/") {
        Some(r) => r.rsplit('/').next()?,
        None => resource.strip_prefix("assumed-role/")?.split('/').next()?,
    };
    (!account.is_empty() && !name.is_empty()).then(|| format!("{account}_{name}"))
}

/// The Vault role: `VAULT_ROLE`, else `<account>_<name>` from
/// `CLOUD_ROLE` (an ARN, or a name with `CLOUD_ACCOUNT`).
pub fn derive_role(env: &CloudEnv) -> Result<String, String> {
    if let Some(r) = env.get("VAULT_ROLE") {
        return Ok(r.to_string());
    }
    match env.get("CLOUD_ROLE") {
        Some(r) if r.starts_with("arn:") => role_from_arn(r).ok_or_else(|| {
            "CLOUD_ROLE is not a role ARN (arn:aws:iam::<account>:role/<name>): set VAULT_ROLE"
                .to_string()
        }),
        Some(r) => match env.get("CLOUD_ACCOUNT") {
            Some(a) => {
                let a: String = a.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
                role_from_arn(&format!("arn:aws:iam::{a}:role/{r}"))
                    .ok_or_else(|| "CLOUD_ROLE / CLOUD_ACCOUNT make no role: set VAULT_ROLE".into())
            }
            None => Err(
                "the Vault role is <account>_<role>: set CLOUD_ACCOUNT with CLOUD_ROLE, \
                 CLOUD_ROLE to the role ARN, or VAULT_ROLE"
                    .into(),
            ),
        },
        None => Err(
            "no Vault role: set VAULT_ROLE, or CLOUD_ROLE (a role ARN, or a name with \
             CLOUD_ACCOUNT)"
                .into(),
        ),
    }
}

/// The STS endpoint the signed request names (`global`: the global one).
pub fn sts_url(region: &str) -> String {
    match region.trim() {
        "" | "global" => "https://sts.amazonaws.com/".into(),
        r if r.starts_with("cn-") => format!("https://sts.{r}.amazonaws.com.cn/"),
        r => format!("https://sts.{r}.amazonaws.com/"),
    }
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

/// The login body, before it is posted. No `Debug`: it carries the
/// signature and the session token.
pub struct LoginRequest {
    /// `auth/<mount>/login` (under `/v1/`).
    pub path: String,
    /// `{role, iam_http_request_method, iam_request_url,
    /// iam_request_body, iam_request_headers}` (the last three base64).
    pub body: Value,
    /// The signed STS request: its URL, its headers as replayed.
    pub sts_url: String,
    pub sts_headers: Vec<(String, String)>,
    /// What SigV4 produced (tests compare it with a known vector).
    pub signed: sigv4::Signed,
}

/// The login for `role` with `creds`, signed at `t`.
pub fn login_request(cfg: &VaultConfig, role: &str, creds: &Creds, t: &AmzTime) -> LoginRequest {
    let (url, region) = match cfg.sts_region.trim() {
        "global" | "" => (sts_url("global"), "us-east-1".to_string()),
        r => (sts_url(r), r.to_string()),
    };
    let host = url
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_string();
    let mut to_sign = vec![("content-type".to_string(), STS_CONTENT_TYPE.to_string())];
    let mut sent = vec![("Content-Type".to_string(), STS_CONTENT_TYPE.to_string())];
    if let Some(id) = &cfg.server_id {
        to_sign.push((SERVER_ID_HEADER.to_ascii_lowercase(), id.clone()));
        sent.push((SERVER_ID_HEADER.to_string(), id.clone()));
    }
    let req = sigv4::Request {
        method: "POST",
        host: &host,
        path: "/",
        query: Vec::new(),
        headers: to_sign,
        payload_hash: sigv4::sha256_hex(STS_BODY.as_bytes()),
    };
    let signed = sigv4::sign(creds.key(), &region, "sts", &req, t);
    for (k, v) in &signed.headers {
        let name = match k.as_str() {
            "x-amz-date" => "X-Amz-Date",
            "x-amz-security-token" => "X-Amz-Security-Token",
            "authorization" => "Authorization",
            other => other,
        };
        sent.push((name.to_string(), v.clone()));
    }
    let mut map = Map::new();
    for (k, v) in &sent {
        map.insert(k.clone(), json!([v]));
    }
    let body = json!({
        "role": role,
        "iam_http_request_method": "POST",
        "iam_request_url": b64(&url),
        "iam_request_body": b64(STS_BODY),
        "iam_request_headers": b64(&Value::Object(map).to_string()),
    });
    LoginRequest {
        path: format!("auth/{}/login", cfg.mount),
        body,
        sts_url: url,
        sts_headers: sent,
        signed,
    }
}

/// A Vault token. No `Debug` of the token itself.
#[derive(Clone)]
pub struct Token {
    secret: String,
    /// `lease_duration` (zero: no expiry).
    pub lease: Duration,
    pub renewable: bool,
    /// When it was issued or last renewed.
    pub obtained: SystemTime,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("lease", &self.lease)
            .field("renewable", &self.renewable)
            .finish_non_exhaustive()
    }
}

impl Token {
    /// Used while `now` is before the lease end minus [`LEASE_MARGIN`].
    pub fn fresh_at(&self, now: SystemTime) -> bool {
        self.lease.is_zero() || now + LEASE_MARGIN < self.obtained + self.lease
    }

    /// Not expired at `now` (a renewal can still work).
    pub fn alive_at(&self, now: SystemTime) -> bool {
        self.lease.is_zero() || now < self.obtained + self.lease
    }

    /// What is left of the lease at `now` (`None`: no expiry).
    pub fn left(&self, now: SystemTime) -> Option<Duration> {
        (!self.lease.is_zero()).then(|| {
            (self.obtained + self.lease)
                .duration_since(now)
                .unwrap_or_default()
        })
    }
}

/// `59m` / `40s` / `no expiry`.
pub fn lease_text(left: Option<Duration>) -> String {
    match left {
        None => "no expiry".into(),
        Some(d) if d.as_secs() >= 60 => format!("{}m", d.as_secs() / 60),
        Some(d) => format!("{}s", d.as_secs()),
    }
}

/// A Vault call that failed: the HTTP status (`None`: no answer) and one
/// line naming the request, Vault's `errors` and the role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultError {
    pub status: Option<u16>,
    pub text: String,
}

impl VaultError {
    /// A failure before anything was sent.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            status: None,
            text: text.into(),
        }
    }

    /// A refusal (403).
    pub fn forbidden(&self) -> bool {
        self.status == Some(403)
    }
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Vault's `errors` array, joined (`(no message)` without one).
fn errors_of(v: &Value) -> String {
    let e: Vec<String> = v
        .get("errors")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|e| match e {
                    Value::String(s) => s.clone(),
                    o => o.to_string(),
                })
                .filter(|s| !s.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    if e.is_empty() {
        "(no message)".into()
    } else {
        e.join("; ")
    }
}

/// A KV v2 secret version as read. `Debug` names the keys only.
#[derive(Clone, Default, PartialEq)]
pub struct SecretData {
    /// `data.data`: key and value (a non-string value as compact JSON),
    /// in key order.
    pub pairs: Vec<(String, String)>,
    pub version: Option<u64>,
    /// `data.metadata.created_time`.
    pub created: Option<String>,
    /// Deleted (its `deletion_time`) or `destroyed`: no data.
    pub deleted: Option<String>,
    /// `data.metadata` (version, created / deletion time, custom
    /// metadata) - no values.
    pub meta: Value,
}

impl fmt::Debug for SecretData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.pairs.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("SecretData")
            .field("keys", &keys)
            .field("version", &self.version)
            .field("deleted", &self.deleted)
            .finish_non_exhaustive()
    }
}

/// A value as text: a string as is, anything else compact JSON.
pub fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        o => o.to_string(),
    }
}

fn parse_secret(v: &Value) -> SecretData {
    let data = v.get("data").unwrap_or(&Value::Null);
    let meta = data.get("metadata").cloned().unwrap_or(Value::Null);
    let pairs = data
        .get("data")
        .and_then(Value::as_object)
        .map(|o| o.iter().map(|(k, v)| (k.clone(), value_text(v))).collect())
        .unwrap_or_default();
    let deleted = if meta.get("destroyed").and_then(Value::as_bool) == Some(true) {
        Some("destroyed".to_string())
    } else {
        meta.get("deletion_time")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    SecretData {
        pairs,
        version: meta.get("version").and_then(Value::as_u64),
        created: meta
            .get("created_time")
            .and_then(Value::as_str)
            .map(str::to_string),
        deleted,
        meta,
    }
}

/// Each segment of `path` percent-encoded (a trailing `/` kept).
fn enc_path(path: &str) -> String {
    path.split('/')
        .map(|s| sigv4::uri_encode(s, false))
        .collect::<Vec<_>>()
        .join("/")
}

/// The Vault side of the [`crate::hub::CloudHub`]: tokens by (profile
/// fingerprint, address, mount, role), shared by every session's tab and
/// held until [`LEASE_MARGIN`] before the lease ends, then renewed when
/// renewable or logged in again; the HTTP client (the process-wide one,
/// or one per `VAULT_CACERT`). Memory only.
pub struct VaultHub {
    /// Held across a login, so concurrent reads share one.
    tokens: tokio::sync::Mutex<HashMap<String, Token>>,
    clock: Clock,
    logins: AtomicUsize,
    renewals: AtomicUsize,
    clients: Mutex<HashMap<String, reqwest::Client>>,
}

impl Default for VaultHub {
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemTime::now))
    }
}

impl VaultHub {
    /// Over `clock` (tests move it to expire a lease).
    pub fn with_clock(clock: Clock) -> Self {
        Self {
            tokens: tokio::sync::Mutex::new(HashMap::new()),
            clock,
            logins: AtomicUsize::new(0),
            renewals: AtomicUsize::new(0),
            clients: Mutex::new(HashMap::new()),
        }
    }

    /// The clock.
    pub fn now(&self) -> SystemTime {
        (self.clock)()
    }

    /// Logins sent so far (tests).
    pub fn logins(&self) -> usize {
        self.logins.load(Ordering::Relaxed)
    }

    /// Renewals sent so far (tests).
    pub fn renewals(&self) -> usize {
        self.renewals.load(Ordering::Relaxed)
    }

    /// Drop every token whose lease ran out (a renewal can no longer
    /// work), and a token with no expiry once it is a day old - the next
    /// read logs in again, as after a restart. Run every few minutes by
    /// the server's sweep. Skipped while a login holds the map. How many
    /// went. (The token is a plain `String`: nothing to zeroize with.)
    pub fn sweep_expired(&self) -> usize {
        let now = self.now();
        let Ok(mut map) = self.tokens.try_lock() else {
            return 0;
        };
        let before = map.len();
        map.retain(|_, t| {
            if t.lease.is_zero() {
                now.duration_since(t.obtained)
                    .map_or(true, |age| age < kludge_idle::MAX_IDLE)
            } else {
                t.alive_at(now)
            }
        });
        before - map.len()
    }

    /// Tokens held (tests).
    pub fn held(&self) -> usize {
        self.tokens.try_lock().map(|m| m.len()).unwrap_or(0)
    }

    fn key(env: &CloudEnv, cfg: &VaultConfig, role: &str) -> String {
        format!(
            "{}|{}|{}|{role}",
            crate::hub::profile_print(env),
            cfg.address,
            cfg.mount
        )
    }

    /// The client for `cfg`: the process-wide one; for plain HTTP on
    /// loopback (a dev server, the tests' fake) one without a proxy
    /// lookup or TLS roots (loading the native roots can take seconds,
    /// and neither applies there); with `VAULT_CACERT`, one of this
    /// hub's own with that root added.
    async fn client(&self, cfg: &VaultConfig) -> Result<reqwest::Client, VaultError> {
        let plain_loopback = crate::aws::split_endpoint(&cfg.address).is_ok_and(|(s, h, _)| {
            let host = h.rsplit_once(':').map_or(h.as_str(), |(a, _)| a);
            s == "http" && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
        });
        let Some(path) = &cfg.cacert else {
            if plain_loopback {
                static LOOPBACK: std::sync::OnceLock<Result<reqwest::Client, String>> =
                    std::sync::OnceLock::new();
                return LOOPBACK
                    .get_or_init(|| {
                        reqwest::Client::builder()
                            .connect_timeout(Duration::from_secs(10))
                            .timeout(Duration::from_secs(60))
                            .no_proxy()
                            .tls_built_in_root_certs(false)
                            .build()
                            .map_err(|e| format!("vault: the HTTP client: {e}"))
                    })
                    .clone()
                    .map_err(VaultError::plain);
            }
            return crate::aws::http_client().map_err(VaultError::plain);
        };
        if let Some(c) = self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
        {
            return Ok(c.clone());
        }
        let fail = |e: &dyn fmt::Display| VaultError::plain(format!("VAULT_CACERT {path}: {e}"));
        let pem = tokio::fs::read(path).await.map_err(|e| fail(&e))?;
        let cert = reqwest::Certificate::from_pem(&pem).map_err(|e| fail(&e))?;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .add_root_certificate(cert)
            .build()
            .map_err(|e| fail(&e))?;
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.clone(), client.clone());
        Ok(client)
    }

    /// One call: `method` on `/v1/<path>` (+ `query`), with the token
    /// and the namespace when given. `(status, JSON body or null)`.
    async fn send(
        &self,
        cfg: &VaultConfig,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        token: Option<&Token>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), VaultError> {
        let client = self.client(cfg).await?;
        let mut url = format!("{}/v1/{path}", cfg.address);
        if !query.is_empty() {
            let q: Vec<String> = query
                .iter()
                .map(|(k, v)| format!("{k}={}", sigv4::uri_encode(v, false)))
                .collect();
            url.push('?');
            url.push_str(&q.join("&"));
        }
        let m = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| VaultError::plain(e.to_string()))?;
        let mut rb = client.request(m, url).header("X-Vault-Request", "true");
        if let Some(t) = token {
            rb = rb.header("X-Vault-Token", &t.secret);
        }
        if let Some(ns) = &cfg.namespace {
            rb = rb.header("X-Vault-Namespace", ns);
        }
        if let Some(b) = body {
            rb = rb
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let what = format!("{method} {path}");
        let fail = |e: reqwest::Error| {
            VaultError::plain(format!(
                "vault {what}: the request failed: {}",
                e.without_url()
            ))
        };
        let mut resp = rb.send().await.map_err(fail)?;
        let status = resp.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(fail)? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > BODY_LIMIT {
                return Err(VaultError {
                    status: Some(status),
                    text: format!("vault {what}: the answer is over 16 MB"),
                });
            }
        }
        let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok((status, v))
    }

    /// A token for `cfg`'s role with `a`'s credentials: the held one,
    /// renewed, or a new login (`fresh`: always a new login).
    pub async fn token(
        &self,
        cfg: &VaultConfig,
        a: &Access,
        fresh: bool,
    ) -> Result<Token, VaultError> {
        let role = cfg.role.clone().map_err(VaultError::plain)?;
        let key = Self::key(&a.env, cfg, &role);
        let mut map = self.tokens.lock().await;
        if fresh {
            map.remove(&key);
        }
        if let Some(t) = map.get(&key).cloned() {
            let now = self.now();
            if t.fresh_at(now) {
                return Ok(t);
            }
            map.remove(&key);
            if t.renewable
                && t.alive_at(now)
                && let Ok(n) = self.renew(cfg, &t).await
                && (n.lease.is_zero() || n.lease > LEASE_MARGIN)
            {
                map.insert(key, n.clone());
                return Ok(n);
            }
        }
        let t = self.login(cfg, &role, a).await?;
        map.insert(key, t.clone());
        Ok(t)
    }

    fn token_of(&self, v: &Value, old: Option<&Token>) -> Option<Token> {
        let auth = v.get("auth")?;
        let secret = match auth.get("client_token").and_then(Value::as_str) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => old?.secret.clone(),
        };
        Some(Token {
            secret,
            lease: Duration::from_secs(
                auth.get("lease_duration")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            ),
            renewable: auth
                .get("renewable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            obtained: self.now(),
        })
    }

    async fn login(&self, cfg: &VaultConfig, role: &str, a: &Access) -> Result<Token, VaultError> {
        let creds = a.creds().map_err(VaultError::plain)?;
        let req = login_request(cfg, role, creds, &AmzTime::at(SystemTime::now()));
        self.logins.fetch_add(1, Ordering::Relaxed);
        let (status, v) = self
            .send(cfg, "POST", &req.path, &[], None, Some(&req.body))
            .await?;
        let where_ = format!("auth/{}, role {role}", cfg.mount);
        if status != 200 {
            return Err(VaultError {
                status: Some(status),
                text: format!("vault login {status} ({where_}): {}", errors_of(&v)),
            });
        }
        self.token_of(&v, None).ok_or_else(|| VaultError {
            status: Some(status),
            text: format!("vault login ({where_}): the answer has no auth.client_token"),
        })
    }

    async fn renew(&self, cfg: &VaultConfig, t: &Token) -> Result<Token, VaultError> {
        self.renewals.fetch_add(1, Ordering::Relaxed);
        let (status, v) = self
            .send(
                cfg,
                "POST",
                "auth/token/renew-self",
                &[],
                Some(t),
                Some(&json!({})),
            )
            .await?;
        if status != 200 {
            return Err(VaultError {
                status: Some(status),
                text: format!("vault renew-self {status}: {}", errors_of(&v)),
            });
        }
        self.token_of(&v, Some(t))
            .ok_or_else(|| VaultError::plain("vault renew-self: no auth in the answer"))
    }

    fn failed(cfg: &VaultConfig, what: &str, status: u16, v: &Value) -> VaultError {
        VaultError {
            status: Some(status),
            text: format!(
                "vault {status} {what}: {} (role {})",
                errors_of(v),
                cfg.role_label()
            ),
        }
    }

    /// `LIST <kv>/metadata/<path>` (`path` empty or ending `/`): the
    /// names under it, folders ending `/`. A 404 is an empty folder.
    pub async fn list(
        &self,
        cfg: &VaultConfig,
        a: &Access,
        path: &str,
    ) -> Result<Vec<String>, VaultError> {
        let t = self.token(cfg, a, false).await?;
        let p = format!("{}/metadata/{}", cfg.kv, enc_path(path));
        let (status, v) = self
            .send(cfg, "GET", &p, &[("list", "true")], Some(&t), None)
            .await?;
        match status {
            200 => Ok(v
                .pointer("/data/keys")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()),
            404 => Ok(Vec::new()),
            s => Err(Self::failed(
                cfg,
                &format!("LIST {}/metadata/{path}", cfg.kv),
                s,
                &v,
            )),
        }
    }

    /// `GET <kv>/data/<path>` (`version`: an older one).
    pub async fn read(
        &self,
        cfg: &VaultConfig,
        a: &Access,
        path: &str,
        version: Option<u64>,
    ) -> Result<SecretData, VaultError> {
        let t = self.token(cfg, a, false).await?;
        let p = format!("{}/data/{}", cfg.kv, enc_path(path));
        let n = version.map(|n| n.to_string());
        let q: Vec<(&str, &str)> = n.iter().map(|n| ("version", n.as_str())).collect();
        let (status, v) = self.send(cfg, "GET", &p, &q, Some(&t), None).await?;
        match status {
            200 => Ok(parse_secret(&v)),
            // A deleted / destroyed version answers 404 with its metadata.
            404 if v.pointer("/data/metadata").is_some_and(Value::is_object) => {
                let mut d = parse_secret(&v);
                d.pairs.clear();
                if d.deleted.is_none() {
                    d.deleted = Some("deleted".into());
                }
                Ok(d)
            }
            s => Err(Self::failed(
                cfg,
                &format!("GET {}/data/{path}", cfg.kv),
                s,
                &v,
            )),
        }
    }

    /// `GET <kv>/metadata/<path>`: its `data` (versions, current version,
    /// custom metadata - no values).
    pub async fn metadata(
        &self,
        cfg: &VaultConfig,
        a: &Access,
        path: &str,
    ) -> Result<Value, VaultError> {
        let t = self.token(cfg, a, false).await?;
        let p = format!("{}/metadata/{}", cfg.kv, enc_path(path));
        let (status, v) = self.send(cfg, "GET", &p, &[], Some(&t), None).await?;
        match status {
            200 => Ok(v.get("data").cloned().unwrap_or(Value::Null)),
            s => Err(Self::failed(
                cfg,
                &format!("GET {}/metadata/{path}", cfg.kv),
                s,
                &v,
            )),
        }
    }
}

/// `metadata.current_version` and the version numbers it lists.
pub fn versions_of(meta: &Value) -> (Option<u64>, Vec<u64>) {
    let current = meta.get("current_version").and_then(Value::as_u64);
    let mut all: Vec<u64> = meta
        .get("versions")
        .and_then(Value::as_object)
        .map(|o| o.keys().filter_map(|k| k.parse().ok()).collect())
        .unwrap_or_default();
    all.sort_unstable();
    (current, all)
}

#[cfg(test)]
mod tests;
