//! OpenAPI 3 (YAML or JSON): one request per operation. The first
//! server becomes the collection var `baseUrl` and every URL is
//! `{{baseUrl}}<path>`, with `{param}` written as `{{param}}`; the first
//! tag is the folder; `summary` (else `operationId`, else `METHOD path`)
//! the name. Query parameters become params and header parameters
//! headers (the `example` / `schema.default` as value); a JSON request
//! body comes from its `example` (or the first of `examples`), a form
//! body from the schema's properties. Security (operation, else global):
//! HTTP bearer -> `{{token}}`, basic -> `{{username}}` / `{{password}}`,
//! API key -> its name with `{{apiKey}}`. Local `$ref`s
//! (`#/components/...`) are followed.

use serde_json::Value;
use yaml_rust::{Yaml, YamlLoader};

use super::{Imported, blank_request, join_folder, kv};
use crate::{ApiKeyLocation, AuthKind, BodyKind, Collection};

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];
const REF_DEPTH: usize = 16;

/// YAML to JSON (keys as strings; aliases and bad values become null).
fn yaml_to_json(y: &Yaml) -> Value {
    match y {
        Yaml::Real(r) => r
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(r.clone())),
        Yaml::Integer(i) => Value::from(*i),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Boolean(b) => Value::Bool(*b),
        Yaml::Array(a) => Value::Array(a.iter().map(yaml_to_json).collect()),
        Yaml::Hash(h) => Value::Object(
            h.iter()
                .map(|(k, v)| {
                    let key = match k {
                        Yaml::String(s) => s.clone(),
                        Yaml::Integer(i) => i.to_string(),
                        Yaml::Real(r) => r.clone(),
                        Yaml::Boolean(b) => b.to_string(),
                        _ => String::new(),
                    };
                    (key, yaml_to_json(v))
                })
                .collect(),
        ),
        Yaml::Alias(_) | Yaml::Null | Yaml::BadValue => Value::Null,
    }
}

/// How [`parse_with`] names the base URL and marks the operations.
#[derive(Clone, Debug)]
pub struct ParseOpts {
    /// The collection var holding the server URL (`baseUrl` for a file).
    pub base_var: String,
    /// The server URL to use: `Some` for a definition fetched from a link
    /// (`servers[0].url` resolved against the definition URL, else its
    /// origin - [`server_url`]); `None` keeps `servers[0].url` as written.
    pub base_url: Option<String>,
    /// Mark each request with its operation (`source_path` = `METHOD
    /// /path/{template}`, `source_hash` = the hash of the request the spec
    /// made) so a re-import can merge (`import::merge_spec`).
    pub op_keys: bool,
}

impl Default for ParseOpts {
    fn default() -> Self {
        Self {
            base_var: "baseUrl".into(),
            base_url: None,
            op_keys: false,
        }
    }
}

/// What a fetched text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    /// A top-level `openapi: 3.x`.
    OpenApi3,
    /// A top-level `swagger` (2.0): refused.
    Swagger2,
    /// Anything else (HTML, another document, not JSON / YAML).
    Other,
}

/// `text` as a document: JSON, else YAML (`Null` when neither).
pub(crate) fn load_doc(text: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return v;
    }
    YamlLoader::load_from_str(text)
        .ok()
        .and_then(|docs| docs.first().map(yaml_to_json))
        .unwrap_or(Value::Null)
}

/// Which [`DocKind`] `text` is (JSON, else YAML; a top-level `openapi`
/// starting `3.`, or a top-level `swagger`).
pub fn kind_of(text: &str) -> DocKind {
    // An HTML page is never a definition (YAML would read it as a string).
    if text.trim_start().starts_with('<') {
        return DocKind::Other;
    }
    let doc = load_doc(text);
    let Some(obj) = doc.as_object() else {
        return DocKind::Other;
    };
    let version = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    match (obj.get("openapi"), obj.get("swagger")) {
        (Some(v), _) if version(v).starts_with("3.") => DocKind::OpenApi3,
        (None, Some(_)) => DocKind::Swagger2,
        _ => DocKind::Other,
    }
}

/// The server URL of `text`'s definition fetched from `definition_url`:
/// `servers[0].url` resolved against it (a relative one made absolute),
/// else the definition's origin; no trailing `/`.
pub fn server_url(text: &str, definition_url: &str) -> String {
    let doc = load_doc(text);
    let base = reqwest::Url::parse(definition_url).ok();
    let url = match doc.pointer("/servers/0/url").and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => match &base {
            Some(b) => b
                .join(s.trim())
                .map(|u| u.to_string())
                .unwrap_or_else(|_| s.trim().to_string()),
            None => s.trim().to_string(),
        },
        _ => base
            .as_ref()
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default(),
    };
    url.trim_end_matches('/').to_string()
}

/// Parse an OpenAPI 3 document.
pub fn parse(text: &str) -> Result<Imported, String> {
    parse_with(text, &ParseOpts::default())
}

/// Parse an OpenAPI 3 document with `opts` (the base var's name and value,
/// the operation keys).
pub fn parse_with(text: &str, opts: &ParseOpts) -> Result<Imported, String> {
    let doc: Value = if text.trim_start().starts_with('{') {
        serde_json::from_str(text).map_err(|e| format!("openapi: {e}"))?
    } else {
        let docs = YamlLoader::load_from_str(text).map_err(|e| format!("openapi: {e}"))?;
        docs.first().map(yaml_to_json).unwrap_or(Value::Null)
    };
    let version = doc.get("openapi").map(|v| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    match version {
        Some(v) if v.starts_with('3') => {}
        Some(v) => return Err(format!("openapi: version {v} is not 3.x")),
        None => return Err("openapi: no `openapi:` version".into()),
    }
    let title = doc
        .pointer("/info/title")
        .and_then(Value::as_str)
        .unwrap_or("openapi")
        .to_string();
    let mut imp = Imported {
        collection: Collection {
            name: title,
            ..Collection::default()
        },
        ..Imported::default()
    };
    let base_var = opts.base_var.as_str();
    match (
        &opts.base_url,
        doc.pointer("/servers/0/url").and_then(Value::as_str),
    ) {
        (Some(url), _) => imp.collection.vars.push(kv(base_var, url, true)),
        (None, Some(server)) => imp.collection.vars.push(kv(base_var, server, true)),
        (None, None) => {}
    }
    let global_security = doc.get("security").cloned();
    let Some(paths) = doc.get("paths").and_then(Value::as_object) else {
        return Ok(imp);
    };
    for (path, item) in paths {
        let item = resolve(&doc, item, 0);
        let shared_params: Vec<Value> = item
            .get("parameters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for m in METHODS {
            let Some(op) = item.get(*m) else { continue };
            let op = resolve(&doc, op, 0);
            let name = [op.get("summary"), op.get("operationId")]
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| format!("{} {path}", m.to_ascii_uppercase()));
            let mut r = blank_request(&name, m);
            r.url = format!("{{{{{base_var}}}}}{}", templated(path));
            if let Some(tag) = op.pointer("/tags/0").and_then(Value::as_str) {
                r.folder = join_folder("", tag);
            }
            let mut params = shared_params.clone();
            if let Some(p) = op.get("parameters").and_then(Value::as_array) {
                params.extend(p.iter().cloned());
            }
            for p in &params {
                let p = resolve(&doc, p, 0);
                let pname = p.get("name").and_then(Value::as_str).unwrap_or("");
                if pname.is_empty() {
                    continue;
                }
                let value = example_of(&p);
                let required = p.get("required").and_then(Value::as_bool).unwrap_or(false);
                match p.get("in").and_then(Value::as_str) {
                    Some("query") => {
                        r.params
                            .push(kv(pname, &value, required || !value.is_empty()))
                    }
                    Some("header") => r.headers.push(kv(pname, &value, true)),
                    _ => {}
                }
            }
            if let Some(body) = op.get("requestBody") {
                let body = resolve(&doc, body, 0);
                body_into(&doc, &body, &mut r);
            }
            let security = op
                .get("security")
                .cloned()
                .or_else(|| global_security.clone());
            if let Some(sec) = security {
                auth_into(&doc, &sec, &mut r);
            }
            if let Some(d) = op.get("description").and_then(Value::as_str) {
                r.notes = d.trim().to_string();
            }
            if opts.op_keys {
                // The hash first: of the request as the spec made it.
                let bytes = serde_json::to_vec(&r).unwrap_or_default();
                r.source_hash = super::content_hash(&bytes);
                r.source_path = op_key(m, path);
            }
            imp.collection.requests.push(r);
        }
    }
    imp.collection.normalize();
    Ok(imp)
}

/// An operation's key: `GET /users/{id}` (the method upper case, the path
/// template as the spec writes it).
pub fn op_key(method: &str, path: &str) -> String {
    format!("{} {path}", method.to_ascii_uppercase())
}

/// `/users/{id}` -> `/users/{{id}}`.
fn templated(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    let mut rest = path;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        match rest[i..].find('}') {
            Some(j) => {
                out.push_str("{{");
                out.push_str(&rest[i + 1..i + j]);
                out.push_str("}}");
                rest = &rest[i + j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Follow a local `$ref` (`#/a/b`), up to a depth.
fn resolve(doc: &Value, v: &Value, depth: usize) -> Value {
    match v.get("$ref").and_then(Value::as_str) {
        Some(r) if depth < REF_DEPTH => match r.strip_prefix('#') {
            Some(ptr) => doc
                .pointer(ptr)
                .map(|t| resolve(doc, t, depth + 1))
                .unwrap_or(Value::Null),
            None => Value::Null,
        },
        _ => v.clone(),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn example_of(p: &Value) -> String {
    [
        p.get("example"),
        p.pointer("/schema/example"),
        p.pointer("/schema/default"),
    ]
    .into_iter()
    .flatten()
    .map(scalar)
    .next()
    .unwrap_or_default()
}

fn body_into(doc: &Value, body: &Value, r: &mut crate::SavedRequest) {
    let Some(content) = body.get("content").and_then(Value::as_object) else {
        return;
    };
    let json = content
        .iter()
        .find(|(ct, _)| ct.contains("json"))
        .map(|(_, m)| m);
    if let Some(media) = json {
        r.body_kind = BodyKind::Json;
        let example = media
            .get("example")
            .cloned()
            .or_else(|| {
                media
                    .get("examples")
                    .and_then(Value::as_object)
                    .and_then(|e| e.values().next())
                    .map(|e| resolve(doc, e, 0))
                    .and_then(|e| e.get("value").cloned())
            })
            .or_else(|| {
                media
                    .get("schema")
                    .map(|s| resolve(doc, s, 0))
                    .and_then(|s| s.get("example").cloned())
            });
        if let Some(ex) = example {
            r.body = match ex {
                Value::String(s) => s,
                v => serde_json::to_string_pretty(&v).unwrap_or_default(),
            };
        }
        return;
    }
    if let Some(media) = content.get("application/x-www-form-urlencoded") {
        r.body_kind = BodyKind::Form;
        let schema = media
            .get("schema")
            .map(|s| resolve(doc, s, 0))
            .unwrap_or(Value::Null);
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (k, p) in props {
                let p = resolve(doc, p, 0);
                let v = [p.get("example"), p.get("default")]
                    .into_iter()
                    .flatten()
                    .map(scalar)
                    .next()
                    .unwrap_or_default();
                r.body_form.push(kv(k, &v, true));
            }
        }
        return;
    }
    if let Some((ct, media)) = content.iter().next() {
        r.body_kind = BodyKind::Raw;
        r.body_content_type = ct.clone();
        if let Some(ex) = media.get("example") {
            r.body = scalar(ex);
        }
    }
}

fn auth_into(doc: &Value, security: &Value, r: &mut crate::SavedRequest) {
    let Some(first) = security.as_array().and_then(|a| a.first()) else {
        return;
    };
    let Some(name) = first.as_object().and_then(|o| o.keys().next()) else {
        return;
    };
    let Some(scheme) = doc
        .pointer(&format!(
            "/components/securitySchemes/{}",
            name.replace('/', "~1")
        ))
        .map(|s| resolve(doc, s, 0))
    else {
        return;
    };
    let kind = scheme.get("type").and_then(Value::as_str).unwrap_or("");
    let http_scheme = scheme
        .get("scheme")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    match (kind, http_scheme.as_str()) {
        ("http", "bearer") | ("oauth2", _) | ("openIdConnect", _) => {
            r.auth.kind = AuthKind::Bearer;
            r.auth.bearer_token = "{{token}}".into();
        }
        ("http", "basic") => {
            r.auth.kind = AuthKind::Basic;
            r.auth.basic_username = "{{username}}".into();
            r.auth.basic_password = "{{password}}".into();
        }
        ("apiKey", _) => {
            r.auth.kind = AuthKind::ApiKey;
            r.auth.api_key_name = scheme
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("X-API-Key")
                .to_string();
            r.auth.api_key_value = "{{apiKey}}".into();
            r.auth.api_key_in = match scheme.get("in").and_then(Value::as_str) {
                Some("query") => ApiKeyLocation::Query,
                _ => ApiKeyLocation::Header,
            };
        }
        _ => {}
    }
}
