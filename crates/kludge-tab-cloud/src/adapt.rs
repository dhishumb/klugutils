//! Adapt: one provider of the template gateway, joined across the stores
//! that hold it - the provider store (DynamoDB: `$LATEST` = the editable
//! record, numbered versions = immutable snapshots), the RBAC store, the
//! install history, the runtime registry (`LIVE` / `STAGING`), the Valkey
//! hash the gateway reads, and an artifact path per version. The model,
//! the joins, the health flags, the profile keys and the queries (every
//! read is a `Query` by primary key or index - never a `Scan`); the view
//! is `views/adapt.rs`.
//!
//! The stores are independent: a provider-store row is no proof the
//! runtime or the cache is current, so each subsystem's state is shown
//! on its own and [`health`] only compares what was read.

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::auth::CloudEnv;
use crate::dynamo::QuerySpec;
use crate::filter_expr::{self, Cmp, Cond, Lit, Operand, Placeholders, Seg};

/// The `version` of a provider's `$LATEST` record (2^53 - 1): the
/// editable record, not an installed version.
pub const LATEST_VERSION: u64 = 9_007_199_254_740_991;

/// The provider store (DynamoDB; PK `id`, SK `version`).
pub const KEY_PROVIDER_TABLE: &str = "ADAPT_PROVIDER_TABLE";
/// The RBAC store (PK `entityId` = the provider id).
pub const KEY_RBAC_TABLE: &str = "ADAPT_RBAC_TABLE";
/// The install history (GSI `provider-id-index`).
pub const KEY_INSTALL_TABLE: &str = "ADAPT_INSTALL_TABLE";
/// The runtime registry (PK `provider_id`, SK `segment`).
pub const KEY_RUNTIME_TABLE: &str = "ADAPT_RUNTIME_TABLE";
/// The Valkey key prefix of the live hashes (`<prefix><providername>`).
pub const KEY_LIVE_PREFIX: &str = "ADAPT_LIVE_PREFIX";
/// The Valkey connection alias to read the hashes with (default: the
/// Valkey view's current connection).
pub const KEY_VALKEY: &str = "ADAPT_VALKEY";
/// Further tables queried by the provider id: `label:table:keyattr[:gsi],...`.
pub const KEY_EXTRA_TABLES: &str = "ADAPT_EXTRA_TABLES";

/// The keys seeded empty into every profile (`cloud_keys_v4`).
pub const SEED_KEYS: [&str; 7] = [
    KEY_PROVIDER_TABLE,
    KEY_RBAC_TABLE,
    KEY_INSTALL_TABLE,
    KEY_RUNTIME_TABLE,
    KEY_LIVE_PREFIX,
    KEY_VALKEY,
    KEY_EXTRA_TABLES,
];

/// The keys the view cannot run without, and what each names.
pub const REQUIRED_KEYS: [(&str, &str); 5] = [
    (KEY_PROVIDER_TABLE, "the provider store (DynamoDB)"),
    (KEY_RBAC_TABLE, "the RBAC store (DynamoDB)"),
    (KEY_INSTALL_TABLE, "the install history (DynamoDB)"),
    (KEY_RUNTIME_TABLE, "the runtime registry (DynamoDB)"),
    (KEY_LIVE_PREFIX, "the Valkey key prefix of the live hashes"),
];

/// Index-name overrides and their defaults.
pub const INDEX_KEYS: [(&str, &str); 4] = [
    ("ADAPT_INDEX_VERSION", "provider-version-index"),
    ("ADAPT_INDEX_NAME", "provider-name-index"),
    ("ADAPT_INDEX_INSTALL", "provider-id-index"),
    ("ADAPT_INDEX_SEGMENT", "segment-index"),
];

/// Every key the view reads (the tab's `PROFILE_KEYS` include them, so
/// an edit starts the views over).
pub const PROFILE_KEYS: [&str; 11] = [
    KEY_PROVIDER_TABLE,
    KEY_RBAC_TABLE,
    KEY_INSTALL_TABLE,
    KEY_RUNTIME_TABLE,
    KEY_LIVE_PREFIX,
    KEY_VALKEY,
    KEY_EXTRA_TABLES,
    "ADAPT_INDEX_VERSION",
    "ADAPT_INDEX_NAME",
    "ADAPT_INDEX_INSTALL",
    "ADAPT_INDEX_SEGMENT",
];

/// The provider-store attributes the list reads (`ProjectionExpression`:
/// everything but `mappings`, which can be megabytes per provider).
pub const LIST_FIELDS: [&str; 17] = [
    "id",
    "name",
    "type",
    "version",
    "latestVersion",
    "checksum",
    "changeGroup",
    "acl",
    "workspaces",
    "installNotificationList",
    "createdAt",
    "createdBy",
    "updatedAt",
    "updatedBy",
    "disabled",
    "disabledBy",
    "disabledAt",
];

/// The runtime-registry attributes read (no `mappings`).
pub const RUNTIME_FIELDS: [&str; 7] = [
    "provider_id",
    "segment",
    "name",
    "install_id",
    "createdAt",
    "metadata",
    "version",
];

/// The registry segments.
pub const SEGMENTS: [&str; 2] = ["LIVE", "STAGING"];

/// Items per `Query` page (the list) and pages one job reads at most.
pub const LIST_PAGE: u32 = 1000;
pub const LIST_PAGES: usize = 100;
/// Versions / installs read for the selected provider (newest first).
pub const VERSIONS_LIMIT: u32 = 100;
pub const INSTALLS_LIMIT: u32 = 50;

/// A further table queried by the provider id (`ADAPT_EXTRA_TABLES`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraTable {
    pub label: String,
    pub table: String,
    pub key_attr: String,
    pub index: Option<String>,
}

/// `label:table:keyattr[:gsi],...` (commas or newlines between entries).
pub fn parse_extra(s: &str) -> Result<Vec<ExtraTable>, String> {
    let mut out = Vec::new();
    for e in s
        .split([',', '\n'])
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let parts: Vec<&str> = e.split(':').map(str::trim).collect();
        let all = |v: &[&str]| v.iter().all(|p| !p.is_empty());
        match parts.as_slice() {
            [l, t, k] if all(&[*l, *t, *k]) => out.push(ExtraTable {
                label: l.to_string(),
                table: t.to_string(),
                key_attr: k.to_string(),
                index: None,
            }),
            [l, t, k, i] if all(&[*l, *t, *k, *i]) => out.push(ExtraTable {
                label: l.to_string(),
                table: t.to_string(),
                key_attr: k.to_string(),
                index: Some(i.to_string()),
            }),
            _ => {
                return Err(format!(
                    "{KEY_EXTRA_TABLES}: `{e}` is not label:table:keyattr[:gsi]"
                ));
            }
        }
    }
    Ok(out)
}

/// The view's settings, from the profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdaptConfig {
    pub provider_table: String,
    pub rbac_table: String,
    pub install_table: String,
    pub runtime_table: String,
    pub live_prefix: String,
    /// `ADAPT_VALKEY`: a connection alias; `None` = the Valkey view's.
    pub valkey: Option<String>,
    pub extra: Vec<ExtraTable>,
    pub version_index: String,
    pub name_index: String,
    pub install_index: String,
    pub segment_index: String,
}

impl AdaptConfig {
    /// From the profile, or what is missing / wrong (one line each, keys
    /// only, never a value).
    pub fn from_env(env: &CloudEnv) -> Result<AdaptConfig, Vec<String>> {
        let mut problems: Vec<String> = REQUIRED_KEYS
            .iter()
            .filter(|(k, _)| env.get(k).is_none())
            .map(|(k, what)| format!("{k:<22} {what}  (missing)"))
            .collect();
        let extra = match env.get(KEY_EXTRA_TABLES).map(parse_extra) {
            Some(Ok(x)) => x,
            Some(Err(e)) => {
                problems.push(e);
                Vec::new()
            }
            None => Vec::new(),
        };
        if !problems.is_empty() {
            return Err(problems);
        }
        let get = |k: &str| env.get(k).unwrap_or_default().to_string();
        let index = |i: usize| {
            let (k, d) = INDEX_KEYS[i];
            env.get(k).unwrap_or(d).to_string()
        };
        Ok(AdaptConfig {
            provider_table: get(KEY_PROVIDER_TABLE),
            rbac_table: get(KEY_RBAC_TABLE),
            install_table: get(KEY_INSTALL_TABLE),
            runtime_table: get(KEY_RUNTIME_TABLE),
            live_prefix: get(KEY_LIVE_PREFIX),
            valkey: env.get(KEY_VALKEY).map(str::to_string),
            extra,
            version_index: index(0),
            name_index: index(1),
            install_index: index(2),
            segment_index: index(3),
        })
    }

    /// The Valkey key of provider `name`'s live hash.
    pub fn cache_key(&self, name: &str) -> String {
        format!("{}{name}", self.live_prefix)
    }
}

// ---------------------------------------------------------------- queries

/// A `Query` whose key condition is `attr = lit` (on `index`, or the
/// table), newest / largest sort key first unless `forward`, reading
/// only `projection` when it names attributes.
pub fn key_query(
    attr: &str,
    lit: Lit,
    index: Option<&str>,
    forward: bool,
    limit: u32,
    projection: &[&str],
) -> QuerySpec {
    let shown = match &lit {
        Lit::S(s) => format!("\"{s}\""),
        Lit::N(n) => n.clone(),
        Lit::Bool(b) => b.to_string(),
        Lit::Null => "null".into(),
    };
    let cond = Cond::Cmp(
        Operand::Path(vec![Seg::Name(attr.to_string())]),
        Cmp::Eq,
        Operand::Lit(lit),
    );
    let mut ph = Placeholders::new("k", "k");
    let key_condition = filter_expr::render(&cond, &mut ph);
    let (mut names, values) = ph.maps();
    let projection = (!projection.is_empty()).then(|| {
        let mut pp = Placeholders::new("p", "p");
        let p = projection
            .iter()
            .map(|a| pp.name(a))
            .collect::<Vec<_>>()
            .join(", ");
        names.extend(pp.maps().0);
        p
    });
    let mut summary = String::new();
    if let Some(i) = index {
        summary.push_str(&format!("{i}: "));
    }
    summary.push_str(&format!("{attr} = {shown}"));
    QuerySpec {
        key_condition,
        filter: None,
        names,
        values,
        index: index.map(str::to_string),
        forward,
        consistent: false,
        limit,
        key_cond: cond,
        filter_cond: None,
        summary,
        projection,
    }
}

/// Every provider's `$LATEST` record: `version = 2^53-1` on the version
/// index (paginated), without `mappings`.
pub fn latest_query(cfg: &AdaptConfig) -> QuerySpec {
    key_query(
        "version",
        Lit::N(LATEST_VERSION.to_string()),
        Some(&cfg.version_index),
        true,
        LIST_PAGE,
        &LIST_FIELDS,
    )
}

/// Provider `id`'s records by primary key, newest version first (the
/// `$LATEST` record, then the numbered ones).
pub fn versions_query(id: &str) -> QuerySpec {
    key_query("id", Lit::S(id.into()), None, false, VERSIONS_LIMIT, &[])
}

/// The RBAC record of provider `id` (`entityId`).
pub fn rbac_query(id: &str) -> QuerySpec {
    key_query("entityId", Lit::S(id.into()), None, true, 10, &[])
}

/// Provider `id`'s installs on the install index, newest first.
pub fn installs_query(cfg: &AdaptConfig, id: &str, limit: u32) -> QuerySpec {
    key_query(
        "provider_id",
        Lit::S(id.into()),
        Some(&cfg.install_index),
        false,
        limit,
        &[],
    )
}

/// The registry rows of `segment` on the segment index (no mappings).
pub fn segment_query(cfg: &AdaptConfig, segment: &str) -> QuerySpec {
    key_query(
        "segment",
        Lit::S(segment.into()),
        Some(&cfg.segment_index),
        true,
        LIST_PAGE,
        &RUNTIME_FIELDS,
    )
}

/// Provider `id`'s registry rows (`LIVE` / `STAGING`) by primary key.
pub fn runtime_query(id: &str) -> QuerySpec {
    key_query(
        "provider_id",
        Lit::S(id.into()),
        None,
        true,
        10,
        &RUNTIME_FIELDS,
    )
}

/// An `ADAPT_EXTRA_TABLES` table's rows for provider `id`.
pub fn extra_query(x: &ExtraTable, id: &str) -> QuerySpec {
    key_query(
        &x.key_attr,
        Lit::S(id.into()),
        x.index.as_deref(),
        false,
        VERSIONS_LIMIT,
        &[],
    )
}

// ---------------------------------------------------------------- model

/// A number (or numeric string) at `key`.
pub fn num(v: &Value, key: &str) -> Option<i64> {
    match v.get(key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A string at `key` (numbers and booleans as text).
pub fn text(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

fn truthy(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "true" | "yes" | "1"),
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        _ => false,
    }
}

/// Is `item` (plain JSON) a `$LATEST` record?
pub fn is_latest(item: &Value) -> bool {
    match item.get("version") {
        Some(Value::Number(n)) => n.as_u64() == Some(LATEST_VERSION),
        Some(Value::String(s)) => s.trim() == LATEST_VERSION.to_string() || s == "$LATEST",
        _ => false,
    }
}

/// A provider as its `$LATEST` record says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// `latestVersion`: the newest numbered version.
    pub latest: Option<i64>,
    pub change_group: String,
    pub disabled: bool,
    pub updated_at: Option<i64>,
    /// The record (plain JSON).
    pub record: Value,
}

impl Provider {
    /// From a `$LATEST` record (plain JSON); `None` without an `id`.
    pub fn from_plain(v: &Value) -> Option<Provider> {
        let id = text(v, "id")?;
        Some(Provider {
            name: text(v, "name").unwrap_or_else(|| id.clone()),
            id,
            latest: num(v, "latestVersion"),
            change_group: text(v, "changeGroup").unwrap_or_default(),
            disabled: truthy(v, "disabled"),
            updated_at: num(v, "updatedAt"),
            record: v.clone(),
        })
    }
}

/// A runtime-registry row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Runtime {
    pub provider_id: String,
    pub segment: String,
    pub name: String,
    pub install_id: String,
    pub created_at: Option<i64>,
    /// `metadata.version` (else a top-level `version`).
    pub version: Option<i64>,
    pub record: Value,
}

impl Runtime {
    /// From a registry row (plain JSON).
    pub fn from_plain(v: &Value) -> Option<Runtime> {
        Some(Runtime {
            provider_id: text(v, "provider_id")?,
            segment: text(v, "segment").unwrap_or_default(),
            name: text(v, "name").unwrap_or_default(),
            install_id: text(v, "install_id").unwrap_or_default(),
            created_at: num(v, "createdAt"),
            version: v
                .get("metadata")
                .and_then(|m| num(m, "version"))
                .or_else(|| num(v, "version")),
            record: v.clone(),
        })
    }
}

/// An install-history row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    pub id: String,
    pub provider_id: String,
    pub version: Option<i64>,
    /// `IN_PROGRESS` / `COMPLETED` / `FAILED` / `PENDING` / `ROLLED_BACK`.
    pub status: String,
    pub error: Option<String>,
    pub created_at: Option<i64>,
    pub record: Value,
}

impl Install {
    /// From an install row (plain JSON).
    pub fn from_plain(v: &Value) -> Install {
        Install {
            id: text(v, "id")
                .or_else(|| text(v, "install_id"))
                .unwrap_or_default(),
            provider_id: text(v, "provider_id").unwrap_or_default(),
            version: num(v, "version"),
            status: text(v, "status").unwrap_or_else(|| "?".into()),
            error: text(v, "errorMessage").filter(|e| !e.is_empty()),
            created_at: num(v, "createdAt"),
            record: v.clone(),
        }
    }
}

/// The Valkey hash of a provider.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cache {
    pub key: String,
    /// `(field, value)` as the server answered.
    pub fields: Vec<(String, String)>,
}

impl Cache {
    /// The hash's `metadata` field's `version`.
    pub fn metadata_version(&self) -> Option<i64> {
        self.fields
            .iter()
            .find(|(f, _)| f == "metadata")
            .and_then(|(_, v)| metadata_version(v))
    }
}

/// `version` in a hash's `metadata` JSON.
pub fn metadata_version(metadata: &str) -> Option<i64> {
    let v: Value = serde_json::from_str(metadata).ok()?;
    num(&v, "version")
}

/// A store's answer for one section: not asked yet / in flight, failed
/// (the AWS / RESP error), not applicable (why), or in.
#[derive(Clone, Debug, PartialEq)]
pub enum Loaded<T> {
    Pending,
    Failed(String),
    Skip(String),
    Ready(T),
}

impl<T> Loaded<T> {
    /// The value, when in.
    pub fn ready(&self) -> Option<&T> {
        match self {
            Loaded::Ready(t) => Some(t),
            _ => None,
        }
    }

    /// In flight.
    pub fn pending(&self) -> bool {
        matches!(self, Loaded::Pending)
    }
}

/// One row of the provider list: the `$LATEST` record and / or the live
/// hash, matched by name.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub provider: Option<Provider>,
    /// The hash's key, when `SCAN` found one.
    pub cache_key: Option<String>,
}

impl Row {
    /// The provider id (none for a Valkey-only row).
    pub fn id(&self) -> Option<&str> {
        self.provider.as_ref().map(|p| p.id.as_str())
    }
}

/// The provider list: every `$LATEST` record and every `<prefix>*` key,
/// matched by name (exactly, else ignoring case), sorted by name. A
/// Valkey-only provider has no record; a Dynamo-only one no cache key.
pub fn join(providers: &[Provider], keys: &[String], prefix: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = providers
        .iter()
        .map(|p| Row {
            name: p.name.clone(),
            provider: Some(p.clone()),
            cache_key: None,
        })
        .collect();
    let exact: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.name.clone(), i))
        .collect();
    let lower: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.name.to_ascii_lowercase(), i))
        .collect();
    let mut extra = Vec::new();
    for k in keys {
        let Some(name) = k.strip_prefix(prefix) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let at = exact
            .get(name)
            .copied()
            .or_else(|| lower.get(&name.to_ascii_lowercase()).copied());
        match at {
            Some(i) if rows[i].cache_key.is_none() => rows[i].cache_key = Some(k.clone()),
            Some(_) => {}
            None => extra.push(Row {
                name: name.to_string(),
                provider: None,
                cache_key: Some(k.clone()),
            }),
        }
    }
    rows.extend(extra);
    rows.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id().cmp(&b.id()))
    });
    rows
}

/// The list's cache column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheCol {
    /// Not known yet (the keys or the metadata are in flight).
    Unknown,
    Missing,
    Ok,
    Stale,
    /// The hash has no readable `metadata.version`, or the read failed.
    NoMeta,
}

impl CacheCol {
    /// The cell.
    pub fn label(self) -> &'static str {
        match self {
            CacheCol::Unknown => "...",
            CacheCol::Missing => "missing",
            CacheCol::Ok => "ok",
            CacheCol::Stale => "stale",
            CacheCol::NoMeta => "?",
        }
    }
}

/// The cache column from what is known: no key -> `missing`; the
/// metadata version against LIVE's -> `ok` / `stale` (`ok` with no LIVE
/// to compare with).
pub fn cache_col(
    has_key: Option<bool>,
    meta: Option<&Loaded<Option<i64>>>,
    live: Option<i64>,
) -> CacheCol {
    match has_key {
        None => CacheCol::Unknown,
        Some(false) => CacheCol::Missing,
        Some(true) => match meta {
            None | Some(Loaded::Pending) => CacheCol::Unknown,
            Some(Loaded::Ready(Some(v))) => match live {
                Some(l) if l != *v => CacheCol::Stale,
                _ => CacheCol::Ok,
            },
            Some(_) => CacheCol::NoMeta,
        },
    }
}

// ---------------------------------------------------------------- time

/// Milliseconds since the epoch, now.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `ms` before `now` as `30s` / `5m` / `2h` / `3d` (`in 5m` ahead).
pub fn age(ms: i64, now: i64) -> String {
    let d = (now - ms) / 1000;
    let (ahead, s) = (d < 0, d.unsigned_abs());
    let t = match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 48 * 3600 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    };
    if ahead { format!("in {t}") } else { t }
}

/// [`age`] with `ago`: `2h ago`.
pub fn ago(ms: i64, now: i64) -> String {
    let a = age(ms, now);
    if a.starts_with("in ") {
        a
    } else {
        format!("{a} ago")
    }
}

/// Epoch ms as `2026-10-09 12:34:56Z` (UTC).
pub fn stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = crate::auth::sigv4::civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// `stamp (2h ago)`, or `-`.
pub fn when(ms: Option<i64>, now: i64) -> String {
    match ms {
        Some(ms) => format!("{} ({})", stamp(ms), ago(ms, now)),
        None => "-".into(),
    }
}

// ---------------------------------------------------------------- health

/// How a health check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    /// A store it needs is not in, or failed.
    Unknown,
}

impl Level {
    /// The line's tag.
    pub fn tag(self) -> &'static str {
        match self {
            Level::Ok => "[ok]  ",
            Level::Warn => "[warn]",
            Level::Unknown => "[?]   ",
        }
    }
}

/// One derived flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub level: Level,
    pub text: String,
}

fn flag(level: Level, text: impl Into<String>) -> Flag {
    Flag {
        level,
        text: text.into(),
    }
}

/// What the health flags look at, as far as it is in.
pub struct Facts<'a> {
    pub provider: Option<&'a Provider>,
    pub runtime: &'a Loaded<Vec<Runtime>>,
    pub installs: &'a Loaded<Vec<Install>>,
    pub cache: &'a Loaded<Option<Cache>>,
    pub rbac: &'a Loaded<Option<Value>>,
}

fn why<T>(l: &Loaded<T>, store: &str) -> String {
    match l {
        Loaded::Pending => format!("{store}: loading"),
        Loaded::Failed(e) => format!("{store} failed: {e}"),
        Loaded::Skip(s) => format!("{store}: {s}"),
        Loaded::Ready(_) => String::new(),
    }
}

/// The derived flags, in a fixed order: `$LATEST` newer than LIVE; LIVE
/// != the last COMPLETED install; cache missing while LIVE exists; cache
/// `metadata.version` != LIVE; RBAC record missing; a disabled provider
/// with a LIVE runtime. A check whose store is not in says so (`?`).
pub fn health(f: &Facts) -> Vec<Flag> {
    let mut out = Vec::new();
    let live = f
        .runtime
        .ready()
        .map(|r| r.iter().find(|x| x.segment == "LIVE"));
    let v = |n: Option<i64>| n.map_or("?".into(), |n| format!("v{n}"));
    // 1. $LATEST newer than LIVE.
    out.push(match (f.provider, &live) {
        (None, _) => flag(Level::Unknown, "LATEST vs LIVE: no provider-store record"),
        (_, None) => flag(
            Level::Unknown,
            format!("LATEST vs LIVE: {}", why(f.runtime, "runtime")),
        ),
        (Some(_), Some(None)) => flag(Level::Warn, "no LIVE runtime row (never installed?)"),
        (Some(p), Some(Some(l))) => match (p.latest, l.version) {
            (Some(a), Some(b)) if a > b => flag(
                Level::Warn,
                format!("LATEST v{a} is newer than LIVE v{b} (not installed yet)"),
            ),
            (Some(a), Some(b)) => flag(Level::Ok, format!("LIVE v{b} is the latest (v{a})")),
            _ => flag(Level::Unknown, "LATEST vs LIVE: a version is missing"),
        },
    });
    // 2. LIVE vs the last COMPLETED install.
    out.push(match (&live, f.installs.ready()) {
        (None, _) => flag(
            Level::Unknown,
            format!("LIVE vs installs: {}", why(f.runtime, "runtime")),
        ),
        (_, None) => flag(
            Level::Unknown,
            format!("LIVE vs installs: {}", why(f.installs, "installs")),
        ),
        (Some(None), Some(_)) => flag(Level::Unknown, "LIVE vs installs: no LIVE row"),
        (Some(Some(l)), Some(i)) => match i.iter().find(|x| x.status == "COMPLETED") {
            None => flag(
                Level::Warn,
                format!("no COMPLETED install, LIVE is {}", v(l.version)),
            ),
            Some(c) if c.version != l.version => flag(
                Level::Warn,
                format!(
                    "LIVE {} != the last COMPLETED install {} ({})",
                    v(l.version),
                    v(c.version),
                    c.id
                ),
            ),
            Some(c) => flag(
                Level::Ok,
                format!(
                    "LIVE {} = the last COMPLETED install ({})",
                    v(l.version),
                    c.id
                ),
            ),
        },
    });
    // 3. / 4. The cache against LIVE.
    match (&live, f.cache) {
        (Some(Some(_)), Loaded::Ready(None)) => {
            out.push(flag(Level::Warn, "cache missing while LIVE exists"));
            out.push(flag(Level::Unknown, "cache metadata.version: no hash"));
        }
        (Some(Some(l)), Loaded::Ready(Some(c))) => {
            out.push(flag(Level::Ok, format!("cache present ({})", c.key)));
            out.push(match (c.metadata_version(), l.version) {
                (Some(a), Some(b)) if a != b => flag(
                    Level::Warn,
                    format!("cache metadata.version v{a} != LIVE v{b} (stale)"),
                ),
                (Some(a), Some(_)) => {
                    flag(Level::Ok, format!("cache metadata.version v{a} = LIVE"))
                }
                (None, _) => flag(Level::Unknown, "cache has no readable metadata.version"),
                (_, None) => flag(Level::Unknown, "LIVE has no version"),
            });
        }
        (Some(None), Loaded::Ready(c)) => {
            let what = if c.is_some() { "present" } else { "missing" };
            out.push(flag(Level::Ok, format!("cache {what}, no LIVE runtime")));
            out.push(flag(
                Level::Unknown,
                "cache metadata.version: no LIVE to compare",
            ));
        }
        (_, c) => {
            let w = if c.ready().is_some() {
                why(f.runtime, "runtime")
            } else {
                why(c, "cache")
            };
            out.push(flag(Level::Unknown, format!("cache vs LIVE: {w}")));
            out.push(flag(Level::Unknown, format!("cache metadata.version: {w}")));
        }
    }
    // 5. RBAC.
    out.push(match f.rbac {
        Loaded::Ready(Some(_)) => flag(Level::Ok, "RBAC record present"),
        Loaded::Ready(None) => flag(Level::Warn, "RBAC record missing"),
        l => flag(Level::Unknown, format!("RBAC: {}", why(l, "rbac"))),
    });
    // 6. Disabled with a LIVE runtime.
    out.push(match (f.provider, &live) {
        (Some(p), Some(Some(_))) if p.disabled => flag(
            Level::Warn,
            "the provider is disabled but has a LIVE runtime",
        ),
        (Some(p), Some(_)) if p.disabled => flag(Level::Ok, "disabled, and no LIVE runtime"),
        (Some(_), Some(_)) => flag(Level::Ok, "enabled"),
        (None, _) => flag(Level::Unknown, "disabled?: no provider-store record"),
        (_, None) => flag(
            Level::Unknown,
            format!("disabled vs LIVE: {}", why(f.runtime, "runtime")),
        ),
    });
    out
}

/// How many flags warn.
pub fn warnings(flags: &[Flag]) -> usize {
    flags.iter().filter(|f| f.level == Level::Warn).count()
}

// ---------------------------------------------------------------- text

/// The mapping keys in display order: the known ones first, then the
/// rest sorted.
pub fn mapping_keys(m: &Map<String, Value>) -> Vec<String> {
    const KNOWN: [&str; 6] = [
        "schema",
        "datasource",
        "req.j2",
        "res.j2",
        "README",
        "endpoints",
    ];
    let mut out: Vec<String> = KNOWN
        .iter()
        .filter(|k| m.contains_key(**k))
        .map(|k| k.to_string())
        .collect();
    let mut rest: Vec<String> = m
        .keys()
        .filter(|k| !KNOWN.contains(&k.as_str()))
        .cloned()
        .collect();
    rest.sort();
    out.extend(rest);
    out
}

/// A mapping's text: a string as stored, anything else as pretty JSON.
pub fn mapping_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// A record's `mappings` as one text (`== key ==` then the value, keys
/// in [`mapping_keys`] order): what the version diff compares.
pub fn mappings_doc(record: &Value) -> String {
    let Some(m) = record.get("mappings").and_then(Value::as_object) else {
        return String::new();
    };
    let mut out = String::new();
    for k in mapping_keys(m) {
        out.push_str(&format!("== {k} ==\n"));
        let t = mapping_text(&m[&k]);
        out.push_str(&t);
        if !t.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// A unified diff (3 lines of context) of `old` against `new`.
pub fn unified(old: &str, new: &str, old_label: &str, new_label: &str) -> String {
    let d = similar::TextDiff::from_lines(old, new);
    let body = d
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string();
    if body.trim().is_empty() {
        format!("--- {old_label}\n+++ {new_label}\n(the mappings are the same)\n")
    } else {
        body
    }
}

/// The combined provider JSON the export writes: `{provider, rbac,
/// versions, installs, runtime, cache, health}` (the cache as field
/// sizes and its metadata, never the values).
pub fn combined(name: &str, f: &Facts, versions: &Loaded<Vec<Value>>) -> Value {
    let flags = health(f);
    let (provider, rbac, installs, runtime, cache) =
        (f.provider, f.rbac, f.installs, f.runtime, f.cache);
    fn state<T>(l: &Loaded<T>, f: impl Fn(&T) -> Value) -> Value {
        match l {
            Loaded::Ready(t) => f(t),
            Loaded::Pending => json!({"pending": true}),
            Loaded::Failed(e) => json!({"error": e}),
            Loaded::Skip(s) => json!({"skipped": s}),
        }
    }
    json!({
        "name": name,
        "provider": provider.map_or(Value::Null, |p| p.record.clone()),
        "rbac": state(rbac, |r| r.clone().unwrap_or(Value::Null)),
        "versions": state(versions, |v| Value::Array(v.clone())),
        "installs": state(installs, |i| Value::Array(i.iter().map(|x| x.record.clone()).collect())),
        "runtime": state(runtime, |r| Value::Array(r.iter().map(|x| x.record.clone()).collect())),
        "cache": state(cache, |c| match c {
            None => Value::Null,
            Some(c) => {
                let sizes: BTreeMap<&str, usize> =
                    c.fields.iter().map(|(f, v)| (f.as_str(), v.len())).collect();
                let meta = c
                    .fields
                    .iter()
                    .find(|(f, _)| f == "metadata")
                    .and_then(|(_, v)| serde_json::from_str::<Value>(v).ok())
                    .unwrap_or(Value::Null);
                json!({"key": c.key, "field_sizes": sizes, "metadata": meta})
            }
        }),
        "health": flags.iter().map(|f| json!({
            "level": match f.level { Level::Ok => "ok", Level::Warn => "warn", Level::Unknown => "unknown" },
            "text": f.text,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests;
