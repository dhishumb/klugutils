//! Postman collection v2.1 (`info.schema` names it): `item` trees of
//! folders (an item with `item`) and requests. Read: method, URL (`raw`
//! or the string form; the query moves to params, `disabled` kept),
//! headers, body (`raw` - JSON when `options.raw.language` says so or it
//! parses -, `urlencoded`, `formdata` with file parts, `graphql`), auth
//! (`bearer`, `basic`, `apikey`, `digest`, `ntlm`, `awsv4`, an `oauth2`
//! access token; request-level, else the folder's / collection's),
//! `prerequest` / `test` scripts (JavaScript, as the pre / post script;
//! a folder's and the collection's as theirs), path `variable`s as `:name`
//! params, `response`s as examples, the description as the request's
//! notes, and the collection's `variable` list as its vars.

use serde_json::Value;

use super::{Imported, blank_request, join_folder, kv, pretty, split_query};
use crate::{ApiKeyLocation, Auth, AuthKind, BodyKind, Collection, KvPair, MultipartRow};

const MAX_DEPTH: usize = 32;

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn disabled(v: &Value) -> bool {
    v.get("disabled").and_then(Value::as_bool).unwrap_or(false)
}

fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Parse a Postman v2.1 export.
pub fn parse(text: &str) -> Result<Imported, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("postman: {e}"))?;
    let schema = v
        .pointer("/info/schema")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !schema.contains("v2.1") && !schema.contains("v2.0") {
        return Err(format!(
            "postman: schema `{schema}` is not v2.0 / v2.1 (export the collection as v2.1)"
        ));
    }
    let mut imp = Imported {
        collection: Collection {
            name: v
                .pointer("/info/name")
                .and_then(Value::as_str)
                .unwrap_or("postman")
                .to_string(),
            vars: v
                .get("variable")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|x| kv(s(x, "key"), &value_str(&x["value"]), !disabled(x)))
                        .filter(|p| !p.key.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            ..Collection::default()
        },
        ..Imported::default()
    };
    let top_auth = v.get("auth").map(auth_of).unwrap_or_default();
    let (pre, post) = scripts_of(&v);
    imp.collection.pre_script = pre;
    imp.collection.post_script = post;
    if let Some(items) = v.get("item").and_then(Value::as_array) {
        items_into(items, "", &top_auth, 0, &mut imp);
    }
    imp.collection.normalize();
    Ok(imp)
}

fn items_into(items: &[Value], folder: &str, inherited: &Auth, depth: usize, imp: &mut Imported) {
    if depth > MAX_DEPTH {
        imp.notes
            .push("postman: folders nested too deep, skipped".into());
        return;
    }
    for it in items {
        let name = s(it, "name");
        if let Some(children) = it.get("item").and_then(Value::as_array) {
            let path = join_folder(folder, if name.is_empty() { "folder" } else { name });
            imp.collection.folders.push(path.clone());
            let auth = it
                .get("auth")
                .map(auth_of)
                .unwrap_or_else(|| inherited.clone());
            let (pre, post) = scripts_of(it);
            if !pre.is_empty() || !post.is_empty() {
                let f = imp
                    .collection
                    .folder_settings
                    .entry(path.clone())
                    .or_default();
                f.pre_script = pre;
                f.post_script = post;
            }
            items_into(children, &path, &auth, depth + 1, imp);
            continue;
        }
        let Some(req) = it.get("request") else {
            continue;
        };
        let mut r = blank_request(if name.is_empty() { "request" } else { name }, "GET");
        r.folder = folder.to_string();
        if req.is_string() {
            r.url = req.as_str().unwrap_or("").to_string();
            imp.collection.requests.push(r);
            continue;
        }
        let m = s(req, "method");
        if !m.is_empty() {
            r.method = m.to_ascii_uppercase();
        }
        match req.get("url") {
            Some(Value::String(u)) => {
                let (base, q) = split_query(u);
                r.url = base;
                r.params = q.iter().map(|(k, v)| kv(k, v, true)).collect();
            }
            Some(u @ Value::Object(_)) => {
                let (base, q) = split_query(s(u, "raw"));
                r.url = base;
                r.params = match u.get("query").and_then(Value::as_array) {
                    Some(qs) => qs
                        .iter()
                        .map(|x| kv(s(x, "key"), &value_str(&x["value"]), !disabled(x)))
                        .collect(),
                    None => q.iter().map(|(k, v)| kv(k, v, true)).collect(),
                };
                if let Some(vars) = u.get("variable").and_then(Value::as_array) {
                    r.params.extend(
                        vars.iter().filter(|x| !s(x, "key").is_empty()).map(|x| {
                            kv(&format!(":{}", s(x, "key")), &value_str(&x["value"]), true)
                        }),
                    );
                }
            }
            _ => {}
        }
        r.headers = req
            .get("header")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|h| kv(s(h, "key"), &value_str(&h["value"]), !disabled(h)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(b) = req.get("body") {
            body_into(b, &mut r, &mut imp.notes);
        }
        r.auth = req
            .get("auth")
            .map(auth_of)
            .unwrap_or_else(|| inherited.clone());
        let (pre, post) = scripts_of(it);
        r.pre_script = pre;
        r.post_script = post;
        if let Some(resps) = it.get("response").and_then(Value::as_array) {
            r.examples = resps
                .iter()
                .map(|x| crate::Example {
                    name: s(x, "name").to_string(),
                    status: x.get("code").and_then(Value::as_u64).unwrap_or(0) as u16,
                    headers: x
                        .get("header")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .map(|h| (s(h, "key").to_string(), value_str(&h["value"])))
                                .collect()
                        })
                        .unwrap_or_default(),
                    body: s(x, "body").to_string(),
                    saved_at: 0,
                })
                .collect();
        }
        r.notes = match req.get("description") {
            Some(Value::String(d)) => d.clone(),
            Some(d @ Value::Object(_)) => s(d, "content").to_string(),
            _ => String::new(),
        };
        imp.collection.requests.push(r);
    }
}

/// An item's (or the collection's) `prerequest` and `test` scripts.
fn scripts_of(it: &Value) -> (String, String) {
    let (mut pre, mut post) = (String::new(), String::new());
    if let Some(events) = it.get("event").and_then(Value::as_array) {
        for e in events {
            let code = match e.pointer("/script/exec") {
                Some(Value::Array(lines)) => lines
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some(Value::String(t)) => t.clone(),
                _ => String::new(),
            };
            match s(e, "listen") {
                "prerequest" => pre = code,
                "test" => post = code,
                _ => {}
            }
        }
    }
    (pre, post)
}

fn body_into(b: &Value, r: &mut crate::SavedRequest, notes: &mut Vec<String>) {
    match s(b, "mode") {
        "raw" => {
            let raw = s(b, "raw").to_string();
            let lang = b
                .pointer("/options/raw/language")
                .and_then(Value::as_str)
                .unwrap_or("");
            let is_json =
                lang == "json" || (lang.is_empty() && serde_json::from_str::<Value>(&raw).is_ok());
            if is_json {
                r.body_kind = BodyKind::Json;
                r.body = pretty(&raw);
            } else {
                r.body_kind = BodyKind::Raw;
                r.body_content_type = match lang {
                    "xml" => "application/xml",
                    "html" => "text/html",
                    "javascript" => "application/javascript",
                    _ => "text/plain",
                }
                .into();
                r.body = raw;
            }
        }
        "urlencoded" => {
            r.body_kind = BodyKind::Form;
            r.body_form = rows(b.get("urlencoded"));
        }
        "formdata" => {
            r.body_kind = BodyKind::Multipart;
            r.body_multipart = b
                .get("formdata")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|x| {
                            let file = s(x, "type") == "file";
                            MultipartRow {
                                enabled: !disabled(x),
                                name: s(x, "key").to_string(),
                                value: if file {
                                    value_str(&x["src"])
                                } else {
                                    value_str(&x["value"])
                                },
                                is_file: file,
                                content_type: s(x, "contentType").to_string(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        "graphql" => {
            r.body_kind = BodyKind::GraphQL;
            r.body = b
                .pointer("/graphql/query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            r.body_variables = match b.pointer("/graphql/variables") {
                Some(Value::String(t)) => pretty(t),
                Some(v @ Value::Object(_)) => serde_json::to_string_pretty(v).unwrap_or_default(),
                _ => String::new(),
            };
        }
        "" | "none" => {}
        other => notes.push(format!(
            "postman: `{}`: body mode `{other}` not imported",
            r.name
        )),
    }
}

fn rows(v: Option<&Value>) -> Vec<KvPair> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|x| kv(s(x, "key"), &value_str(&x["value"]), !disabled(x)))
                .collect()
        })
        .unwrap_or_default()
}

/// A Postman auth object: `{type, <type>: [{key, value}]}`.
fn auth_of(a: &Value) -> Auth {
    let kind = s(a, "type");
    let field = |name: &str| -> String {
        a.get(kind)
            .and_then(Value::as_array)
            .and_then(|l| l.iter().find(|x| s(x, "key") == name))
            .map(|x| value_str(&x["value"]))
            .unwrap_or_default()
    };
    let mut out = Auth::default();
    match kind {
        "bearer" => {
            out.kind = AuthKind::Bearer;
            out.bearer_token = field("token");
        }
        "basic" => {
            out.kind = AuthKind::Basic;
            out.basic_username = field("username");
            out.basic_password = field("password");
        }
        "apikey" => {
            out.kind = AuthKind::ApiKey;
            out.api_key_name = field("key");
            out.api_key_value = field("value");
            out.api_key_in = if field("in") == "query" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            };
        }
        "digest" | "ntlm" => {
            out.kind = if kind == "digest" {
                AuthKind::Digest
            } else {
                AuthKind::Ntlm
            };
            out.basic_username = field("username");
            out.basic_password = field("password");
            out.ntlm_domain = field("domain");
        }
        "awsv4" => {
            out.kind = AuthKind::AwsV4;
            out.aws_access_key_id = field("accessKey");
            out.aws_secret_access_key = field("secretKey");
            out.aws_session_token = field("sessionToken");
            out.aws_region = field("region");
            out.aws_service = field("service");
        }
        "oauth2" => {
            out.kind = AuthKind::OAuth2;
            out.oauth.access_token = field("accessToken");
            out.oauth.token_url = field("accessTokenUrl");
            out.oauth.client_id = field("clientId");
            out.oauth.scope = field("scope");
        }
        _ => {}
    }
    out
}
