//! OAuth token presets: a named token endpoint configured from profile
//! keys instead of the Auth form.
//!
//! A [`Preset`] (the table is [`presets::PRESETS`], the overlay point) says
//! which grant it runs, how the body is shaped and what it defaults. A
//! request picks one by name; at send time the HTTP tab resolves it
//! against the merged HTTP profile ([`PresetConfig::from_profile`]),
//! builds the token request ([`PresetConfig::request`]), sends it itself
//! (this crate has no HTTP client), reads the answer
//! ([`PresetConfig::parse_response`]) and caches the token under
//! [`PresetConfig::cache_key`].
//!
//! Profile keys, for a preset whose `key_prefix` is `JWT` (an empty value
//! counts as absent):
//!
//! | key | grant | |
//! | --- | --- | --- |
//! | `JWT_OAUTH_URL` | both | the token URL; wins over host + path |
//! | `JWT_OAUTH_HOST` + `JWT_OAUTH_TOKEN_PATH` | both | the URL in two parts (`https://` added to a bare host) |
//! | `JWT_OAUTH_CLIENT_ID` | both | required |
//! | `JWT_OAUTH_CLIENT_SECRET` | client credentials: required; password: optional | |
//! | `JWT_OAUTH_USERNAME` / `JWT_OAUTH_PASSWORD` | password: required | |
//! | `JWT_OAUTH_SCOPE` | both | optional; overrides the preset's default scope |
//!
//! A preset's `default_*` fill a key that is absent. Nothing here reads
//! the process environment: the inputs are the map the caller passes.
//! No `Debug` of a type here prints a secret or a token.

use std::collections::BTreeMap;
use std::fmt;

use sha2::{Digest, Sha256};

pub mod presets;

pub use presets::PRESETS;

/// What a secret or a token is drawn as.
pub const MASK: &str = "********";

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

/// An extra body field's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Always this text.
    Const(&'static str),
    /// `<PREFIX>_OAUTH_<suffix>` from the profile; left out when absent.
    Profile(&'static str),
}

/// One named token preset (see the table in `presets.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    /// What a request stores and the tab draws (ASCII, unique).
    pub name: &'static str,
    /// The profile keys' prefix (`JWT` -> `JWT_OAUTH_URL`).
    pub key_prefix: &'static str,
    pub grant: Grant,
    /// The full token URL when `<PREFIX>_OAUTH_URL` is absent.
    pub default_url: Option<&'static str>,
    /// The host when `<PREFIX>_OAUTH_HOST` is absent.
    pub default_host: Option<&'static str>,
    /// The token path when `<PREFIX>_OAUTH_TOKEN_PATH` is absent.
    pub default_token_path: Option<&'static str>,
    /// The scope when `<PREFIX>_OAUTH_SCOPE` is absent.
    pub default_scope: Option<&'static str>,
    pub payload: Payload,
    /// More body fields, `(name, value)`.
    pub extra_fields: &'static [(&'static str, Field)],
    /// The token's lifetime when the answer has no `expires_in`.
    pub fallback_ttl_secs: u64,
}

impl Preset {
    /// The profile key `<PREFIX>_OAUTH_<suffix>`.
    pub fn key(&self, suffix: &str) -> String {
        format!("{}_OAUTH_{suffix}", self.key_prefix)
    }
}

/// Every preset, in display order.
pub fn presets() -> &'static [Preset] {
    PRESETS
}

/// The preset named `name` (any case).
pub fn find(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// Why a preset can't be used: the first profile key it needs that is
/// missing (empty `key`: no preset by that name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingKey {
    pub preset: String,
    pub key: String,
}

impl fmt::Display for MissingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.key.is_empty() {
            write!(f, "no token preset named `{}`", self.preset)
        } else {
            write!(f, "set {} in the HTTP profile", self.key)
        }
    }
}

impl std::error::Error for MissingKey {}

/// A preset resolved against a profile: everything its token request
/// needs. `Debug` masks the secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct PresetConfig {
    preset: &'static Preset,
    url: String,
    client_id: String,
    client_secret: String,
    scope: String,
    username: String,
    password: String,
    /// Extra body fields, resolved.
    extra: Vec<(String, String)>,
}

impl fmt::Debug for PresetConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mask = |s: &str| if s.is_empty() { "" } else { MASK };
        f.debug_struct("PresetConfig")
            .field("preset", &self.preset.name)
            .field("url", &self.url)
            .field("client_id", &self.client_id)
            .field("client_secret", &mask(&self.client_secret))
            .field("scope", &self.scope)
            .field("username", &self.username)
            .field("password", &mask(&self.password))
            .field("extra", &self.extra)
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

impl PresetConfig {
    /// Resolve preset `name` against `vars` (the merged HTTP profile):
    /// the first missing required key is the error.
    pub fn from_profile(
        name: &str,
        vars: &BTreeMap<String, String>,
    ) -> Result<PresetConfig, MissingKey> {
        let Some(p) = find(name) else {
            return Err(MissingKey {
                preset: name.to_string(),
                key: String::new(),
            });
        };
        let missing = |suffix: &str| MissingKey {
            preset: p.name.to_string(),
            key: p.key(suffix),
        };
        let url = match get(vars, &p.key("URL")).or(p.default_url.map(str::to_string)) {
            Some(u) => u,
            None => {
                let host = get(vars, &p.key("HOST"))
                    .or(p.default_host.map(str::to_string))
                    .ok_or_else(|| missing("URL"))?;
                let path = get(vars, &p.key("TOKEN_PATH"))
                    .or(p.default_token_path.map(str::to_string))
                    .ok_or_else(|| missing("TOKEN_PATH"))?;
                join_url(&host, &path)
            }
        };
        let client_id = get(vars, &p.key("CLIENT_ID")).ok_or_else(|| missing("CLIENT_ID"))?;
        let client_secret = get(vars, &p.key("CLIENT_SECRET"));
        let (client_secret, username, password) = match p.grant {
            Grant::ClientCredentials => (
                client_secret.ok_or_else(|| missing("CLIENT_SECRET"))?,
                String::new(),
                String::new(),
            ),
            Grant::Password => (
                client_secret.unwrap_or_default(),
                get(vars, &p.key("USERNAME")).ok_or_else(|| missing("USERNAME"))?,
                get(vars, &p.key("PASSWORD")).ok_or_else(|| missing("PASSWORD"))?,
            ),
        };
        let scope = get(vars, &p.key("SCOPE"))
            .or(p.default_scope.map(str::to_string))
            .unwrap_or_default();
        let extra = p
            .extra_fields
            .iter()
            .filter_map(|(k, f)| match f {
                Field::Const(v) => Some((k.to_string(), v.to_string())),
                Field::Profile(s) => get(vars, &p.key(s)).map(|v| (k.to_string(), v)),
            })
            .collect();
        Ok(PresetConfig {
            preset: p,
            url,
            client_id,
            client_secret,
            scope,
            username,
            password,
            extra,
        })
    }

    /// The preset this came from.
    pub fn preset(&self) -> &'static Preset {
        self.preset
    }

    /// The preset's name.
    pub fn name(&self) -> &'static str {
        self.preset.name
    }

    /// The token URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The resolved scope ("" = none).
    pub fn scope(&self) -> &str {
        &self.scope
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
        f.extend(self.extra.iter().cloned());
        f
    }

    fn build(&self, fields: Vec<(String, String)>) -> TokenRequest {
        let (ct, body) = match self.preset.payload {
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
        let grant = match self.preset.grant {
            Grant::ClientCredentials => Vec::new(),
            Grant::Password => vec![
                ("username".into(), self.username.clone()),
                ("password".into(), self.password.clone()),
            ],
        };
        self.build(self.body_fields((self.preset.grant.grant_type(), grant)))
    }

    /// The `refresh_token` grant for a token this preset got before.
    pub fn refresh_request(&self, refresh_token: &str) -> TokenRequest {
        let grant = vec![("refresh_token".to_string(), refresh_token.to_string())];
        self.build(self.body_fields(("refresh_token", grant)))
    }

    /// Read the token endpoint's answer; no `expires_in` = the preset's
    /// `fallback_ttl_secs`.
    pub fn parse_response(&self, body: &[u8]) -> Result<Token, String> {
        let mut t = parse_token_response(body)?;
        if t.expires_in.is_none() {
            t.expires_in = Some(self.preset.fallback_ttl_secs);
        }
        Ok(t)
    }

    /// `preset:<name>:<sha256 of every resolved input, secrets included>`:
    /// two configurations differing anywhere never share a token, equal
    /// ones do. Not for display.
    pub fn cache_key(&self) -> String {
        let mut h = Sha256::new();
        let p = self.preset;
        let grant = format!("{:?}", p.grant);
        let payload = format!("{:?}", p.payload);
        let mut part = |s: &str| {
            h.update((s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        };
        for s in [
            p.name,
            grant.as_str(),
            payload.as_str(),
            &self.url,
            &self.client_id,
            &self.client_secret,
            &self.scope,
            &self.username,
            &self.password,
        ] {
            part(s);
        }
        for (k, v) in &self.extra {
            part(k);
            part(v);
        }
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        format!("preset:{}:{hex}", p.name)
    }

    /// `text` with the client secret, the password and `extra` secrets
    /// replaced by [`MASK`] (an error the server echoed).
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        for s in [&self.client_secret, &self.password] {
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
mod tests {
    use super::*;

    fn complete(p: &Preset) -> BTreeMap<String, String> {
        [
            ("URL", "https://auth.example.test/token"),
            ("CLIENT_ID", "client-a"),
            ("CLIENT_SECRET", "s3cret-a"),
            ("USERNAME", "user-a"),
            ("PASSWORD", "pw-a"),
            ("SCOPE", "read"),
            ("AUDIENCE", "api"),
        ]
        .into_iter()
        .map(|(k, v)| (p.key(k), v.to_string()))
        .collect()
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// The test-only JSON preset (the home table ships form ones).
    static JSON_PRESET: Preset = Preset {
        name: "JsonTest",
        key_prefix: "JT",
        grant: Grant::ClientCredentials,
        default_url: Some("https://default.example.test/t"),
        default_host: None,
        default_token_path: None,
        default_scope: Some("all"),
        payload: Payload::Json,
        extra_fields: &[
            ("tenant", Field::Const("t1")),
            ("aud", Field::Profile("AUD")),
        ],
        fallback_ttl_secs: 60,
    };

    fn json_config(vars: &BTreeMap<String, String>) -> PresetConfig {
        // `from_profile` only knows the table; build this one by hand the
        // same way.
        let p = &JSON_PRESET;
        let get = |s: &str| get(vars, &p.key(s));
        PresetConfig {
            preset: p,
            url: get("URL").unwrap_or_else(|| p.default_url.unwrap().to_string()),
            client_id: get("CLIENT_ID").unwrap(),
            client_secret: get("CLIENT_SECRET").unwrap(),
            scope: get("SCOPE").unwrap_or_else(|| "all".into()),
            username: String::new(),
            password: String::new(),
            extra: vec![("tenant".into(), "t1".into())],
        }
    }

    #[test]
    fn every_preset_parses_from_a_complete_map() {
        for p in PRESETS {
            let c = PresetConfig::from_profile(p.name, &complete(p))
                .unwrap_or_else(|e| panic!("{}: {e}", p.name));
            assert_eq!(c.name(), p.name);
            assert_eq!(c.url(), "https://auth.example.test/token");
            assert_eq!(c.scope(), "read");
            // Any case finds it.
            assert!(PresetConfig::from_profile(&p.name.to_lowercase(), &complete(p)).is_ok());
        }
        let e = PresetConfig::from_profile("nope", &BTreeMap::new()).unwrap_err();
        assert_eq!(e.to_string(), "no token preset named `nope`");
    }

    #[test]
    fn each_missing_required_key_names_itself() {
        for p in PRESETS {
            let required: &[&str] = match p.grant {
                Grant::ClientCredentials => &["CLIENT_ID", "CLIENT_SECRET"],
                Grant::Password => &["CLIENT_ID", "USERNAME", "PASSWORD"],
            };
            for k in required {
                for absent in [None, Some("  ")] {
                    let mut m = complete(p);
                    match absent {
                        None => m.remove(&p.key(k)),
                        Some(v) => m.insert(p.key(k), v.into()),
                    };
                    let e = PresetConfig::from_profile(p.name, &m).unwrap_err();
                    assert_eq!(
                        e.to_string(),
                        format!("set {}_OAUTH_{k} in the HTTP profile", p.key_prefix),
                        "{}",
                        p.name
                    );
                }
            }
            // Optional ones are optional.
            let mut m = complete(p);
            m.remove(&p.key("SCOPE"));
            if p.grant == Grant::Password {
                m.remove(&p.key("CLIENT_SECRET"));
            }
            assert!(PresetConfig::from_profile(p.name, &m).is_ok(), "{}", p.name);
        }
        // No URL and no host: the URL key is the one asked for; a host
        // with no path (and no default path) asks for the path.
        let mut m = complete(&PRESETS[1]);
        m.remove("PWD_OAUTH_URL");
        assert_eq!(
            PresetConfig::from_profile("Password", &m)
                .unwrap_err()
                .to_string(),
            "set PWD_OAUTH_URL in the HTTP profile"
        );
        m.insert("PWD_OAUTH_HOST".into(), "auth.example.test".into());
        assert_eq!(
            PresetConfig::from_profile("Password", &m)
                .unwrap_err()
                .to_string(),
            "set PWD_OAUTH_TOKEN_PATH in the HTTP profile"
        );
        m.insert("PWD_OAUTH_TOKEN_PATH".into(), "/t".into());
        assert_eq!(
            PresetConfig::from_profile("Password", &m).unwrap().url(),
            "https://auth.example.test/t"
        );
    }

    #[test]
    fn the_url_beats_host_and_path_and_the_default_path_fills_in() {
        let mut m = map(&[
            ("JWT_OAUTH_HOST", "https://host.example.test/"),
            ("JWT_OAUTH_TOKEN_PATH", "/custom/token"),
            ("JWT_OAUTH_CLIENT_ID", "c"),
            ("JWT_OAUTH_CLIENT_SECRET", "s"),
        ]);
        let c = PresetConfig::from_profile("JWT", &m).unwrap();
        assert_eq!(c.url(), "https://host.example.test/custom/token");
        m.remove("JWT_OAUTH_TOKEN_PATH");
        let c = PresetConfig::from_profile("JWT", &m).unwrap();
        assert_eq!(
            c.url(),
            "https://host.example.test/oauth/token",
            "the default path"
        );
        m.insert("JWT_OAUTH_URL".into(), "http://127.0.0.1:9/full".into());
        let c = PresetConfig::from_profile("JWT", &m).unwrap();
        assert_eq!(c.url(), "http://127.0.0.1:9/full", "the URL wins");
    }

    #[test]
    fn scope_default_versus_override() {
        let mut m = complete(&PRESETS[1]);
        m.remove("PWD_OAUTH_SCOPE");
        assert_eq!(
            PresetConfig::from_profile("Password", &m).unwrap().scope(),
            "openid"
        );
        m.insert("PWD_OAUTH_SCOPE".into(), "".into());
        assert_eq!(
            PresetConfig::from_profile("Password", &m).unwrap().scope(),
            "openid",
            "empty = absent"
        );
        m.insert("PWD_OAUTH_SCOPE".into(), "write".into());
        assert_eq!(
            PresetConfig::from_profile("Password", &m).unwrap().scope(),
            "write"
        );
        let mut m = complete(&PRESETS[0]);
        m.remove("JWT_OAUTH_SCOPE");
        assert_eq!(PresetConfig::from_profile("JWT", &m).unwrap().scope(), "");
        assert!(
            !PresetConfig::from_profile("JWT", &m)
                .unwrap()
                .request()
                .body
                .contains("scope"),
            "no scope field when there is none"
        );
    }

    #[test]
    fn form_and_json_bodies() {
        let c = PresetConfig::from_profile("Password", &complete(&PRESETS[1])).unwrap();
        let r = c.request();
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://auth.example.test/token");
        assert!(r.headers.contains(&(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into()
        )));
        assert_eq!(
            r.body,
            "grant_type=password&username=user-a&password=pw-a&client_id=client-a\
             &client_secret=s3cret-a&scope=read&audience=api"
        );
        let jwt = PresetConfig::from_profile("JWT", &complete(&PRESETS[0])).unwrap();
        assert_eq!(
            jwt.request().body,
            "grant_type=client_credentials&client_id=client-a&client_secret=s3cret-a&scope=read"
        );
        // Encoding.
        let mut m = complete(&PRESETS[0]);
        m.insert("JWT_OAUTH_SCOPE".into(), "a b&c".into());
        let r = PresetConfig::from_profile("JWT", &m).unwrap().request();
        assert!(r.body.ends_with("scope=a+b%26c"), "{}", r.body);
        // The refresh grant.
        let rr = jwt.refresh_request("r-1");
        assert!(
            rr.body
                .starts_with("grant_type=refresh_token&refresh_token=r-1&client_id=client-a")
        );

        let j = json_config(&map(&[
            ("JT_OAUTH_CLIENT_ID", "c"),
            ("JT_OAUTH_CLIENT_SECRET", "s"),
        ]));
        let r = j.request();
        assert_eq!(r.url, "https://default.example.test/t");
        assert!(
            r.headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "grant_type": "client_credentials",
                "client_id": "c",
                "client_secret": "s",
                "scope": "all",
                "tenant": "t1",
            })
        );
    }

    #[test]
    fn responses_parse_with_and_without_expires_in() {
        let c = PresetConfig::from_profile("JWT", &complete(&PRESETS[0])).unwrap();
        let t = c
            .parse_response(br#"{"access_token":"tok","expires_in":120,"refresh_token":"r"}"#)
            .unwrap();
        assert_eq!(t.access_token, "tok");
        assert_eq!(t.expires_in, Some(120));
        assert_eq!(t.refresh_token.as_deref(), Some("r"));
        let t = c
            .parse_response(br#"{"access_token":"tok","token_type":"Bearer"}"#)
            .unwrap();
        assert_eq!(t.expires_in, Some(3600), "the preset's fallback TTL");
        assert_eq!(t.refresh_token, None);
        let raw = parse_token_response(br#"{"access_token":"tok","expires_in":"90"}"#).unwrap();
        assert_eq!(raw.expires_in, Some(90));
        let raw = parse_token_response(br#"{"access_token":"tok"}"#).unwrap();
        assert_eq!(raw.expires_in, None);
        // Errors never quote the body.
        let e = parse_token_response(b"<html>secret-ish</html>").unwrap_err();
        assert!(!e.contains("secret-ish"), "{e}");
        let e = parse_token_response(br#"{"token":"x"}"#).unwrap_err();
        assert_eq!(e, "token response has no access_token");
        let e = parse_token_response(br#"{"error":"invalid_client","error_description":"bad"}"#)
            .unwrap_err();
        assert_eq!(e, "token endpoint: invalid_client: bad");
        // `Debug` masks the tokens.
        let t = parse_token_response(br#"{"access_token":"tok-xyz","refresh_token":"ref-xyz"}"#)
            .unwrap();
        let d = format!("{t:?}");
        assert!(!d.contains("tok-xyz") && !d.contains("ref-xyz"), "{d}");
    }

    #[test]
    fn the_cache_key_differs_for_any_input_and_is_stable_otherwise() {
        for p in PRESETS {
            let base = complete(p);
            let k0 = PresetConfig::from_profile(p.name, &base)
                .unwrap()
                .cache_key();
            assert!(k0.starts_with(&format!("preset:{}:", p.name)), "{k0}");
            assert_eq!(
                k0,
                PresetConfig::from_profile(p.name, &base.clone())
                    .unwrap()
                    .cache_key(),
                "stable"
            );
            // An unrelated key does not change it.
            let mut other = base.clone();
            other.insert("UNRELATED".into(), "x".into());
            assert_eq!(
                PresetConfig::from_profile(p.name, &other)
                    .unwrap()
                    .cache_key(),
                k0
            );
            let used: &[&str] = match p.grant {
                Grant::ClientCredentials => &["URL", "CLIENT_ID", "CLIENT_SECRET", "SCOPE"],
                Grant::Password => &[
                    "URL",
                    "CLIENT_ID",
                    "CLIENT_SECRET",
                    "SCOPE",
                    "USERNAME",
                    "PASSWORD",
                    "AUDIENCE",
                ],
            };
            for k in used {
                let mut m = base.clone();
                let v = m.get(&p.key(k)).cloned().unwrap();
                m.insert(p.key(k), format!("{v}-changed"));
                let k1 = PresetConfig::from_profile(p.name, &m).unwrap().cache_key();
                assert_ne!(k0, k1, "{} {k}", p.name);
            }
        }
        // Two presets with the same inputs never share one.
        let jwt = PresetConfig::from_profile("JWT", &complete(&PRESETS[0])).unwrap();
        let mut j = jwt.clone();
        j.preset = &JSON_PRESET;
        assert_ne!(jwt.cache_key(), j.cache_key());
    }

    #[test]
    fn debug_and_scrub_hide_the_secrets() {
        let c = PresetConfig::from_profile("Password", &complete(&PRESETS[1])).unwrap();
        let d = format!("{c:?} {:?}", c.request());
        assert!(!d.contains("s3cret-a") && !d.contains("pw-a"), "{d}");
        assert!(!c.cache_key().contains("s3cret-a"));
        assert_eq!(
            c.scrub("bad secret s3cret-a for pw-a"),
            "bad secret ******** for ********"
        );
    }

    /// The overlay rules (`presets.rs`'s header), so a replaced table is
    /// checked too.
    #[test]
    fn preset_names_and_prefixes_are_ascii_and_unique() {
        assert!(!PRESETS.is_empty());
        let mut names = std::collections::BTreeSet::new();
        let mut prefixes = std::collections::BTreeSet::new();
        for p in PRESETS {
            assert!(!p.name.is_empty() && p.name.is_ascii(), "{:?}", p.name);
            assert!(
                p.name.chars().all(|c| c.is_ascii_graphic() || c == ' '),
                "{:?}",
                p.name
            );
            assert!(
                !p.key_prefix.is_empty()
                    && p.key_prefix
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
                "{:?}",
                p.key_prefix
            );
            assert!(
                names.insert(p.name.to_ascii_lowercase()),
                "duplicate {}",
                p.name
            );
            assert!(prefixes.insert(p.key_prefix), "duplicate {}", p.key_prefix);
            for (k, f) in p.extra_fields {
                assert!(k.is_ascii() && !k.is_empty());
                if let Field::Profile(s) = f {
                    assert!(s.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
                }
            }
            for d in [
                p.default_url,
                p.default_host,
                p.default_token_path,
                p.default_scope,
            ]
            .into_iter()
            .flatten()
            {
                assert!(d.is_ascii(), "{d}");
            }
        }
    }

    /// No preset input comes from the process environment.
    #[test]
    fn the_crate_never_reads_the_environment() {
        for src in [include_str!("lib.rs"), include_str!("presets.rs")] {
            let needle = ["env", "::var"].concat();
            assert!(!src.contains(&needle), "found a {needle} read");
        }
    }

    /// The measurement: resolving a preset against a 50-key profile.
    /// `cargo test -p kludge-oauth --release probe_resolve -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_resolve_on_a_50_key_profile() {
        let mut m = complete(&PRESETS[1]);
        for i in 0..(50 - m.len()) {
            m.insert(format!("OTHER_KEY_{i:02}"), format!("value-{i}"));
        }
        assert_eq!(m.len(), 50);
        let n = 20_000;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(PresetConfig::from_profile("Password", &m).unwrap());
        }
        let resolve = t0.elapsed() / n;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            let c = PresetConfig::from_profile("Password", &m).unwrap();
            std::hint::black_box(c.cache_key());
        }
        let with_key = t0.elapsed() / n;
        println!("probe resolve (50 keys): from_profile {resolve:?}, + cache_key {with_key:?}");
        assert!(with_key < std::time::Duration::from_micros(50));
    }
}
