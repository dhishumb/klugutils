//! A collection as an OpenAPI 3.0 document (JSON), the inverse of what
//! `import/openapi.rs` reads: a path item per URL path, an operation per
//! request (WebSocket ones skipped).
//!
//! - **servers**: the base most requests share - a leading `{{var}}`
//!   becomes `{var}` with the collection var's value as its default, else
//!   the URL's `scheme://host[:port]`; a request on another base keeps
//!   it as the path item's own `servers`.
//! - **paths**: the rest of the URL, the query dropped, `:id` and
//!   `{{id}}` segments as `{id}` path parameters.
//! - **operations**: `summary` = the name, a unique `operationId`, `tags`
//!   = the top folder, `description` = the docs; query and header params
//!   (not `Content-Type` / `Authorization`) with their value as `example`;
//!   the body as the `requestBody` example (JSON parsed when it is JSON;
//!   form / multipart as schema properties); the saved examples as
//!   `responses` (else `200 OK`).
//! - **security**: the auth each request goes out with (its folder's or
//!   the collection's for `Inherit`): HTTP bearer / basic / digest, API
//!   key (header or query), OAuth 2.0 (its token URL); NTLM and SigV4 as
//!   an `x-kludge-auth` note.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::effective_auth;
use crate::{ApiKeyLocation, AuthKind, BodyKind, Collection, SavedRequest};

/// `(base, path)`: the base a server can name and the rest of the URL
/// (no query, no fragment).
pub(crate) fn split_base(url: &str) -> (String, String) {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    if url.starts_with("{{")
        && let Some(end) = url.find("}}")
    {
        let (b, rest) = url.split_at(end + 2);
        return (b.to_string(), rest.to_string());
    }
    if let Some(i) = url.find("://") {
        let after = &url[i + 3..];
        let cut = after.find('/').map_or(url.len(), |j| i + 3 + j);
        return (url[..cut].to_string(), url[cut..].to_string());
    }
    (String::new(), url.to_string())
}

/// `/users/:id/{{x}}` -> (`/users/{id}/{x}`, `["id", "x"]`).
fn templated(path: &str) -> (String, Vec<String>) {
    let mut names = Vec::new();
    let segs: Vec<String> = path
        .split('/')
        .map(|seg| {
            if let Some(n) = seg.strip_prefix(':').filter(|n| !n.is_empty()) {
                names.push(n.to_string());
                format!("{{{n}}}")
            } else if let Some(n) = seg
                .strip_prefix("{{")
                .and_then(|s| s.strip_suffix("}}"))
                .filter(|n| !n.is_empty() && !n.starts_with('$'))
            {
                names.push(n.to_string());
                format!("{{{n}}}")
            } else {
                seg.to_string()
            }
        })
        .collect();
    let p = segs.join("/");
    let p = if p.is_empty() || !p.starts_with('/') {
        format!("/{p}")
    } else {
        p
    };
    (p, names)
}

/// A base as a server URL (`{{baseUrl}}` -> `{baseUrl}` + its variable).
fn server(c: &Collection, base: &str) -> Value {
    match base.strip_prefix("{{").and_then(|b| b.strip_suffix("}}")) {
        Some(var) => {
            let default = c
                .vars
                .iter()
                .find(|v| v.key == var)
                .map(|v| v.value.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "https://api.example.com".into());
            json!({ "url": format!("{{{var}}}"), "variables": { var: { "default": default } } })
        }
        None => json!({ "url": base }),
    }
}

/// An example body: JSON parsed when it is, else the text.
fn example(text: &str) -> Value {
    serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string()))
}

fn props(rows: impl Iterator<Item = (String, String, bool)>) -> Value {
    let mut p = Map::new();
    for (k, v, file) in rows {
        p.insert(
            k,
            if file {
                json!({ "type": "string", "format": "binary" })
            } else {
                json!({ "type": "string", "example": v })
            },
        );
    }
    json!({ "type": "object", "properties": p })
}

fn request_body(r: &SavedRequest) -> Option<Value> {
    let content = match r.body_kind {
        BodyKind::None => return None,
        BodyKind::Json => json!({ "application/json": { "example": example(&r.body) } }),
        BodyKind::Raw => {
            let ct = if r.body_content_type.trim().is_empty() {
                "text/plain"
            } else {
                r.body_content_type.trim()
            };
            json!({ ct: { "example": example(&r.body) } })
        }
        BodyKind::GraphQL => json!({ "application/json": { "example": {
            "query": r.body,
            "variables": example(if r.body_variables.trim().is_empty() { "{}" } else { &r.body_variables }),
        } } }),
        BodyKind::Form => json!({ "application/x-www-form-urlencoded": { "schema": props(
            r.body_form.iter().filter(|p| p.enabled && !p.key.is_empty()).map(|p| (p.key.clone(), p.value.clone(), false))
        ) } }),
        BodyKind::Multipart => json!({ "multipart/form-data": { "schema": props(
            r.body_multipart.iter().filter(|m| m.enabled && !m.name.is_empty()).map(|m| (m.name.clone(), m.value.clone(), m.is_file))
        ) } }),
    };
    Some(json!({ "content": content }))
}

fn responses(r: &SavedRequest) -> Value {
    let mut out = Map::new();
    for e in &r.examples {
        let code = if e.status == 0 {
            "default".to_string()
        } else {
            e.status.to_string()
        };
        let ct = e
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.split(';').next().unwrap_or(v).trim().to_string())
            .unwrap_or_else(|| "application/json".into());
        out.entry(code).or_insert_with(
            || json!({ "description": e.name, "content": { ct: { "example": example(&e.body) } } }),
        );
    }
    if out.is_empty() {
        out.insert("200".into(), json!({ "description": "OK" }));
    }
    Value::Object(out)
}

/// The security scheme an auth needs: `(name, scheme)`, or a note.
fn scheme_of(a: &crate::Auth) -> Result<Option<(String, Value)>, String> {
    Ok(Some(match a.kind {
        AuthKind::None | AuthKind::Inherit => return Ok(None),
        AuthKind::Bearer => (
            "bearerAuth".into(),
            json!({ "type": "http", "scheme": "bearer" }),
        ),
        AuthKind::Basic => (
            "basicAuth".into(),
            json!({ "type": "http", "scheme": "basic" }),
        ),
        AuthKind::Digest => (
            "digestAuth".into(),
            json!({ "type": "http", "scheme": "digest" }),
        ),
        AuthKind::ApiKey => {
            let at = match a.api_key_in {
                ApiKeyLocation::Header => "header",
                ApiKeyLocation::Query => "query",
            };
            (
                format!("apiKey_{at}_{}", a.api_key_name),
                json!({ "type": "apiKey", "in": at, "name": a.api_key_name }),
            )
        }
        AuthKind::OAuth2 => (
            "oauth2".into(),
            json!({ "type": "oauth2", "flows": { "clientCredentials": {
                "tokenUrl": if a.oauth.token_url.is_empty() { "https://auth.example.com/token" } else { a.oauth.token_url.as_str() },
                "scopes": {},
            } } }),
        ),
        AuthKind::Ntlm => return Err("ntlm".into()),
        AuthKind::AwsV4 => return Err("aws-sigv4".into()),
    }))
}

/// `c` as OpenAPI 3.0.3 JSON.
pub fn export(c: &Collection) -> String {
    let reqs: Vec<&SavedRequest> = c
        .requests
        .iter()
        .filter(|r| !r.method.eq_ignore_ascii_case("WS"))
        .collect();
    // The base most requests share.
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in &reqs {
        *counts.entry(split_base(r.url.trim()).0).or_default() += 1;
    }
    let main = counts
        .iter()
        .max_by_key(|(b, n)| (**n, std::cmp::Reverse((*b).clone())))
        .map(|(b, _)| b.clone())
        .unwrap_or_default();
    let mut paths: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut schemes = Map::new();
    let mut op_ids: BTreeMap<String, usize> = BTreeMap::new();
    for r in reqs {
        let (base, rest) = split_base(r.url.trim());
        let (path, names) = templated(&rest);
        let item = paths.entry(path.clone()).or_default();
        if base != main && !base.is_empty() && !item.contains_key("servers") {
            item.insert("servers".into(), json!([server(c, &base)]));
        }
        let mut params: Vec<Value> = Vec::new();
        for n in &names {
            let ex = r
                .params
                .iter()
                .find(|p| p.key.trim_start_matches(':') == n)
                .map(|p| p.value.clone())
                .unwrap_or_default();
            let mut p = json!({ "name": n, "in": "path", "required": true, "schema": { "type": "string" } });
            if !ex.is_empty() {
                p["example"] = json!(ex);
            }
            params.push(p);
        }
        for q in r
            .params
            .iter()
            .filter(|p| !p.key.is_empty() && !p.key.starts_with(':'))
        {
            params.push(json!({ "name": q.key, "in": "query", "required": false, "schema": { "type": "string" }, "example": q.value }));
        }
        for h in r.headers.iter().filter(|h| {
            !h.key.is_empty()
                && !h.key.eq_ignore_ascii_case("content-type")
                && !h.key.eq_ignore_ascii_case("authorization")
        }) {
            params.push(json!({ "name": h.key, "in": "header", "required": false, "schema": { "type": "string" }, "example": h.value }));
        }
        let base_id: String = r
            .name
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect::<String>()
            .trim_matches('_')
            .to_string();
        let base_id = if base_id.is_empty() {
            "operation".to_string()
        } else {
            base_id
        };
        let n = op_ids.entry(base_id.clone()).or_default();
        *n += 1;
        let op_id = if *n == 1 {
            base_id
        } else {
            format!("{base_id}_{n}")
        };
        let mut op = json!({
            "summary": r.name,
            "operationId": op_id,
            "responses": responses(r),
        });
        if !params.is_empty() {
            op["parameters"] = Value::Array(params);
        }
        if let Some(top) = r.folder.split('/').next().filter(|f| !f.is_empty()) {
            op["tags"] = json!([top]);
        }
        if !r.notes.trim().is_empty() {
            op["description"] = json!(r.notes);
        }
        if let Some(b) = request_body(r) {
            op["requestBody"] = b;
        }
        match scheme_of(&effective_auth(c, r)) {
            Ok(Some((name, s))) => {
                op["security"] = json!([{ name.clone(): [] }]);
                schemes.insert(name, s);
            }
            Ok(None) => {}
            Err(note) => op["x-kludge-auth"] = json!(note),
        }
        let method = if r.body_kind == BodyKind::GraphQL {
            "post".to_string()
        } else {
            r.method.to_ascii_lowercase()
        };
        item.insert(method, op);
    }
    let mut v = json!({
        "openapi": "3.0.3",
        "info": { "title": c.name, "version": "1.0.0" },
        "paths": paths,
    });
    if !main.is_empty() {
        v["servers"] = json!([server(c, &main)]);
    }
    if !schemes.is_empty() {
        v["components"] = json!({ "securitySchemes": schemes });
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}
