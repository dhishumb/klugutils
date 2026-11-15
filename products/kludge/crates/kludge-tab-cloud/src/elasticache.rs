//! ElastiCache caches are named in the profile: the Valkey view's
//! `[aws]` section is the active profile's `ELASTICACHE_CACHES` plus the
//! `shared` profile's ([`profile_caches`]) - no endpoint typed into a
//! form, and no discovery: nothing here calls ElastiCache (the `Describe*`
//! discovery was removed; the accounts it was for never allowed it).
//!
//! `ELASTICACHE_CACHES` (comma or newline separated, like `S3_BUCKETS`):
//! `[name=]host[:port]` each, `rediss://` tolerated; serverless when the
//! host has `.serverless.`; the IAM token's cache name is `name`, else
//! derived from the host ([`derive_name`]). The IAM user the token is
//! signed for is the profile's `VALKEY_USER` (the `shared` profile's when
//! the active one has none): an entry has no user of its own.

use std::collections::HashSet;

use crate::auth::CloudEnv;
use crate::connections::{ConnAuth, DEFAULT_PORT, DEFAULT_TIMEOUT_MS, ValkeyConn};

/// The profile key that lists caches for the `[aws]` section.
pub const PROFILE_KEY: &str = "ELASTICACHE_CACHES";

/// What a connection row's id starts with (`aws:<name>`): stored aliases
/// can't hold a `:`, so it never names a `[manual]` row.
pub const AWS_ID: &str = "aws:";

/// Is `name` an `[aws]` row's id?
pub fn is_aws_id(name: &str) -> bool {
    name.starts_with(AWS_ID)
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

/// Which profile an `[aws]` row's entry is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The active profile's `ELASTICACHE_CACHES`.
    Profile,
    /// The `shared` profile's `ELASTICACHE_CACHES`.
    Shared,
}

impl Origin {
    /// The row's tag.
    pub fn tag(self) -> &'static str {
        match self {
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
    pub entry: CacheEntry,
}

impl AwsRow {
    /// What the row shows after its name: `host:port  serverless|cluster
    /// (profile)|(shared)`.
    pub fn shown(&self) -> String {
        let e = &self.entry;
        let kind = if e.serverless() {
            "serverless"
        } else {
            "cluster"
        };
        format!("{}:{}  {kind}  {}", e.host, e.port, self.origin.tag())
    }
}

/// The `[aws]` rows: the profile's entries, then `shared`'s - one row per
/// endpoint (the profile's wins).
pub fn merge(own: &[CacheEntry], shared: &[CacheEntry]) -> Vec<AwsRow> {
    let mut seen = HashSet::new();
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    let rows = own
        .iter()
        .map(|e| (Origin::Profile, e))
        .chain(shared.iter().map(|e| (Origin::Shared, e)));
    for (origin, entry) in rows {
        if !seen.insert(entry.endpoint()) {
            continue;
        }
        let name = entry.cache_name();
        let mut id = format!("{AWS_ID}{name}");
        if !ids.insert(id.clone()) {
            id = format!("{AWS_ID}{name}@{}", entry.host.to_ascii_lowercase());
            ids.insert(id.clone());
        }
        out.push(AwsRow {
            id,
            origin,
            entry: entry.clone(),
        });
    }
    out
}

/// The connection `Enter` on `row` makes as `user`: IAM auth, TLS, the
/// cache name and the serverless flag the token is signed with.
pub fn to_conn(row: &AwsRow, user: &str) -> ValkeyConn {
    ValkeyConn {
        name: row.id.clone(),
        auth: ConnAuth::Aws,
        host: row.entry.host.clone(),
        port: row.entry.port,
        user: Some(user.to_string()),
        password: None,
        tls: true,
        iam: true,
        timeout_ms: DEFAULT_TIMEOUT_MS,
        db: None,
        cache: Some(row.entry.cache_name()),
        serverless: row.entry.serverless(),
    }
}

#[cfg(test)]
mod tests;
