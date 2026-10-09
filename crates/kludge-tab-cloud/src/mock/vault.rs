//! A fake Vault on loopback for the Vault view's tests and the glyph
//! guard: plain HTTP on `127.0.0.1`, a thread per connection, every
//! answer `connection: close`. It speaks just enough of Vault's API -
//! the AWS login (the body's base64 fields decoded and checked, the
//! server-id header when one is required, the role), `renew-self`, KV v2
//! `LIST` (as `GET ?list=true` or the `LIST` method) / `GET data`
//! (`?version=N`) / `GET metadata` - and logs every request. Generic
//! names only: applications `ap000001`.., a platform folder `plat`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde_json::{Value, json};

use crate::auth::CloudEnv;

/// A value the guard and the tests look for: never on screen masked.
pub const VAULT_SECRET: &str = "vault-secret-do-not-show";
/// The role the fake accepts (from `CLOUD_ROLE` = [`VAULT_ROLE_ARN`]).
pub const VAULT_ROLE: &str = "111111111111_reader";
/// `CLOUD_ROLE` in [`vault_env`].
pub const VAULT_ROLE_ARN: &str = "arn:aws:iam::111111111111:role/reader";

/// One request the fake got.
#[derive(Clone, Debug)]
pub struct VaultReq {
    pub method: String,
    /// The path and query, as sent.
    pub path: String,
    pub token: Option<String>,
    pub namespace: Option<String>,
    pub body: String,
}

impl VaultReq {
    /// `METHOD /path?query`.
    pub fn line(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

/// What the fake holds and how it behaves.
#[derive(Clone, Debug)]
pub struct VaultState {
    /// Secret path (under the KV mount) -> versions from 1 (`None`: a
    /// deleted version).
    pub secrets: BTreeMap<String, Vec<Option<Value>>>,
    /// `LIST kv2/metadata/` answers 403.
    pub top_forbidden: bool,
    /// Path prefixes that answer 403.
    pub forbidden: Vec<String>,
    /// The login's `lease_duration` (seconds) and `renewable`.
    pub lease: u64,
    pub renewable: bool,
    /// The mount wants `X-Vault-AWS-IAM-Server-ID` with this value.
    pub server_id: Option<String>,
    /// The role it accepts.
    pub role: String,
    /// Tokens issued (`hvs.fake-N`).
    pub issued: u32,
}

impl Default for VaultState {
    fn default() -> Self {
        Self {
            secrets: BTreeMap::new(),
            top_forbidden: false,
            forbidden: Vec::new(),
            lease: 3600,
            renewable: true,
            server_id: None,
            role: VAULT_ROLE.into(),
            issued: 0,
        }
    }
}

impl VaultState {
    /// Two applications: `ap000001` (`plat/tenant01/userName` with three
    /// versions - the second deleted -, `plat/tenant01/db`,
    /// `plat/tenant02/api`) and `ap000002` (`plat/svc/token`).
    pub fn sample() -> Self {
        let mut s = Self::default();
        s.secrets.insert(
            "ap000001/plat/tenant01/userName".into(),
            vec![
                Some(json!({"userName": "svc-old"})),
                None,
                Some(json!({
                    "userName": "svc-user",
                    "password": VAULT_SECRET,
                    "port": 5432,
                })),
            ],
        );
        s.secrets.insert(
            "ap000001/plat/tenant01/db".into(),
            vec![Some(
                json!({"host": "db.example.invalid", "token": "db-token-do-not-show"}),
            )],
        );
        s.secrets.insert(
            "ap000001/plat/tenant02/api".into(),
            vec![Some(json!({"apiKey": "api-key-do-not-show"}))],
        );
        s.secrets.insert(
            "ap000002/plat/svc/token".into(),
            vec![Some(json!({"value": "svc-token-do-not-show"}))],
        );
        s
    }

    /// `n` folders under `ap000009/plat/`, each with `per` secrets.
    pub fn wide(n: usize, per: usize) -> Self {
        let mut s = Self::default();
        for i in 0..n {
            for j in 0..per {
                s.secrets.insert(
                    format!("ap000009/plat/f{i:03}/s{j}"),
                    vec![Some(json!({"k": format!("v{i}-{j}")}))],
                );
            }
        }
        s
    }

    /// The names directly under `prefix` (folders end `/`).
    fn children(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in self.secrets.keys() {
            let Some(rest) = p.strip_prefix(prefix) else {
                continue;
            };
            let name = match rest.find('/') {
                Some(i) => format!("{}/", &rest[..i]),
                None => rest.to_string(),
            };
            if !name.is_empty() && out.last() != Some(&name) && !out.contains(&name) {
                out.push(name);
            }
        }
        out.sort();
        out
    }
}

/// The fake, running.
pub struct FakeVault {
    /// `http://127.0.0.1:<port>` (`VAULT_ADDRESS`).
    pub address: String,
    pub log: Arc<Mutex<Vec<VaultReq>>>,
    pub state: Arc<Mutex<VaultState>>,
}

impl FakeVault {
    /// Every request so far, `METHOD /path?query`.
    pub fn lines(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(VaultReq::line)
            .collect()
    }

    /// Requests whose line starts with `prefix`.
    pub fn count(&self, prefix: &str) -> usize {
        self.lines()
            .iter()
            .filter(|l| l.starts_with(prefix))
            .count()
    }

    /// The logins so far.
    pub fn logins(&self) -> usize {
        self.count("POST /v1/auth/aws/login")
    }
}

/// Start a fake over `state`.
pub fn vault_fake(state: VaultState) -> FakeVault {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("addr"));
    let log: Arc<Mutex<Vec<VaultReq>>> = Arc::default();
    let state = Arc::new(Mutex::new(state));
    let (l2, s2) = (log.clone(), state.clone());
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { break };
            let (log, state) = (l2.clone(), s2.clone());
            std::thread::spawn(move || {
                if let Some(req) = read_req(&s) {
                    log.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(req.clone());
                    let (status, body) = route(&state, &req);
                    respond(&mut s, status, &body);
                }
            });
        }
    });
    FakeVault {
        address,
        log,
        state,
    }
}

/// A configured profile (static keys, a region) whose `VAULT_ADDRESS` is
/// `address` and whose `CLOUD_ROLE` derives [`VAULT_ROLE`].
pub fn vault_env(profile: &str, address: &str) -> CloudEnv {
    let mut env = super::configured_env(profile).env_part().to_vec();
    env.push(("VAULT_ADDRESS".into(), address.into()));
    env.push(("CLOUD_ROLE".into(), VAULT_ROLE_ARN.into()));
    CloudEnv::new(profile, env, vec![])
}

fn read_req(s: &std::net::TcpStream) -> Option<VaultReq> {
    let mut r = BufReader::new(s.try_clone().ok()?);
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let (mut len, mut token, mut namespace) = (0usize, None, None);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let v = v.trim().to_string();
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.parse().unwrap_or(0),
                "x-vault-token" => token = Some(v),
                "x-vault-namespace" => namespace = Some(v),
                _ => {}
            }
        }
    }
    let mut body = vec![0u8; len];
    let _ = r.read_exact(&mut body);
    Some(VaultReq {
        method,
        path,
        token,
        namespace,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn respond(s: &mut std::net::TcpStream, status: u16, body: &Value) {
    let text = body.to_string();
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = s.flush();
}

fn errors(e: &str) -> Value {
    json!({ "errors": [e] })
}

fn unb64(s: &str) -> Option<String> {
    let b = base64::engine::general_purpose::STANDARD.decode(s).ok()?;
    String::from_utf8(b).ok()
}

fn created(n: usize) -> String {
    format!("2026-01-{:02}T10:00:00.000000Z", n.min(28))
}

fn route(state: &Mutex<VaultState>, req: &VaultReq) -> (u16, Value) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let (path, query) = match req.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (req.path.as_str(), ""),
    };
    let q = |k: &str| {
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
            .map(str::to_string)
    };
    let authed = req
        .token
        .as_deref()
        .and_then(|t| t.strip_prefix("hvs.fake-"))
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n >= 1 && n <= st.issued);
    let auth = |st: &VaultState, token: String| {
        json!({"auth": {
            "client_token": token,
            "lease_duration": st.lease,
            "renewable": st.renewable,
            "policies": ["default", "reader"],
        }})
    };
    match (req.method.as_str(), path) {
        ("POST", "/v1/auth/aws/login") => {
            let Ok(b) = serde_json::from_str::<Value>(&req.body) else {
                return (400, errors("bad body"));
            };
            let field = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("");
            if field("iam_http_request_method") != "POST"
                || unb64(field("iam_request_body")).as_deref() != Some(crate::vault::STS_BODY)
                || !unb64(field("iam_request_url")).is_some_and(|u| u.starts_with("https://sts."))
            {
                return (400, errors("invalid iam request"));
            }
            let headers: Value = unb64(field("iam_request_headers"))
                .and_then(|h| serde_json::from_str(&h).ok())
                .unwrap_or(Value::Null);
            let hv = |k: &str| {
                headers
                    .get(k)
                    .and_then(|v| v.get(0))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            if !hv("Authorization").is_some_and(|a| a.starts_with("AWS4-HMAC-SHA256 ")) {
                return (400, errors("missing Authorization"));
            }
            if let Some(id) = &st.server_id {
                match hv(crate::vault::SERVER_ID_HEADER) {
                    None => {
                        return (400, errors("missing header \"X-Vault-AWS-IAM-Server-ID\""));
                    }
                    Some(v) if v != *id => {
                        return (
                            400,
                            errors("expected \"X-Vault-AWS-IAM-Server-ID\" mismatch"),
                        );
                    }
                    Some(_) => {}
                }
            }
            if field("role") != st.role {
                return (
                    400,
                    errors(&format!("entry for role {} not found", field("role"))),
                );
            }
            st.issued += 1;
            let t = format!("hvs.fake-{}", st.issued);
            (200, auth(&st, t))
        }
        ("POST", "/v1/auth/token/renew-self") if authed => {
            let t = req.token.clone().unwrap_or_default();
            (200, auth(&st, t))
        }
        _ if !authed => (403, errors("permission denied")),
        (m, p) if p.starts_with("/v1/kv2/") => {
            let rest = &p["/v1/kv2/".len()..];
            let rest = url_decode(rest);
            if let Some(prefix) = rest.strip_prefix("metadata/") {
                let listing = m == "LIST" || q("list").as_deref() == Some("true");
                if (prefix.is_empty() && st.top_forbidden)
                    || st.forbidden.iter().any(|f| prefix.starts_with(f.as_str()))
                {
                    return (403, errors("permission denied"));
                }
                if listing {
                    let keys = st.children(prefix);
                    if keys.is_empty() {
                        return (404, json!({"errors": []}));
                    }
                    return (200, json!({"data": {"keys": keys}}));
                }
                let Some(vs) = st.secrets.get(prefix) else {
                    return (404, json!({"errors": []}));
                };
                let mut versions = serde_json::Map::new();
                for (i, v) in vs.iter().enumerate() {
                    versions.insert(
                        (i + 1).to_string(),
                        json!({
                            "created_time": created(i + 1),
                            "deletion_time": if v.is_none() { created(i + 2) } else { String::new() },
                            "destroyed": false,
                        }),
                    );
                }
                return (
                    200,
                    json!({"data": {
                        "current_version": vs.len(),
                        "oldest_version": 1,
                        "max_versions": 0,
                        "created_time": created(1),
                        "updated_time": created(vs.len()),
                        "custom_metadata": {"owner": "team-a"},
                        "versions": versions,
                    }}),
                );
            }
            if let Some(sp) = rest.strip_prefix("data/") {
                if st.forbidden.iter().any(|f| sp.starts_with(f.as_str())) {
                    return (403, errors("permission denied"));
                }
                let Some(vs) = st.secrets.get(sp) else {
                    return (404, json!({"errors": []}));
                };
                let n = q("version")
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|n| *n >= 1)
                    .unwrap_or(vs.len());
                let Some(v) = vs.get(n - 1) else {
                    return (404, json!({"errors": []}));
                };
                return match v {
                    Some(data) => (
                        200,
                        json!({"data": {
                            "data": data,
                            "metadata": {
                                "version": n,
                                "created_time": created(n),
                                "deletion_time": "",
                                "destroyed": false,
                                "custom_metadata": {"owner": "team-a"},
                            },
                        }}),
                    ),
                    None => (
                        404,
                        json!({"data": {
                            "data": null,
                            "metadata": {
                                "version": n,
                                "created_time": created(n),
                                "deletion_time": created(n + 1),
                                "destroyed": false,
                            },
                        }}),
                    ),
                };
            }
            (404, errors("no handler"))
        }
        _ => (404, errors("no handler for route")),
    }
}

/// `%XX` decoded (the client encodes each path segment).
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
