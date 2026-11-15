//! Adapt: one provider of the template gateway, joined from its Valkey
//! hash. `A` on a key `<ns>:<env>:<ProviderName>` reads the hash; its
//! `metadata.provider_id` is the join key into five DynamoDB stores
//! found by name suffix ([`discover`]): the provider store (`$LATEST` =
//! the editable record, numbered versions = immutable snapshots), the
//! RBAC store, the install history, the runtime registry (`LIVE` /
//! `STAGING`) and the user store. Every read is a `Query` or a `GetItem`
//! by key - never a `Scan`. The model, the discovery, the requests, the
//! health flags and the masking of the user records live here; the view
//! is `views/adapt.rs`.
//!
//! The stores are independent: a provider-store row is no proof the
//! runtime or the cache is current, so each is shown on its own and
//! [`health`] only compares what was read. A user record's `apiKey` and
//! its raw session `jwt` are secrets: [`mask_user`] is the only way a
//! user record reaches the screen or an export.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::{Map, Value, json};

use crate::auth::CloudEnv;
use crate::dynamo::QuerySpec;
use crate::filter_expr::{self, Cmp, Cond, Lit, Operand, Placeholders, Seg};

/// The `version` of a provider's `$LATEST` record (2^53 - 1): the
/// editable record, not an installed version.
pub const LATEST_VERSION: u64 = 9_007_199_254_740_991;

/// The default name of the install store's GSI by provider id.
pub const INSTALL_INDEX: &str = "provider-id-index";
/// Its override key.
pub const KEY_INSTALL_INDEX: &str = "ADAPT_INDEX_INSTALL";

/// Versions / installs read for the provider (newest first).
pub const VERSIONS_LIMIT: u32 = 100;
pub const INSTALLS_LIMIT: u32 = 50;

/// The registry segments.
pub const SEGMENTS: [&str; 2] = ["LIVE", "STAGING"];

/// What a masked secret reads as.
pub const MASKED: &str = "******** (hidden)";

/// The five stores, each found by its table-name suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Provider,
    Rbac,
    Install,
    Runtime,
    User,
}

impl Role {
    /// Every role, in display order.
    pub const ALL: [Role; 5] = [
        Role::Provider,
        Role::Rbac,
        Role::Install,
        Role::Runtime,
        Role::User,
    ];

    /// The table-name suffix [`discover`] looks for.
    pub fn suffix(self) -> &'static str {
        match self {
            Role::Provider => "-adapt-provider-store",
            Role::Rbac => "-adapt-rbac-store",
            Role::Install => "-adapt-provider-install-store",
            Role::Runtime => "-adapt-runtime-registry",
            Role::User => "-adapt-user-store",
        }
    }

    /// The optional profile key that names the table instead.
    pub fn key(self) -> &'static str {
        match self {
            Role::Provider => "ADAPT_PROVIDER_TABLE",
            Role::Rbac => "ADAPT_RBAC_TABLE",
            Role::Install => "ADAPT_INSTALL_TABLE",
            Role::Runtime => "ADAPT_RUNTIME_TABLE",
            Role::User => "ADAPT_USER_TABLE",
        }
    }

    /// The store in words.
    pub fn label(self) -> &'static str {
        match self {
            Role::Provider => "provider store",
            Role::Rbac => "RBAC store",
            Role::Install => "install store",
            Role::Runtime => "runtime registry",
            Role::User => "user store",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Every profile key the view reads (in `auth::PROFILE_KEYS`, so an edit
/// starts the views over). None is seeded: they are overrides.
pub const PROFILE_KEYS: [&str; 6] = [
    "ADAPT_PROVIDER_TABLE",
    "ADAPT_RBAC_TABLE",
    "ADAPT_INSTALL_TABLE",
    "ADAPT_RUNTIME_TABLE",
    "ADAPT_USER_TABLE",
    KEY_INSTALL_INDEX,
];

/// The profile's overrides: a table per role when set, the install index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdaptConfig {
    pub overrides: [Option<String>; 5],
    pub install_index: String,
}

impl Default for AdaptConfig {
    fn default() -> Self {
        Self {
            overrides: Default::default(),
            install_index: INSTALL_INDEX.into(),
        }
    }
}

impl AdaptConfig {
    /// From the profile (every key optional).
    pub fn from_env(env: &CloudEnv) -> AdaptConfig {
        let mut c = AdaptConfig::default();
        for r in Role::ALL {
            c.overrides[r.index()] = env.get(r.key()).map(str::to_string);
        }
        if let Some(i) = env.get(KEY_INSTALL_INDEX) {
            c.install_index = i.to_string();
        }
        c
    }

    /// Does some role still need the table list?
    pub fn needs_list(&self) -> bool {
        self.overrides.iter().any(Option::is_none)
    }
}

// ---------------------------------------------------------------- discovery

/// The table of each role (or why there is none) and, when a choice was
/// made between deployments, the line that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tables {
    pub table: [Result<String, String>; 5],
    pub note: Option<String>,
}

impl Tables {
    /// Role `r`'s table, or why not.
    pub fn of(&self, r: Role) -> &Result<String, String> {
        &self.table[r.index()]
    }

    /// Every role failed for the same reason (the list could not be read).
    pub fn failed(why: &str, cfg: &AdaptConfig) -> Tables {
        Tables {
            table: std::array::from_fn(|i| match &cfg.overrides[i] {
                Some(t) => Ok(t.clone()),
                None => Err(format!(
                    "the table list failed: {why} (or set {})",
                    Role::ALL[i].key()
                )),
            }),
            note: None,
        }
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

/// Does `prefix` name the environment `env` (a `-` / `_` / `.` word)?
fn names_env(prefix: &str, env: &str) -> bool {
    !env.is_empty()
        && prefix
            .split(['-', '_', '.'])
            .any(|w| w.eq_ignore_ascii_case(env))
}

/// Each role's table out of `names` (the table list), by suffix. A role
/// the profile names (`ADAPT_<ROLE>_TABLE`) takes that table as is. Of
/// several matches, the deployment wins: every match's prefix (the name
/// minus the suffix) is a candidate deployment, the one that covers the
/// most roles is chosen (ties: the one naming `env` - the key's
/// environment - then the alphabetically first), and each role takes
/// its match sharing the longest common prefix with it. A role without
/// a match reads `no table ending <suffix>`.
pub fn discover(names: &[String], cfg: &AdaptConfig, env: &str) -> Tables {
    let matches: Vec<Vec<&str>> = Role::ALL
        .iter()
        .map(|r| {
            names
                .iter()
                .map(String::as_str)
                .filter(|n| n.len() > r.suffix().len() && n.ends_with(r.suffix()))
                .collect()
        })
        .collect();
    // Candidate deployments: every prefix, with the roles it covers.
    let mut cover: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for (i, r) in Role::ALL.iter().enumerate() {
        if cfg.overrides[i].is_some() {
            continue;
        }
        for n in &matches[i] {
            let p = &n[..n.len() - r.suffix().len()];
            cover.entry(p).or_default().insert(i);
        }
    }
    let several = Role::ALL
        .iter()
        .enumerate()
        .any(|(i, _)| cfg.overrides[i].is_none() && matches[i].len() > 1);
    let chosen: Option<&str> = cover
        .iter()
        .max_by(|(pa, ca), (pb, cb)| {
            ca.len()
                .cmp(&cb.len())
                .then_with(|| names_env(pa, env).cmp(&names_env(pb, env)))
                // Alphabetically first wins a tie: reverse for `max_by`.
                .then_with(|| pb.cmp(pa))
        })
        .map(|(p, _)| *p);
    let table = std::array::from_fn(|i| {
        let r = Role::ALL[i];
        if let Some(t) = &cfg.overrides[i] {
            return Ok(t.clone());
        }
        let m = &matches[i];
        match (m.len(), chosen) {
            (0, _) => Err(format!("no table ending {}", r.suffix())),
            (1, _) | (_, None) => Ok(m[0].to_string()),
            (_, Some(c)) => {
                let best = m
                    .iter()
                    .max_by(|a, b| {
                        let pa = &a[..a.len() - r.suffix().len()];
                        let pb = &b[..b.len() - r.suffix().len()];
                        common_prefix(pa, c)
                            .cmp(&common_prefix(pb, c))
                            .then_with(|| b.cmp(a))
                    })
                    .copied()
                    .unwrap_or(m[0]);
                Ok(best.to_string())
            }
        }
    });
    let note = match (several, chosen) {
        (true, Some(c)) => {
            let others: Vec<&str> = cover.keys().copied().filter(|p| *p != c).collect();
            Some(format!(
                "Adapt: {} deployments match; using {c}-adapt-* ({} of 5 roles; also: {})",
                cover.len(),
                cover[c].len(),
                others.join(", ")
            ))
        }
        _ => None,
    };
    Tables { table, note }
}

// ---------------------------------------------------------------- the hash

/// A Valkey key `<ns>:<env>:<ProviderName>` as `(name, env)`: the last
/// segment and the one before it (empty when there is none).
pub fn key_parts(key: &str) -> (String, String) {
    let parts: Vec<&str> = key.split(':').collect();
    let name = parts.last().copied().unwrap_or(key).to_string();
    let env = if parts.len() >= 3 {
        parts[parts.len() - 2].to_string()
    } else {
        String::new()
    };
    (if name.is_empty() { key.into() } else { name }, env)
}

/// The provider's Valkey hash, as the server answered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hash {
    pub key: String,
    pub fields: Vec<(String, String)>,
}

impl Hash {
    /// A field's value.
    pub fn field(&self, f: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == f)
            .map(|(_, v)| v.as_str())
    }

    /// `metadata` parsed.
    pub fn metadata(&self) -> Option<Value> {
        serde_json::from_str(self.field("metadata")?).ok()
    }

    /// `metadata.provider_id`: what makes this an Adapt provider hash.
    pub fn provider_id(&self) -> Option<String> {
        text(&self.metadata()?, "provider_id").filter(|s| !s.is_empty())
    }

    /// `metadata.version`.
    pub fn metadata_version(&self) -> Option<i64> {
        num(&self.metadata()?, "version")
    }
}

// ---------------------------------------------------------------- requests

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

/// The runtime-registry attributes read (its `mappings` can be large).
pub const RUNTIME_FIELDS: [&str; 7] = [
    "provider_id",
    "segment",
    "name",
    "install_id",
    "createdAt",
    "metadata",
    "version",
];

/// Provider `pid`'s records by primary key, newest version first (the
/// `$LATEST` record, then the numbered ones).
pub fn versions_query(pid: &str) -> QuerySpec {
    key_query("id", Lit::S(pid.into()), None, false, VERSIONS_LIMIT, &[])
}

/// Provider `pid`'s registry rows (`LIVE` / `STAGING`) by primary key.
pub fn runtime_query(pid: &str) -> QuerySpec {
    key_query(
        "provider_id",
        Lit::S(pid.into()),
        None,
        true,
        10,
        &RUNTIME_FIELDS,
    )
}

/// Provider `pid`'s installs on the install index, newest first.
pub fn installs_query(cfg: &AdaptConfig, pid: &str) -> QuerySpec {
    key_query(
        "provider_id",
        Lit::S(pid.into()),
        Some(&cfg.install_index),
        false,
        INSTALLS_LIMIT,
        &[],
    )
}

/// A `GetItem` key: `{attr: {"S": value}}`.
pub fn string_key(attr: &str, value: &str) -> Value {
    json!({ attr: {"S": value} })
}

/// The RBAC record's key (`entityId` = the provider id).
pub fn rbac_key(pid: &str) -> Value {
    string_key("entityId", pid)
}

/// An install record's key.
pub fn install_key(id: &str) -> Value {
    string_key("install_id", id)
}

/// A user record's key.
pub fn user_key(id: &str) -> Value {
    string_key("userId", id)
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

/// A truthy flag at `key` (`true`, `"true"`, `1`).
pub fn truthy(v: &Value, key: &str) -> bool {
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

/// A version's label: `LATEST` or `v3`.
pub fn version_label(item: &Value) -> String {
    if is_latest(item) {
        "LATEST".into()
    } else {
        num(item, "version").map_or("v?".into(), |n| format!("v{n}"))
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

/// An install record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    pub id: String,
    pub provider_id: String,
    /// `metadata.version` (else a top-level `version`).
    pub version: Option<i64>,
    /// `IN_PROGRESS` / `COMPLETED` / `FAILED` / `PENDING` / ...
    pub status: String,
    pub error: Option<String>,
    pub installed_by: Option<String>,
    pub created_at: Option<i64>,
    pub record: Value,
}

impl Install {
    /// From an install record (plain JSON).
    pub fn from_plain(v: &Value) -> Install {
        Install {
            id: text(v, "install_id")
                .or_else(|| text(v, "id"))
                .unwrap_or_default(),
            provider_id: text(v, "provider_id")
                .or_else(|| v.get("metadata").and_then(|m| text(m, "provider_id")))
                .unwrap_or_default(),
            version: v
                .get("metadata")
                .and_then(|m| num(m, "version"))
                .or_else(|| num(v, "version")),
            status: text(v, "status").unwrap_or_else(|| "?".into()),
            error: text(v, "errorMessage").filter(|e| !e.is_empty()),
            installed_by: text(v, "installedBy").filter(|s| !s.is_empty()),
            created_at: num(v, "createdAt"),
            record: v.clone(),
        }
    }
}

/// One RBAC role: its name, user ids and directory groups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleUsers {
    pub role: String,
    pub users: Vec<String>,
    pub groups: Vec<String>,
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| match x {
                Value::String(s) => Some(s.clone()),
                Value::Null => None,
                other => Some(other.to_string()),
            })
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// The roles of an RBAC record (`rbac: [{role, users, activeDirectoryGroups}]`).
pub fn roles(rbac: &Value) -> Vec<RoleUsers> {
    rbac.get("rbac")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| RoleUsers {
                    role: text(r, "role").unwrap_or_else(|| "?".into()),
                    users: strings(r.get("users")),
                    groups: strings(r.get("activeDirectoryGroups")),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `installNotificationList`'s ids: each entry split on `,` (an entry
/// may be `a, b`), trimmed.
pub fn notify_ids(record: &Value) -> Vec<String> {
    strings(record.get("installNotificationList"))
        .iter()
        .flat_map(|e| e.split(',').map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty())
        .collect()
}

/// A store's answer: not in yet, failed (the AWS / RESP error), not
/// applicable (why), or in.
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

    /// Why it is not in (empty when it is).
    pub fn why(&self, store: &str) -> String {
        match self {
            Loaded::Pending => format!("{store}: loading"),
            Loaded::Failed(e) => format!("{store} failed: {e}"),
            Loaded::Skip(s) => format!("{store}: {s}"),
            Loaded::Ready(_) => String::new(),
        }
    }
}

/// Where a user id was met (People's tags).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub created: bool,
    pub updated: bool,
    pub disabled: bool,
    pub installed: usize,
    pub roles: BTreeSet<String>,
    pub notify: bool,
}

impl Tags {
    /// `created  updated  installed x3  ADMIN  notify`.
    pub fn label(&self) -> String {
        let mut t = Vec::new();
        if self.created {
            t.push("created".to_string());
        }
        if self.updated {
            t.push("updated".into());
        }
        if self.disabled {
            t.push("disabled".into());
        }
        match self.installed {
            0 => {}
            1 => t.push("installed".into()),
            n => t.push(format!("installed x{n}")),
        }
        t.extend(self.roles.iter().cloned());
        if self.notify {
            t.push("notify".into());
        }
        t.join(" ")
    }
}

/// Every user id met in what was read, with where: the `$LATEST`
/// record's `createdBy` / `updatedBy` / `disabledBy` /
/// `installNotificationList`, each install's `installedBy`, the RBAC
/// roles' users. In first-met order.
pub fn people(
    latest: Option<&Value>,
    installs: &[&Install],
    rbac: Option<&Value>,
) -> Vec<(String, Tags)> {
    let mut out: Vec<(String, Tags)> = Vec::new();
    let mut at = |id: &str, f: &mut dyn FnMut(&mut Tags)| {
        let id = id.trim();
        if id.is_empty() {
            return;
        }
        let i = match out.iter().position(|(x, _)| x == id) {
            Some(i) => i,
            None => {
                out.push((id.to_string(), Tags::default()));
                out.len() - 1
            }
        };
        f(&mut out[i].1);
    };
    if let Some(l) = latest {
        if let Some(u) = text(l, "createdBy") {
            at(&u, &mut |t| t.created = true);
        }
        if let Some(u) = text(l, "updatedBy") {
            at(&u, &mut |t| t.updated = true);
        }
        if let Some(u) = text(l, "disabledBy") {
            at(&u, &mut |t| t.disabled = true);
        }
    }
    for i in installs {
        if let Some(u) = &i.installed_by {
            at(u, &mut |t| t.installed += 1);
        }
    }
    if let Some(r) = rbac {
        for role in roles(r) {
            for u in &role.users {
                at(u, &mut |t| {
                    t.roles.insert(role.role.clone());
                });
            }
        }
    }
    if let Some(l) = latest {
        for u in notify_ids(l) {
            at(&u, &mut |t| t.notify = true);
        }
    }
    out
}

// ---------------------------------------------------------------- users

/// The claims of a session token: a JWT string's payload decoded
/// (base64url, no signature check), or the object as stored.
pub fn jwt_claims(jwt: &Value) -> Option<Value> {
    match jwt {
        Value::Object(_) => Some(jwt.clone()),
        Value::String(s) => {
            let payload = s.split('.').nth(1)?;
            let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload.trim_end_matches('='))
                .ok()?;
            serde_json::from_slice(&bytes).ok()
        }
        _ => None,
    }
}

/// An epoch value as milliseconds: seconds (JWT `exp`, < 1e11) scaled.
pub fn epoch_ms(n: i64) -> i64 {
    if n.abs() < 100_000_000_000 {
        n * 1000
    } else {
        n
    }
}

/// The claims shown for a session: `name email department employeeid
/// exp expired groups_count groups` - the token itself never.
pub fn shown_claims(claims: &Value, now: i64) -> Value {
    let name = [text(claims, "given_name"), text(claims, "family_name")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = Map::new();
    out.insert(
        "name".into(),
        if name.is_empty() {
            text(claims, "name").map_or(Value::Null, Value::String)
        } else {
            Value::String(name)
        },
    );
    for k in ["email", "department", "employeeid"] {
        out.insert(k.into(), text(claims, k).map_or(Value::Null, Value::String));
    }
    if let Some(exp) = num(claims, "exp").map(epoch_ms) {
        out.insert("exp".into(), Value::String(stamp(exp)));
        out.insert("expired".into(), Value::Bool(exp < now));
    }
    let groups = strings(claims.get("groups"));
    out.insert("groups_count".into(), json!(groups.len()));
    out.insert("groups".into(), json!(groups));
    Value::Object(out)
}

fn secret_key(k: &str) -> bool {
    let l = k.to_ascii_lowercase();
    l == "apikey"
        || l.contains("token")
        || l.contains("secret")
        || l.contains("password")
        || l == "jwt"
}

fn mask_value(v: &Value, now: i64) -> Value {
    match v {
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, x) in o {
                let shown = if k.eq_ignore_ascii_case("jwt") {
                    match jwt_claims(x) {
                        Some(c) => shown_claims(&c, now),
                        None => Value::String(MASKED.into()),
                    }
                } else if secret_key(k) {
                    Value::String(MASKED.into())
                } else {
                    mask_value(x, now)
                };
                let key = if k.eq_ignore_ascii_case("jwt") {
                    "jwt_claims".to_string()
                } else {
                    k.clone()
                };
                out.insert(key, shown);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| mask_value(x, now)).collect()),
        other => other.clone(),
    }
}

/// A user record fit to show or export: `apiKey` (and anything named
/// like a token / secret / password) masked, the session's `jwt`
/// replaced by its shown claims ([`shown_claims`]) under `jwt_claims`.
pub fn mask_user(v: &Value, now: i64) -> Value {
    mask_value(v, now)
}

/// A user as the view shows them (from the masked record).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub email: String,
    pub department: String,
    pub api_key_expires: Option<i64>,
    pub session_expires: Option<i64>,
    pub jwt_exp: Option<i64>,
    pub groups: Vec<String>,
    /// The masked record.
    pub masked: Value,
}

impl Person {
    /// From a raw user record (masked here first).
    pub fn from_record(id: &str, v: &Value, now: i64) -> Person {
        let masked = mask_user(v, now);
        let session = v.get("session");
        let claims = session
            .and_then(|s| s.get("jwt"))
            .and_then(jwt_claims)
            .unwrap_or(Value::Null);
        let name = [text(&claims, "given_name"), text(&claims, "family_name")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        Person {
            id: id.to_string(),
            name: if name.is_empty() {
                text(&claims, "name").unwrap_or_default()
            } else {
                name
            },
            email: text(&claims, "email").unwrap_or_default(),
            department: text(&claims, "department").unwrap_or_default(),
            api_key_expires: num(v, "apiKeyExpiresAt").map(epoch_ms),
            session_expires: session.and_then(|s| num(s, "expiresAt")).map(epoch_ms),
            jwt_exp: num(&claims, "exp").map(epoch_ms),
            groups: strings(claims.get("groups")),
            masked,
        }
    }

    /// What has expired by `now`: `api key` / `session` (dates only).
    pub fn expired(&self, now: i64) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.api_key_expires.is_some_and(|t| t < now) {
            out.push("api key");
        }
        if self
            .session_expires
            .or(self.jwt_exp)
            .is_some_and(|t| t < now)
        {
            out.push("session");
        }
        out
    }

    /// `a000001  Given Family  dept  email`.
    pub fn line(&self) -> String {
        let mut parts = vec![self.id.clone()];
        for p in [&self.name, &self.department, &self.email] {
            if !p.is_empty() {
                parts.push(p.clone());
            }
        }
        parts.join("  ")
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

    /// The export's word.
    pub fn word(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Unknown => "unknown",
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
    /// The `$LATEST` record (from the provider store).
    pub latest: &'a Loaded<Option<Value>>,
    pub runtime: &'a Loaded<Vec<Runtime>>,
    /// Install records by id: the page, plus each the registry names
    /// (`None` = GetItem found none; absent = not asked / in flight).
    pub install: &'a dyn Fn(&str) -> Loaded<Option<Install>>,
    pub installs: &'a Loaded<Vec<Install>>,
    pub cache: Option<&'a Hash>,
    pub rbac: &'a Loaded<Option<Value>>,
    /// A user's record (`None` = not in the user store).
    pub user: &'a dyn Fn(&str) -> Loaded<Option<Person>>,
    pub now: i64,
}

/// The derived flags, in a fixed order: `LATEST` newer than LIVE; the
/// LIVE install not COMPLETED; LIVE != the cache's `metadata.version`;
/// no RBAC record / no ADMIN user; disabled with a LIVE runtime; a
/// runtime `install_id` with no install record; an installer or admin
/// whose API key / session has expired. A check whose store is not in
/// says so (`[?]`).
pub fn health(f: &Facts) -> Vec<Flag> {
    let mut out = Vec::new();
    let live: Loaded<Option<&Runtime>> = match f.runtime {
        Loaded::Ready(r) => Loaded::Ready(r.iter().find(|x| x.segment == "LIVE")),
        Loaded::Pending => Loaded::Pending,
        Loaded::Failed(e) => Loaded::Failed(e.clone()),
        Loaded::Skip(s) => Loaded::Skip(s.clone()),
    };
    // 1. LATEST newer than LIVE.
    out.push(match (f.latest, &live) {
        (Loaded::Ready(None), _) => flag(Level::Warn, "no LATEST record in the provider store"),
        (l @ (Loaded::Pending | Loaded::Failed(_) | Loaded::Skip(_)), _) => flag(
            Level::Unknown,
            format!("LATEST vs LIVE: {}", l.why("provider store")),
        ),
        (_, Loaded::Ready(None)) => flag(Level::Warn, "no LIVE runtime row (never installed?)"),
        (_, l @ (Loaded::Pending | Loaded::Failed(_) | Loaded::Skip(_))) => flag(
            Level::Unknown,
            format!("LATEST vs LIVE: {}", l.why("runtime")),
        ),
        (Loaded::Ready(Some(p)), Loaded::Ready(Some(l))) => {
            match (num(p, "latestVersion"), l.version) {
                (Some(a), Some(b)) if a > b => flag(
                    Level::Warn,
                    format!("LATEST v{a} is newer than LIVE v{b} (not installed yet)"),
                ),
                (Some(a), Some(b)) => flag(Level::Ok, format!("LIVE v{b} is the latest (v{a})")),
                _ => flag(Level::Unknown, "LATEST vs LIVE: a version is missing"),
            }
        }
    });
    // 2. The LIVE install not COMPLETED.
    out.push(match &live {
        Loaded::Ready(Some(l)) if l.install_id.is_empty() => {
            flag(Level::Warn, "the LIVE row names no install_id")
        }
        Loaded::Ready(Some(l)) => match (f.install)(&l.install_id) {
            Loaded::Ready(Some(i)) if i.status == "COMPLETED" => flag(
                Level::Ok,
                format!("the LIVE install {} is COMPLETED", l.install_id),
            ),
            Loaded::Ready(Some(i)) => flag(
                Level::Warn,
                format!(
                    "the LIVE install {} is {}, not COMPLETED",
                    l.install_id, i.status
                ),
            ),
            Loaded::Ready(None) => flag(
                Level::Unknown,
                format!("the LIVE install {}: no install record", l.install_id),
            ),
            x => flag(
                Level::Unknown,
                format!("the LIVE install: {}", x.why("install store")),
            ),
        },
        Loaded::Ready(None) => flag(Level::Unknown, "the LIVE install: no LIVE row"),
        x => flag(
            Level::Unknown,
            format!("the LIVE install: {}", x.why("runtime")),
        ),
    });
    // 3. LIVE vs the cache's metadata.version.
    out.push(match (&live, f.cache.and_then(Hash::metadata_version)) {
        (Loaded::Ready(Some(l)), Some(c)) => match l.version {
            Some(b) if b != c => flag(
                Level::Warn,
                format!("LIVE v{b} != the cache's metadata.version v{c} (stale)"),
            ),
            Some(_) => flag(
                Level::Ok,
                format!("the cache's metadata.version v{c} = LIVE"),
            ),
            None => flag(Level::Unknown, "LIVE has no version"),
        },
        (_, None) => flag(Level::Unknown, "the cache has no readable metadata.version"),
        (Loaded::Ready(None), Some(_)) => {
            flag(Level::Unknown, "the cache's metadata.version: no LIVE row")
        }
        (x, Some(_)) => flag(
            Level::Unknown,
            format!("the cache's metadata.version: {}", x.why("runtime")),
        ),
    });
    // 4. RBAC: a record with an ADMIN user.
    out.push(match f.rbac {
        Loaded::Ready(Some(r)) => {
            let admins = roles(r)
                .into_iter()
                .filter(|x| x.role.eq_ignore_ascii_case("ADMIN"))
                .map(|x| x.users.len())
                .sum::<usize>();
            if admins == 0 {
                flag(Level::Warn, "the RBAC record has no ADMIN user")
            } else {
                flag(Level::Ok, format!("RBAC: {admins} ADMIN user(s)"))
            }
        }
        Loaded::Ready(None) => flag(Level::Warn, "no RBAC record"),
        l => flag(Level::Unknown, format!("RBAC: {}", l.why("RBAC store"))),
    });
    // 5. Disabled with a LIVE runtime.
    out.push(match (f.latest, &live) {
        (Loaded::Ready(Some(p)), Loaded::Ready(Some(_))) if truthy(p, "disabled") => flag(
            Level::Warn,
            "the provider is disabled but has a LIVE runtime",
        ),
        (Loaded::Ready(Some(p)), Loaded::Ready(_)) if truthy(p, "disabled") => {
            flag(Level::Ok, "disabled, and no LIVE runtime")
        }
        (Loaded::Ready(_), Loaded::Ready(_)) => flag(Level::Ok, "enabled"),
        (Loaded::Ready(_), x) => flag(
            Level::Unknown,
            format!("disabled vs LIVE: {}", x.why("runtime")),
        ),
        (x, _) => flag(
            Level::Unknown,
            format!("disabled?: {}", x.why("provider store")),
        ),
    });
    // 6. A runtime install_id with no install record.
    out.push(match f.runtime {
        Loaded::Ready(rows) => {
            let mut missing = Vec::new();
            let mut unknown = Vec::new();
            for r in rows.iter().filter(|r| !r.install_id.is_empty()) {
                match (f.install)(&r.install_id) {
                    Loaded::Ready(Some(_)) => {}
                    Loaded::Ready(None) => missing.push(format!("{} {}", r.segment, r.install_id)),
                    x => unknown.push(x.why("install store")),
                }
            }
            if !missing.is_empty() {
                flag(
                    Level::Warn,
                    format!("no install record for {}", missing.join(", ")),
                )
            } else if let Some(u) = unknown.first() {
                flag(Level::Unknown, format!("runtime installs: {u}"))
            } else {
                flag(Level::Ok, "every runtime install_id has its install record")
            }
        }
        l => flag(
            Level::Unknown,
            format!("runtime installs: {}", l.why("runtime")),
        ),
    });
    // 7. An installer or admin with an expired API key / session.
    let mut ids: Vec<String> = Vec::new();
    if let Loaded::Ready(list) = f.installs {
        ids.extend(list.iter().filter_map(|i| i.installed_by.clone()));
    }
    if let Loaded::Ready(Some(r)) = f.rbac {
        for x in roles(r)
            .into_iter()
            .filter(|x| x.role.eq_ignore_ascii_case("ADMIN"))
        {
            ids.extend(x.users);
        }
    }
    let mut seen = BTreeSet::new();
    ids.retain(|i| seen.insert(i.clone()));
    let mut expired = Vec::new();
    let mut unknown = None;
    for id in &ids {
        match (f.user)(id) {
            Loaded::Ready(Some(p)) => {
                let e = p.expired(f.now);
                if !e.is_empty() {
                    expired.push(format!("{id} ({})", e.join(", ")));
                }
            }
            Loaded::Ready(None) => {}
            x => unknown = unknown.or_else(|| Some(x.why("user store"))),
        }
    }
    out.push(if !expired.is_empty() {
        flag(
            Level::Warn,
            format!("expired for an installer / admin: {}", expired.join(", ")),
        )
    } else if let Some(u) = unknown {
        flag(Level::Unknown, format!("installers / admins: {u}"))
    } else if ids.is_empty() {
        flag(Level::Ok, "no installer or admin to check")
    } else {
        flag(
            Level::Ok,
            format!("{} installer(s) / admin(s): nothing expired", ids.len()),
        )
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
    const KNOWN: [&str; 5] = ["schema", "datasource", "req.j2", "res.j2", "README"];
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

#[cfg(test)]
mod tests;
