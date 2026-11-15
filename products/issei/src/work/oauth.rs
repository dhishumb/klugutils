//! An OAuth 2 token for the story API: the client credentials grant
//! against a token endpoint, the token kept in the store's `tokens`
//! table until it expires, so one token serves every call, in this
//! process and the next ([`token`]; the staleness rule is
//! [`CachedToken::still_good`]). The request shapes and the response
//! reader are copied from kludge's `kludge-oauth` crate (MIT), minus
//! its profile-key presets and its password grant, and the cache is
//! kludge's HTTP-tab token table in SQLite: issei has one endpoint, set
//! in Settings (*token: …*), with a client id and secret. An endpoint
//! that wants another `grant_type` or more fields gets them from
//! *token: extra*.
//!
//! Nothing here logs or prints a secret or a token: `Debug` masks them,
//! and an error the server echoed is scrubbed of the client secret
//! before it is shown.

use std::{fmt, path::Path};

use crate::{
    config::WorkConfig,
    db::{CachedToken, Db, now_secs},
};

/// What a secret or a token is drawn as.
pub const MASK: &str = "********";

/// The token lifetime when the answer has no `expires_in`.
pub const DEFAULT_TTL_SECS: u64 = 3600;

/// The `grant_type` sent (an extra of that name replaces it).
pub const GRANT_TYPE: &str = "client_credentials";

/// How the token request's body is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload {
    /// `application/x-www-form-urlencoded` (RFC 6749).
    Form,
    /// A JSON object with the same fields.
    Json,
}

/// The token endpoint and its credentials, from Settings. `Debug`
/// masks the secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenConfig {
    url: String,
    payload: Payload,
    client_id: String,
    client_secret: String,
    scope: String,
    audience: String,
    /// `token: extra`'s body fields.
    extra: Vec<(String, String)>,
    ttl_secs: u64,
}

impl fmt::Debug for TokenConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mask = |s: &str| if s.is_empty() { "" } else { MASK };
        let extra: Vec<(&str, &str)> = self.extra.iter().map(|(k, _)| (k.as_str(), MASK)).collect();
        f.debug_struct("TokenConfig")
            .field("url", &self.url)
            .field("payload", &self.payload)
            .field("client_id", &self.client_id)
            .field("client_secret", &mask(&self.client_secret))
            .field("scope", &self.scope)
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
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl fmt::Debug for TokenRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenRequest")
            .field("url", &self.url)
            .field("headers", &self.headers)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .finish()
    }
}

/// A token endpoint's answer. `Debug` masks the token.
#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub access_token: String,
    /// Seconds; `None` = the server gave none.
    pub expires_in: Option<u64>,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("access_token", &MASK)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// `k=v,k2=v2` → pairs: `\,` is a literal comma, blank items are
/// skipped, keys and values are trimmed. An item without `=` is an
/// error naming it.
pub fn parse_extra(s: &str) -> Result<Vec<(String, String)>, String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&',') {
            cur.push(',');
            chars.next();
        } else if c == ',' {
            items.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    items.push(cur);
    items
        .into_iter()
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty())
        .map(|i| match i.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => {
                Ok((k.trim().to_string(), v.trim().to_string()))
            }
            _ => Err(format!("token: extra: `{i}` is not key=value")),
        })
        .collect()
}

impl TokenConfig {
    /// Whether Settings name a token endpoint at all.
    pub fn is_set(cfg: &WorkConfig) -> bool {
        !cfg.token_url.trim().is_empty()
    }

    /// The endpoint from Settings; an error names the setting to fill.
    pub fn from_work(cfg: &WorkConfig) -> Result<Self, String> {
        let url = cfg.token_url.trim().to_string();
        if url.is_empty() {
            return Err("set token: url in Settings".into());
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err("token: url must start with http:// or https://".into());
        }
        let payload = match cfg.token_payload.trim() {
            "" | "form" => Payload::Form,
            "json" => Payload::Json,
            _ => return Err("token: payload must be form or json".into()),
        };
        let client_id = cfg.token_client_id.trim().to_string();
        if client_id.is_empty() {
            return Err("set token: client id in Settings".into());
        }
        let client_secret = cfg.token_client_secret.trim().to_string();
        if client_secret.is_empty() {
            return Err("set token: client secret in Settings".into());
        }
        Ok(Self {
            url,
            payload,
            client_id,
            client_secret,
            scope: cfg.token_scope.trim().to_string(),
            audience: cfg.token_audience.trim().to_string(),
            extra: parse_extra(&cfg.token_extra)?,
            ttl_secs: DEFAULT_TTL_SECS,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// `host[:port]` of the endpoint, for a status line that names it
    /// without its path.
    pub fn host(&self) -> String {
        host_of(&self.url)
    }

    /// The body fields: `grant_type`, the client, scope / audience when
    /// set, then the extras (an extra with a standard name replaces it).
    fn body_fields(&self) -> Vec<(String, String)> {
        let mut fields: Vec<(String, String)> = vec![
            ("grant_type".into(), GRANT_TYPE.into()),
            ("client_id".into(), self.client_id.clone()),
        ];
        if !self.client_secret.is_empty() {
            fields.push(("client_secret".into(), self.client_secret.clone()));
        }
        if !self.scope.is_empty() {
            fields.push(("scope".into(), self.scope.clone()));
        }
        if !self.audience.is_empty() {
            fields.push(("audience".into(), self.audience.clone()));
        }
        for (k, v) in &self.extra {
            fields.retain(|(fk, _)| fk != k);
            fields.push((k.clone(), v.clone()));
        }
        fields
    }

    /// The token request.
    pub fn request(&self) -> TokenRequest {
        let fields = self.body_fields();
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
            headers: vec![
                ("Content-Type".into(), ct.into()),
                ("Accept".into(), "application/json".into()),
            ],
            body,
        }
    }

    /// Read the token endpoint's answer; no `expires_in` = the TTL.
    pub fn parse_response(&self, body: &[u8]) -> Result<Token, String> {
        let mut t = parse_token_response(body)?;
        if t.expires_in.is_none() {
            t.expires_in = Some(self.ttl_secs);
        }
        Ok(t)
    }

    /// `text` with the client secret and every extra value replaced by
    /// [`MASK`] (an error the server echoed).
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        let secrets = std::iter::once(&self.client_secret).chain(self.extra.iter().map(|(_, v)| v));
        for s in secrets {
            if s.len() >= 3 {
                out = out.replace(s.as_str(), MASK);
            }
        }
        out
    }

    /// What the store's `tokens` table keys a token by: everything but
    /// the secrets, which change the token only along with these.
    pub fn cache_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.url, self.client_id, self.scope, self.audience
        )
    }
}

/// Read a standard OAuth token answer (`access_token`, `expires_in` as a
/// number or numeric text). An `error` answer and a malformed one are
/// errors that never quote the body.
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
    Ok(Token {
        access_token,
        expires_in,
    })
}

/// `host[:port]` of a URL (`""` when it has none).
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..end]
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(&rest[..end])
        .to_string()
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

/// POST the token request; the body of a 2xx answer. Errors keep the
/// status and the server's OAuth `error` (scrubbed), never the body.
async fn send(
    client: &reqwest::Client,
    cfg: &TokenConfig,
    req: TokenRequest,
) -> Result<Vec<u8>, String> {
    let mut b = client.post(&req.url).body(req.body);
    for (k, v) in &req.headers {
        b = b.header(k, v);
    }
    let resp = b
        .send()
        .await
        .map_err(|e| cfg.scrub(&format!("token request: {e}")))?;
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("token response: {e}"))?
        .to_vec();
    if !status.is_success() {
        let why = parse_token_response(&bytes)
            .err()
            .filter(|e| e.starts_with("token endpoint:"))
            .map(|e| format!(" ({})", cfg.scrub(&e)))
            .unwrap_or_default();
        return Err(format!(
            "token endpoint answered {}{why}: check the token: … settings",
            status.as_u16()
        ));
    }
    Ok(bytes)
}

/// One fetch at a time: a second call that arrives while a token is
/// being fetched waits and finds the first one's token in the store.
static IN_FLIGHT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A token in hand: the one from the store, or one fetched now.
/// `Debug` masks it.
#[derive(Clone, PartialEq, Eq)]
pub struct Obtained {
    pub access_token: String,
    /// Fetched from the endpoint in this call (else the store's).
    pub fetched: bool,
    /// Unix seconds; 0 = no expiry known.
    pub expires_at: i64,
}

impl fmt::Debug for Obtained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Obtained")
            .field("access_token", &MASK)
            .field("fetched", &self.fetched)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl Obtained {
    /// Seconds left at `now` (none when no expiry is known).
    pub fn expires_in(&self, now: i64) -> Option<i64> {
        (self.expires_at > 0).then(|| (self.expires_at - now).max(0))
    }
}

/// A bearer token for `cfg`: the one in the store under `store` while
/// it is good ([`CachedToken::still_good`]), else a fresh one from the
/// endpoint, written to the store. `refresh` skips the store's and
/// always fetches. Without a store (headless tests) every call fetches.
pub async fn obtain(
    client: &reqwest::Client,
    cfg: &TokenConfig,
    store: Option<&Path>,
    refresh: bool,
) -> Result<Obtained, String> {
    let _one = IN_FLIGHT.lock().await;
    let key = cfg.cache_key();
    let db = match store {
        Some(root) => Some(Db::open(root).map_err(|e| format!("open the store: {e:#}"))?),
        None => None,
    };
    if !refresh
        && let Some(db) = &db
        && let Some(t) = db
            .token_take(&key, now_secs())
            .map_err(|e| format!("read the token: {e:#}"))?
    {
        return Ok(Obtained {
            access_token: t.access_token,
            fetched: false,
            expires_at: t.expires_at,
        });
    }
    let bytes = send(client, cfg, cfg.request()).await?;
    let t = cfg.parse_response(&bytes)?;
    let now = now_secs();
    let cached = CachedToken {
        access_token: t.access_token,
        expires_at: t
            .expires_in
            .map(|s| now + i64::try_from(s).unwrap_or(i64::MAX - now))
            .unwrap_or(0),
        fetched_at: now,
    };
    if let Some(db) = &db
        && let Err(e) = db.token_set(&key, &cached)
    {
        tracing::warn!("the token was not kept: {e:#}");
    }
    Ok(Obtained {
        access_token: cached.access_token,
        fetched: true,
        expires_at: cached.expires_at,
    })
}

/// [`obtain`] without a refresh: the token and whether it was fetched
/// now.
pub async fn token(
    client: &reqwest::Client,
    cfg: &TokenConfig,
    store: Option<&Path>,
) -> Result<(String, bool), String> {
    let t = obtain(client, cfg, store, false).await?;
    Ok((t.access_token, t.fetched))
}

/// Drop the stored token for `cfg` (a 401 from the API).
pub fn forget(cfg: &TokenConfig, store: Option<&Path>) {
    let Some(root) = store else { return };
    match Db::open(root) {
        Ok(db) => {
            if let Err(e) = db.token_forget(&cfg.cache_key()) {
                tracing::warn!("the token was not dropped: {e:#}");
            }
        }
        Err(e) => tracing::warn!("open the store: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> WorkConfig {
        WorkConfig {
            token_url: "https://login.example.com/oauth2/token".into(),
            token_client_id: "cid".into(),
            token_client_secret: "s3cret".into(),
            token_scope: "api.read".into(),
            ..WorkConfig::default()
        }
    }

    #[test]
    fn client_credentials_form_request() {
        let c = TokenConfig::from_work(&cfg()).unwrap();
        let r = c.request();
        assert_eq!(r.url, "https://login.example.com/oauth2/token");
        assert_eq!(
            r.body,
            "grant_type=client_credentials&client_id=cid&client_secret=s3cret&scope=api.read"
        );
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "Content-Type" && v == "application/x-www-form-urlencoded")
        );
        // Debug never shows the secret; scrub removes it from text.
        assert!(!format!("{c:?}").contains("s3cret"));
        assert!(!format!("{r:?}").contains("s3cret"));
        assert_eq!(c.scrub("bad s3cret here"), "bad ******** here");
    }

    #[test]
    fn json_payload_and_extras() {
        let mut w = cfg();
        w.token_payload = "json".into();
        w.token_audience = "aud".into();
        w.token_extra = "resource=r1,scope=other\\,one,grant_type=urn:esg".into();
        let c = TokenConfig::from_work(&w).unwrap();
        let r = c.request();
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["grant_type"], "urn:esg", "an extra renames the grant");
        assert_eq!(v["client_id"], "cid");
        assert_eq!(v["audience"], "aud");
        assert_eq!(v["resource"], "r1");
        assert_eq!(
            v["scope"], "other,one",
            "an extra replaces the standard field"
        );
    }

    #[test]
    fn missing_settings_are_named() {
        let mut w = cfg();
        w.token_url.clear();
        assert_eq!(
            TokenConfig::from_work(&w).unwrap_err(),
            "set token: url in Settings"
        );
        let mut w = cfg();
        w.token_client_secret.clear();
        assert!(
            TokenConfig::from_work(&w)
                .unwrap_err()
                .contains("client secret")
        );
        let mut w = cfg();
        w.token_extra = "novalue".into();
        assert!(
            TokenConfig::from_work(&w)
                .unwrap_err()
                .contains("key=value")
        );
        assert!(!TokenConfig::is_set(&WorkConfig::default()));
    }

    #[test]
    fn token_responses() {
        let t = parse_token_response(br#"{"access_token":"abc","expires_in":"120"}"#).unwrap();
        assert_eq!(t.access_token, "abc");
        assert_eq!(t.expires_in, Some(120));
        assert!(!format!("{t:?}").contains("abc"));
        let c = TokenConfig::from_work(&cfg()).unwrap();
        assert_eq!(
            c.parse_response(br#"{"access_token":"abc"}"#)
                .unwrap()
                .expires_in,
            Some(DEFAULT_TTL_SECS)
        );
        assert_eq!(
            parse_token_response(br#"{"error":"invalid_client","error_description":"nope"}"#)
                .unwrap_err(),
            "token endpoint: invalid_client: nope"
        );
        assert!(
            parse_token_response(b"<html>")
                .unwrap_err()
                .contains("not JSON")
        );
        assert!(
            parse_token_response(b"{}")
                .unwrap_err()
                .contains("no access_token")
        );
    }

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn hosts_and_expiry() {
        assert_eq!(
            host_of("https://login.example.com:8443/oauth2/token"),
            "login.example.com:8443"
        );
        assert_eq!(host_of("http://u:p@127.0.0.1:9/x?y"), "127.0.0.1:9");
        assert_eq!(
            TokenConfig::from_work(&cfg()).unwrap().host(),
            "login.example.com"
        );
        let t = Obtained {
            access_token: "abc".into(),
            fetched: true,
            expires_at: 1000,
        };
        assert_eq!(t.expires_in(900), Some(100));
        assert_eq!(t.expires_in(2000), Some(0));
        assert_eq!(
            Obtained {
                expires_at: 0,
                ..t.clone()
            }
            .expires_in(1),
            None
        );
        assert!(!format!("{t:?}").contains("abc"));
    }
}
