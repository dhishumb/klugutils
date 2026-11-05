//! Artifactory's REST API (3.15.0), through `/usr/bin/curl` with its
//! whole config on stdin (`curl -K -`): the URL, the method, the body and
//! `user = "id:password"` never reach argv, so `ps` never shows the
//! login. `--fail-with-body` keeps an error's body, `-w` adds the status
//! on a last line, and timeouts bound every call. Each call is logged as
//! its verb, status and time (and the caller's counts), never the login.
//!
//! What it calls (JFrog's REST API reference):
//!
//! - `GET api/system/ping`: `OK`, no login needed.
//! - `GET api/system/version`: needs a valid login (401 otherwise).
//! - `POST api/search/aql` (text/plain): `items.find(...)` over the trash
//!   can's repo, `auto-trashcan`. A trashed file keeps its path there
//!   under its repo (`auto-trashcan/<repo>/<path>`) and gets properties
//!   `trash.time` (Unix ms), `trash.deletedBy`, `trash.originalRepository`
//!   and `trash.originalPath`. A non-admin must include repo, path and
//!   name, as this does; an instance that refuses AQL anyway answers 4xx.
//! - `GET api/storage/auto-trashcan?list&deep=1&listFolders=0`: the
//!   fallback, every file in the trash can; then each matching file's
//!   `?properties` for who deleted it and when.
//! - `POST api/trash/restore/<repo>/<path>?to=<repo>/<path>`: puts one
//!   file back (202 `Successfully restored trash items`); 404 when it is
//!   not in the trash can, 400 when the user may not (needs Manage or
//!   admin).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::creds::Creds;
use super::names::{self, Kind};
use crate::command::{self, Failure, Pipe};

/// The trash can's repo.
pub const TRASH: &str = "auto-trashcan";
/// How long curl may take to connect, and a whole call.
const CONNECT_SECS: u64 = 10;
const CALL_SECS: u64 = 60;
/// Most bytes of an answer kept (a large trash can's file list).
const BODY_CAP: usize = 64 * 1024 * 1024;
/// Most files whose properties the fallback asks for, one call each.
pub const MAX_PROPS: usize = 300;

/// One request: `path` after the base URL (`api/search/aql`, query
/// included); `log` how the log names it (no login, no host).
pub struct Req {
    pub method: &'static str,
    pub path: String,
    pub body: Option<String>,
    pub log: String,
}

impl Req {
    pub fn get(path: impl Into<String>, log: impl Into<String>) -> Req {
        Req {
            method: "GET",
            path: path.into(),
            body: None,
            log: log.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resp {
    pub status: u16,
    pub body: String,
}

/// Sends a request: curl, or a test's double.
pub trait Http: Send + Sync {
    /// The answer with its status, whatever the status; Err only when no
    /// answer came (no connection, a timeout, a bad URL), in words.
    fn send(&self, base: &str, req: &Req, creds: Option<&Creds>) -> Result<Resp, String>;
}

/// `/usr/bin/curl`, the config on stdin.
pub struct Curl(pub PathBuf);

/// A curl config string: quoted, `\` `"` and line breaks escaped.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The full URL of `path` under `base`.
pub fn url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// What curl reads on stdin for `req` (the login inside, never argv).
pub fn curl_config(base: &str, req: &Req, creds: Option<&Creds>) -> String {
    let mut c = String::new();
    let mut line = |k: &str, v: &str| c.push_str(&format!("{k} = {}\n", quote(v)));
    line("url", &url(base, &req.path));
    line("request", req.method);
    if let Some(cr) = creds {
        line("user", &format!("{}:{}", cr.user, cr.password));
    }
    if let Some(b) = &req.body {
        line("header", "Content-Type: text/plain");
        line("data-binary", b);
    }
    // Only http(s), no redirect followed (a login is never sent on), and
    // the status after the body.
    line("proto", "=http,https");
    line("noproxy", "localhost,127.0.0.1");
    line("connect-timeout", &CONNECT_SECS.to_string());
    line("max-time", &CALL_SECS.to_string());
    line("write-out", "\n%{http_code}");
    c.push_str("silent\nshow-error\nfail-with-body\n");
    c
}

/// TLS only: `https://`, or `http://` to this Mac itself (loopback; the
/// tests' fake server). No `user:password@` in the URL: the login goes in
/// curl's stdin config only.
pub fn check_base(base: &str) -> Result<(), String> {
    let (scheme, rest) = base
        .split_once("://")
        .ok_or("artifactory_url must start with https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(
            "artifactory_url must not hold a user or password; Update credentials keeps the login"
                .into(),
        );
    }
    let host = authority
        .rsplit_once(':')
        .filter(|(h, port)| !h.ends_with(']') || port.chars().all(|c| c.is_ascii_digit()))
        .map_or(authority, |(h, _)| h);
    match scheme {
        "https" => Ok(()),
        "http" if matches!(host, "127.0.0.1" | "localhost" | "[::1]") => Ok(()),
        _ => Err("artifactory_url must start with https:// (plain http only to localhost)".into()),
    }
}

/// What curl's environment keeps: proxy and CA settings the user chose,
/// the locale. Nothing else of Pluck's environment (tokens a terminal
/// started daemon may have) reaches it.
pub const CURL_ENV: &[&str] = &[
    "http_proxy",
    "https_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
    "CURL_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "LANG",
    "LC_ALL",
    "TMPDIR",
];

impl Http for Curl {
    fn send(&self, base: &str, req: &Req, creds: Option<&Creds>) -> Result<Resp, String> {
        check_base(base)?;
        let config = curl_config(base, req, creds);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        // `-q` first: no ~/.curlrc (it could turn off certificate checks or
        // add a proxy); everything else is in the stdin config.
        let (code, r) = command::stream_input_only_env(
            &self.0,
            &["-q", "-K", "-"],
            CURL_ENV,
            Some(config.as_bytes()),
            Duration::from_secs(CALL_SECS + 5),
            &mut |pipe, b| {
                let buf = if pipe == Pipe::Out {
                    &mut out
                } else {
                    &mut err
                };
                let room = BODY_CAP.saturating_sub(buf.len());
                buf.extend_from_slice(&b[..b.len().min(room)]);
            },
        );
        match (code, r) {
            // 22: an HTTP error, its body kept (`--fail-with-body`).
            (Some(0 | 22), _) => {
                let text = String::from_utf8_lossy(&out);
                let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
                let status: u16 = status
                    .trim()
                    .parse()
                    .map_err(|_| "curl gave no HTTP status".to_string())?;
                Ok(Resp {
                    status,
                    body: body.to_string(),
                })
            }
            (_, Err(Failure::TimedOut)) => Err(format!("no answer in {} s", CALL_SECS + 5)),
            (_, Err(Failure::Spawn(e))) => Err(format!("curl did not start: {e}")),
            _ => Err(curl_error(&String::from_utf8_lossy(&err))),
        }
    }
}

/// curl's own error line (`curl: (6) Could not resolve host: x`) as
/// `Could not resolve host: x`.
fn curl_error(stderr: &str) -> String {
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("curl failed");
    let line = line.strip_prefix("curl: ").unwrap_or(line);
    let line = match line.split_once(") ") {
        Some((n, rest)) if n.starts_with('(') => rest,
        _ => line,
    };
    line.chars().take(200).collect()
}

/// Send `req`, logged as its verb, status and time.
pub fn call(http: &dyn Http, base: &str, req: &Req, creds: Option<&Creds>) -> Result<Resp, String> {
    let t = Instant::now();
    let r = http.send(base, req, creds);
    let ms = t.elapsed().as_millis();
    match &r {
        Ok(resp) => say!("artifactory: {} → {} in {ms} ms", req.log, resp.status),
        Err(e) => say!("artifactory: {} failed after {ms} ms: {e}", req.log),
    }
    r
}

/// What an error answer says: Artifactory's `{"errors":[{"message":…}]}`,
/// else its first line.
pub fn message(body: &str) -> String {
    #[derive(Deserialize)]
    struct E {
        message: Option<String>,
    }
    #[derive(Deserialize)]
    struct Errs {
        errors: Vec<E>,
    }
    if let Ok(e) = serde_json::from_str::<Errs>(body)
        && let Some(m) = e.errors.into_iter().find_map(|e| e.message)
    {
        return m.chars().take(200).collect();
    }
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

/// A status that is not an answer, in words for a row.
pub fn status_words(status: u16, body: &str) -> String {
    let said = message(body);
    let said = if said.is_empty() {
        String::new()
    } else {
        format!(": {said}")
    };
    match status {
        401 => "401: the user ID or password was refused (Update credentials)".into(),
        403 => format!("403: this login may not do that{said}"),
        404 => format!("404: not found{said}"),
        _ => format!("HTTP {status}{said}"),
    }
}

// ───────────────────────── the trash can ─────────────────────────

/// A file in the trash can.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashFile {
    /// Its path in `auto-trashcan`: `pypi-local/pkg/1.0/pkg-1.0.tar.gz`.
    pub trash_path: String,
    /// Where it was deleted from: the repo, and the path in it.
    pub repo: String,
    pub path: String,
    pub name: String,
    pub size: Option<u64>,
    /// When it was deleted, Unix ms.
    pub deleted_ms: Option<i64>,
    pub deleted_by: Option<String>,
}

impl TrashFile {
    /// `repo/path`: where a restore puts it back.
    pub fn target(&self) -> String {
        format!("{}/{}", self.repo, self.path)
    }
}

/// A trashed file from where it sits in the trash can (`folder`/`name`,
/// relative to `auto-trashcan`) and its `trash.*` properties.
fn trash_file(
    folder: &str,
    name: &str,
    size: Option<u64>,
    fallback_ms: Option<i64>,
    prop: &dyn Fn(&str) -> Option<String>,
) -> Option<TrashFile> {
    let folder = folder.trim_matches('/');
    let trash_path = if folder.is_empty() || folder == "." {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    };
    // The first segment is the repo it was deleted from.
    let (seg_repo, seg_path) = trash_path.split_once('/')?;
    let repo = prop("trash.originalRepository")
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| seg_repo.to_string());
    let path = match prop("trash.originalPath") {
        Some(p) if !p.trim_matches('/').is_empty() => {
            let p = p.trim_matches('/').to_string();
            // A folder's path: the file's name after it.
            if p == name || p.ends_with(&format!("/{name}")) {
                p
            } else {
                format!("{p}/{name}")
            }
        }
        _ => seg_path.to_string(),
    };
    Some(TrashFile {
        trash_path,
        repo,
        path,
        name: name.to_string(),
        size,
        deleted_ms: prop("trash.time")
            .and_then(|t| parse_time(&t))
            .or(fallback_ms),
        deleted_by: prop("trash.deletedBy").filter(|u| !u.is_empty()),
    })
}

/// A size field: a number, or a number in a string (both are seen).
fn size_of(v: &serde_json::Value) -> Option<u64> {
    match v {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// The AQL query for `aliases` in the trash can.
pub fn aql_query(aliases: &[String]) -> String {
    let mut pats: Vec<String> = Vec::new();
    for a in aliases {
        let p = names::aql_pattern(a);
        // `$match` may be case-sensitive: the alias as normalised
        // (lowercase, as wheels and most sdists are) and in capitals.
        for p in [p.clone(), p.to_uppercase()] {
            if !pats.contains(&p) {
                pats.push(p);
            }
        }
    }
    let ors: Vec<String> = pats
        .iter()
        .map(|p| {
            format!(
                "{{\"name\":{{\"$match\":{}}}}}",
                serde_json::Value::from(p.as_str())
            )
        })
        .collect();
    format!(
        "items.find({{\"repo\":\"{TRASH}\",\"type\":\"file\",\"$or\":[{}]}}).include(\"repo\",\"path\",\"name\",\"size\",\"created\",\"modified\",\"property.*\")",
        ors.join(",")
    )
}

/// An AQL answer's files.
pub fn parse_aql(json: &str) -> Result<Vec<TrashFile>, String> {
    #[derive(Deserialize)]
    struct P {
        key: String,
        #[serde(default)]
        value: Option<String>,
    }
    #[derive(Deserialize)]
    struct R {
        #[serde(default)]
        repo: String,
        path: String,
        name: String,
        #[serde(default)]
        size: serde_json::Value,
        #[serde(default)]
        created: Option<String>,
        #[serde(default)]
        properties: Vec<P>,
    }
    #[derive(Deserialize)]
    struct A {
        results: Vec<R>,
    }
    let a: A = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(a.results
        .into_iter()
        .filter(|r| r.repo.is_empty() || r.repo == TRASH)
        .filter_map(|r| {
            let prop = |k: &str| {
                r.properties
                    .iter()
                    .find(|p| p.key == k)
                    .and_then(|p| p.value.clone())
            };
            let fallback = r.created.as_deref().and_then(parse_time);
            trash_file(&r.path, &r.name, size_of(&r.size), fallback, &prop)
        })
        .collect())
}

/// A storage file list's files (`uri` relative to `auto-trashcan`), each
/// with only its `lastModified` as the time until its properties come.
pub fn parse_storage_list(json: &str) -> Result<Vec<TrashFile>, String> {
    #[derive(Deserialize)]
    struct F {
        uri: String,
        #[serde(default)]
        size: serde_json::Value,
        #[serde(default, rename = "lastModified")]
        last_modified: Option<String>,
        #[serde(default)]
        folder: bool,
    }
    #[derive(Deserialize)]
    struct L {
        #[serde(default)]
        files: Vec<F>,
    }
    let l: L = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(l.files
        .into_iter()
        .filter(|f| !f.folder)
        .filter_map(|f| {
            let uri = f.uri.trim_matches('/');
            let (folder, name) = uri.rsplit_once('/').unwrap_or(("", uri));
            let ms = f.last_modified.as_deref().and_then(parse_time);
            trash_file(folder, name, size_of(&f.size), ms, &|_| None)
        })
        .collect())
}

/// An item's properties (`?properties`): name → its first value.
pub fn parse_properties(json: &str) -> Result<Vec<(String, String)>, String> {
    #[derive(Deserialize)]
    struct P {
        #[serde(default)]
        properties: std::collections::BTreeMap<String, Vec<String>>,
    }
    let p: P = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(p.properties
        .into_iter()
        .filter_map(|(k, v)| v.into_iter().next().map(|v| (k, v)))
        .collect())
}

/// Percent-encoding for a path or query value: everything but unreserved
/// characters and `/` (a `+` in a local version stays a `+`).
pub fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// How the trash can was listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Aql,
    /// The storage API, AQL refused with this status.
    Storage(u16),
}

/// The alias's files in the trash can: AQL, or when the instance refuses
/// AQL (4xx but 401, or a 5xx), the storage file list and each matching
/// file's properties. Only `.tar.gz` and `.whl` files under an alias are
/// kept; `skipped` counts the others the alias matched.
pub struct Found {
    pub files: Vec<TrashFile>,
    pub via: Via,
    pub skipped: usize,
}

pub fn list_trash(
    http: &dyn Http,
    base: &str,
    creds: &Creds,
    aliases: &[String],
) -> Result<Found, String> {
    let aql = Req {
        method: "POST",
        path: "api/search/aql".into(),
        body: Some(aql_query(aliases)),
        log: "POST api/search/aql".into(),
    };
    let r = call(http, base, &aql, Some(creds))?;
    let (files, via) = match r.status {
        200..=299 => (
            parse_aql(&r.body).map_err(|e| couldnt_read("AQL", &e))?,
            Via::Aql,
        ),
        401 => return Err(status_words(401, &r.body)),
        s => {
            say!("artifactory: AQL refused ({s}); listing the trash can instead");
            (
                storage_listing(http, base, creds, aliases)?,
                Via::Storage(s),
            )
        }
    };
    let total = files.len();
    let (keep, skipped) = keep_alias(files, aliases);
    say!(
        "artifactory: {} files in the trash can under the alias ({} kept, {skipped} not a .tar.gz or .whl)",
        total,
        keep.len()
    );
    Ok(Found {
        files: keep,
        via,
        skipped,
    })
}

/// The `.tar.gz` and `.whl` files whose name has an alias; and how many
/// other files the alias matched.
pub(crate) fn keep_alias(files: Vec<TrashFile>, aliases: &[String]) -> (Vec<TrashFile>, usize) {
    let mut skipped = 0;
    let keep = files
        .into_iter()
        .filter(|f| match names::parse_file(&f.name) {
            Some(d) => names::matches_alias(&d.name, aliases),
            None => {
                // Not a distribution: counted when its name has the alias.
                skipped += usize::from(names::matches_alias(
                    &names::normalize_name(&f.name),
                    aliases,
                ));
                false
            }
        })
        .collect();
    (keep, skipped)
}

fn couldnt_read(what: &str, e: &str) -> String {
    say!("artifactory: couldn't read the {what} answer: {e}");
    format!("couldn't read Artifactory's {what} answer ({e})")
}

/// The fallback: the whole trash can's file list, the alias's files kept,
/// then who deleted each and when (`?properties`, one call per file, at
/// most `MAX_PROPS`; past that, or when a call fails, the file's
/// `lastModified` stands for when).
fn storage_listing(
    http: &dyn Http,
    base: &str,
    creds: &Creds,
    aliases: &[String],
) -> Result<Vec<TrashFile>, String> {
    let req = Req::get(
        format!("api/storage/{TRASH}?list&deep=1&listFolders=0"),
        format!("GET api/storage/{TRASH}?list"),
    );
    let r = call(http, base, &req, Some(creds))?;
    match r.status {
        200..=299 => {}
        404 => {
            return Err(format!(
                "404: no trash can ({TRASH}) here: is it turned on in Artifactory?"
            ));
        }
        s => return Err(status_words(s, &r.body)),
    }
    let all = parse_storage_list(&r.body).map_err(|e| couldnt_read("file list", &e))?;
    let mut mine: Vec<TrashFile> = all
        .into_iter()
        .filter(|f| {
            names::parse_file(&f.name).is_some_and(|d| names::matches_alias(&d.name, aliases))
        })
        .collect();
    let mut asked = 0;
    for f in mine.iter_mut().take(MAX_PROPS) {
        let req = Req::get(
            format!("api/storage/{TRASH}/{}?properties", encode(&f.trash_path)),
            format!("GET properties of {}", f.name),
        );
        asked += 1;
        let Ok(r) = http.send(base, &req, Some(creds)) else {
            continue;
        };
        if !(200..300).contains(&r.status) {
            continue;
        }
        let Ok(props) = parse_properties(&r.body) else {
            continue;
        };
        let prop = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let folder = f
            .trash_path
            .rsplit_once('/')
            .map_or("", |(d, _)| d)
            .to_string();
        if let Some(g) = trash_file(&folder, &f.name, f.size, f.deleted_ms, &prop) {
            *f = g;
        }
    }
    say!("artifactory: asked the properties of {asked} files");
    Ok(mine)
}

// ───────────────────────── restore ─────────────────────────

/// What a restore of one file came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Restored,
    /// 404: not in the trash can (restored or emptied meanwhile).
    Gone,
    /// The target has a file already (seen before the restore, or a 409).
    Exists,
    /// 400 or 403: this login may not restore there.
    Denied(String),
    Failed(String),
}

impl Outcome {
    pub fn ok(&self) -> bool {
        *self == Outcome::Restored
    }

    /// For the footer and the detail view.
    pub fn words(&self, f: &TrashFile) -> String {
        match self {
            Outcome::Restored => format!("restored to {}", f.target()),
            Outcome::Gone => "already gone from the trash can".into(),
            Outcome::Exists => format!("{} already exists: left as it is", f.target()),
            Outcome::Denied(why) => format!(
                "not allowed ({why}): restoring needs Manage permission on {}",
                f.repo
            ),
            Outcome::Failed(why) => why.clone(),
        }
    }
}

/// Put `f` back where it was deleted from, unless a file is there
/// already (never overwritten).
pub fn restore(http: &dyn Http, base: &str, creds: &Creds, f: &TrashFile) -> Outcome {
    let target = encode(&f.target());
    let look = Req::get(
        format!("api/storage/{target}"),
        format!("GET storage of {}", f.name),
    );
    if let Ok(r) = call(http, base, &look, Some(creds))
        && r.status == 200
    {
        return Outcome::Exists;
    }
    let req = Req {
        method: "POST",
        path: format!("api/trash/restore/{}?to={target}", encode(&f.trash_path)),
        body: None,
        log: format!("POST api/trash/restore of {}", f.name),
    };
    match call(http, base, &req, Some(creds)) {
        Err(e) => Outcome::Failed(e),
        Ok(r) => match r.status {
            200..=299 => Outcome::Restored,
            404 => Outcome::Gone,
            409 => Outcome::Exists,
            400 | 403 => Outcome::Denied(format!("{}{}", r.status, colon(&message(&r.body)))),
            s => Outcome::Failed(status_words(s, &r.body)),
        },
    }
}

fn colon(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!(": {s}")
    }
}

// ───────────────────────── Test connection ─────────────────────────

/// Test connection: ping (no login), the login (`system/version`), the
/// trash can (its top listed) and AQL (a query that finds nothing). One
/// line each; the report, and whether the login worked.
pub fn test(http: &dyn Http, base: &str, creds: Option<&Creds>) -> String {
    let mut out = Vec::new();
    let line = |r: &Result<Resp, String>, ok: &dyn Fn(&Resp) -> String| match r {
        Err(e) => format!("failed: {e}"),
        Ok(resp) if (200..300).contains(&resp.status) => ok(resp),
        Ok(resp) => status_words(resp.status, &resp.body),
    };
    let ping = call(
        http,
        base,
        &Req::get("api/system/ping", "GET api/system/ping"),
        None,
    );
    out.push(format!(
        "ping        {}",
        line(&ping, &|r| format!("{} ({})", r.body.trim(), r.status))
    ));
    if let Err(e) = &ping {
        out.push(String::new());
        out.push(format!(
            "{} did not answer: {e}",
            url(base, "api/system/ping")
        ));
        return out.join("\n");
    }
    let Some(creds) = creds else {
        out.push("login       no credentials saved: Update credentials".into());
        return out.join("\n");
    };
    let ver = call(
        http,
        base,
        &Req::get("api/system/version", "GET api/system/version"),
        Some(creds),
    );
    out.push(format!(
        "login       {}",
        line(&ver, &|r| {
            let v = serde_json::from_str::<serde_json::Value>(&r.body)
                .ok()
                .and_then(|j| j["version"].as_str().map(str::to_string));
            match v {
                Some(v) => format!("ok ({}): Artifactory {v}", r.status),
                None => format!("ok ({})", r.status),
            }
        })
    ));
    if matches!(&ver, Ok(r) if r.status == 401) {
        return out.join("\n");
    }
    let trash = call(
        http,
        base,
        &Req::get(
            format!("api/storage/{TRASH}"),
            format!("GET api/storage/{TRASH}"),
        ),
        Some(creds),
    );
    out.push(format!(
        "trash can   {}",
        match &trash {
            Ok(r) if r.status == 404 =>
                format!("404: no {TRASH} here: is the trash can turned on?"),
            other => line(other, &|r| format!("readable ({})", r.status)),
        }
    ));
    let probe = Req {
        method: "POST",
        path: "api/search/aql".into(),
        body: Some(format!(
            "items.find({{\"repo\":\"{TRASH}\",\"name\":\"pluck-connection-test\"}}).include(\"repo\",\"path\",\"name\")"
        )),
        log: "POST api/search/aql (test)".into(),
    };
    let aql = call(http, base, &probe, Some(creds));
    out.push(format!(
        "AQL         {}",
        match &aql {
            Ok(r) if (400..500).contains(&r.status) && r.status != 401 => format!(
                "refused ({}): Pluck lists the trash can's files instead (slower)",
                r.status
            ),
            other => line(other, &|r| format!("allowed ({})", r.status)),
        }
    ));
    out.join("\n")
}

// ───────────────────────── times ─────────────────────────

/// A `trash.time` or a listing's date as Unix ms: digits (ms; seconds
/// when it is too small to be ms), or ISO 8601
/// (`2026-11-03T14:02:11.123Z`, `…+01:00`).
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        let n: i64 = s.parse().ok()?;
        return Some(if n < 100_000_000_000 { n * 1000 } else { n });
    }
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, mo, da): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    // The time, then Z or an offset.
    let (time, offset_min) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (t, off) = rest.split_at(i);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let off = off[1..].replace(':', "");
        if off.len() != 4 {
            return None;
        }
        let h: i64 = off[..2].parse().ok()?;
        let m: i64 = off[2..].parse().ok()?;
        (t, sign * (h * 60 + m))
    } else {
        (rest, 0)
    };
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = hms.split(':');
    let (h, mi, se): (i64, i64, i64) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next().unwrap_or("0").parse().ok()?,
    );
    let ms: i64 = format!("{:0<3}", &frac[..frac.len().min(3)])
        .parse()
        .unwrap_or(0);
    let days = days_from_civil(y, mo, da);
    Some(((days * 86_400 + h * 3600 + mi * 60 + se - offset_min * 60) * 1000) + ms)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of `days` since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Unix ms as `2026-11-03 14:02 UTC`.
pub fn utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        s / 3600,
        s / 60 % 60
    )
}

/// Unix ms now.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// How long ago `ms` was: `just now`, `3 h ago`.
pub fn ago(ms: i64, now: i64) -> String {
    let secs = (now - ms) / 1000;
    if secs < 60 {
        "just now".into()
    } else {
        format!("{} ago", crate::sources::notes::age(secs as u64))
    }
}

/// A size as `12.3 KB`.
pub fn size_words(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n} B")
    } else if f < K * K {
        format!("{:.1} KB", f / K)
    } else if f < K * K * K {
        format!("{:.1} MB", f / K / K)
    } else {
        format!("{:.1} GB", f / K / K / K)
    }
}

/// `Kind`s of a version's files as its row says them: `tar.gz · whl`,
/// `tar.gz · 3 whl`, `whl only (no tar.gz)`.
pub fn files_words(kinds: &[Kind]) -> String {
    let sd = kinds.iter().filter(|k| **k == Kind::Sdist).count();
    let wh = kinds.iter().filter(|k| **k == Kind::Wheel).count();
    let part = |n: usize, w: &str| match n {
        1 => w.to_string(),
        n => format!("{n} {w}"),
    };
    match (sd, wh) {
        (0, 0) => "no files".into(),
        (0, w) => format!("{} only (no tar.gz)", part(w, "whl")),
        (s, 0) => format!("{} only (no whl)", part(s, "tar.gz")),
        (s, w) => format!("{} · {}", part(s, "tar.gz"), part(w, "whl")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_unix_ms_and_iso_8601() {
        assert_eq!(parse_time("1762178531123"), Some(1_762_178_531_123));
        assert_eq!(parse_time("1762178531"), Some(1_762_178_531_000), "seconds");
        let t = parse_time("2025-11-03T14:02:11.123Z").unwrap();
        assert_eq!(t, 1_762_178_531_123);
        assert_eq!(parse_time("2025-11-03T15:02:11.123+01:00"), Some(t));
        assert_eq!(parse_time("2025-11-03T09:02:11.123-0500"), Some(t));
        assert_eq!(utc(t), "2025-11-03 14:02 UTC");
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(
            parse_time("2024-02-29T00:00:00Z").map(utc).as_deref(),
            Some("2024-02-29 00:00 UTC")
        );
        assert_eq!(parse_time("yesterday"), None);
        assert_eq!(ago(t - 3 * 3_600_000, t), "3 h ago");
    }

    #[test]
    fn the_curl_config_quotes_the_login_and_carries_the_body() {
        let c = Creds {
            user: "user1".into(),
            password: "fake-\"pa\\ss\nx".into(),
        };
        let req = Req {
            method: "POST",
            path: "api/search/aql".into(),
            body: Some("items.find({\"repo\":\"auto-trashcan\"})".into()),
            log: "POST api/search/aql".into(),
        };
        let cfg = curl_config("https://a.example.com/artifactory/", &req, Some(&c));
        assert!(cfg.contains("url = \"https://a.example.com/artifactory/api/search/aql\"\n"));
        assert!(
            cfg.contains("user = \"user1:fake-\\\"pa\\\\ss\\nx\"\n"),
            "{cfg}"
        );
        assert!(
            cfg.contains("data-binary = \"items.find({\\\"repo\\\":\\\"auto-trashcan\\\"})\"\n")
        );
        assert!(cfg.contains("proto = \"=http,https\""));
        assert!(cfg.contains("fail-with-body"));
        assert!(
            !cfg.contains("location"),
            "never follows a redirect with the login"
        );
        let no = curl_config("https://a", &Req::get("api/system/ping", "ping"), None);
        assert!(!no.contains("user ="));
    }

    #[test]
    fn paths_are_percent_encoded_but_slashes() {
        assert_eq!(
            encode("pypi-local/pkg/1.0+cpu/a b.whl"),
            "pypi-local/pkg/1.0%2Bcpu/a%20b.whl"
        );
        assert_eq!(encode("x~y_z.tar.gz"), "x~y_z.tar.gz");
    }

    #[test]
    fn the_aql_query_names_the_trash_can_and_each_alias_loosely() {
        let q = aql_query(&["xxx-xxxxxxx-".to_string()]);
        assert_eq!(
            q,
            "items.find({\"repo\":\"auto-trashcan\",\"type\":\"file\",\"$or\":[{\"name\":{\"$match\":\"xxx?xxxxxxx?*\"}},{\"name\":{\"$match\":\"XXX?XXXXXXX?*\"}}]}).include(\"repo\",\"path\",\"name\",\"size\",\"created\",\"modified\",\"property.*\")"
        );
    }

    #[test]
    fn error_bodies_say_their_message() {
        assert_eq!(
            message(r#"{"errors":[{"status":404,"message":"Could not find path"}]}"#),
            "Could not find path"
        );
        assert_eq!(message("Permission Denied\n"), "Permission Denied");
        assert!(status_words(401, "").contains("Update credentials"));
        assert_eq!(
            curl_error("curl: (6) Could not resolve host: nope.invalid\n"),
            "Could not resolve host: nope.invalid"
        );
    }

    #[test]
    fn a_versions_files_are_named_by_kind() {
        use Kind::*;
        assert_eq!(files_words(&[Sdist, Wheel]), "tar.gz · whl");
        assert_eq!(files_words(&[Wheel, Sdist, Wheel, Wheel]), "tar.gz · 3 whl");
        assert_eq!(files_words(&[Wheel]), "whl only (no tar.gz)");
        assert_eq!(files_words(&[Sdist]), "tar.gz only (no whl)");
        assert_eq!(size_words(12_595), "12.3 KB");
    }
}

#[cfg(test)]
mod base_tests {
    use super::check_base;

    #[test]
    fn only_tls_or_loopback_and_never_a_login_in_the_url() {
        assert!(check_base("https://art.example.com/artifactory").is_ok());
        assert!(check_base("https://art.example.com:8443").is_ok());
        assert!(check_base("http://127.0.0.1:8081/artifactory").is_ok());
        assert!(check_base("http://localhost/artifactory").is_ok());
        assert!(check_base("http://[::1]:8081/a").is_ok());
        assert!(check_base("http://art.example.com/artifactory").is_err());
        assert!(check_base("http://127.0.0.1.evil.example/").is_err());
        assert!(check_base("ftp://art.example.com").is_err());
        assert!(check_base("art.example.com").is_err());
        assert!(check_base("https://u:p@art.example.com/").is_err());
        assert!(check_base("http://u@127.0.0.1/").is_err());
    }
}
