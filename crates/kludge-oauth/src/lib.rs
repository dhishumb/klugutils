//! OAuth token presets: a token endpoint configured from profile keys
//! instead of the Auth form.
//!
//! There is no preset table. A preset **is** a key prefix in the HTTP
//! profile: every `<PREFIX>` (ASCII `[A-Z0-9_]+`) that has a non-empty
//! `<PREFIX>_OAUTH_CLIENT_ID`, `_OAUTH_URL` or `_OAUTH_HOST` is one
//! ([`discover`]). A request stores the prefix; at send time the HTTP tab
//! resolves it against the merged HTTP profile
//! ([`PresetConfig::from_profile`]), builds the token request
//! ([`PresetConfig::request`]), sends it itself (this crate has no HTTP
//! client), reads the answer ([`PresetConfig::parse_response`]) and
//! caches the token under [`PresetConfig::cache_key`].
//!
//! Profile keys, for prefix `JWT` (an empty value counts as absent):
//!
//! | key | required | default |
//! | --- | --- | --- |
//! | `JWT_OAUTH_CLIENT_ID` | always | |
//! | `JWT_OAUTH_URL` | this or `_HOST` | the token URL; wins over host + path |
//! | `JWT_OAUTH_HOST` | this or `_URL` | `https://` added to a bare host |
//! | `JWT_OAUTH_TOKEN_PATH` | no | `/oauth2/token` |
//! | `JWT_OAUTH_GRANT` | no | `password` when USERNAME and PASSWORD are set, else `client_credentials` |
//! | `JWT_OAUTH_CLIENT_SECRET` | client credentials | (password: optional) |
//! | `JWT_OAUTH_USERNAME` / `JWT_OAUTH_PASSWORD` | password | |
//! | `JWT_OAUTH_SCOPE` | no | none |
//! | `JWT_OAUTH_AUDIENCE` | no | none (sent as `audience`) |
//! | `JWT_OAUTH_PAYLOAD` | no | `form` (or `json`) |
//! | `JWT_OAUTH_EXTRA` | no | none: `k=v,k2=v2` (`\,` a comma, `{{KEY}}` a profile key) |
//! | `JWT_OAUTH_TTL_SECS` | no | `3600` (when the answer has no `expires_in`) |
//! | `JWT_OAUTH_NAME` | no | the prefix title-cased (display only) |
//! | `JWT_OAUTH_ORDER` | no | after the ordered ones (display order) |
//! | `JWT_OAUTH_EXTENDS` | no | none: another prefix this preset takes every key it does not set from |
//!
//! A preset with `_OAUTH_EXTENDS = B2B` inherits every key but `NAME`,
//! `ORDER` and `EXTENDS` from `B2B` (and on through `B2B`'s own
//! `EXTENDS`, at most [`MAX_EXTENDS_DEPTH`] hops): one endpoint and
//! client, one preset per service account.
//!
//! Nothing here reads the process environment: the inputs are the map
//! the caller passes. No `Debug` of a type here prints a secret or a
//! token.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sha2::{Digest, Sha256};

/// What a secret or a token is drawn as.
pub const MASK: &str = "********";

/// The token path when `<PREFIX>_OAUTH_TOKEN_PATH` is absent.
pub const DEFAULT_TOKEN_PATH: &str = "/oauth2/token";

/// The token lifetime when the answer has no `expires_in` and
/// `<PREFIX>_OAUTH_TTL_SECS` is absent.
pub const DEFAULT_TTL_SECS: u64 = 3600;

/// The key suffixes whose non-empty value makes a prefix a preset.
pub const TRIGGER_SUFFIXES: [&str; 4] = ["CLIENT_ID", "URL", "HOST", "EXTENDS"];

/// The most `_OAUTH_EXTENDS` hops a preset's chain may take.
pub const MAX_EXTENDS_DEPTH: usize = 8;

/// The suffixes a preset never takes from its base: display, and the
/// chain itself.
const NOT_INHERITED: [&str; 3] = ["NAME", "ORDER", "EXTENDS"];

/// The OAuth grant a preset runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    ClientCredentials,
    Password,
}

impl Grant {
    /// The `grant_type` value.
    pub fn grant_type(self) -> &'static str {
        match self {
            Self::ClientCredentials => "client_credentials",
            Self::Password => "password",
        }
    }
}

/// How the token request's body is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload {
    /// `application/x-www-form-urlencoded` (RFC 6749).
    Form,
    /// A JSON object with the same fields.
    Json,
}

/// A preset found in a profile: its key prefix and the name it is drawn
/// with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetId {
    /// `AZURE` for the `AZURE_OAUTH_*` keys; what a request stores.
    pub prefix: String,
    /// `<PREFIX>_OAUTH_NAME`, else the prefix title-cased.
    pub name: String,
}

/// The profile key `<PREFIX>_OAUTH_<suffix>`.
pub fn key(prefix: &str, suffix: &str) -> String {
    format!("{prefix}_OAUTH_{suffix}")
}

/// Whether `s` is a valid key prefix: non-empty ASCII `[A-Z0-9_]`.
pub fn is_prefix(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// `stored` (a request's preset, any case) as a key prefix, or `None`
/// when it can't be one.
pub fn normalize_prefix(stored: &str) -> Option<String> {
    let p = stored.trim().to_ascii_uppercase();
    is_prefix(&p).then_some(p)
}

/// The prefix title-cased per `_`-separated word: a word with a digit or
/// of at most 3 characters stays as it is (`B2B`, `JWT`, `DX`), the rest
/// get one capital (`AZURE` -> `Azure`); words are joined with a space.
pub fn title_case(prefix: &str) -> String {
    prefix
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.len() <= 3 || w.bytes().any(|b| b.is_ascii_digit()) {
                w.to_string()
            } else {
                let lower = w.to_ascii_lowercase();
                let mut c = lower.chars();
                match c.next() {
                    Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The name preset `prefix` is drawn with: `<PREFIX>_OAUTH_NAME`, else
/// [`title_case`].
pub fn display_name(prefix: &str, vars: &BTreeMap<String, String>) -> String {
    get(vars, &key(prefix, "NAME")).unwrap_or_else(|| title_case(prefix))
}

/// Every preset in `vars`: each valid prefix with a non-empty
/// `_OAUTH_CLIENT_ID`, `_OAUTH_URL`, `_OAUTH_HOST` or `_OAUTH_EXTENDS`,
/// ordered by `_OAUTH_ORDER` (an integer; absent or unreadable ones go
/// last) and then by display name. A base another preset extends is left
/// out while it is only a template (resolving it misses a key).
pub fn discover(vars: &BTreeMap<String, String>) -> Vec<PresetId> {
    let mut prefixes: BTreeSet<String> = BTreeSet::new();
    for (k, v) in vars {
        if v.trim().is_empty() {
            continue;
        }
        let Some(head) = TRIGGER_SUFFIXES
            .iter()
            .find_map(|s| k.strip_suffix(s).and_then(|h| h.strip_suffix("_OAUTH_")))
        else {
            continue;
        };
        if is_prefix(head) && !prefixes.contains(head) {
            prefixes.insert(head.to_string());
        }
    }
    // A base another discovered preset extends: listed only when it is a
    // preset in its own right. A `Missing` key hides it (a template); an
    // `Invalid` one keeps it, so a cycle or a bad value stays visible.
    let bases: BTreeSet<String> = prefixes
        .iter()
        .filter_map(|p| {
            get(vars, &key(p, "EXTENDS"))
                .and_then(|b| normalize_prefix(&b))
                .filter(|b| b != p)
        })
        .collect();
    prefixes.retain(|p| {
        !bases.contains(p)
            || !matches!(
                PresetConfig::from_profile(p, vars),
                Err(PresetError::Missing { .. })
            )
    });
    let mut out: Vec<(Option<i64>, PresetId)> = prefixes
        .into_iter()
        .map(|prefix| {
            let order = get(vars, &key(&prefix, "ORDER")).and_then(|o| o.parse().ok());
            let name = display_name(&prefix, vars);
            (order, PresetId { prefix, name })
        })
        .collect();
    out.sort_by(|(oa, a), (ob, b)| {
        (oa.is_none(), oa, a.name.to_ascii_lowercase(), &a.prefix).cmp(&(
            ob.is_none(),
            ob,
            b.name.to_ascii_lowercase(),
            &b.prefix,
        ))
    });
    out.into_iter().map(|(_, id)| id).collect()
}

/// Why a preset can't be used. `Display` is what the HTTP tab shows after
/// `preset <name>: `; it names the key, never its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetError {
    /// A required key is absent (or blank).
    Missing { preset: String, key: String },
    /// A key holds a value the engine can't use; `expected` says what
    /// it takes.
    Invalid {
        preset: String,
        key: String,
        expected: &'static str,
    },
    /// The stored preset can't be a key prefix.
    BadName(String),
}

impl PresetError {
    /// The key the user has to set ("" for a bad name).
    pub fn key(&self) -> &str {
        match self {
            Self::Missing { key, .. } | Self::Invalid { key, .. } => key,
            Self::BadName(_) => "",
        }
    }
}

impl fmt::Display for PresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { key, .. } => write!(f, "set {key} in the HTTP profile"),
            Self::Invalid { key, expected, .. } => {
                write!(f, "set {key} to {expected} in the HTTP profile")
            }
            Self::BadName(n) => write!(f, "no token preset named `{n}`"),
        }
    }
}

impl std::error::Error for PresetError {}

/// A preset resolved against a profile: everything its token request
/// needs. `Debug` masks the secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct PresetConfig {
    prefix: String,
    name: String,
    grant: Grant,
    payload: Payload,
    url: String,
    client_id: String,
    client_secret: String,
    scope: String,
    username: String,
    password: String,
    audience: String,
    /// `_OAUTH_EXTRA`'s body fields, resolved.
    extra: Vec<(String, String)>,
    ttl_secs: u64,
}

impl fmt::Debug for PresetConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mask = |s: &str| if s.is_empty() { "" } else { MASK };
        let extra: Vec<(&str, &str)> = self.extra.iter().map(|(k, _)| (k.as_str(), MASK)).collect();
        f.debug_struct("PresetConfig")
            .field("prefix", &self.prefix)
            .field("name", &self.name)
            .field("grant", &self.grant)
            .field("payload", &self.payload)
            .field("url", &self.url)
            .field("client_id", &self.client_id)
            .field("client_secret", &mask(&self.client_secret))
            .field("scope", &self.scope)
            .field("username", &self.username)
            .field("password", &mask(&self.password))
            .field("audience", &self.audience)
            .field("extra", &extra)
            .field("ttl_secs", &self.ttl_secs)
            .finish()
    }
}

/// An HTTP request for the caller to send. `Debug` masks the body.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenRequest {
    pub url: String,
    pub method: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl fmt::Debug for TokenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenRequest")
            .field("url", &self.url)
            .field("method", &self.method)
            .field("headers", &self.headers)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .finish()
    }
}

/// A token endpoint's answer. `Debug` masks both tokens.
#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub access_token: String,
    /// Seconds; `None` = the server gave none.
    pub expires_in: Option<u64>,
    pub refresh_token: Option<String>,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("access_token", &MASK)
            .field("expires_in", &self.expires_in)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| MASK))
            .finish()
    }
}

/// `value` of `key` in `vars`, trimmed; empty = absent.
fn get(vars: &BTreeMap<String, String>, key: &str) -> Option<String> {
    vars.get(key)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `host` + `path`, one `/` between; `https://` in front of a bare host.
fn join_url(host: &str, path: &str) -> String {
    let host = host.trim_end_matches('/');
    let host = if host.contains("://") {
        host.to_string()
    } else {
        format!("https://{host}")
    };
    format!("{host}/{}", path.trim_start_matches('/'))
}

/// Why `_OAUTH_EXTRA` can't be read: a malformed item, or a `{{KEY}}`
/// that names an absent key.
enum ExtraError {
    Malformed,
    Missing(String),
}

/// `k=v,k2=v2` -> pairs: `\,` is a literal comma, blank items are
/// skipped, keys and values are trimmed, and `{{KEY}}` in a value is
/// `resolve(KEY)` (`Err(key)`: the key to ask for).
fn parse_extra(
    text: &str,
    resolve: &dyn Fn(&str) -> Result<String, String>,
) -> Result<Vec<(String, String)>, ExtraError> {
    let mut items = vec![String::new()];
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&',') => {
                chars.next();
                items.last_mut().unwrap().push(',');
            }
            ',' => items.push(String::new()),
            c => items.last_mut().unwrap().push(c),
        }
    }
    let mut out = Vec::new();
    for item in items {
        if item.trim().is_empty() {
            continue;
        }
        let (k, v) = item.split_once('=').ok_or(ExtraError::Malformed)?;
        let k = k.trim();
        if k.is_empty() {
            return Err(ExtraError::Malformed);
        }
        out.push((k.to_string(), substitute(v.trim(), resolve)?));
    }
    Ok(out)
}

/// `{{KEY}}` -> `resolve(KEY)` (absent: the error names the key it gives).
fn substitute(
    v: &str,
    resolve: &dyn Fn(&str) -> Result<String, String>,
) -> Result<String, ExtraError> {
    let mut out = String::new();
    let mut rest = v;
    while let Some(i) = rest.find("{{") {
        let Some(j) = rest[i + 2..].find("}}") else {
            break;
        };
        out.push_str(&rest[..i]);
        let name = rest[i + 2..i + 2 + j].trim();
        out.push_str(&resolve(name).map_err(ExtraError::Missing)?);
        rest = &rest[i + 2 + j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Why a preset's `_OAUTH_EXTENDS` chain can't be followed: the key
/// holding the bad value, and what it takes.
struct ChainError {
    key: String,
    expected: &'static str,
}

/// `p` and every base its `_OAUTH_EXTENDS` names, nearest first; each
/// preset's own `EXTENDS` names the next. A target that is not a prefix,
/// one already in the chain, or a hop past [`MAX_EXTENDS_DEPTH`] is an
/// error naming the `EXTENDS` key that holds it.
fn extends_chain(p: &str, vars: &BTreeMap<String, String>) -> Result<Vec<String>, ChainError> {
    let mut chain = vec![p.to_string()];
    loop {
        let cur = chain.last().unwrap();
        let k = key(cur, "EXTENDS");
        let Some(target) = get(vars, &k) else {
            return Ok(chain);
        };
        let Some(base) = normalize_prefix(&target) else {
            return Err(ChainError {
                key: k,
                expected: "a preset prefix",
            });
        };
        if chain.contains(&base) || chain.len() > MAX_EXTENDS_DEPTH {
            return Err(ChainError {
                key: k,
                expected: "a preset that does not extend back to it",
            });
        }
        chain.push(base);
    }
}

/// `suffix` for the preset whose chain is `chain`: its own key, else the
/// nearest base's (`NAME` / `ORDER` / `EXTENDS`: its own only).
fn lookup(chain: &[String], vars: &BTreeMap<String, String>, suffix: &str) -> Option<String> {
    if NOT_INHERITED.contains(&suffix) {
        return get(vars, &key(&chain[0], suffix));
    }
    chain.iter().find_map(|p| get(vars, &key(p, suffix)))
}

/// An `EXTRA` `{{name}}` for the preset whose chain is `chain`:
/// `<Q>_OAUTH_<S>` with `<Q>` in the chain is this preset's `<S>`
/// (through [`lookup`]; absent asks for this preset's key), any other
/// name a plain read of `vars` (absent asks for `name`).
fn resolve_ref(
    chain: &[String],
    vars: &BTreeMap<String, String>,
    name: &str,
) -> Result<String, String> {
    let suffix = chain.iter().find_map(|q| {
        name.strip_prefix(q.as_str())
            .and_then(|r| r.strip_prefix("_OAUTH_"))
            .filter(|s| !s.is_empty())
    });
    match suffix {
        Some(s) => lookup(chain, vars, s).ok_or_else(|| key(&chain[0], s)),
        None => get(vars, name).ok_or_else(|| name.to_string()),
    }
}

impl PresetConfig {
    /// Resolve preset `prefix` (any case) against `vars` (the merged HTTP
    /// profile), following its `_OAUTH_EXTENDS` chain for every key it
    /// does not set. Check order: EXTENDS, CLIENT_ID, URL (or HOST),
    /// GRANT, PAYLOAD, CLIENT_SECRET (client credentials) or USERNAME +
    /// PASSWORD (password), EXTRA, TTL_SECS; the first problem is the
    /// error, and it names this preset's key, never a base's.
    pub fn from_profile(
        prefix: &str,
        vars: &BTreeMap<String, String>,
    ) -> Result<PresetConfig, PresetError> {
        let Some(p) = normalize_prefix(prefix) else {
            return Err(PresetError::BadName(prefix.to_string()));
        };
        let k = |suffix: &str| key(&p, suffix);
        let missing = |suffix: &str| PresetError::Missing {
            preset: p.clone(),
            key: k(suffix),
        };
        let invalid = |suffix: &str, expected: &'static str| PresetError::Invalid {
            preset: p.clone(),
            key: k(suffix),
            expected,
        };
        let chain = extends_chain(&p, vars).map_err(|e| PresetError::Invalid {
            preset: p.clone(),
            key: e.key,
            expected: e.expected,
        })?;
        let look = |suffix: &str| lookup(&chain, vars, suffix);
        let client_id = look("CLIENT_ID").ok_or_else(|| missing("CLIENT_ID"))?;
        let url = match look("URL") {
            Some(u) => u,
            None => {
                let host = look("HOST").ok_or_else(|| missing("URL"))?;
                let path = look("TOKEN_PATH").unwrap_or_else(|| DEFAULT_TOKEN_PATH.to_string());
                join_url(&host, &path)
            }
        };
        let username = look("USERNAME");
        let password = look("PASSWORD");
        let grant = match look("GRANT").map(|g| g.to_ascii_lowercase()) {
            None if username.is_some() && password.is_some() => Grant::Password,
            None => Grant::ClientCredentials,
            Some(g) if g == "client_credentials" => Grant::ClientCredentials,
            Some(g) if g == "password" => Grant::Password,
            Some(_) => return Err(invalid("GRANT", "client_credentials or password")),
        };
        let payload = match look("PAYLOAD").map(|g| g.to_ascii_lowercase()) {
            None => Payload::Form,
            Some(v) if v == "form" => Payload::Form,
            Some(v) if v == "json" => Payload::Json,
            Some(_) => return Err(invalid("PAYLOAD", "form or json")),
        };
        let client_secret = look("CLIENT_SECRET");
        let (client_secret, username, password) = match grant {
            Grant::ClientCredentials => (
                client_secret.ok_or_else(|| missing("CLIENT_SECRET"))?,
                String::new(),
                String::new(),
            ),
            Grant::Password => (
                client_secret.unwrap_or_default(),
                username.ok_or_else(|| missing("USERNAME"))?,
                password.ok_or_else(|| missing("PASSWORD"))?,
            ),
        };
        let extra = match look("EXTRA") {
            None => Vec::new(),
            Some(t) => {
                parse_extra(&t, &|name| resolve_ref(&chain, vars, name)).map_err(|e| match e {
                    ExtraError::Malformed => invalid("EXTRA", "k=v,k2=v2"),
                    ExtraError::Missing(name) => PresetError::Missing {
                        preset: p.clone(),
                        key: name,
                    },
                })?
            }
        };
        let ttl_secs = match look("TTL_SECS") {
            None => DEFAULT_TTL_SECS,
            Some(t) => t
                .parse()
                .map_err(|_| invalid("TTL_SECS", "a number of seconds"))?,
        };
        Ok(PresetConfig {
            name: display_name(&p, vars),
            prefix: p.clone(),
            grant,
            payload,
            url,
            client_id,
            client_secret,
            scope: look("SCOPE").unwrap_or_default(),
            username,
            password,
            audience: look("AUDIENCE").unwrap_or_default(),
            extra,
            ttl_secs,
        })
    }

    /// The key prefix (`JWT`).
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// The display name ([`display_name`]).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The grant it runs.
    pub fn grant(&self) -> Grant {
        self.grant
    }

    /// How the body is encoded.
    pub fn payload(&self) -> Payload {
        self.payload
    }

    /// The token URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The resolved scope ("" = none).
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// The lifetime a token without `expires_in` gets.
    pub fn ttl_secs(&self) -> u64 {
        self.ttl_secs
    }

    fn body_fields(&self, grant: (&str, Vec<(String, String)>)) -> Vec<(String, String)> {
        let mut f = vec![("grant_type".to_string(), grant.0.to_string())];
        f.extend(grant.1);
        f.push(("client_id".into(), self.client_id.clone()));
        if !self.client_secret.is_empty() {
            f.push(("client_secret".into(), self.client_secret.clone()));
        }
        if !self.scope.is_empty() {
            f.push(("scope".into(), self.scope.clone()));
        }
        if !self.audience.is_empty() {
            f.push(("audience".into(), self.audience.clone()));
        }
        f.extend(self.extra.iter().cloned());
        f
    }

    fn build(&self, fields: Vec<(String, String)>) -> TokenRequest {
        let (ct, body) = match self.payload {
            Payload::Form => (
                "application/x-www-form-urlencoded",
                fields
                    .iter()
                    .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
                    .collect::<Vec<_>>()
                    .join("&"),
            ),
            Payload::Json => {
                let obj: serde_json::Map<String, serde_json::Value> = fields
                    .into_iter()
                    .map(|(k, v)| (k, serde_json::Value::String(v)))
                    .collect();
                (
                    "application/json",
                    serde_json::Value::Object(obj).to_string(),
                )
            }
        };
        TokenRequest {
            url: self.url.clone(),
            method: "POST",
            headers: vec![
                ("Content-Type".into(), ct.into()),
                ("Accept".into(), "application/json".into()),
            ],
            body,
        }
    }

    /// The token request the preset's grant makes.
    pub fn request(&self) -> TokenRequest {
        let grant = match self.grant {
            Grant::ClientCredentials => Vec::new(),
            Grant::Password => vec![
                ("username".into(), self.username.clone()),
                ("password".into(), self.password.clone()),
            ],
        };
        self.build(self.body_fields((self.grant.grant_type(), grant)))
    }

    /// The `refresh_token` grant for a token this preset got before.
    pub fn refresh_request(&self, refresh_token: &str) -> TokenRequest {
        let grant = vec![("refresh_token".to_string(), refresh_token.to_string())];
        self.build(self.body_fields(("refresh_token", grant)))
    }

    /// Read the token endpoint's answer; no `expires_in` = the preset's
    /// TTL ([`PresetConfig::ttl_secs`]).
    pub fn parse_response(&self, body: &[u8]) -> Result<Token, String> {
        let mut t = parse_token_response(body)?;
        if t.expires_in.is_none() {
            t.expires_in = Some(self.ttl_secs);
        }
        Ok(t)
    }

    /// `preset:<PREFIX>:<sha256 of every resolved input, secrets
    /// included>`: two configurations differing anywhere never share a
    /// token, equal ones do. Not for display.
    pub fn cache_key(&self) -> String {
        let mut h = Sha256::new();
        let grant = format!("{:?}", self.grant);
        let payload = format!("{:?}", self.payload);
        let ttl = self.ttl_secs.to_string();
        let mut part = |s: &str| {
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        };
        for s in [
            self.prefix.as_str(),
            grant.as_str(),
            payload.as_str(),
            &self.url,
            &self.client_id,
            &self.client_secret,
            &self.scope,
            &self.username,
            &self.password,
            &self.audience,
            &ttl,
        ] {
            part(s);
        }
        part(&self.extra.len().to_string());
        for (k, v) in &self.extra {
            part(k);
            part(v);
        }
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        format!("preset:{}:{hex}", self.prefix)
    }

    /// `text` with the client secret, the password and every `EXTRA`
    /// value replaced by [`MASK`] (an error the server echoed).
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        let secrets = [&self.client_secret, &self.password]
            .into_iter()
            .chain(self.extra.iter().map(|(_, v)| v));
        for s in secrets {
            if s.len() >= 3 {
                out = out.replace(s.as_str(), MASK);
            }
        }
        out
    }
}

/// Read a standard OAuth token answer (`access_token`, `expires_in` as a
/// number or numeric text, `refresh_token`). An `error` answer and a
/// malformed one are errors that never quote the body.
pub fn parse_token_response(body: &[u8]) -> Result<Token, String> {
    let v: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| format!("token response is not JSON ({} bytes)", body.len()))?;
    let Some(o) = v.as_object() else {
        return Err("token response is not a JSON object".into());
    };
    if let Some(e) = o.get("error").and_then(|e| e.as_str()) {
        let d = o
            .get("error_description")
            .and_then(|d| d.as_str())
            .map(|d| format!(": {d}"))
            .unwrap_or_default();
        return Err(format!("token endpoint: {e}{d}"));
    }
    let access_token = o
        .get("access_token")
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
        .ok_or("token response has no access_token")?
        .to_string();
    let expires_in = o.get("expires_in").and_then(|e| {
        e.as_u64()
            .or_else(|| e.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
            .or_else(|| e.as_str().and_then(|s| s.trim().parse().ok()))
    });
    let refresh_token = o
        .get("refresh_token")
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    Ok(Token {
        access_token,
        expires_in,
        refresh_token,
    })
}

/// `application/x-www-form-urlencoded` for one key or value.
fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests;
