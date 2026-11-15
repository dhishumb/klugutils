//! Insomnia v4 export (`"_type": "export"`, `"__export_format": 4`): a
//! flat `resources` list linked by `parentId`. The workspace names the
//! collection; `request_group`s are folders (nested by parent);
//! `request`s carry method, URL, `parameters`, `headers`, `body` (a JSON
//! / text `mimeType` with `text`, `application/x-www-form-urlencoded` /
//! `multipart/form-data` `params` - file parts by `fileName` -,
//! `application/graphql` as a GraphQL body), `authentication` (`bearer`,
//! `basic`, `apikey`, `digest`, `ntlm`, `iam` = AWS SigV4, an `oauth2`
//! token), `description` (the docs) and the newer `preRequestScript` /
//! `afterResponseScript`. The base environment's `data` becomes the
//! collection's vars; each sub-environment a profile's `[http]` part.
//! Insomnia's `{{ _.name }}` / `{{ name }}` become `{{name}}`; a template
//! tag (`{% ... %}`) is kept as written and noted.

use std::collections::HashMap;

use serde_json::Value;

use super::{Imported, ImportedEnv, blank_request, join_folder, kv, pretty};
use crate::{ApiKeyLocation, AuthKind, BodyKind, Collection, MultipartRow};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Insomnia's variable syntax as kludge's: `{{ _.a.b }}` / `{{a}}` ->
/// `{{a.b}}`.
pub(crate) fn vars_of(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let inner = after[..end].trim();
                let inner = inner.strip_prefix("_.").unwrap_or(inner);
                out.push_str("{{");
                out.push_str(inner.trim());
                out.push_str("}}");
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether `text` looks like an Insomnia v4 export.
pub(crate) fn detect(v: &Value) -> bool {
    s(v, "_type") == "export"
        && v.get("resources").is_some_and(Value::is_array)
        && v.get("__export_format")
            .and_then(Value::as_u64)
            .unwrap_or(4)
            >= 4
}

/// A flat env `data` object as pairs (nested objects as `a.b`).
fn flatten(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&key, x, out);
            }
        }
        other => out.push((prefix.to_string(), vars_of(&value_str(other)))),
    }
}

/// Parse an Insomnia v4 export.
pub fn parse(text: &str) -> Result<Imported, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("insomnia: {e}"))?;
    if !detect(&v) {
        return Err("insomnia: not a v4 export (`_type: export`, `resources`)".into());
    }
    let res: Vec<&Value> = v["resources"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let by_id: HashMap<&str, &Value> = res.iter().map(|&r| (s(r, "_id"), r)).collect();
    let workspace = res.iter().find(|r| s(r, "_type") == "workspace").copied();
    let ws_id = workspace.map(|w| s(w, "_id")).unwrap_or("");
    let mut imp = Imported {
        collection: Collection {
            name: workspace
                .map(|w| s(w, "name"))
                .filter(|n| !n.is_empty())
                .unwrap_or("insomnia")
                .to_string(),
            ..Collection::default()
        },
        ..Imported::default()
    };
    // A request group's folder path: its parents' names, outermost first.
    let folder_of = |start: &str| -> String {
        let mut names = Vec::new();
        let mut guard = 0;
        let mut id = start.to_string();
        while let Some(r) = by_id.get(id.as_str()) {
            if s(r, "_type") != "request_group" || guard > 64 {
                break;
            }
            names.push(s(r, "name").to_string());
            id = s(r, "parentId").to_string();
            guard += 1;
        }
        names.iter().rev().fold(String::new(), |acc, n| {
            join_folder(&acc, if n.is_empty() { "folder" } else { n })
        })
    };
    for r in &res {
        match s(r, "_type") {
            "request_group" => {
                let path = folder_of(s(r, "_id"));
                if !path.is_empty() && !imp.collection.folders.contains(&path) {
                    imp.collection.folders.push(path);
                }
            }
            "environment" => {
                let mut pairs = Vec::new();
                flatten("", r.get("data").unwrap_or(&Value::Null), &mut pairs);
                if s(r, "parentId") == ws_id || ws_id.is_empty() && s(r, "parentId").is_empty() {
                    imp.collection
                        .vars
                        .extend(pairs.iter().map(|(k, val)| kv(k, val, true)));
                } else {
                    let name = s(r, "name").trim().to_lowercase().replace(' ', "-");
                    if !name.is_empty() {
                        imp.envs.push(ImportedEnv {
                            name,
                            vars: pairs,
                            secrets: Vec::new(),
                        });
                    }
                }
            }
            "request" => {
                let name = s(r, "name");
                let mut q = blank_request(if name.is_empty() { "request" } else { name }, "GET");
                let m = s(r, "method");
                if !m.is_empty() {
                    q.method = m.to_ascii_uppercase();
                }
                q.folder = folder_of(s(r, "parentId"));
                let (base, query) = super::split_query(&vars_of(s(r, "url")));
                q.url = base;
                q.params = query.iter().map(|(k, val)| kv(k, val, true)).collect();
                if let Some(ps) = r.get("parameters").and_then(Value::as_array) {
                    q.params.extend(ps.iter().map(|p| {
                        kv(
                            &vars_of(s(p, "name")),
                            &vars_of(&value_str(&p["value"])),
                            !p.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                        )
                    }));
                }
                if let Some(hs) = r.get("headers").and_then(Value::as_array) {
                    q.headers = hs
                        .iter()
                        .filter(|h| !s(h, "name").is_empty())
                        .map(|h| {
                            kv(
                                &vars_of(s(h, "name")),
                                &vars_of(&value_str(&h["value"])),
                                !h.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                            )
                        })
                        .collect();
                }
                if let Some(b) = r.get("body") {
                    body_into(b, &mut q);
                }
                if let Some(a) = r.get("authentication") {
                    auth_into(a, &mut q, &mut imp.notes);
                }
                q.notes = vars_of(s(r, "description"));
                q.pre_script = s(r, "preRequestScript").to_string();
                q.post_script = s(r, "afterResponseScript").to_string();
                let all = format!("{} {} {}", q.url, q.body, s(r, "url"));
                if all.contains("{%") {
                    imp.notes.push(format!(
                        "insomnia: `{}` uses a template tag ({{% ... %}}): kept as written",
                        q.name
                    ));
                }
                imp.collection.requests.push(q);
            }
            _ => {}
        }
    }
    imp.collection.normalize();
    Ok(imp)
}

fn body_into(b: &Value, q: &mut crate::SavedRequest) {
    let mime = s(b, "mimeType");
    let text = vars_of(s(b, "text"));
    fn params(b: &Value) -> Vec<&Value> {
        b.get("params")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default()
    }
    match mime {
        "" if text.is_empty() => {}
        "application/json" => {
            q.body_kind = BodyKind::Json;
            q.body = pretty(&text);
        }
        "application/x-www-form-urlencoded" => {
            q.body_kind = BodyKind::Form;
            q.body_form = params(b)
                .iter()
                .map(|p| {
                    kv(
                        &vars_of(s(p, "name")),
                        &vars_of(&value_str(&p["value"])),
                        !p.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                    )
                })
                .collect();
        }
        "multipart/form-data" => {
            q.body_kind = BodyKind::Multipart;
            q.body_multipart = params(b)
                .iter()
                .map(|p| {
                    let file = s(p, "type") == "file";
                    MultipartRow {
                        enabled: !p.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                        name: vars_of(s(p, "name")),
                        value: if file {
                            s(p, "fileName").to_string()
                        } else {
                            vars_of(&value_str(&p["value"]))
                        },
                        is_file: file,
                        content_type: String::new(),
                    }
                })
                .collect();
        }
        "application/graphql" => {
            q.body_kind = BodyKind::GraphQL;
            match serde_json::from_str::<Value>(&text) {
                Ok(g) => {
                    q.body = s(&g, "query").to_string();
                    q.body_variables = match g.get("variables") {
                        Some(Value::Null) | None => String::new(),
                        Some(Value::String(t)) => t.clone(),
                        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
                    };
                }
                Err(_) => q.body = text,
            }
        }
        other => {
            q.body_kind = BodyKind::Raw;
            q.body_content_type = if other.is_empty() {
                "text/plain".into()
            } else {
                other.to_string()
            };
            q.body = text;
        }
    }
}

fn auth_into(a: &Value, q: &mut crate::SavedRequest, notes: &mut Vec<String>) {
    if a.get("disabled").and_then(Value::as_bool).unwrap_or(false) {
        return;
    }
    let f = |k: &str| vars_of(s(a, k));
    let au = &mut q.auth;
    match s(a, "type") {
        "bearer" => {
            au.kind = AuthKind::Bearer;
            au.bearer_token = f("token");
            let prefix = s(a, "prefix");
            if !prefix.is_empty() && !prefix.eq_ignore_ascii_case("bearer") {
                notes.push(format!(
                    "insomnia: `{}`: bearer prefix `{prefix}` sent as Bearer",
                    q.name
                ));
            }
        }
        "basic" => {
            au.kind = AuthKind::Basic;
            au.basic_username = f("username");
            au.basic_password = f("password");
        }
        "digest" | "ntlm" => {
            au.kind = if s(a, "type") == "digest" {
                AuthKind::Digest
            } else {
                AuthKind::Ntlm
            };
            au.basic_username = f("username");
            au.basic_password = f("password");
        }
        "apikey" => {
            au.kind = AuthKind::ApiKey;
            au.api_key_name = f("key");
            au.api_key_value = f("value");
            au.api_key_in = if s(a, "addTo") == "queryParams" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            };
        }
        "iam" => {
            au.kind = AuthKind::AwsV4;
            au.aws_access_key_id = f("accessKeyId");
            au.aws_secret_access_key = f("secretAccessKey");
            au.aws_session_token = f("sessionToken");
            au.aws_region = f("region");
            au.aws_service = f("service");
        }
        "oauth2" => {
            au.kind = AuthKind::OAuth2;
            au.oauth.token_url = f("accessTokenUrl");
            au.oauth.client_id = f("clientId");
            au.oauth.client_secret = f("clientSecret");
            au.oauth.scope = f("scope");
            au.oauth.username = f("username");
            au.oauth.password = f("password");
            au.oauth.grant = match s(a, "grantType") {
                "password" => crate::OAuthGrant::Password,
                "authorization_code" => crate::OAuthGrant::AuthorizationCode,
                "refresh_token" => crate::OAuthGrant::RefreshToken,
                _ => crate::OAuthGrant::ClientCredentials,
            };
        }
        "" | "none" => {}
        other => notes.push(format!(
            "insomnia: `{}`: auth `{other}` not imported",
            q.name
        )),
    }
}
