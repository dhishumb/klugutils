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
//! | `meta` | `name`, `type` (`graphql` = GraphQL body), `seq` (order), `kludge:oauth_preset` (the request's token preset, kludge's own line) |
//! | `get` / `post` / `put` / `patch` / `delete` / `head` / `options` | method, `url`, `body` (which body block is live), `auth` |
//! | `params:query` | params (the URL keeps no query) |
//! | `params:path` | params named `:id` (a `:id` URL segment takes the value on send) |
//! | `headers` | headers |
//! | `auth:bearer` / `auth:basic` / `auth:apikey` | auth (`auth: inherit` = `AuthKind::Inherit`) |
//! | `body:json` / `body:text` / `body:xml` / `body:sparql` | body (JSON / Raw with a content type) |
//! | `body:form-urlencoded` / `body:multipart-form` | form rows / multipart parts (`@file(..)` = a file part) |
//! | `body:graphql` / `body:graphql:vars` | GraphQL query / variables |
//! | `script:pre-request` / `script:post-response` | pre / post script (JavaScript, run by `node` through the Bruno shim, `scripts.rs`) |
//! | `tests` | the Scripts sub-tab's tests block (run after the post script) |
//! | `assert` | the Assert sub-tab, one `res.status: eq 200` line per row (`~` rows as `# ~...` comments) |
//! | `vars:pre-request` / `vars:post-response` | the Vars sub-tab (`vars_pre` / `vars_post`) |
//! | `docs` | the request's notes (the Docs sub-tab) |
//! | `settings` | ignored |
//! | anything else (other auth or body modes, unknown blocks) | kept in the notes as `[bru <name>] not imported` + its text |
//!
//! `folder.bru` gives a folder's order (`meta seq`) and, like
//! `collection.bru`, the auth (`auth { mode }` + `auth:<mode>`; a
//! `kludge:oauth_preset: <PREFIX>` line in `auth` is the token preset),
//! headers,
//! `vars:pre-request`, `script:pre-request` / `script:post-response` and
//! `tests` its requests inherit (`parse_settings` / `settings_text`, also
//! the tree's `e` editor). An environment file is `vars { k: v }` plus
//! `vars:secret [ a, b ]`.

use std::path::Path;

use super::{Imported, ImportedEnv, blank_request, content_hash, kv, rel_path, split_query};
use crate::inherit::FolderSettings;
use crate::{
    ApiKeyLocation, Auth, AuthKind, BodyKind, Collection, KvPair, MultipartRow, SavedRequest,
};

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

/// A `kludge:<name>: value` line in `meta` (kludge's own keys; the
/// dictionary split at the first `:` reads it as key `kludge`).
fn kludge_meta(b: &Block, name: &str) -> Option<String> {
    dict(b).into_iter().find_map(|(k, v, _)| {
        (k == "kludge")
            .then(|| {
                v.strip_prefix(name)?
                    .strip_prefix(':')
                    .map(|v| v.trim().to_string())
            })
            .flatten()
            .filter(|v| !v.is_empty())
    })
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
    let mut preset = String::new();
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
        preset = kludge_meta(m, "oauth_preset").unwrap_or_default();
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
    if let Some(p) = find("params:path") {
        r.params.extend(dict(p).into_iter().map(|(k, v, on)| {
            let k = k.trim_start_matches(':');
            kv(&format!(":{k}"), &v, on)
        }));
    }
    if let Some(a) = find("assert") {
        r.asserts = dict(a)
            .into_iter()
            .filter(|(k, _, _)| !k.is_empty())
            .map(|(k, v, on)| {
                let line = format!("{k}: {v}");
                if on { line } else { format!("# ~{line}") }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(v) = find("vars:pre-request") {
        r.vars_pre = pairs(v);
    }
    if let Some(v) = find("vars:post-response") {
        r.vars_post = pairs(v);
    }
    if let Some(t) = find("tests") {
        r.tests = text_of(t);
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

    let inherits_auth = auth_mode == "inherit";
    match auth_from(&bs, &auth_mode) {
        Ok(a) => r.auth = a,
        Err(why) => notes.push(why),
    }
    r.auth.preset = preset;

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
                "params:query"
                    | "params:path"
                    | "headers"
                    | "script:pre-request"
                    | "script:post-response"
                    | "docs"
                    | "tests"
                    | "assert"
                    | "vars:pre-request"
                    | "vars:post-response"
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

/// The auth for `mode` from its `auth:<mode>` block (`inherit` ->
/// `AuthKind::Inherit`, `none` -> none). An unknown mode is an error
/// line for the notes.
fn auth_from(bs: &[Block], mode: &str) -> Result<Auth, String> {
    let find = |name: &str| bs.iter().find(|b| b.name == name);
    let mut a = Auth::default();
    match mode {
        "bearer" => {
            a.kind = AuthKind::Bearer;
            a.bearer_token = find("auth:bearer")
                .and_then(|b| dict_get(b, "token"))
                .unwrap_or_default();
        }
        "basic" => {
            a.kind = AuthKind::Basic;
            if let Some(b) = find("auth:basic") {
                a.basic_username = dict_get(b, "username").unwrap_or_default();
                a.basic_password = dict_get(b, "password").unwrap_or_default();
            }
        }
        "apikey" => {
            a.kind = AuthKind::ApiKey;
            if let Some(b) = find("auth:apikey") {
                a.api_key_name = dict_get(b, "key").unwrap_or_default();
                a.api_key_value = dict_get(b, "value").unwrap_or_default();
                a.api_key_in = match dict_get(b, "placement").as_deref() {
                    Some("queryparams") | Some("query") => ApiKeyLocation::Query,
                    _ => ApiKeyLocation::Header,
                };
            }
        }
        "digest" | "ntlm" => {
            let block = format!("auth:{mode}");
            a.kind = if mode == "digest" {
                AuthKind::Digest
            } else {
                AuthKind::Ntlm
            };
            if let Some(b) = find(&block) {
                a.basic_username = dict_get(b, "username").unwrap_or_default();
                a.basic_password = dict_get(b, "password").unwrap_or_default();
                a.ntlm_domain = dict_get(b, "domain").unwrap_or_default();
            }
        }
        "awsv4" => {
            a.kind = AuthKind::AwsV4;
            if let Some(b) = find("auth:awsv4") {
                a.aws_access_key_id = dict_get(b, "accessKeyId").unwrap_or_default();
                a.aws_secret_access_key = dict_get(b, "secretAccessKey").unwrap_or_default();
                a.aws_session_token = dict_get(b, "sessionToken").unwrap_or_default();
                a.aws_service = dict_get(b, "service").unwrap_or_default();
                a.aws_region = dict_get(b, "region").unwrap_or_default();
            }
        }
        "inherit" => a.kind = AuthKind::Inherit,
        "none" | "" => {}
        other => return Err(format!("[bru] auth mode `{other}` not imported")),
    }
    Ok(a)
}

/// A `collection.bru` / `folder.bru` (or the tree's `e` editor text):
/// `auth { mode }` + `auth:<mode>`, `headers`, `vars:pre-request` (or
/// `vars`). Returns the settings and a note per block not understood.
pub(crate) fn parse_settings(text: &str) -> (FolderSettings, Vec<String>) {
    let bs = blocks(text);
    let mut out = FolderSettings::default();
    let mut notes = Vec::new();
    let mode = bs
        .iter()
        .find(|b| b.name == "auth")
        .and_then(|b| dict_get(b, "mode"))
        .unwrap_or_default();
    match auth_from(&bs, &mode) {
        Ok(a) => out.auth = a,
        Err(why) => notes.push(why),
    }
    // kludge's token preset (a name, never a token), inherited by the
    // requests that inherit this auth.
    if let Some(p) = bs
        .iter()
        .find(|b| b.name == "auth")
        .and_then(|b| kludge_meta(b, "oauth_preset"))
    {
        out.auth.preset = p;
    }
    for b in &bs {
        match b.name.as_str() {
            "headers" => out.headers = pairs(b),
            "vars:pre-request" | "vars" => out.vars = pairs(b),
            "script:pre-request" => out.pre_script = text_of(b),
            "script:post-response" => out.post_script = text_of(b),
            "tests" => out.tests = text_of(b),
            "meta" | "docs" | "auth" | "settings" => {}
            n if AUTH_READ.contains(&n) => {}
            other if !b.lines.iter().all(|l| l.trim().is_empty()) => {
                notes.push(format!("block `{other}` not imported"))
            }
            _ => {}
        }
    }
    (out, notes)
}

/// `s` as `.bru` blocks (the inverse of [`parse_settings`]; `meta` is
/// the caller's).
pub(crate) fn settings_text(s: &FolderSettings) -> String {
    let mut out = String::new();
    let mode = bru_mode(s.auth.kind);
    let mut auth = vec![("mode".into(), mode.into(), true)];
    // kludge's token preset: Bruno reads `mode` only.
    if !s.auth.preset.trim().is_empty() {
        auth.push(("kludge:oauth_preset".into(), one_line(&s.auth.preset), true));
    }
    push_dict(&mut out, "auth", &auth);
    push_auth(&mut out, &s.auth);
    push_dict(&mut out, "headers", &kv_rows(&s.headers));
    push_dict(&mut out, "vars:pre-request", &kv_rows(&s.vars));
    push_text(&mut out, "script:pre-request", &s.pre_script);
    push_text(&mut out, "script:post-response", &s.post_script);
    push_text(&mut out, "tests", &s.tests);
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// Bruno's `auth` mode word for `kind` (`Inherit` / OAuth 2.0: `none`).
fn bru_mode(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::Bearer => "bearer",
        AuthKind::Basic => "basic",
        AuthKind::ApiKey => "apikey",
        AuthKind::Digest => "digest",
        AuthKind::Ntlm => "ntlm",
        AuthKind::AwsV4 => "awsv4",
        AuthKind::None | AuthKind::Inherit | AuthKind::OAuth2 => "none",
    }
}

fn push_auth(out: &mut String, a: &Auth) {
    match a.kind {
        AuthKind::Digest => push_dict(
            out,
            "auth:digest",
            &[
                ("username".into(), one_line(&a.basic_username), true),
                ("password".into(), one_line(&a.basic_password), true),
            ],
        ),
        AuthKind::Ntlm => push_dict(
            out,
            "auth:ntlm",
            &[
                ("username".into(), one_line(&a.basic_username), true),
                ("password".into(), one_line(&a.basic_password), true),
                ("domain".into(), one_line(&a.ntlm_domain), true),
            ],
        ),
        AuthKind::AwsV4 => push_dict(
            out,
            "auth:awsv4",
            &[
                ("accessKeyId".into(), one_line(&a.aws_access_key_id), true),
                (
                    "secretAccessKey".into(),
                    one_line(&a.aws_secret_access_key),
                    true,
                ),
                ("sessionToken".into(), one_line(&a.aws_session_token), true),
                ("service".into(), one_line(&a.aws_service), true),
                ("region".into(), one_line(&a.aws_region), true),
                ("profileName".into(), String::new(), true),
            ],
        ),
        AuthKind::Bearer => push_dict(
            out,
            "auth:bearer",
            &[("token".into(), one_line(&a.bearer_token), true)],
        ),
        AuthKind::Basic => push_dict(
            out,
            "auth:basic",
            &[
                ("username".into(), one_line(&a.basic_username), true),
                ("password".into(), one_line(&a.basic_password), true),
            ],
        ),
        AuthKind::ApiKey => push_dict(
            out,
            "auth:apikey",
            &[
                ("key".into(), one_line(&a.api_key_name), true),
                ("value".into(), one_line(&a.api_key_value), true),
                (
                    "placement".into(),
                    match a.api_key_in {
                        ApiKeyLocation::Header => "header",
                        ApiKeyLocation::Query => "queryparams",
                    }
                    .into(),
                    true,
                ),
            ],
        ),
        AuthKind::None | AuthKind::Inherit | AuthKind::OAuth2 => {}
    }
}

/// Auth blocks that are read (or harmlessly ignored) when another mode is live.
const AUTH_READ: &[&str] = &[
    "auth:bearer",
    "auth:basic",
    "auth:apikey",
    "auth:digest",
    "auth:ntlm",
    "auth:awsv4",
];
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
            "{inherit} request(s) inherit their folder's or the collection's auth"
        ));
    }

    // Collection-level file: auth, headers and vars every request inherits.
    let cfile = root.join("collection.bru");
    if cfile.is_file() {
        let text = super::read_text(&cfile)?;
        let (set, notes) = parse_settings(&text);
        imp.collection.auth = set.auth;
        imp.collection.headers = set.headers;
        imp.collection.vars = set.vars;
        imp.collection.pre_script = set.pre_script;
        imp.collection.post_script = set.post_script;
        imp.collection.tests = set.tests;
        imp.notes
            .extend(notes.into_iter().map(|n| format!("collection.bru: {n}")));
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
        if let Ok(text) = std::fs::read_to_string(p.join("folder.bru")) {
            let (set, notes) = parse_settings(&text);
            imp.notes
                .extend(notes.into_iter().map(|x| format!("{path}/folder.bru: {x}")));
            if !set.is_empty() {
                imp.collection.folder_settings.insert(path.clone(), set);
            }
        }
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
    let mut meta = vec![
        ("name".into(), one_line(&r.name), true),
        (
            "type".into(),
            if graphql { "graphql" } else { "http" }.into(),
            true,
        ),
        ("seq".into(), seq.to_string(), true),
    ];
    // kludge's token preset (a name, never a token): Bruno ignores it.
    if !r.auth.preset.is_empty() {
        meta.push(("kludge:oauth_preset".into(), one_line(&r.auth.preset), true));
    }
    push_dict(&mut out, "meta", &meta);
    let method = r.method.to_ascii_lowercase();
    let method = if METHOD_BLOCKS.contains(&method.as_str()) {
        method
    } else {
        "get".into()
    };
    let mut url = r.url.clone();
    let (path_params, query_params): (Vec<KvPair>, Vec<KvPair>) = r
        .params
        .iter()
        .cloned()
        .partition(|p| p.key.starts_with(':'));
    let on: Vec<String> = query_params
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
        AuthKind::Inherit => "inherit",
        k => bru_mode(k),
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
    let params = kv_rows(&query_params);
    if !params.is_empty() {
        push_dict(&mut out, "params:query", &params);
    }
    let path: Vec<(String, String, bool)> = kv_rows(&path_params)
        .into_iter()
        .map(|(k, v, on)| (k.trim_start_matches(':').to_string(), v, on))
        .collect();
    push_dict(&mut out, "params:path", &path);
    push_dict(&mut out, "headers", &kv_rows(&r.headers));
    push_auth(&mut out, &r.auth);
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
    push_dict(&mut out, "vars:pre-request", &kv_rows(&r.vars_pre));
    push_dict(&mut out, "vars:post-response", &kv_rows(&r.vars_post));
    push_dict(&mut out, "assert", &assert_rows(&r.asserts));
    push_text(&mut out, "script:pre-request", &r.pre_script);
    push_text(&mut out, "script:post-response", &r.post_script);
    push_text(&mut out, "tests", &r.tests);
    push_text(&mut out, "docs", &r.notes);
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

/// The Assert sub-tab as Bruno `assert` rows: each check in Bruno's form
/// (`# ~...` comments become disabled rows); what Bruno can't say
/// (`size`) and other comments are left out.
fn assert_rows(text: &str) -> Vec<(String, String, bool)> {
    text.lines()
        .map(str::trim)
        .filter_map(|l| {
            let (on, l) = match l.strip_prefix("# ~").or_else(|| l.strip_prefix("#~")) {
                Some(rest) => (false, rest.trim()),
                None if l.starts_with('#') || l.is_empty() => return None,
                None => (true, l),
            };
            let b = crate::asserts::to_bruno(l)?;
            let (k, v) = b.split_once(": ")?;
            Some((k.to_string(), v.to_string(), on))
        })
        .collect()
}

/// The Vars sub-tab's text: both blocks, empty ones too (the editor's
/// template).
pub(crate) fn request_vars_text(pre: &[KvPair], post: &[KvPair]) -> String {
    let mut out = String::new();
    for (name, rows) in [("vars:pre-request", pre), ("vars:post-response", post)] {
        out.push_str(name);
        out.push_str(" {\n");
        for (k, v, on) in kv_rows(rows) {
            let tilde = if on { "" } else { "~" };
            out.push_str(&format!("  {tilde}{k}: {v}\n"));
        }
        out.push_str("}\n\n");
    }
    out.trim_end().to_string() + "\n"
}

/// The Vars sub-tab's text back: `(pre, post)`; any other block refuses.
pub(crate) fn parse_request_vars(text: &str) -> Result<(Vec<KvPair>, Vec<KvPair>), String> {
    let body: String = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let mut pre = Vec::new();
    let mut post = Vec::new();
    for b in blocks(&body) {
        match b.name.as_str() {
            "vars:pre-request" => pre = pairs(&b),
            "vars:post-response" => post = pairs(&b),
            other => {
                return Err(format!(
                    "block `{other}`: only vars:pre-request and vars:post-response go here"
                ));
            }
        }
    }
    Ok((pre, post))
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
    let cset = crate::inherit::collection_settings(c);
    if !cset.is_empty() {
        let mut t = String::new();
        push_dict(&mut t, "meta", &[("name".into(), one_line(&c.name), true)]);
        t.push_str(&settings_text(&cset));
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
        if let Some(set) = c.folder_settings.get(f).filter(|s| !s.is_empty()) {
            t.push_str(&settings_text(set));
        }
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
