//! Bruno collections: `.bru` files in a folder tree with `bruno.json`
//! at the root and `environments/*.bru` beside the requests.
//!
//! The `.bru` subset read here: top-level blocks `name {` ... `}` (a
//! closing brace at column 0) and `name [` ... `]`. Dictionary blocks
//! hold `key: value` lines (split at the first `:`, `~` in front = a
//! disabled row); text blocks (`body:*` other than the form ones,
//! `script:*`, `tests`, `docs`) hold raw text indented by two spaces.
//!
//! | block | lands in |
//! | --- | --- |
//! | `meta` | `name`, `type` (`graphql` = GraphQL body), `seq` (order) |
//! | `get` / `post` / `put` / `patch` / `delete` / `head` / `options` | method, `url`, `body` (which body block is live), `auth` |
//! | `params:query` | params (the URL keeps no query) |
//! | `headers` | headers |
//! | `auth:bearer` / `auth:basic` / `auth:apikey` | auth |
//! | `body:json` / `body:text` / `body:xml` / `body:sparql` | body (JSON / Raw with a content type) |
//! | `body:form-urlencoded` / `body:multipart-form` | form rows / multipart parts (`@file(..)` = a file part) |
//! | `body:graphql` / `body:graphql:vars` | GraphQL query / variables |
//! | `script:pre-request` / `script:post-response` | pre / post script (JavaScript, run by `node` as any kludge script) |
//! | `docs` | the request's notes |
//! | `settings` | ignored |
//! | anything else (`vars:*`, `assert`, `tests`, `params:path`, other auth modes) | kept in the notes as `[bru <name>] not imported` + its text |
//!
//! `folder.bru` gives a folder's order (`meta seq`); `collection.bru`'s
//! `vars:pre-request` become the collection's vars. An environment file
//! is `vars { k: v }` plus `vars:secret [ a, b ]`.

use std::path::Path;

use super::{Imported, ImportedEnv, blank_request, content_hash, kv, rel_path, split_query};
use crate::{ApiKeyLocation, AuthKind, BodyKind, Collection, KvPair, MultipartRow, SavedRequest};

const METHOD_BLOCKS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options"];
const MAX_DEPTH: usize = 32;

/// How a block's inner lines read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Dict,
    List,
    Text,
}

/// One top-level block: its name and inner lines (verbatim).
#[derive(Clone, Debug)]
struct Block {
    name: String,
    shape: Shape,
    lines: Vec<String>,
}

fn is_text_block(name: &str) -> bool {
    (name.starts_with("body:") && name != "body:form-urlencoded" && name != "body:multipart-form")
        || name.starts_with("script:")
        || name == "tests"
        || name == "docs"
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let t = line.trim();
        let (name, close, list) = if let Some(n) = t.strip_suffix('{') {
            (n.trim(), "}", false)
        } else if let Some(n) = t.strip_suffix('[') {
            (n.trim(), "]", true)
        } else {
            continue;
        };
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        let mut inner = Vec::new();
        for l in lines.by_ref() {
            if l.trim_end() == close {
                break;
            }
            inner.push(l.to_string());
        }
        let shape = if list {
            Shape::List
        } else if is_text_block(name) {
            Shape::Text
        } else {
            Shape::Dict
        };
        out.push(Block {
            name: name.to_string(),
            shape,
            lines: inner,
        });
    }
    out
}

/// `(key, value, enabled)` rows of a dictionary block.
fn dict(b: &Block) -> Vec<(String, String, bool)> {
    b.lines
        .iter()
        .filter_map(|l| {
            let t = l.trim();
            if t.is_empty() {
                return None;
            }
            let (enabled, t) = match t.strip_prefix('~') {
                Some(rest) => (false, rest),
                None => (true, t),
            };
            let (k, v) = t.split_once(':').unwrap_or((t, ""));
            let k = k.trim();
            let k = k
                .strip_prefix('"')
                .and_then(|k| k.strip_suffix('"'))
                .unwrap_or(k);
            Some((k.to_string(), v.trim().to_string(), enabled))
        })
        .collect()
}

fn dict_get(b: &Block, key: &str) -> Option<String> {
    dict(b)
        .into_iter()
        .find(|(k, _, _)| k == key)
        .map(|(_, v, _)| v)
}

/// A text block's content: two spaces of indent off each line, blank
/// lines at either end dropped.
fn text_of(b: &Block) -> String {
    let lines: Vec<&str> = b
        .lines
        .iter()
        .map(|l| {
            l.strip_prefix("  ")
                .unwrap_or_else(|| l.trim_start_matches(' '))
        })
        .collect();
    let start = lines.iter().position(|l| !l.trim().is_empty());
    let end = lines.iter().rposition(|l| !l.trim().is_empty());
    match (start, end) {
        (Some(s), Some(e)) => lines[s..=e].join("\n"),
        _ => String::new(),
    }
}

fn list(b: &Block) -> Vec<String> {
    b.lines
        .iter()
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn pairs(b: &Block) -> Vec<KvPair> {
    dict(b)
        .into_iter()
        .map(|(k, v, on)| kv(&k, &v, on))
        .collect()
}

/// A parsed `.bru` request: the request, its `meta seq`, and whether its
/// auth was `inherit` (counted in the import log, not noted per request).
pub(crate) struct BruRequest {
    pub request: SavedRequest,
    pub seq: i64,
    pub inherits_auth: bool,
}

/// Parse one `.bru` request file. `fallback_name` names a file with no
/// `meta name`.
pub(crate) fn parse_bru(text: &str, fallback_name: &str) -> BruRequest {
    let bs = blocks(text);
    let mut r = blank_request(fallback_name, "GET");
    let mut seq = i64::MAX;
    let mut graphql = false;
    let mut body_mode = String::from("none");
    let mut auth_mode = String::from("none");
    let mut notes: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let find = |name: &str| bs.iter().find(|b| b.name == name);

    if let Some(m) = find("meta") {
        if let Some(n) = dict_get(m, "name").filter(|n| !n.is_empty()) {
            r.name = n;
        }
        graphql = dict_get(m, "type").is_some_and(|t| t == "graphql");
        seq = dict_get(m, "seq")
            .and_then(|s| s.parse().ok())
            .unwrap_or(i64::MAX);
    }
    if let Some(mb) = bs.iter().find(|b| METHOD_BLOCKS.contains(&b.name.as_str())) {
        r.method = mb.name.to_ascii_uppercase();
        r.url = dict_get(mb, "url").unwrap_or_default();
        body_mode = dict_get(mb, "body").unwrap_or_else(|| "none".into());
        auth_mode = dict_get(mb, "auth").unwrap_or_else(|| "none".into());
    }
    let (base, url_query) = split_query(&r.url);
    match find("params:query") {
        Some(p) => {
            r.url = base;
            r.params = pairs(p);
        }
        None if !url_query.is_empty() => {
            r.url = base;
            r.params = url_query.iter().map(|(k, v)| kv(k, v, true)).collect();
        }
        None => {}
    }
    if let Some(h) = find("headers") {
        r.headers = pairs(h);
    }

    match body_mode.as_str() {
        "json" => {
            r.body_kind = BodyKind::Json;
            r.body = find("body:json").map(text_of).unwrap_or_default();
        }
        "text" | "xml" | "sparql" => {
            r.body_kind = BodyKind::Raw;
            r.body_content_type = match body_mode.as_str() {
                "xml" => "application/xml",
                "sparql" => "application/sparql-query",
                _ => "text/plain",
            }
            .into();
            r.body = find(&format!("body:{body_mode}"))
                .map(text_of)
                .unwrap_or_default();
        }
        "formUrlEncoded" => {
            r.body_kind = BodyKind::Form;
            r.body_form = find("body:form-urlencoded").map(pairs).unwrap_or_default();
        }
        "multipartForm" => {
            r.body_kind = BodyKind::Multipart;
            r.body_multipart = find("body:multipart-form")
                .map(|b| {
                    dict(b)
                        .into_iter()
                        .map(|(k, v, on)| {
                            let file = v
                                .strip_prefix("@file(")
                                .and_then(|s| s.strip_suffix(')'))
                                .map(str::to_string);
                            MultipartRow {
                                enabled: on,
                                name: k,
                                is_file: file.is_some(),
                                value: file.unwrap_or(v),
                                content_type: String::new(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        "graphql" => graphql = true,
        "none" => {}
        other => notes.push(format!("[bru] body mode `{other}` not imported")),
    }
    if graphql {
        r.body_kind = BodyKind::GraphQL;
        r.body = find("body:graphql").map(text_of).unwrap_or_default();
        r.body_variables = find("body:graphql:vars").map(text_of).unwrap_or_default();
    }

    let mut inherits_auth = false;
    match auth_mode.as_str() {
        "bearer" => {
            r.auth.kind = AuthKind::Bearer;
            r.auth.bearer_token = find("auth:bearer")
                .and_then(|b| dict_get(b, "token"))
                .unwrap_or_default();
        }
        "basic" => {
            r.auth.kind = AuthKind::Basic;
            if let Some(b) = find("auth:basic") {
                r.auth.basic_username = dict_get(b, "username").unwrap_or_default();
                r.auth.basic_password = dict_get(b, "password").unwrap_or_default();
            }
        }
        "apikey" => {
            r.auth.kind = AuthKind::ApiKey;
            if let Some(b) = find("auth:apikey") {
                r.auth.api_key_name = dict_get(b, "key").unwrap_or_default();
                r.auth.api_key_value = dict_get(b, "value").unwrap_or_default();
                r.auth.api_key_in = match dict_get(b, "placement").as_deref() {
                    Some("queryparams") | Some("query") => ApiKeyLocation::Query,
                    _ => ApiKeyLocation::Header,
                };
            }
        }
        "inherit" => inherits_auth = true,
        "none" => {}
        other => notes.push(format!("[bru] auth mode `{other}` not imported")),
    }

    if let Some(s) = find("script:pre-request") {
        r.pre_script = text_of(s);
    }
    if let Some(s) = find("script:post-response") {
        r.post_script = text_of(s);
    }
    let docs = find("docs").map(text_of).unwrap_or_default();

    for b in &bs {
        let n = b.name.as_str();
        let known = n == "meta"
            || n == "settings"
            || METHOD_BLOCKS.contains(&n)
            || matches!(
                n,
                "params:query" | "headers" | "script:pre-request" | "script:post-response" | "docs"
            )
            || AUTH_READ.contains(&n)
            || BODY_READ.contains(&n)
            || (graphql && n.starts_with("body:graphql"));
        if known {
            continue;
        }
        let content = match b.shape {
            Shape::Text => text_of(b),
            _ => b
                .lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if content.is_empty() {
            continue;
        }
        unknown.push(format!("[bru {n}] not imported:\n{content}"));
    }
    let mut all = Vec::new();
    if !docs.is_empty() {
        all.push(docs);
    }
    all.extend(notes);
    all.extend(unknown);
    r.notes = all.join("\n\n");
    BruRequest {
        request: r,
        seq,
        inherits_auth,
    }
}

/// Auth blocks that are read (or harmlessly ignored) when another mode is live.
const AUTH_READ: &[&str] = &["auth:bearer", "auth:basic", "auth:apikey"];
/// Body blocks kept by Bruno for a mode that isn't live: dropped quietly.
const BODY_READ: &[&str] = &[
    "body:json",
    "body:text",
    "body:xml",
    "body:sparql",
    "body:form-urlencoded",
    "body:multipart-form",
];

/// Parse an environment file (`environments/<name>.bru`).
pub(crate) fn parse_env(text: &str, name: &str) -> ImportedEnv {
    let bs = blocks(text);
    let mut e = ImportedEnv {
        name: name.to_string(),
        ..ImportedEnv::default()
    };
    for b in &bs {
        match (b.name.as_str(), b.shape) {
            ("vars", Shape::Dict) => {
                e.vars = dict(b)
                    .into_iter()
                    .filter(|(k, _, on)| *on && !k.is_empty())
                    .map(|(k, v, _)| (k, v))
                    .collect();
            }
            ("vars:secret", Shape::List) => e.secrets = list(b),
            _ => {}
        }
    }
    e.secrets.retain(|s| !e.vars.iter().any(|(k, _)| k == s));
    e
}

/// Read a Bruno collection folder. Every request carries its file
/// (`source_path`, relative to `root`) and content hash, so the result
/// can be linked; [`super::import_into_store`] clears them for a copy.
pub fn read_folder(root: &Path) -> Result<Imported, String> {
    let manifest = super::read_text(&root.join("bruno.json"))?;
    let manifest: serde_json::Value = serde_json::from_str(&manifest)
        .map_err(|e| format!("{}: bruno.json: {e}", root.display()))?;
    let name = manifest
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "bruno".into())
        });
    let ignore: Vec<String> = manifest
        .get("ignore")
        .and_then(|i| i.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(|s| s.trim_matches('/').to_string()))
                .collect()
        })
        .unwrap_or_default();

    let mut imp = Imported {
        collection: Collection {
            name,
            ..Collection::default()
        },
        ..Imported::default()
    };
    let mut inherit = 0usize;
    walk(root, root, "", 0, &ignore, &mut imp, &mut inherit)?;
    if inherit > 0 {
        imp.notes.push(format!(
            "{inherit} request(s) inherit the collection's auth: imported with none (inheritance is not supported yet)"
        ));
    }

    // Collection-level file: its vars become the collection's.
    let cfile = root.join("collection.bru");
    if cfile.is_file() {
        let text = super::read_text(&cfile)?;
        let bs = blocks(&text);
        for b in &bs {
            match b.name.as_str() {
                "vars:pre-request" => imp.collection.vars = pairs(b),
                "meta" | "docs" => {}
                other if !b.lines.iter().all(|l| l.trim().is_empty()) => imp.notes.push(format!(
                    "collection.bru: block `{other}` not imported (collection-level settings are not supported yet)"
                )),
                _ => {}
            }
        }
    }

    let env_dir = root.join("environments");
    if env_dir.is_dir() {
        let mut files: Vec<_> = std::fs::read_dir(&env_dir)
            .map_err(|e| format!("{}: {e}", env_dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "bru"))
            .collect();
        files.sort();
        for f in files {
            let stem = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            imp.envs.push(parse_env(&super::read_text(&f)?, &stem));
        }
    }
    imp.collection.normalize();
    Ok(imp)
}

#[allow(clippy::too_many_arguments)]
fn walk(
    root: &Path,
    dir: &Path,
    folder: &str,
    depth: usize,
    ignore: &[String],
    imp: &mut Imported,
    inherit: &mut usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        imp.notes
            .push(format!("{}: nested too deep, skipped", dir.display()));
        return Ok(());
    }
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
    {
        let p = e.path();
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') || n == "node_modules" {
            continue;
        }
        let rel = rel_path(root, &p);
        if ignore.iter().any(|i| *i == rel || *i == n) {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth == 0 && n == "environments" {
                continue;
            }
            dirs.push((p, n));
        } else if ft.is_file()
            && p.extension().is_some_and(|x| x == "bru")
            && n != "folder.bru"
            && !(depth == 0 && n == "collection.bru")
        {
            files.push(p);
        }
    }

    let mut reqs: Vec<(i64, String, SavedRequest)> = Vec::new();
    for f in files {
        let bytes = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parsed = parse_bru(&text, &stem);
        if parsed.inherits_auth {
            *inherit += 1;
        }
        let mut r = parsed.request;
        r.folder = folder.to_string();
        r.source_path = rel_path(root, &f);
        r.source_hash = content_hash(&bytes);
        reqs.push((parsed.seq, r.name.to_lowercase(), r));
    }
    reqs.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    imp.collection
        .requests
        .extend(reqs.into_iter().map(|(_, _, r)| r));

    // Folders in `folder.bru` seq order, then by name.
    let mut sub: Vec<(i64, String, std::path::PathBuf)> = dirs
        .into_iter()
        .map(|(p, n)| {
            let seq = std::fs::read_to_string(p.join("folder.bru"))
                .ok()
                .and_then(|t| {
                    blocks(&t)
                        .iter()
                        .find(|b| b.name == "meta")
                        .and_then(|m| dict_get(m, "seq"))
                        .and_then(|s| s.parse().ok())
                })
                .unwrap_or(i64::MAX);
            (seq, n, p)
        })
        .collect();
    sub.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    for (_, n, p) in sub {
        let path = super::join_folder(folder, &n);
        imp.collection.folders.push(path.clone());
        walk(root, &p, &path, depth + 1, ignore, imp, inherit)?;
    }
    Ok(())
}

fn push_dict(out: &mut String, name: &str, rows: &[(String, String, bool)]) {
    if rows.is_empty() {
        return;
    }
    out.push_str(name);
    out.push_str(" {\n");
    for (k, v, on) in rows {
        let tilde = if *on { "" } else { "~" };
        if v.is_empty() {
            out.push_str(&format!("  {tilde}{k}:\n"));
        } else {
            out.push_str(&format!("  {tilde}{k}: {v}\n"));
        }
    }
    out.push_str("}\n\n");
}

fn push_text(out: &mut String, name: &str, body: &str) {
    if body.trim().is_empty() {
        return;
    }
    out.push_str(name);
    out.push_str(" {\n");
    for l in body.lines() {
        if l.is_empty() {
            out.push('\n');
        } else {
            out.push_str("  ");
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str("}\n\n");
}

fn kv_rows(p: &[KvPair]) -> Vec<(String, String, bool)> {
    p.iter()
        .filter(|p| !p.key.is_empty())
        .map(|p| (p.key.clone(), one_line(&p.value), p.enabled))
        .collect()
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// One request as `.bru` text.
pub fn to_bru(r: &SavedRequest, seq: usize) -> String {
    let mut out = String::new();
    let graphql = r.body_kind == BodyKind::GraphQL;
    push_dict(
        &mut out,
        "meta",
        &[
            ("name".into(), one_line(&r.name), true),
            (
                "type".into(),
                if graphql { "graphql" } else { "http" }.into(),
                true,
            ),
            ("seq".into(), seq.to_string(), true),
        ],
    );
    let method = r.method.to_ascii_lowercase();
    let method = if METHOD_BLOCKS.contains(&method.as_str()) {
        method
    } else {
        "get".into()
    };
    let mut url = r.url.clone();
    let on: Vec<String> = r
        .params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| {
            if p.value.is_empty() {
                p.key.clone()
            } else {
                format!("{}={}", p.key, p.value)
            }
        })
        .collect();
    if !on.is_empty() && !url.contains('?') {
        url = format!("{url}?{}", on.join("&"));
    }
    let body = match r.body_kind {
        BodyKind::None => "none",
        BodyKind::Json => "json",
        BodyKind::Raw => match r.body_content_type.as_str() {
            "application/xml" | "text/xml" => "xml",
            "application/sparql-query" => "sparql",
            _ => "text",
        },
        BodyKind::Form => "formUrlEncoded",
        BodyKind::Multipart => "multipartForm",
        BodyKind::GraphQL => "graphql",
    };
    let auth = match r.auth.kind {
        AuthKind::Bearer => "bearer",
        AuthKind::Basic => "basic",
        AuthKind::ApiKey => "apikey",
        AuthKind::None | AuthKind::OAuth2 => "none",
    };
    push_dict(
        &mut out,
        &method,
        &[
            ("url".into(), one_line(&url), true),
            ("body".into(), body.into(), true),
            ("auth".into(), auth.into(), true),
        ],
    );
    let params = kv_rows(&r.params);
    if !params.is_empty() {
        push_dict(&mut out, "params:query", &params);
    }
    push_dict(&mut out, "headers", &kv_rows(&r.headers));
    match r.auth.kind {
        AuthKind::Bearer => push_dict(
            &mut out,
            "auth:bearer",
            &[("token".into(), one_line(&r.auth.bearer_token), true)],
        ),
        AuthKind::Basic => push_dict(
            &mut out,
            "auth:basic",
            &[
                ("username".into(), one_line(&r.auth.basic_username), true),
                ("password".into(), one_line(&r.auth.basic_password), true),
            ],
        ),
        AuthKind::ApiKey => push_dict(
            &mut out,
            "auth:apikey",
            &[
                ("key".into(), one_line(&r.auth.api_key_name), true),
                ("value".into(), one_line(&r.auth.api_key_value), true),
                (
                    "placement".into(),
                    match r.auth.api_key_in {
                        ApiKeyLocation::Header => "header",
                        ApiKeyLocation::Query => "queryparams",
                    }
                    .into(),
                    true,
                ),
            ],
        ),
        AuthKind::None | AuthKind::OAuth2 => {}
    }
    match r.body_kind {
        BodyKind::Json => push_text(&mut out, "body:json", &r.body),
        BodyKind::Raw => push_text(&mut out, &format!("body:{body}"), &r.body),
        BodyKind::Form => push_dict(&mut out, "body:form-urlencoded", &kv_rows(&r.body_form)),
        BodyKind::Multipart => {
            let rows: Vec<(String, String, bool)> = r
                .body_multipart
                .iter()
                .filter(|m| !m.name.is_empty())
                .map(|m| {
                    let v = if m.is_file {
                        format!("@file({})", m.value)
                    } else {
                        one_line(&m.value)
                    };
                    (m.name.clone(), v, m.enabled)
                })
                .collect();
            push_dict(&mut out, "body:multipart-form", &rows);
        }
        BodyKind::GraphQL => {
            push_text(&mut out, "body:graphql", &r.body);
            push_text(&mut out, "body:graphql:vars", &r.body_variables);
        }
        BodyKind::None => {}
    }
    push_text(&mut out, "script:pre-request", &r.pre_script);
    push_text(&mut out, "script:post-response", &r.post_script);
    push_text(&mut out, "docs", &r.notes);
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// A file name for `name`: path separators and other awkward characters
/// become `-`.
fn file_stem_for(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect();
    if s.is_empty() || s == "." || s == ".." {
        "request".into()
    } else {
        s
    }
}

/// Write `c` as a new Bruno folder at `dir` (refused when `dir` exists
/// and is not empty; never into a linked folder in place): `bruno.json`,
/// `collection.bru` for the collection's vars, a directory with a
/// `folder.bru` per folder and a `.bru` per request. Returns the number
/// of requests written.
pub fn export_folder(c: &Collection, dir: &Path) -> Result<usize, String> {
    if dir.exists() {
        let busy = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .next()
            .is_some();
        if busy {
            return Err(format!(
                "{} exists and is not empty (export writes a new folder)",
                dir.display()
            ));
        }
    }
    let io = |e: std::io::Error, p: &Path| format!("{}: {e}", p.display());
    std::fs::create_dir_all(dir).map_err(|e| io(e, dir))?;
    let manifest = serde_json::json!({
        "version": "1",
        "name": c.name,
        "type": "collection",
        "ignore": ["node_modules", ".git"],
    });
    let mf = dir.join("bruno.json");
    std::fs::write(
        &mf,
        serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n",
    )
    .map_err(|e| io(e, &mf))?;
    if !c.vars.is_empty() {
        let mut t = String::new();
        push_dict(&mut t, "meta", &[("name".into(), one_line(&c.name), true)]);
        push_dict(&mut t, "vars:pre-request", &kv_rows(&c.vars));
        let p = dir.join("collection.bru");
        std::fs::write(&p, t.trim_end().to_string() + "\n").map_err(|e| io(e, &p))?;
    }
    // Folders: siblings numbered in `folders` order.
    let mut sibling_seq: std::collections::HashMap<String, usize> = Default::default();
    for f in &c.folders {
        let parent = f.rsplit_once('/').map(|(p, _)| p).unwrap_or("").to_string();
        let seq = sibling_seq.entry(parent).or_insert(0);
        *seq += 1;
        let d = dir.join(folder_dir(f));
        std::fs::create_dir_all(&d).map_err(|e| io(e, &d))?;
        let leaf = f.rsplit('/').next().unwrap_or(f);
        let mut t = String::new();
        push_dict(
            &mut t,
            "meta",
            &[
                ("name".into(), one_line(leaf), true),
                ("seq".into(), seq.to_string(), true),
            ],
        );
        let p = d.join("folder.bru");
        std::fs::write(&p, t.trim_end().to_string() + "\n").map_err(|e| io(e, &p))?;
    }
    let mut used: std::collections::HashSet<String> = Default::default();
    let mut seq_in: std::collections::HashMap<String, usize> = Default::default();
    for r in &c.requests {
        let d = dir.join(folder_dir(&r.folder));
        std::fs::create_dir_all(&d).map_err(|e| io(e, &d))?;
        let stem = file_stem_for(&r.name);
        let mut file = format!("{stem}.bru");
        let mut n = 2;
        while !used.insert(format!("{}/{}", r.folder, file.to_lowercase())) {
            file = format!("{stem}-{n}.bru");
            n += 1;
        }
        let seq = seq_in.entry(r.folder.clone()).or_insert(0);
        *seq += 1;
        let p = d.join(&file);
        std::fs::write(&p, to_bru(r, *seq) + "\n").map_err(|e| io(e, &p))?;
    }
    Ok(c.requests.len())
}

fn folder_dir(folder: &str) -> std::path::PathBuf {
    folder
        .split('/')
        .filter(|s| !s.is_empty())
        .map(file_stem_for)
        .collect()
}
