//! AWS Lambda, read-only: the REST JSON API
//! (`https://lambda.<region>.amazonaws.com/2015-03-31/...`, SigV4 service
//! `lambda`, every path segment signed encoded twice) for the function
//! list and one function's configuration, versions, aliases and resource
//! policy; CloudWatch Logs (`logs`, JSON over `x-amz-target:
//! Logs_20140328.FilterLogEvents`) for its last log lines. No invoke, no
//! write: the client has no call that changes anything.
//!
//! - **Calls** ([`LambdaApi`], [`RealLambda`], `mock::MockLambda`):
//!   `ListFunctions` (`MaxItems` 50, `Marker`), `GetFunction`
//!   (configuration + code location + tags), `ListVersionsByFunction` /
//!   `ListAliases` (`MaxItems` 50, `Marker`), `GetPolicy` (404 = no
//!   policy), `FilterLogEvents` on `/aws/lambda/<name>` (`startTime`,
//!   `nextToken`, `limit`).
//! - **Region**: `AWS_LAMBDA_REGION` (for Lambda and its logs), else the
//!   credentials' / profile's; `LAMBDA_ENDPOINT` / `LOGS_ENDPOINT`
//!   override the hosts (LocalStack, the tests' fake).
//! - **Resource-scoped**: `LAMBDA_FUNCTIONS` (comma / newline separated
//!   names or ARNs) is the list - `ListFunctions` is never called - as
//!   `S3_BUCKETS` is for buckets.
//! - **The last log lines** ([`recent_logs`]): `FilterLogEvents` reads
//!   forward in time, so the tail is taken from a window that widens
//!   ([`LOG_WINDOWS`]: 5 minutes, an hour, a day, a week) until it holds
//!   the lines asked for, at most [`LOG_PAGES`] pages per window.
//! - **Secrets**: the environment's values are masked in every JSON the
//!   view shows ([`mask_config`]: the configuration, each version), and
//!   the code location's presigned query is dropped.
//!
//! Errors are one line: `lambda <status> <Op>: <Code>: <message> (request
//! id <id>)` / `logs <status> FilterLogEvents: ...`.

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

use crate::Backends;
use crate::auth::sigv4;
use crate::auth::{BoxFut, CloudEnv};
use crate::aws::{Access, AwsRequest, CloudResult, split_endpoint};
use crate::scoped;
use crate::views::vault::MASK;

/// Every profile key the Lambda view reads (in `auth::PROFILE_KEYS`).
pub const PROFILE_KEYS: [&str; 4] = [
    "LAMBDA_FUNCTIONS",
    "LAMBDA_ENDPOINT",
    "LOGS_ENDPOINT",
    "AWS_LAMBDA_REGION",
];

/// The REST API's version segment.
pub const API_VERSION: &str = "2015-03-31";

/// Items per list request (`MaxItems`).
pub const PAGE_SIZE: u32 = 50;

/// `ListFunctions` pages one listing reads at most (2500 functions).
pub const LIST_PAGES: usize = 50;

/// Version / alias pages one read follows at most.
pub const DETAIL_PAGES: usize = 20;

/// The windows the log tail widens through, in ms: 5 minutes, an hour,
/// a day, a week.
pub const LOG_WINDOWS: [i64; 4] = [5 * 60_000, 3_600_000, 86_400_000, 7 * 86_400_000];

/// `FilterLogEvents` pages one window reads at most.
pub const LOG_PAGES: usize = 10;

/// Events per `FilterLogEvents` page asked for (the API's maximum).
pub const LOG_PAGE_LIMIT: u32 = 10_000;

/// The response bodies read at most.
const BODY_LIMIT: usize = 16 * 1024 * 1024;

/// One function in the list: what its row shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionSummary {
    /// The name (or, configured, the name / ARN as typed).
    pub name: String,
    /// `python3.12`; a container image has none (`PackageType` `Image`).
    pub runtime: String,
    /// MB.
    pub memory: Option<u64>,
    /// Seconds.
    pub timeout: Option<u64>,
    /// `LastModified` as AWS writes it (`2024-01-02T03:04:05.000+0000`).
    pub last_modified: String,
    /// Read from the API (a configured name is not, until opened).
    pub known: bool,
}

impl FunctionSummary {
    /// A configured name, nothing read yet.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..Self::default()
        }
    }

    /// From a `FunctionConfiguration` object (the list's, or
    /// `GetFunction`'s `Configuration`).
    pub fn from_config(c: &Value) -> Self {
        let runtime = c["Runtime"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                c["PackageType"]
                    .as_str()
                    .filter(|p| *p == "Image")
                    .map(|_| "image".to_string())
            })
            .unwrap_or_default();
        Self {
            name: c["FunctionName"].as_str().unwrap_or("").to_string(),
            runtime,
            memory: c["MemorySize"].as_u64(),
            timeout: c["Timeout"].as_u64(),
            last_modified: c["LastModified"].as_str().unwrap_or("").to_string(),
            known: true,
        }
    }

    /// `2024-01-02 03:04` (the detail's meta line).
    pub fn modified_short(&self) -> String {
        self.last_modified
            .chars()
            .take(16)
            .collect::<String>()
            .replace('T', " ")
    }

    /// `2024-01-02` (the list row).
    pub fn modified_day(&self) -> String {
        self.last_modified.chars().take(10).collect()
    }

    /// The list row: name padded to `name_w`, runtime, memory, timeout,
    /// last modified (`-` for what is not known yet).
    pub fn row(&self, name_w: usize) -> String {
        if !self.known {
            return format!("{:<name_w$}  (configured)", self.name);
        }
        let mem = self.memory.map_or("-".into(), |m| format!("{m}MB"));
        let to = self.timeout.map_or("-".into(), |t| format!("{t}s"));
        format!(
            "{:<name_w$} {:<10} {mem:>6} {to:>5} {}",
            self.name,
            if self.runtime.is_empty() {
                "-"
            } else {
                &self.runtime
            },
            self.modified_day()
        )
    }
}

/// One page of `ListFunctions`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionsPage {
    pub functions: Vec<FunctionSummary>,
    /// `NextMarker`.
    pub next: Option<String>,
}

/// What `GetFunction` answers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FunctionInfo {
    /// `Configuration` (the environment's values included: mask before
    /// showing, [`mask_config`]).
    pub config: Value,
    /// `Code` (`RepositoryType`, `Location` - a presigned URL -, an
    /// image's `ImageUri`).
    pub code: Value,
    /// `Tags`.
    pub tags: Map<String, Value>,
    /// `Concurrency`, when set.
    pub concurrency: Option<Value>,
}

/// One page of versions / aliases.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paged {
    pub items: Vec<Value>,
    /// `NextMarker`.
    pub next: Option<String>,
}

/// One log event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogEvent {
    /// Epoch ms.
    pub timestamp: i64,
    pub stream: String,
    pub message: String,
}

/// One page of `FilterLogEvents`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogPage {
    pub events: Vec<LogEvent>,
    /// `nextToken` (a page may be empty and still have one).
    pub next: Option<String>,
}

/// The last log lines of a function.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogTail {
    /// Oldest first, at most the lines asked for.
    pub events: Vec<LogEvent>,
    /// The window they came from (ms).
    pub window: i64,
    /// The window had more than [`LOG_PAGES`] pages: the newest may be
    /// missing.
    pub truncated: bool,
    /// `FilterLogEvents` requests made.
    pub calls: usize,
}

impl LogTail {
    /// The lines as the viewer shows them: `2024-01-02 03:04:05Z  <msg>`
    /// (a message's own line breaks kept, trailing ones dropped).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for e in &self.events {
            out.push_str(&crate::adapt::stamp(e.timestamp));
            out.push_str("  ");
            out.push_str(e.message.trim_end_matches(['\n', '\r']));
            out.push('\n');
        }
        out.pop();
        out
    }
}

/// `5m`, `1h`, `1d`, `7d`.
pub fn window_text(ms: i64) -> String {
    let m = ms / 60_000;
    match m {
        m if m < 60 => format!("{m}m"),
        m if m < 24 * 60 => format!("{}h", m / 60),
        m => format!("{}d", m / (24 * 60)),
    }
}

/// The log group of `function` (a name, or the name in an ARN).
pub fn log_group(function: &str) -> String {
    format!("/aws/lambda/{}", short_name(function))
}

/// The function name in an ARN (`arn:aws:lambda:r:a:function:name[:q]`),
/// else `s` as is.
pub fn short_name(s: &str) -> &str {
    match s.split_once(":function:") {
        Some((_, rest)) => rest.split(':').next().unwrap_or(rest),
        None => s,
    }
}

/// `LAMBDA_FUNCTIONS` as names (`None` when unset or empty).
pub fn configured_functions(env: &CloudEnv) -> Option<Vec<String>> {
    let v = scoped::split_names(env.get("LAMBDA_FUNCTIONS")?);
    (!v.is_empty()).then_some(v)
}

fn parse(body: &str) -> CloudResult<Value> {
    serde_json::from_str(body).map_err(|e| format!("lambda: unexpected answer ({e})"))
}

fn next_marker(v: &Value) -> Option<String> {
    v["NextMarker"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A `ListFunctions` answer.
pub fn parse_functions(body: &str) -> CloudResult<FunctionsPage> {
    let v = parse(body)?;
    Ok(FunctionsPage {
        functions: v["Functions"]
            .as_array()
            .map(|a| a.iter().map(FunctionSummary::from_config).collect())
            .unwrap_or_default(),
        next: next_marker(&v),
    })
}

/// A `GetFunction` answer.
pub fn parse_function(body: &str) -> CloudResult<FunctionInfo> {
    let v = parse(body)?;
    if !v["Configuration"].is_object() {
        return Err("lambda GetFunction: no Configuration in the answer".into());
    }
    Ok(FunctionInfo {
        config: v["Configuration"].clone(),
        code: v.get("Code").cloned().unwrap_or(Value::Null),
        tags: v["Tags"].as_object().cloned().unwrap_or_default(),
        concurrency: v.get("Concurrency").filter(|c| !c.is_null()).cloned(),
    })
}

/// A `ListVersionsByFunction` (`key` = `Versions`) or `ListAliases`
/// (`Aliases`) answer.
pub fn parse_paged(body: &str, key: &str) -> CloudResult<Paged> {
    let v = parse(body)?;
    Ok(Paged {
        items: v[key].as_array().cloned().unwrap_or_default(),
        next: next_marker(&v),
    })
}

/// A `GetPolicy` answer: the policy document (the API sends it as a JSON
/// string), and the revision.
pub fn parse_policy(body: &str) -> CloudResult<Value> {
    let v = parse(body)?;
    let doc = match v["Policy"].as_str() {
        Some(s) => serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.to_string())),
        None => v["Policy"].clone(),
    };
    Ok(json!({ "Policy": doc, "RevisionId": v["RevisionId"] }))
}

/// A `FilterLogEvents` answer.
pub fn parse_log_events(body: &str) -> CloudResult<LogPage> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| format!("logs: unexpected answer ({e})"))?;
    Ok(LogPage {
        events: v["events"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| LogEvent {
                        timestamp: e["timestamp"].as_i64().unwrap_or(0),
                        stream: e["logStreamName"].as_str().unwrap_or("").to_string(),
                        message: e["message"].as_str().unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        next: v["nextToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// The error code: the `x-amzn-errortype` header (`Code:...` cut at the
/// colon), else the body's `__type` / `Type` / `code`.
pub fn error_code(header: Option<&str>, body: &str) -> Option<String> {
    if let Some(h) = header.map(|h| h.split(':').next().unwrap_or(h).trim())
        && !h.is_empty()
    {
        return Some(h.to_string());
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let t = v["__type"]
        .as_str()
        .or(v["code"].as_str())
        .or(v["Code"].as_str())
        .or(v["Type"].as_str())?;
    Some(t.rsplit('#').next().unwrap_or(t).to_string())
}

/// One line for a failed call: `<service> <status> <Op>: <Code>:
/// <message> (request id <id>)` - nothing else of the answer.
pub fn error_line(
    service: &str,
    status: u16,
    op: &str,
    code: Option<&str>,
    body: &str,
    request_id: Option<&str>,
) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v["message"]
                .as_str()
                .or(v["Message"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            body.lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(200)
                .collect()
        });
    let why = match code.or_else(|| (status == 403).then_some("AccessDenied")) {
        Some(c) if msg.is_empty() => c.to_string(),
        Some(c) => format!("{c}: {msg}"),
        None => msg,
    };
    match request_id.filter(|i| !i.trim().is_empty()) {
        Some(id) => format!("{service} {status} {op}: {why} (request id {id})"),
        None => format!("{service} {status} {op}: {why}"),
    }
}

/// Is `err` a "no such thing" (`ResourceNotFoundException`, a 404)?
pub fn is_not_found(err: &str) -> bool {
    err.contains("ResourceNotFoundException") || err.contains(" 404 ")
}

/// The configuration as the view shows it: every environment value
/// replaced by the mask (the keys kept), the code location's presigned
/// query dropped.
pub fn mask_config(c: &Value) -> Value {
    let mut c = c.clone();
    if let Some(vars) = c
        .get_mut("Environment")
        .and_then(|e| e.get_mut("Variables"))
        .and_then(Value::as_object_mut)
    {
        for v in vars.values_mut() {
            *v = Value::String(MASK.into());
        }
    }
    c
}

/// The code location without its presigned query (a short-lived download
/// grant: never shown, never exported).
pub fn mask_code(code: &Value) -> Value {
    let mut code = code.clone();
    if let Some(loc) = code.get_mut("Location")
        && let Some(s) = loc.as_str()
        && let Some((base, _)) = s.split_once('?')
    {
        *loc = Value::String(format!("{base}?(presigned query hidden)"));
    }
    code
}

/// The environment's `(key, value)`s, in key order (the real values:
/// the view masks them).
pub fn env_pairs(config: &Value) -> Vec<(String, String)> {
    config["Environment"]["Variables"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The environment's error (`Environment.Error`: KMS could not decrypt).
pub fn env_error(config: &Value) -> Option<String> {
    let e = &config["Environment"]["Error"];
    let code = e["ErrorCode"].as_str()?;
    Some(match e["Message"].as_str() {
        Some(m) => format!("{code}: {m}"),
        None => code.to_string(),
    })
}

/// A Lambda REST request: `method` on `/2015-03-31/<rest>` (`rest`
/// already encoded) with `query`.
pub fn lambda_request(
    a: &Access,
    method: &'static str,
    rest: &str,
    query: Vec<(String, String)>,
) -> CloudResult<AwsRequest> {
    let (scheme, host, base) = match a.env.get("LAMBDA_ENDPOINT") {
        Some(ep) => split_endpoint(ep)?,
        None => {
            let region = a.region_for("lambda");
            if region.is_empty() {
                return Err("set AWS_REGION in the profile".into());
            }
            (
                "https".into(),
                format!("lambda.{region}.amazonaws.com"),
                String::new(),
            )
        }
    };
    Ok(AwsRequest {
        method,
        scheme,
        host,
        path: format!("{base}/{API_VERSION}/{rest}"),
        query,
        headers: Vec::new(),
        body: Vec::new(),
        service: "lambda",
    })
}

/// The path of `function` (name or ARN, encoded) under `functions/`,
/// plus `tail` (`/versions`, ...).
pub fn function_path(function: &str, tail: &str) -> String {
    format!("functions/{}{tail}", sigv4::uri_encode(function, false))
}

/// A CloudWatch Logs request (`Logs_20140328.<op>`).
pub fn logs_request(a: &Access, op: &str, body: &Value) -> CloudResult<AwsRequest> {
    let (scheme, host, path) = match a.env.get("LOGS_ENDPOINT") {
        Some(ep) => split_endpoint(ep)?,
        None => {
            let region = a.region_for("logs");
            if region.is_empty() {
                return Err("set AWS_REGION in the profile".into());
            }
            (
                "https".into(),
                format!("logs.{region}.amazonaws.com"),
                String::new(),
            )
        }
    };
    Ok(AwsRequest {
        method: "POST",
        scheme,
        host,
        path: if path.is_empty() { "/".into() } else { path },
        query: Vec::new(),
        headers: vec![
            ("content-type".into(), "application/x-amz-json-1.1".into()),
            ("x-amz-target".into(), format!("Logs_20140328.{op}")),
        ],
        body: body.to_string().into_bytes(),
        service: "logs",
    })
}

/// The `FilterLogEvents` body.
pub fn filter_body(group: &str, start: i64, token: Option<&str>, limit: u32) -> Value {
    let mut b = json!({
        "logGroupName": group,
        "startTime": start,
        "limit": limit,
    });
    if let Some(t) = token {
        b["nextToken"] = json!(t);
    }
    b
}

fn marker_query(marker: Option<&str>) -> Vec<(String, String)> {
    let mut q = vec![("MaxItems".to_string(), PAGE_SIZE.to_string())];
    if let Some(m) = marker {
        q.push(("Marker".into(), m.to_string()));
    }
    q
}

/// The read-only Lambda + Logs surface the view and `kludge cloud check`
/// use (real, or `mock::MockLambda`).
pub trait LambdaApi: Send + Sync {
    /// One page of `ListFunctions`.
    fn list_functions<'a>(
        &'a self,
        a: &'a Access,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<FunctionsPage>>;
    /// `GetFunction`.
    fn get_function<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<FunctionInfo>>;
    /// One page of `ListVersionsByFunction`.
    fn list_versions<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>>;
    /// One page of `ListAliases`.
    fn list_aliases<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>>;
    /// `GetPolicy`: `None` when the function has no resource policy.
    fn get_policy<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Value>>>;
    /// One page of `FilterLogEvents` on `group` from `start` (epoch ms).
    fn filter_log_events<'a>(
        &'a self,
        a: &'a Access,
        group: &'a str,
        start: i64,
        token: Option<&'a str>,
        limit: u32,
    ) -> BoxFut<'a, CloudResult<LogPage>>;
}

/// The real client.
#[derive(Default)]
pub struct RealLambda;

async fn send(service: &str, op: &str, r: AwsRequest, a: &Access) -> CloudResult<String> {
    let creds = a.creds()?;
    let region = a.region_for(if service == "logs" { "logs" } else { "lambda" });
    let (status, headers, bytes) = if service == "lambda" {
        r.send_double_encoded(creds, region, BODY_LIMIT).await?
    } else {
        r.send(creds, region, BODY_LIMIT).await?
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if !(200..300).contains(&status) {
        let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok());
        let code = error_code(h("x-amzn-errortype"), &text);
        return Err(error_line(
            service,
            status,
            op,
            code.as_deref(),
            &text,
            h("x-amzn-requestid"),
        ));
    }
    Ok(text)
}

impl LambdaApi for RealLambda {
    fn list_functions<'a>(
        &'a self,
        a: &'a Access,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<FunctionsPage>> {
        Box::pin(async move {
            let r = lambda_request(a, "GET", "functions/", marker_query(marker))?;
            parse_functions(&send("lambda", "ListFunctions", r, a).await?)
        })
    }

    fn get_function<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<FunctionInfo>> {
        Box::pin(async move {
            let r = lambda_request(a, "GET", &function_path(function, ""), Vec::new())?;
            parse_function(&send("lambda", "GetFunction", r, a).await?)
        })
    }

    fn list_versions<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>> {
        Box::pin(async move {
            let path = function_path(function, "/versions");
            let r = lambda_request(a, "GET", &path, marker_query(marker))?;
            parse_paged(
                &send("lambda", "ListVersionsByFunction", r, a).await?,
                "Versions",
            )
        })
    }

    fn list_aliases<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
        marker: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Paged>> {
        Box::pin(async move {
            let path = function_path(function, "/aliases");
            let r = lambda_request(a, "GET", &path, marker_query(marker))?;
            parse_paged(&send("lambda", "ListAliases", r, a).await?, "Aliases")
        })
    }

    fn get_policy<'a>(
        &'a self,
        a: &'a Access,
        function: &'a str,
    ) -> BoxFut<'a, CloudResult<Option<Value>>> {
        Box::pin(async move {
            let r = lambda_request(a, "GET", &function_path(function, "/policy"), Vec::new())?;
            match send("lambda", "GetPolicy", r, a).await {
                Ok(body) => parse_policy(&body).map(Some),
                Err(e) if is_not_found(&e) => Ok(None),
                Err(e) => Err(e),
            }
        })
    }

    fn filter_log_events<'a>(
        &'a self,
        a: &'a Access,
        group: &'a str,
        start: i64,
        token: Option<&'a str>,
        limit: u32,
    ) -> BoxFut<'a, CloudResult<LogPage>> {
        Box::pin(async move {
            let body = filter_body(group, start, token, limit);
            let r = logs_request(a, "FilterLogEvents", &body)?;
            parse_log_events(&send("logs", "FilterLogEvents", r, a).await?)
        })
    }
}

/// Every function `ListFunctions` lists (at most [`LIST_PAGES`] pages).
pub async fn list_all(api: &dyn LambdaApi, a: &Access) -> CloudResult<Vec<FunctionSummary>> {
    let mut out = Vec::new();
    let mut marker: Option<String> = None;
    for _ in 0..LIST_PAGES {
        let p = api.list_functions(a, marker.as_deref()).await?;
        out.extend(p.functions);
        marker = p.next;
        if marker.is_none() {
            break;
        }
    }
    out.sort_by(|x, y| x.name.cmp(&y.name));
    Ok(out)
}

/// The function list the view shows and whether the profile named it:
/// `LAMBDA_FUNCTIONS` (no call), else [`list_all`] - a refusal gets a
/// hint naming `LAMBDA_FUNCTIONS`.
pub async fn list_functions(b: &Backends, a: &Access) -> CloudResult<(Vec<FunctionSummary>, bool)> {
    if let Some(names) = configured_functions(&a.env) {
        return Ok((
            names.iter().map(|n| FunctionSummary::named(n)).collect(),
            true,
        ));
    }
    match list_all(&*b.lambda, a).await {
        Ok(v) => Ok((v, false)),
        Err(e) if scoped::is_access_denied(&e) => Err(format!(
            "{e} - hint: the role needs lambda:ListFunctions, or name the functions in LAMBDA_FUNCTIONS"
        )),
        Err(e) => Err(e),
    }
}

/// Every version (`versions = true`) or alias of `function` (at most
/// [`DETAIL_PAGES`] pages).
pub async fn all_pages(
    api: &dyn LambdaApi,
    a: &Access,
    function: &str,
    versions: bool,
) -> CloudResult<Vec<Value>> {
    let mut out = Vec::new();
    let mut marker: Option<String> = None;
    for _ in 0..DETAIL_PAGES {
        let p = if versions {
            api.list_versions(a, function, marker.as_deref()).await?
        } else {
            api.list_aliases(a, function, marker.as_deref()).await?
        };
        out.extend(p.items);
        marker = p.next;
        if marker.is_none() {
            break;
        }
    }
    Ok(out)
}

/// The last `n` log lines of `function` at `now` (epoch ms): the first
/// window of [`LOG_WINDOWS`] that holds `n` (or the widest), each read
/// forward page by page keeping the tail.
pub async fn recent_logs(
    api: &dyn LambdaApi,
    a: &Access,
    function: &str,
    n: usize,
    now: i64,
) -> CloudResult<LogTail> {
    let group = log_group(function);
    let n = n.max(1);
    let mut calls = 0;
    let mut last = LogTail::default();
    for (i, w) in LOG_WINDOWS.iter().enumerate() {
        let mut ring: VecDeque<LogEvent> = VecDeque::with_capacity(n.min(4096));
        let mut token: Option<String> = None;
        let mut truncated = false;
        for page in 0.. {
            let p = api
                .filter_log_events(a, &group, now - w, token.as_deref(), LOG_PAGE_LIMIT)
                .await?;
            calls += 1;
            for e in p.events {
                if ring.len() == n {
                    ring.pop_front();
                }
                ring.push_back(e);
            }
            token = p.next;
            if token.is_none() {
                break;
            }
            if page + 1 >= LOG_PAGES {
                truncated = true;
                break;
            }
        }
        last = LogTail {
            events: ring.into(),
            window: *w,
            truncated,
            calls,
        };
        if last.events.len() >= n || truncated || i + 1 == LOG_WINDOWS.len() {
            break;
        }
    }
    Ok(last)
}

#[cfg(test)]
mod tests;
