//! ElastiCache discovery: the Valkey view's `[aws]` section lists the
//! caches the profile's credentials can describe, plus the ones the
//! profile names in `ELASTICACHE_CACHES` - no endpoint typed into a form.
//!
//! The Query API (`https://elasticache.<region>.amazonaws.com/?Action=..
//! &Version=2015-02-02`, SigV4 service `elasticache`, XML replies parsed
//! with `roxmltree` like S3's), three read-only calls, each paginated:
//!
//! - `DescribeServerlessCaches` (`MaxResults` 50, `NextToken`): name,
//!   endpoint, engine, status, user group;
//! - `DescribeReplicationGroups` (`MaxRecords` 100, `Marker`): id, the
//!   configuration endpoint (cluster mode) or the first node group's
//!   primary endpoint, the cluster-mode / auth-token / transit-encryption
//!   flags, user groups, status, engine;
//! - `DescribeUsers` (`MaxRecords` 100, `Marker`): id, name,
//!   authentication type (`iam` / `password` / `no-password`), groups -
//!   so `Enter` can sign the IAM token for the cache's first IAM user.
//!
//! A refused call (`AccessDenied`, or any 403) is not an error: that part
//! of the list is empty and [`Discovery::denied`] says which; when both
//! cache describes are refused the section reads `discovery denied` and
//! the profile's `ELASTICACHE_CACHES` rows are all there is. Any other
//! failure (offline, throttled) is the call's error, and the cached list
//! stays up with its age.
//!
//! `ELASTICACHE_CACHES` (comma or newline separated, like `S3_BUCKETS`):
//! `[name=]host[:port]` each, `rediss://` tolerated; serverless when the
//! host has `.serverless.`; the IAM token's cache name is `name`, else
//! derived from the host ([`derive_name`]). The `shared` profile's
//! entries add to the active profile's ([`profile_caches`]).

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::auth::{BoxFut, CloudEnv};
use crate::aws::{Access, AwsRequest, CloudResult, split_endpoint};
use crate::connections::{ConnAuth, DEFAULT_PORT, DEFAULT_TIMEOUT_MS, ValkeyConn};

/// The Query API version every call names.
pub const VERSION: &str = "2015-02-02";

/// The profile key that names caches by hand.
pub const PROFILE_KEY: &str = "ELASTICACHE_CACHES";

/// The three actions.
pub const SERVERLESS: &str = "DescribeServerlessCaches";
pub const GROUPS: &str = "DescribeReplicationGroups";
pub const USERS: &str = "DescribeUsers";

/// Records per page: `DescribeServerlessCaches` answers at most 50, the
/// other two 100.
pub const SERVERLESS_PAGE: usize = 50;
pub const RECORDS_PAGE: usize = 100;

/// Pages one discovery reads per call at most.
pub const PAGE_MAX: usize = 20;

/// What a connection row's id starts with (`aws:<name>`): stored aliases
/// can't hold a `:`, so it never names a `[manual]` row.
pub const AWS_ID: &str = "aws:";

/// Is `name` an `[aws]` row's id?
pub fn is_aws_id(name: &str) -> bool {
    name.starts_with(AWS_ID)
}

/// One cache: a serverless cache or a replication group (or a profile
/// entry, with no engine / status / groups).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AwsCache {
    /// The serverless cache name / replication group id: what the IAM
    /// token is signed for.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub serverless: bool,
    pub engine: String,
    pub status: String,
    pub user_groups: Vec<String>,
    /// A replication group in cluster mode (the configuration endpoint).
    pub cluster_mode: bool,
    pub auth_token: bool,
    pub transit_encryption: bool,
}

impl AwsCache {
    /// `host:port`, lowercase: what rows are deduplicated by.
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.host.to_ascii_lowercase(), self.port)
    }

    /// `serverless` / `cluster`.
    pub fn kind(&self) -> &'static str {
        if self.serverless {
            "serverless"
        } else {
            "cluster"
        }
    }

    /// The cache row's JSON (the `cloud/valkey_aws` list).
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "host": self.host,
            "port": self.port,
            "serverless": self.serverless,
            "engine": self.engine,
            "status": self.status,
            "user_groups": self.user_groups,
            "cluster_mode": self.cluster_mode,
            "auth_token": self.auth_token,
            "transit_encryption": self.transit_encryption,
        })
    }

    /// Parse [`AwsCache::to_json`]'s shape.
    pub fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let b = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            name: v.get("name")?.as_str()?.to_string(),
            host: v.get("host")?.as_str()?.to_string(),
            port: v
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(DEFAULT_PORT),
            serverless: b("serverless"),
            engine: s("engine"),
            status: s("status"),
            user_groups: strings(v.get("user_groups")),
            cluster_mode: b("cluster_mode"),
            auth_token: b("auth_token"),
            transit_encryption: b("transit_encryption"),
        })
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// One ElastiCache user (RBAC).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheUser {
    pub id: String,
    pub name: String,
    /// `iam` / `password` / `no-password`.
    pub auth: String,
    pub status: String,
    pub groups: Vec<String>,
}

impl CacheUser {
    /// Authenticates with an IAM token.
    pub fn iam(&self) -> bool {
        self.auth.eq_ignore_ascii_case("iam")
    }

    /// The user row's JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "auth": self.auth,
            "status": self.status,
            "groups": self.groups,
        })
    }

    /// Parse [`CacheUser::to_json`]'s shape.
    pub fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Some(Self {
            id: v.get("id")?.as_str()?.to_string(),
            name: s("name"),
            auth: s("auth"),
            status: s("status"),
            groups: strings(v.get("groups")),
        })
    }
}

/// One page of a describe: the records and where the next starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

/// What one discovery found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    /// Serverless caches first, then replication groups, as listed.
    pub caches: Vec<AwsCache>,
    pub users: Vec<CacheUser>,
    /// `(action, code)` per refused describe.
    pub denied: Vec<(&'static str, String)>,
    /// Round trips made.
    pub calls: usize,
}

impl Discovery {
    /// Both cache describes refused: there is no list to show (the code).
    pub fn all_denied(&self) -> Option<&str> {
        let code = |a: &str| {
            self.denied
                .iter()
                .find(|(x, _)| *x == a)
                .map(|(_, c)| c.as_str())
        };
        match (code(SERVERLESS), code(GROUPS)) {
            (Some(c), Some(_)) => Some(c),
            _ => None,
        }
    }

    /// One line per refused describe: `elasticache:<Action> denied: <code>`.
    pub fn problems(&self) -> Vec<String> {
        self.denied
            .iter()
            .map(|(a, c)| format!("elasticache:{a} denied: {c}"))
            .collect()
    }

    /// `kludge cloud check`'s counts: `DescribeServerlessCaches: 2,
    /// DescribeReplicationGroups: 1, DescribeUsers: 3 (2 iam)`.
    pub fn summary(&self) -> String {
        let denied = |a: &str| self.denied.iter().find(|(x, _)| *x == a);
        let part = |a: &str, n: usize| match denied(a) {
            Some((_, c)) => format!("{a}: denied ({c})"),
            None => format!("{a}: {n}"),
        };
        let sls = self.caches.iter().filter(|c| c.serverless).count();
        let rg = self.caches.len() - sls;
        let users = match denied(USERS) {
            Some(_) => part(USERS, 0),
            None => format!(
                "{USERS}: {} ({} iam)",
                self.users.len(),
                self.users.iter().filter(|u| u.iam()).count()
            ),
        };
        format!("{}, {}, {users}", part(SERVERLESS, sls), part(GROUPS, rg))
    }
}

// ------------------------------------------------------------------ XML

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text<'a>(n: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| c.text()).map(str::trim)
}

fn flag(n: roxmltree::Node<'_, '_>, name: &str) -> bool {
    text(n, name).is_some_and(|t| t.eq_ignore_ascii_case("true"))
}

fn endpoint(n: roxmltree::Node<'_, '_>, name: &str) -> Option<(String, u16)> {
    let e = child(n, name)?;
    let host = text(e, "Address")?.to_string();
    let port = text(e, "Port")
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    (!host.is_empty()).then_some((host, port))
}

fn members<'a, 'i>(n: Option<roxmltree::Node<'a, 'i>>) -> Vec<roxmltree::Node<'a, 'i>> {
    n.map(|n| n.children().filter(|c| c.is_element()).collect())
        .unwrap_or_default()
}

fn member_texts(n: roxmltree::Node<'_, '_>, name: &str) -> Vec<String> {
    members(child(n, name))
        .into_iter()
        .filter_map(|m| m.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// The `<...Result>` element of a reply, and the next page's marker.
fn result<'a>(
    d: &'a roxmltree::Document<'a>,
    marker: &str,
) -> (roxmltree::Node<'a, 'a>, Option<String>) {
    let root = d.root_element();
    let res = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name().ends_with("Result"))
        .unwrap_or(root);
    let next = text(res, marker)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    (res, next)
}

fn doc(xml: &str) -> CloudResult<roxmltree::Document<'_>> {
    roxmltree::Document::parse(xml).map_err(|e| format!("elasticache: bad XML: {e}"))
}

/// Parse a `DescribeServerlessCachesResponse`.
pub fn parse_serverless(xml: &str) -> CloudResult<Page<AwsCache>> {
    let d = doc(xml)?;
    let (res, next) = result(&d, "NextToken");
    let items = members(child(res, "ServerlessCaches"))
        .into_iter()
        .filter_map(|m| {
            let (host, port) = endpoint(m, "Endpoint")?;
            Some(AwsCache {
                name: text(m, "ServerlessCacheName")?.to_string(),
                host,
                port,
                serverless: true,
                engine: text(m, "Engine").unwrap_or("").to_string(),
                status: text(m, "Status").unwrap_or("").to_string(),
                user_groups: text(m, "UserGroupId")
                    .filter(|g| !g.is_empty())
                    .map(|g| vec![g.to_string()])
                    .unwrap_or_default(),
                cluster_mode: false,
                auth_token: false,
                // Serverless caches are TLS only.
                transit_encryption: true,
            })
        })
        .collect();
    Ok(Page { items, next })
}

/// Parse a `DescribeReplicationGroupsResponse`. The endpoint is the
/// configuration endpoint (cluster mode), else the first node group's
/// primary endpoint; a group with neither (still creating) is skipped.
pub fn parse_replication_groups(xml: &str) -> CloudResult<Page<AwsCache>> {
    let d = doc(xml)?;
    let (res, next) = result(&d, "Marker");
    let items = members(child(res, "ReplicationGroups"))
        .into_iter()
        .filter_map(|m| {
            let primary = || {
                members(child(m, "NodeGroups"))
                    .into_iter()
                    .find_map(|g| endpoint(g, "PrimaryEndpoint"))
            };
            let (host, port) = endpoint(m, "ConfigurationEndpoint").or_else(primary)?;
            Some(AwsCache {
                name: text(m, "ReplicationGroupId")?.to_string(),
                host,
                port,
                serverless: false,
                engine: text(m, "Engine").unwrap_or("").to_string(),
                status: text(m, "Status").unwrap_or("").to_string(),
                user_groups: member_texts(m, "UserGroupIds"),
                cluster_mode: flag(m, "ClusterEnabled"),
                auth_token: flag(m, "AuthTokenEnabled"),
                transit_encryption: flag(m, "TransitEncryptionEnabled"),
            })
        })
        .collect();
    Ok(Page { items, next })
}

/// Parse a `DescribeUsersResponse`.
pub fn parse_users(xml: &str) -> CloudResult<Page<CacheUser>> {
    let d = doc(xml)?;
    let (res, next) = result(&d, "Marker");
    let items = members(child(res, "Users"))
        .into_iter()
        .filter_map(|m| {
            Some(CacheUser {
                id: text(m, "UserId")?.to_string(),
                name: text(m, "UserName").unwrap_or("").to_string(),
                auth: child(m, "Authentication")
                    .and_then(|a| text(a, "Type"))
                    .unwrap_or("")
                    .to_string(),
                status: text(m, "Status").unwrap_or("").to_string(),
                groups: member_texts(m, "UserGroupIds"),
            })
        })
        .collect();
    Ok(Page { items, next })
}

/// `(Code, Message, RequestId)` of an `<ErrorResponse>` body.
pub fn parse_error(xml: &str) -> Option<(String, String, Option<String>)> {
    let d = roxmltree::Document::parse(xml).ok()?;
    let root = d.root_element();
    let err = if root.tag_name().name() == "Error" {
        root
    } else {
        child(root, "Error")?
    };
    Some((
        text(err, "Code").unwrap_or("Error").to_string(),
        text(err, "Message").unwrap_or("").to_string(),
        text(root, "RequestId")
            .or_else(|| text(err, "RequestId"))
            .map(str::to_string),
    ))
}

/// A failed call's line: `elasticache <status> <Action>: <Code>:
/// <Message> (request id <id>)` - the header's id, else the body's.
pub fn error_line(status: u16, action: &str, body: &str, header_id: Option<&str>) -> String {
    let (why, body_id) = match parse_error(body) {
        Some((c, m, id)) => (format!("{c}: {m}"), id),
        None => (body.lines().next().unwrap_or("").to_string(), None),
    };
    match header_id
        .map(str::to_string)
        .or(body_id)
        .filter(|i| !i.trim().is_empty())
    {
        Some(id) => format!("elasticache {status} {action}: {why} (request id {id})"),
        None => format!("elasticache {status} {action}: {why}"),
    }
}

/// The refusal's code when `err` is an [`error_line`] for a denied call
/// (`AccessDenied`, `AccessDeniedException`, `UnauthorizedOperation`,
/// `NotAuthorized`, or any 403).
pub fn denied_code(err: &str) -> Option<String> {
    let rest = err.strip_prefix("elasticache ")?;
    let (status, rest) = rest.split_once(' ')?;
    let (_, rest) = rest.split_once(": ")?;
    let code = rest.split(':').next().unwrap_or("").trim().to_string();
    let denied = matches!(
        code.as_str(),
        "AccessDenied" | "AccessDeniedException" | "UnauthorizedOperation" | "NotAuthorized"
    ) || status == "403";
    denied.then(|| {
        if code.is_empty() {
            status.to_string()
        } else {
            code
        }
    })
}

// ------------------------------------------------------------------ requests

/// The request for `action` (one of the three), from page `next`, at
/// `a`'s endpoint: `ELASTICACHE_ENDPOINT` (LocalStack, a test fake), else
/// `https://elasticache.<region>.amazonaws.com/`.
pub fn request(a: &Access, action: &str, next: Option<&str>) -> CloudResult<AwsRequest> {
    let (scheme, host, path) = match a.env.get("ELASTICACHE_ENDPOINT") {
        Some(ep) => split_endpoint(ep)?,
        None => {
            let region = a.region_for("elasticache");
            if region.is_empty() {
                return Err("set AWS_REGION in the profile".into());
            }
            (
                "https".into(),
                format!("elasticache.{region}.amazonaws.com"),
                String::new(),
            )
        }
    };
    let mut query = vec![
        ("Action".to_string(), action.to_string()),
        ("Version".to_string(), VERSION.to_string()),
    ];
    let (size, size_name, marker) = if action == SERVERLESS {
        (SERVERLESS_PAGE, "MaxResults", "NextToken")
    } else {
        (RECORDS_PAGE, "MaxRecords", "Marker")
    };
    query.push((size_name.to_string(), size.to_string()));
    if let Some(m) = next {
        query.push((marker.to_string(), m.to_string()));
    }
    Ok(AwsRequest {
        method: "GET",
        scheme,
        host,
        path: if path.is_empty() { "/".into() } else { path },
        query,
        headers: Vec::new(),
        body: Vec::new(),
        service: "elasticache",
    })
}

/// Replies are read up to this much.
const XML_LIMIT: usize = 16 * 1024 * 1024;

/// The describes the `[aws]` section and `kludge cloud check` use.
pub trait ElastiCache: Send + Sync {
    /// One page of `DescribeServerlessCaches`.
    fn serverless_caches<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>>;
    /// One page of `DescribeReplicationGroups`.
    fn replication_groups<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>>;
    /// One page of `DescribeUsers`.
    fn users<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<CacheUser>>>;
}

/// The real client (signed GETs over the process-wide HTTP client).
#[derive(Default)]
pub struct RealElastiCache;

async fn call(a: &Access, action: &str, next: Option<&str>) -> CloudResult<String> {
    let creds = a.creds()?;
    let r = request(a, action, next)?;
    let (status, headers, body) = r
        .send(creds, a.region_for("elasticache"), XML_LIMIT)
        .await?;
    let text = String::from_utf8_lossy(&body).into_owned();
    if !(200..300).contains(&status) {
        let id = headers
            .get("x-amzn-requestid")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        return Err(error_line(status, action, &text, id.as_deref()));
    }
    Ok(text)
}

impl ElastiCache for RealElastiCache {
    fn serverless_caches<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        Box::pin(async move { parse_serverless(&call(a, SERVERLESS, next).await?) })
    }

    fn replication_groups<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<AwsCache>>> {
        Box::pin(async move { parse_replication_groups(&call(a, GROUPS, next).await?) })
    }

    fn users<'a>(
        &'a self,
        a: &'a Access,
        next: Option<&'a str>,
    ) -> BoxFut<'a, CloudResult<Page<CacheUser>>> {
        Box::pin(async move { parse_users(&call(a, USERS, next).await?) })
    }
}

/// Every page of the three describes (at most [`PAGE_MAX`] each). A
/// refused one is recorded in [`Discovery::denied`]; any other error is
/// the discovery's.
pub async fn discover(ec: &dyn ElastiCache, a: &Access) -> CloudResult<Discovery> {
    let mut d = Discovery::default();
    macro_rules! pages {
        ($action:expr, $call:ident, $into:expr) => {{
            let mut next: Option<String> = None;
            for _ in 0..PAGE_MAX {
                d.calls += 1;
                match ec.$call(a, next.as_deref()).await {
                    Ok(p) => {
                        $into(&mut d, p.items);
                        next = p.next;
                        if next.is_none() {
                            break;
                        }
                    }
                    Err(e) => match denied_code(&e) {
                        Some(code) => {
                            d.denied.push(($action, code));
                            break;
                        }
                        None => return Err(e),
                    },
                }
            }
        }};
    }
    pages!(SERVERLESS, serverless_caches, |d: &mut Discovery, v| d
        .caches
        .extend(v));
    pages!(GROUPS, replication_groups, |d: &mut Discovery, v| d
        .caches
        .extend(v));
    pages!(USERS, users, |d: &mut Discovery, v| d.users.extend(v));
    Ok(d)
}

// ------------------------------------------------------------------ profile

/// One `ELASTICACHE_CACHES` entry: `[name=]host[:port]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheEntry {
    /// The cache name the IAM token is signed for, when given.
    pub name: Option<String>,
    pub host: String,
    pub port: u16,
}

fn word_ok(s: &str) -> bool {
    !s.is_empty() && !s.contains(['/', '@', ':', '=', ',']) && !s.contains(char::is_whitespace)
}

impl CacheEntry {
    /// Parse one entry (trimmed; a `rediss://` / `redis://` prefix and a
    /// trailing `/` dropped); `None` when it is not one.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let lower = s.to_ascii_lowercase();
        let s = if lower.starts_with("rediss://") {
            &s[9..]
        } else if lower.starts_with("redis://") {
            &s[8..]
        } else {
            s
        };
        let s = s.trim_end_matches('/');
        let (name, rest) = match s.split_once('=') {
            Some((n, r)) => (Some(n.trim()), r.trim()),
            None => (None, s),
        };
        if let Some(n) = name
            && !word_ok(n)
        {
            return None;
        }
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p != 0)?),
            None => (rest, DEFAULT_PORT),
        };
        if !word_ok(host) {
            return None;
        }
        Some(Self {
            name: name.map(str::to_string),
            host: host.to_string(),
            port,
        })
    }

    /// The entry as written back: `[name=]host[:port]` (`:6379` left out).
    pub fn text(&self) -> String {
        let mut s = match &self.name {
            Some(n) => format!("{n}={}", self.host),
            None => self.host.clone(),
        };
        if self.port != DEFAULT_PORT {
            s.push_str(&format!(":{}", self.port));
        }
        s
    }

    /// `host:port`, lowercase.
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.host.to_ascii_lowercase(), self.port)
    }

    /// An ElastiCache Serverless endpoint (`.serverless.` in the host).
    pub fn serverless(&self) -> bool {
        self.host.to_ascii_lowercase().contains(".serverless.")
    }

    /// The cache name: the entry's, else [`derive_name`].
    pub fn cache_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| derive_name(&self.host))
    }

    /// As a cache row (no engine, status or groups: nothing described it).
    pub fn cache(&self) -> AwsCache {
        let serverless = self.serverless();
        AwsCache {
            name: self.cache_name(),
            host: self.host.clone(),
            port: self.port,
            serverless,
            transit_encryption: true,
            ..AwsCache::default()
        }
    }
}

/// The cache name an endpoint implies: serverless
/// (`<cache>-<id>.serverless.<region>.cache.amazonaws.com`) the label
/// before `.serverless.` without its trailing `-<id>`; a cluster
/// (`clustercfg.<name>.<id>...`, `master.<name>...`, `replica.<name>...`)
/// the label after the prefix; anything else its first label.
pub fn derive_name(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if let Some(i) = h.find(".serverless.") {
        let label = h[..i].rsplit('.').next().unwrap_or("");
        return match label.rsplit_once('-') {
            Some((name, id)) if !name.is_empty() && !id.is_empty() => name.to_string(),
            _ => label.to_string(),
        };
    }
    let mut labels = h.split('.');
    let first = labels.next().unwrap_or("");
    match (first, labels.next()) {
        ("clustercfg" | "master" | "replica", Some(name)) if !name.is_empty() => name.to_string(),
        _ => first.to_string(),
    }
}

/// The entries of an `ELASTICACHE_CACHES` value, in order: split like
/// `S3_BUCKETS` (comma / newline, trimmed, blanks skipped), entries that
/// don't parse skipped, a repeated endpoint once.
pub fn parse_entries(value: &str) -> Vec<CacheEntry> {
    let mut seen = HashSet::new();
    crate::scoped::split_names(value)
        .iter()
        .filter_map(|s| CacheEntry::parse(s))
        .filter(|e| seen.insert(e.endpoint()))
        .collect()
}

/// The value that lists `entries` (`,`-separated).
pub fn entries_value(entries: &[CacheEntry]) -> String {
    entries
        .iter()
        .map(CacheEntry::text)
        .collect::<Vec<_>>()
        .join(",")
}

/// A stored profile's entries (its env part's value, else its http part's).
pub fn stored_entries(p: &kludge_storage::EnvProfile) -> Vec<CacheEntry> {
    use kludge_storage::Section;
    [Section::Env, Section::Http]
        .into_iter()
        .filter_map(|s| p.get(s, PROFILE_KEY))
        .find(|v| !v.value.trim().is_empty())
        .map(|v| parse_entries(&v.value))
        .unwrap_or_default()
}

/// `p` listing `entries` in its env part (an http-part copy is dropped,
/// so the env one is what every reader sees; none = an empty value).
pub fn set_stored_entries(p: &mut kludge_storage::EnvProfile, entries: &[CacheEntry]) {
    use kludge_storage::Section;
    p.remove(Section::Http, PROFILE_KEY);
    p.set(Section::Env, PROFILE_KEY, &entries_value(entries));
}

/// The active profile's entries and the `shared` profile's.
pub fn profile_caches(env: &CloudEnv) -> (Vec<CacheEntry>, Vec<CacheEntry>) {
    (
        env.own(PROFILE_KEY).map(parse_entries).unwrap_or_default(),
        env.shared_get(PROFILE_KEY)
            .map(parse_entries)
            .unwrap_or_default(),
    )
}

// ------------------------------------------------------------------ rows

/// Where an `[aws]` row came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// `Describe*` (read-only).
    Discovered,
    /// The active profile's `ELASTICACHE_CACHES`.
    Profile,
    /// The `shared` profile's `ELASTICACHE_CACHES`.
    Shared,
}

impl Origin {
    /// The row's tag (none for a discovered one).
    pub fn tag(self) -> &'static str {
        match self {
            Origin::Discovered => "",
            Origin::Profile => "(profile)",
            Origin::Shared => "(shared)",
        }
    }
}

/// One `[aws]` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwsRow {
    /// `aws:<name>` (`aws:<name>@<host>` when two rows share a name).
    pub id: String,
    pub origin: Origin,
    pub cache: AwsCache,
}

impl AwsRow {
    /// What the row shows after its name: `host:port  serverless|cluster
    /// engine  status`, or the tag for a profile entry.
    pub fn shown(&self) -> String {
        let c = &self.cache;
        let mut parts = vec![format!("{}:{}", c.host, c.port), c.kind().to_string()];
        for p in [&c.engine, &c.status] {
            if !p.is_empty() {
                parts.push(p.clone());
            }
        }
        if !self.origin.tag().is_empty() {
            parts.push(self.origin.tag().to_string());
        }
        parts.join("  ")
    }
}

/// The `[aws]` rows: the discovered caches, then the profile's entries,
/// then `shared`'s - one row per endpoint (the first source wins).
pub fn merge(discovered: &[AwsCache], own: &[CacheEntry], shared: &[CacheEntry]) -> Vec<AwsRow> {
    let mut seen = HashSet::new();
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    let rows = discovered
        .iter()
        .map(|c| (Origin::Discovered, c.clone()))
        .chain(own.iter().map(|e| (Origin::Profile, e.cache())))
        .chain(shared.iter().map(|e| (Origin::Shared, e.cache())));
    for (origin, cache) in rows {
        if !seen.insert(cache.endpoint()) {
            continue;
        }
        let mut id = format!("{AWS_ID}{}", cache.name);
        if !ids.insert(id.clone()) {
            id = format!("{AWS_ID}{}@{}", cache.name, cache.host.to_ascii_lowercase());
            ids.insert(id.clone());
        }
        out.push(AwsRow { id, origin, cache });
    }
    out
}

/// The IAM user `Enter` signs the token for: the profile's `VALKEY_USER`,
/// else the one picked for this cache earlier (the prompt), else the
/// first IAM user of the cache's user groups (a discovered cache's; a
/// profile entry has no groups). `None`: ask ([`iam_users`] to offer).
pub fn pick_user(
    profile_user: Option<&str>,
    picked: Option<&str>,
    cache: &AwsCache,
    users: &[CacheUser],
) -> Option<String> {
    if let Some(u) = profile_user.or(picked).filter(|u| !u.trim().is_empty()) {
        return Some(u.trim().to_string());
    }
    users
        .iter()
        .filter(|u| u.iam() && !u.name.is_empty())
        .find(|u| u.groups.iter().any(|g| cache.user_groups.contains(g)))
        .map(|u| u.name.clone())
}

/// Every IAM user's name (the prompt's choices), in order, once.
pub fn iam_users(users: &[CacheUser]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for u in users.iter().filter(|u| u.iam() && !u.name.is_empty()) {
        if !out.contains(&u.name) {
            out.push(u.name.clone());
        }
    }
    out
}

/// The connection `Enter` on `row` makes as `user`: IAM auth, TLS, the
/// cache name and the serverless flag the token is signed with.
pub fn to_conn(row: &AwsRow, user: &str) -> ValkeyConn {
    ValkeyConn {
        name: row.id.clone(),
        auth: ConnAuth::Aws,
        host: row.cache.host.clone(),
        port: row.cache.port,
        user: Some(user.to_string()),
        password: None,
        tls: true,
        iam: true,
        timeout_ms: DEFAULT_TIMEOUT_MS,
        db: None,
        cache: Some(row.cache.name.clone()),
        serverless: row.cache.serverless,
    }
}

#[cfg(test)]
mod tests;
