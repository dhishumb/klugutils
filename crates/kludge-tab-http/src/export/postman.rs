//! A collection as a Postman v2.1 export (what `import/postman.rs` reads
//! back): folders as nested `item`s, each request's method, URL (`raw` +
//! `host` / `path` / `query` / path `variable`s), headers, body (`raw`
//! with its language, `urlencoded`, `formdata`, `graphql`), auth
//! (`bearer`, `basic`, `apikey`, `digest`, `ntlm`, `awsv4`, an OAuth
//! token as `oauth2`; `Inherit` writes none, which Postman inherits),
//! scripts (`prerequest`; the post script and the tests as `test`),
//! the docs as `description`, the saved examples as `response`s; the
//! collection's and folders' auth and scripts, and its vars.

use serde_json::{Value, json};

use crate::entries::Entry;
use crate::inherit::FolderSettings;
use crate::{ApiKeyLocation, Auth, AuthKind, BodyKind, Collection, KvPair, SavedRequest};

const SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

fn rows(p: &[KvPair]) -> Value {
    Value::Array(
        p.iter()
            .filter(|x| !x.key.is_empty())
            .map(|x| {
                let mut o = json!({ "key": x.key, "value": x.value });
                if !x.enabled {
                    o["disabled"] = json!(true);
                }
                o
            })
            .collect(),
    )
}

fn pairs(kind: &str, list: &[(&str, &str)]) -> Value {
    json!({
        "type": kind,
        kind: list
            .iter()
            .map(|(k, v)| json!({ "key": k, "value": v, "type": "string" }))
            .collect::<Vec<_>>(),
    })
}

/// A Postman auth object, `None` for `Inherit` (Postman inherits when a
/// request has none).
pub(crate) fn auth(a: &Auth) -> Option<Value> {
    Some(match a.kind {
        AuthKind::Inherit => return None,
        AuthKind::None => json!({ "type": "noauth" }),
        AuthKind::Bearer => pairs("bearer", &[("token", &a.bearer_token)]),
        AuthKind::Basic => pairs(
            "basic",
            &[
                ("username", &a.basic_username),
                ("password", &a.basic_password),
            ],
        ),
        AuthKind::ApiKey => pairs(
            "apikey",
            &[
                ("key", &a.api_key_name),
                ("value", &a.api_key_value),
                (
                    "in",
                    match a.api_key_in {
                        ApiKeyLocation::Header => "header",
                        ApiKeyLocation::Query => "query",
                    },
                ),
            ],
        ),
        AuthKind::Digest => pairs(
            "digest",
            &[
                ("username", &a.basic_username),
                ("password", &a.basic_password),
            ],
        ),
        AuthKind::Ntlm => pairs(
            "ntlm",
            &[
                ("username", &a.basic_username),
                ("password", &a.basic_password),
                ("domain", &a.ntlm_domain),
            ],
        ),
        AuthKind::AwsV4 => pairs(
            "awsv4",
            &[
                ("accessKey", &a.aws_access_key_id),
                ("secretKey", &a.aws_secret_access_key),
                ("sessionToken", &a.aws_session_token),
                ("region", &a.aws_region),
                ("service", &a.aws_service),
            ],
        ),
        // No profile here: a token the request fetched (a token URL set)
        // belongs to one profile's user and stays out; a pasted one with
        // no token URL, or a `{{KEY}}`, goes as before.
        AuthKind::OAuth2 => pairs(
            "oauth2",
            &[
                (
                    "accessToken",
                    &crate::oauth::own_tokens(&a.oauth, &Default::default()).access_token,
                ),
                ("accessTokenUrl", &a.oauth.token_url),
                ("clientId", &a.oauth.client_id),
                ("scope", &a.oauth.scope),
            ],
        ),
    })
}

fn script(listen: &str, code: &str) -> Value {
    json!({
        "listen": listen,
        "script": {
            "type": "text/javascript",
            "exec": code.lines().collect::<Vec<_>>(),
        },
    })
}

fn events(pre: &str, post: &str, tests: &str) -> Vec<Value> {
    let mut out = Vec::new();
    if !pre.trim().is_empty() {
        out.push(script("prerequest", pre));
    }
    let test = [post.trim_end(), tests.trim_end()]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if !test.is_empty() {
        out.push(script("test", &test));
    }
    out
}

/// `host` / `path` of a URL (`{{baseUrl}}/a/b` -> `["{{baseUrl}}"]`,
/// `["a", "b"]`).
fn url_parts(url: &str) -> (Vec<String>, Vec<String>, Option<String>) {
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (Some(s.to_string()), r),
        None => (None, url),
    };
    let mut segs = rest.split('/');
    let host = segs.next().unwrap_or("");
    let host: Vec<String> = if host.starts_with("{{") {
        vec![host.to_string()]
    } else {
        host.split('.').map(str::to_string).collect()
    };
    let path = segs.map(str::to_string).collect();
    (host, path, scheme)
}

fn request(c: &Collection, r: &SavedRequest) -> Value {
    let _ = c;
    let (path_params, query): (Vec<&KvPair>, Vec<&KvPair>) =
        r.params.iter().partition(|p| p.key.starts_with(':'));
    let query: Vec<KvPair> = query.into_iter().cloned().collect();
    let mut raw = r.url.clone();
    let on: Vec<String> = query
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| format!("{}={}", p.key, p.value))
        .collect();
    if !on.is_empty() {
        raw = format!("{raw}?{}", on.join("&"));
    }
    let (host, path, scheme) = url_parts(&r.url);
    let mut url = json!({ "raw": raw, "host": host, "path": path });
    if let Some(s) = scheme {
        url["protocol"] = json!(s);
    }
    if !query.is_empty() {
        url["query"] = rows(&query);
    }
    if !path_params.is_empty() {
        url["variable"] = Value::Array(
            path_params
                .iter()
                .map(|p| json!({ "key": p.key.trim_start_matches(':'), "value": p.value }))
                .collect(),
        );
    }
    let method = if r.body_kind == BodyKind::GraphQL {
        "POST".to_string()
    } else {
        r.method.to_ascii_uppercase()
    };
    let mut req = json!({
        "method": method,
        "header": rows(&r.headers),
        "url": url,
    });
    let body = match r.body_kind {
        BodyKind::None => None,
        BodyKind::Json => Some(json!({
            "mode": "raw",
            "raw": r.body,
            "options": { "raw": { "language": "json" } },
        })),
        BodyKind::Raw => {
            let lang = match r.body_content_type.as_str() {
                ct if ct.contains("xml") => "xml",
                ct if ct.contains("html") => "html",
                ct if ct.contains("javascript") => "javascript",
                _ => "text",
            };
            Some(
                json!({ "mode": "raw", "raw": r.body, "options": { "raw": { "language": lang } } }),
            )
        }
        BodyKind::Form => Some(json!({ "mode": "urlencoded", "urlencoded": rows(&r.body_form) })),
        BodyKind::Multipart => Some(json!({
            "mode": "formdata",
            "formdata": r.body_multipart.iter().map(|m| {
                let mut o = if m.is_file {
                    json!({ "key": m.name, "src": m.value, "type": "file" })
                } else {
                    json!({ "key": m.name, "value": m.value, "type": "text" })
                };
                if !m.enabled {
                    o["disabled"] = json!(true);
                }
                if !m.content_type.is_empty() {
                    o["contentType"] = json!(m.content_type);
                }
                o
            }).collect::<Vec<_>>(),
        })),
        BodyKind::GraphQL => Some(json!({
            "mode": "graphql",
            "graphql": { "query": r.body, "variables": r.body_variables },
        })),
    };
    if let Some(b) = body {
        req["body"] = b;
    }
    if let Some(a) = auth(&r.auth) {
        req["auth"] = a;
    }
    if !r.notes.trim().is_empty() {
        req["description"] = json!(r.notes);
    }
    let mut item = json!({ "name": r.name, "request": req });
    let ev = events(&r.pre_script, &r.post_script, &r.tests);
    if !ev.is_empty() {
        item["event"] = Value::Array(ev);
    }
    if !r.examples.is_empty() {
        item["response"] = Value::Array(
            r.examples
                .iter()
                .map(|e| {
                    json!({
                        "name": e.name,
                        "code": e.status,
                        "header": e.headers.iter().map(|(k, v)| json!({ "key": k, "value": v })).collect::<Vec<_>>(),
                        "body": e.body,
                    })
                })
                .collect(),
        );
    }
    item
}

/// A folder's / the collection's auth as Postman's, when it sets a
/// scheme (a kludge token preset alone has none).
fn level_auth(a: &Auth) -> Option<Value> {
    (!matches!(a.kind, AuthKind::None | AuthKind::Inherit))
        .then(|| auth(a))
        .flatten()
}

fn folder_extras(item: &mut Value, s: Option<&FolderSettings>) {
    let Some(s) = s else { return };
    if let Some(a) = level_auth(&s.auth) {
        item["auth"] = a;
    }
    let ev = events(&s.pre_script, &s.post_script, &s.tests);
    if !ev.is_empty() {
        item["event"] = Value::Array(ev);
    }
}

/// The items under `parent` (`""` = the root): its subfolders (in
/// `folders` order), then its requests - each with the `entries` that
/// apply to it as `response` examples marked `_kludge` (8.1).
fn items(c: &Collection, parent: &str, entries: &[Entry]) -> Vec<Value> {
    let mut out = Vec::new();
    for f in &c.folders {
        if crate::tree::parent_of(f) == parent {
            let leaf = f.rsplit('/').next().unwrap_or(f);
            let mut it = json!({ "name": leaf, "item": items(c, f, entries) });
            folder_extras(&mut it, c.folder_settings.get(f));
            out.push(it);
        }
    }
    for r in c.requests.iter().filter(|r| r.folder == parent) {
        if r.method.eq_ignore_ascii_case("WS") {
            continue;
        }
        let mut item = request(c, r);
        let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
        let ex: Vec<Value> = entries
            .iter()
            .filter(|e| e.applies_to(r, &path))
            .map(|e| entry_example(c, r, e))
            .collect();
        if !ex.is_empty() {
            match item.get_mut("response").and_then(Value::as_array_mut) {
                Some(list) => list.extend(ex),
                None => item["response"] = Value::Array(ex),
            }
        }
        out.push(item);
    }
    out
}

/// Entry `e` of request `r` as a Postman `response` example: its name, the
/// request with the entry applied (its plain vars substituted, its body,
/// its headers) as `originalRequest`, code 0, an empty body and
/// `"_kludge": {"entry", "vars"}` - what `import/postman.rs` reads back.
fn entry_example(c: &Collection, r: &SavedRequest, e: &Entry) -> Value {
    let applied = crate::export::safe::applied(r, e);
    json!({
        "name": e.name,
        "originalRequest": request(c, &applied)["request"].clone(),
        "code": 0,
        "body": "",
        "_kludge": { "entry": e.name, "vars": e.vars },
    })
}

/// `c` as Postman v2.1 JSON.
pub fn export(c: &Collection) -> String {
    export_with(c, &[])
}

/// `c` as Postman v2.1 JSON with `entries` as examples on the requests
/// they apply to (the safe export passes [`crate::export::safe::Safe`]'s).
pub fn export_with(c: &Collection, entries: &[Entry]) -> String {
    let id = kludge_sigv4::sha256_hex(c.name.as_bytes());
    let mut v = json!({
        "info": {
            "_postman_id": format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..32]),
            "name": c.name,
            "schema": SCHEMA,
        },
        "item": items(c, "", entries),
    });
    if !c.vars.is_empty() {
        v["variable"] = rows(&c.vars);
    }
    if let Some(a) = level_auth(&c.auth) {
        v["auth"] = a;
    }
    let ev = events(&c.pre_script, &c.post_script, &c.tests);
    if !ev.is_empty() {
        v["event"] = Value::Array(ev);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}
