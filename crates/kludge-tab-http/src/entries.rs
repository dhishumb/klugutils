//! Entries (8.1; `docs/plans/http-export-and-entries.md` section B, a
//! contract with Pluck): a named set of values for one collection's
//! requests - vars (`FLOW_ID = 1234`), a body, headers - picked at send
//! time instead of a request per case.
//!
//! Stored in the encrypted store, KV table [`ENTRIES_TABLE`]
//! (`http/entries`), key `<collection>\x1f<name>`, value the [`Entry`]
//! JSON (`v: 1`). Never written to a linked Bruno folder. A collection
//! rename moves its entries ([`move_collection`]); a delete removes them
//! ([`drop_collection`]). Every write bumps [`entries_generation`], which
//! the tabs' entries pickers compare on `poll`.
//!
//! **Applies to** ([`Entry::applies_to`]): a request of its collection
//! whose URL (path or query) holds `{{K}}` for a key `K` of its vars, or
//! the request it was made from (`request`). **Applying** one: its vars
//! over the profile's and the collection's (under `--var` / `--edit`);
//! its body (and kind) when it has one; each of its headers replacing the
//! request's of that name (any case) or added; the auth is the request's.
//! An entry never holds `Authorization`, `Cookie`, `Host` or
//! `Content-Length` ([`NEVER_HELD`], refused on save).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kludge_storage::{EnvStore, KvStore, MASK, SHARED_PROFILE, is_secret_header, is_secret_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{BodyKind, KvPair, MultipartRow, SavedRequest};

/// The KV table entries live in.
pub const ENTRIES_TABLE: &str = "http/entries";

/// Headers an entry never holds (refused on save, dropped by the curl
/// import and the tab's `s`).
pub const NEVER_HELD: [&str; 4] = ["Authorization", "Cookie", "Host", "Content-Length"];

/// `body_kind`'s values (the contract's names).
pub const BODY_KIND_NAMES: [&str; 7] = [
    "none",
    "json",
    "text",
    "xml",
    "form",
    "multipart",
    "graphql",
];

/// The longest entry name, in characters.
pub const NAME_MAX: usize = 80;

static ENTRIES_GEN: AtomicU64 = AtomicU64::new(0);

/// Bumped by every entry write in this process (a save, a delete, a
/// collection rename or delete, an import); the tabs' pickers re-read on
/// `poll` when it moved.
pub fn entries_generation() -> u64 {
    ENTRIES_GEN.load(Ordering::Relaxed)
}

fn bump() {
    ENTRIES_GEN.fetch_add(1, Ordering::Relaxed);
}

fn version() -> u32 {
    1
}

/// One entry, as stored (the contract's JSON minus `masked`, plus `v`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default = "version")]
    pub v: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub collection: String,
    /// The request path it was made from (`collection/folder/name`).
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    /// `None` = the request's own body.
    #[serde(default)]
    pub body: Option<String>,
    /// One of [`BODY_KIND_NAMES`]; `None` with no body.
    #[serde(default)]
    pub body_kind: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Unix seconds.
    #[serde(default)]
    pub saved_at: i64,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .field("collection", &self.collection)
            .field("request", &self.request)
            .field("vars", &self.vars.keys().collect::<Vec<_>>())
            .field(
                "body",
                &self
                    .body
                    .as_ref()
                    .map(|b| format!("<{} bytes, not shown>", b.len())),
            )
            .field("body_kind", &self.body_kind)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Entry {
    /// An empty entry `name` of `collection`, stamped now.
    pub fn new(collection: &str, name: &str) -> Self {
        Self {
            v: 1,
            name: name.to_string(),
            collection: collection.to_string(),
            saved_at: now_secs(),
            ..Self::default()
        }
    }

    /// Whether it applies to request `r` (its `ls` path `path`): its URL
    /// (path or query) holds `{{K}}` for a key of the vars, or it is the
    /// request the entry was made from.
    pub fn applies_to(&self, r: &SavedRequest, path: &str) -> bool {
        if self.request.as_deref() == Some(path) {
            return true;
        }
        let used = url_vars(r);
        self.vars.keys().any(|k| used.iter().any(|u| u == k))
    }

    /// The var names, `, `-joined (`FLOW_ID`), or `no vars`.
    pub fn sets(&self) -> String {
        if self.vars.is_empty() {
            "no vars".into()
        } else {
            self.vars.keys().cloned().collect::<Vec<_>>().join(", ")
        }
    }

    /// The contract's JSON (`name, collection, request, vars, body,
    /// body_kind, headers, saved_at, masked`), secrets masked unless
    /// `reveal`: vars by `is_secret_key`, headers by `is_secret_header`,
    /// the body's fields by `mask_value`.
    pub fn json(&self, reveal: bool) -> Value {
        let (vars, headers, body, masked) = self.shown(reveal);
        json!({
            "name": self.name,
            "collection": self.collection,
            "request": self.request,
            "vars": vars,
            "body": body,
            "body_kind": self.body_kind,
            "headers": headers,
            "saved_at": self.saved_at,
            "masked": masked,
        })
    }

    /// Vars, headers and body as shown, and whether anything was masked.
    #[allow(clippy::type_complexity)]
    fn shown(
        &self,
        reveal: bool,
    ) -> (
        BTreeMap<String, String>,
        BTreeMap<String, String>,
        Option<String>,
        bool,
    ) {
        let mut masked = false;
        let vars = self
            .vars
            .iter()
            .map(|(k, v)| {
                if !reveal && is_secret_key(k) && !v.is_empty() {
                    masked = true;
                    (k.clone(), MASK.to_string())
                } else {
                    (k.clone(), v.clone())
                }
            })
            .collect();
        let headers = self
            .headers
            .iter()
            .map(|(k, v)| {
                if !reveal && is_secret_header(k, v) {
                    masked = true;
                    (k.clone(), MASK.to_string())
                } else {
                    (k.clone(), v.clone())
                }
            })
            .collect();
        let body = self.body.as_ref().map(|b| {
            if reveal {
                return b.clone();
            }
            let m = kludge_storage::mask_value("", b.as_bytes());
            match m.shown {
                kludge_storage::Shown::Json(v) if m.masked => {
                    masked = true;
                    serde_json::to_string(&v).unwrap_or_default()
                }
                _ => b.clone(),
            }
        });
        (vars, headers, body, masked)
    }

    /// Whether anything would be masked without `reveal`.
    pub fn has_secrets(&self) -> bool {
        self.shown(false).3
    }

    /// One row: `name  VAR=value ...  (N headers, body)`, masked unless
    /// `reveal`.
    pub fn row(&self, reveal: bool) -> String {
        let (vars, headers, body, _) = self.shown(reveal);
        let mut parts = vec![self.name.clone()];
        let v: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
        if !v.is_empty() {
            parts.push(v.join(" "));
        }
        parts.push(format!(
            "({})",
            what_it_holds(headers.len(), body.is_some())
        ));
        parts.join("  ")
    }

    /// `r` with the entry's body (and kind) and headers applied (the vars
    /// go into the `{{KEY}}` map, not here).
    pub fn apply_to(&self, r: &mut SavedRequest) {
        if let Some(body) = &self.body {
            apply_body(r, self.body_kind.as_deref(), body);
        }
        for (name, value) in &self.headers {
            set_header(&mut r.headers, name, value);
        }
    }
}

/// `N header(s), body` / `no headers`.
pub fn what_it_holds(headers: usize, body: bool) -> String {
    let h = match headers {
        0 if body => String::new(),
        0 => "no headers".into(),
        1 => "1 header".into(),
        n => format!("{n} headers"),
    };
    match (h.is_empty(), body) {
        (true, _) => "body".into(),
        (false, true) => format!("{h}, body"),
        (false, false) => h,
    }
}

/// Header `name` of `headers` set to `value` (the first of that name, any
/// case, enabled; later ones dropped), else added.
pub(crate) fn set_header(headers: &mut Vec<KvPair>, name: &str, value: &str) {
    let mut found = false;
    headers.retain_mut(|h| {
        if !h.key.trim().eq_ignore_ascii_case(name) {
            return true;
        }
        if found {
            return false;
        }
        found = true;
        h.value = value.to_string();
        h.enabled = true;
        true
    });
    if !found {
        headers.push(crate::import::kv(name, value, true));
    }
}

/// `r`'s body set to `body` of kind `kind` (a [`BODY_KIND_NAMES`] name;
/// `None` keeps the request's kind, or raw when it had none).
pub(crate) fn apply_body(r: &mut SavedRequest, kind: Option<&str>, body: &str) {
    let kind = kind.unwrap_or(match r.body_kind {
        BodyKind::None | BodyKind::Raw => "text",
        BodyKind::Json => "json",
        BodyKind::Form => "form",
        BodyKind::Multipart => "multipart",
        BodyKind::GraphQL => "graphql",
    });
    match kind {
        "none" => {
            r.body_kind = BodyKind::None;
            r.body.clear();
        }
        "json" => {
            r.body_kind = BodyKind::Json;
            r.body = body.to_string();
        }
        "xml" => {
            if !(r.body_kind == BodyKind::Raw && r.body_content_type.contains("xml")) {
                r.body_content_type = "application/xml".into();
            }
            r.body_kind = BodyKind::Raw;
            r.body = body.to_string();
        }
        "form" => {
            r.body_kind = BodyKind::Form;
            r.body_form = body
                .split('&')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap_or((p, ""));
                    crate::import::kv(k, v, true)
                })
                .collect();
        }
        "multipart" => {
            r.body_kind = BodyKind::Multipart;
            r.body_multipart = body
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| {
                    let (k, v) = l.split_once('=').unwrap_or((l, ""));
                    let (is_file, v) = match v.strip_prefix('@') {
                        Some(p) => (true, p),
                        None => (false, v),
                    };
                    MultipartRow {
                        name: k.to_string(),
                        value: v.to_string(),
                        is_file,
                        enabled: true,
                        ..MultipartRow::default()
                    }
                })
                .collect();
        }
        "graphql" => {
            r.body_kind = BodyKind::GraphQL;
            r.body = body.to_string();
        }
        // "text" and anything else: raw.
        _ => {
            if r.body_kind != BodyKind::Raw {
                r.body_content_type.clear();
            }
            r.body_kind = BodyKind::Raw;
            r.body = body.to_string();
        }
    }
}

/// `r`'s body kind as [`BODY_KIND_NAMES`] names it; `None` with no body.
pub(crate) fn kind_name(r: &SavedRequest) -> Option<&'static str> {
    Some(match r.body_kind {
        BodyKind::None => return None,
        BodyKind::Json => "json",
        BodyKind::Raw if r.body_content_type.to_ascii_lowercase().contains("xml") => "xml",
        BodyKind::Raw => "text",
        BodyKind::Form => "form",
        BodyKind::Multipart => "multipart",
        BodyKind::GraphQL => "graphql",
    })
}

/// `r`'s body as an entry holds it: the text, a form as `k=v&k=v`
/// (as written, not encoded), multipart as `name=value` / `name=@file`
/// lines; `""` with none.
pub(crate) fn body_text(r: &SavedRequest) -> String {
    match r.body_kind {
        BodyKind::None => String::new(),
        BodyKind::Json | BodyKind::Raw | BodyKind::GraphQL => r.body.clone(),
        BodyKind::Form => r
            .body_form
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| format!("{}={}", p.key, p.value))
            .collect::<Vec<_>>()
            .join("&"),
        BodyKind::Multipart => r
            .body_multipart
            .iter()
            .filter(|m| m.enabled && !m.name.is_empty())
            .map(|m| {
                if m.is_file {
                    format!("{}=@{}", m.name, m.value)
                } else {
                    format!("{}={}", m.name, m.value)
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Two bodies the same: equal as JSON when both parse, else equal once
/// trimmed.
pub(crate) fn same_body(a: &str, b: &str) -> bool {
    match (
        serde_json::from_str::<Value>(a),
        serde_json::from_str::<Value>(b),
    ) {
        (Ok(x), Ok(y)) => x == y,
        _ => a.trim() == b.trim(),
    }
}

/// The key of entry `name` of `collection`.
pub fn key_of(collection: &str, name: &str) -> Vec<u8> {
    format!("{collection}\x1f{name}").into_bytes()
}

/// `name` checked (trimmed): 1-[`NAME_MAX`] characters, no `\x1f`, no
/// line break.
pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > NAME_MAX || n.contains(['\x1f', '\n', '\r']) {
        return Err(format!(
            "an entry name is 1-{NAME_MAX} characters, without a line break (got `{}`)",
            n.chars().take(NAME_MAX).collect::<String>()
        ));
    }
    Ok(n.to_string())
}

/// The names of `headers` an entry never holds ([`NEVER_HELD`]), as
/// written.
pub fn never_held<'a>(headers: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    headers
        .into_iter()
        .filter(|h| NEVER_HELD.iter().any(|n| h.trim().eq_ignore_ascii_case(n)))
        .cloned()
        .collect()
}

/// Every stored entry (a row that does not parse is skipped), by
/// collection then name.
pub fn load_all(kv: &dyn KvStore) -> Vec<Entry> {
    let mut out: Vec<Entry> = kv
        .iter(ENTRIES_TABLE, 0, usize::MAX)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_slice::<Entry>(&v).ok())
        .filter(|e| !e.name.is_empty())
        .collect();
    out.sort_by(|a, b| {
        a.collection
            .cmp(&b.collection)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// The entries of `collection` (its name as stored), by name.
pub fn load_for(kv: &dyn KvStore, collection: &str) -> Vec<Entry> {
    let mut prefix = collection.as_bytes().to_vec();
    prefix.push(0x1f);
    let mut out: Vec<Entry> = kv
        .iter(ENTRIES_TABLE, 0, usize::MAX)
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .filter_map(|(_, v)| serde_json::from_slice::<Entry>(&v).ok())
        .filter(|e| !e.name.is_empty())
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Entry `name` of `collection`: exact, then any case.
pub fn find(kv: &dyn KvStore, collection: &str, name: &str) -> Option<Entry> {
    let all = load_for(kv, collection);
    let name = name.trim();
    all.iter()
        .position(|e| e.name == name)
        .or_else(|| all.iter().position(|e| e.name.eq_ignore_ascii_case(name)))
        .map(|i| all[i].clone())
}

/// `no entry `x` in flows (there are: a, b)`.
pub fn no_entry(collection: &str, name: &str, all: &[Entry]) -> String {
    let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
    format!(
        "no entry `{name}` in {collection} (there are: {})",
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        }
    )
}

/// Save `e` (its name checked, no [`NEVER_HELD`] header): a name taken in
/// its collection (any case) is refused unless `replace`, which
/// overwrites it. `Ok(true)` when one was replaced.
pub fn save(kv: &dyn KvStore, mut e: Entry, replace: bool) -> Result<bool, String> {
    e.name = check_name(&e.name)?;
    let bad = never_held(e.headers.keys());
    if !bad.is_empty() {
        return Err(format!("an entry never holds {}", bad.join(", ")));
    }
    e.v = 1;
    if e.saved_at == 0 {
        e.saved_at = now_secs();
    }
    let taken = load_for(kv, &e.collection)
        .into_iter()
        .find(|x| x.name.eq_ignore_ascii_case(&e.name));
    if let Some(old) = &taken {
        if !replace {
            return Err(format!(
                "entry `{}` exists in {} (--replace overwrites)",
                old.name, e.collection
            ));
        }
        kv.delete(ENTRIES_TABLE, &key_of(&old.collection, &old.name))
            .map_err(|x| x.to_string())?;
    }
    let bytes = serde_json::to_vec(&e).map_err(|x| x.to_string())?;
    kv.put(ENTRIES_TABLE, &key_of(&e.collection, &e.name), &bytes)
        .map_err(|x| x.to_string())?;
    let _ = kv.flush();
    bump();
    Ok(taken.is_some())
}

/// Delete entry `name` (any case) of `collection`; the entry deleted, or
/// [`no_entry`]'s line.
pub fn delete(kv: &dyn KvStore, collection: &str, name: &str) -> Result<Entry, String> {
    let all = load_for(kv, collection);
    let Some(e) = find(kv, collection, name) else {
        return Err(no_entry(collection, name.trim(), &all));
    };
    kv.delete(ENTRIES_TABLE, &key_of(&e.collection, &e.name))
        .map_err(|x| x.to_string())?;
    let _ = kv.flush();
    bump();
    Ok(e)
}

/// A collection renamed `old` -> `new`: its entries move with it.
pub fn move_collection(kv: &dyn KvStore, old: &str, new: &str) {
    let moving = load_for(kv, old);
    if moving.is_empty() {
        return;
    }
    for mut e in moving {
        let _ = kv.delete(ENTRIES_TABLE, &key_of(old, &e.name));
        e.collection = new.to_string();
        if let Some(r) = &e.request
            && let Some(rest) = r.strip_prefix(&format!("{old}/"))
        {
            e.request = Some(format!("{new}/{rest}"));
        }
        if let Ok(bytes) = serde_json::to_vec(&e) {
            let _ = kv.put(ENTRIES_TABLE, &key_of(new, &e.name), &bytes);
        }
    }
    let _ = kv.flush();
    bump();
}

/// A collection deleted: its entries go too.
pub fn drop_collection(kv: &dyn KvStore, name: &str) {
    let gone = load_for(kv, name);
    if gone.is_empty() {
        return;
    }
    for e in gone {
        let _ = kv.delete(ENTRIES_TABLE, &key_of(name, &e.name));
    }
    let _ = kv.flush();
    bump();
}

/// Every `{{NAME}}` in `text`, trimmed, in order (duplicates kept).
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            break;
        };
        let name = after[..j].trim();
        if !name.is_empty() {
            out.push(name.to_string());
        }
        rest = &after[j + 2..];
    }
    out
}

/// The `{{NAME}}`s of `r`'s URL: its text and its enabled params'
/// values (path and query).
pub fn url_vars(r: &SavedRequest) -> Vec<String> {
    let mut out = placeholders(&r.url);
    for p in r.params.iter().filter(|p| p.enabled) {
        out.extend(placeholders(&p.value));
    }
    out
}

/// The `{{KEY}}` map of profile `profile` (any case; `shared` under it,
/// `env` then `http` part each) - the tab's `active_env_vars_map` over
/// the store. A missing profile gives `shared`'s alone.
pub fn profile_vars(kv: &Arc<dyn KvStore>, profile: &str) -> BTreeMap<String, String> {
    let store = EnvStore::new(kv.clone());
    let name = kludge_storage::normalize_profile_name(profile);
    let mut out = BTreeMap::new();
    let mut add = |p: kludge_storage::EnvProfile| {
        for v in p.env.iter().chain(p.http.iter()) {
            if v.key.is_empty()
                || (v.value.is_empty() && kludge_storage::CLOUD_SEED_KEYS.contains(&v.key.as_str()))
            {
                continue;
            }
            out.insert(v.key.clone(), v.value.clone());
        }
    };
    if name != SHARED_PROFILE
        && let Ok(Some(p)) = store.load(SHARED_PROFILE)
    {
        add(p);
    }
    if let Ok(Some(p)) = store.load(&name) {
        add(p);
    }
    out
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (std::path::PathBuf, Arc<dyn KvStore>) {
        let dir = crate::import::scratch_dir("entries");
        let kv: Arc<dyn KvStore> =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        (dir, kv)
    }

    fn req(url: &str, params: &[(&str, &str)]) -> SavedRequest {
        let mut r = crate::import::blank_request("x", "POST");
        r.url = url.into();
        r.params = params
            .iter()
            .map(|(k, v)| crate::import::kv(k, v, true))
            .collect();
        r
    }

    fn entry(vars: &[(&str, &str)]) -> Entry {
        let mut e = Entry::new("flows", "nightly");
        e.vars = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        e
    }

    /// Two requests that use `FLOW_ID` (in a whole segment, inside one)
    /// share the entry; one that does not, does not - unless it is the
    /// entry's own request; a query var counts.
    #[test]
    fn the_applies_to_rule() {
        let e = entry(&[("FLOW_ID", "1234")]);
        let exec = req("{{BASE}}/executeFlow/{{FLOW_ID}}", &[]);
        let preview = req("{{BASE}}/previewFlow{{FLOW_ID}}", &[]);
        let other = req("{{BASE}}/health", &[]);
        let query = req("{{BASE}}/q", &[("id", "{{ FLOW_ID }}")]);
        assert!(e.applies_to(&exec, "flows/executeFlow"));
        assert!(e.applies_to(&preview, "flows/previewFlow"));
        assert!(!e.applies_to(&other, "flows/health"));
        assert!(e.applies_to(&query, "flows/q"));
        let mut own = e.clone();
        own.request = Some("flows/health".into());
        assert!(own.applies_to(&other, "flows/health"));
    }

    /// An entry header replaces the request's of that name in any case
    /// (the first, enabled; a later one dropped) or is added; the body
    /// and its kind replace the saved one.
    #[test]
    fn headers_replace_by_name_any_case_and_the_body_replaces() {
        let mut r = req("{{BASE}}/x", &[]);
        r.headers = vec![
            crate::import::kv("x-tenant", "old", false),
            crate::import::kv("Accept", "*/*", true),
            crate::import::kv("X-TENANT", "dup", true),
        ];
        r.body_kind = BodyKind::Json;
        r.body = "{\"a\":1}".into();
        let mut e = entry(&[]);
        e.headers.insert("X-Tenant".into(), "acme".into());
        e.headers.insert("X-New".into(), "1".into());
        e.body = Some("a=1&b={{B}}".into());
        e.body_kind = Some("form".into());
        e.apply_to(&mut r);
        let hs: Vec<(&str, &str, bool)> = r
            .headers
            .iter()
            .map(|h| (h.key.as_str(), h.value.as_str(), h.enabled))
            .collect();
        assert_eq!(
            hs,
            [
                ("x-tenant", "acme", true),
                ("Accept", "*/*", true),
                ("X-New", "1", true)
            ]
        );
        assert_eq!(r.body_kind, BodyKind::Form);
        assert_eq!(body_text(&r), "a=1&b={{B}}");
        assert_eq!(kind_name(&r), Some("form"));
    }

    /// `Authorization` (any case) is refused on save, a name is checked,
    /// a taken one (any case) needs `replace`; a collection rename moves
    /// the entries and a delete drops them.
    #[test]
    fn save_refuses_authorization_and_names_and_follows_the_collection() {
        let (dir, kv) = store();
        let mut e = entry(&[("FLOW_ID", "1")]);
        e.headers.insert("authorization".into(), "Bearer x".into());
        assert_eq!(
            save(&*kv, e.clone(), false).unwrap_err(),
            "an entry never holds authorization"
        );
        e.headers.clear();
        e.name = "a\nb".into();
        assert!(save(&*kv, e.clone(), false).is_err());
        e.name = "x".repeat(81);
        assert!(save(&*kv, e.clone(), false).is_err());
        e.name = "nightly".into();
        let g = entries_generation();
        assert!(!save(&*kv, e.clone(), false).unwrap());
        assert!(entries_generation() > g);
        let mut again = e.clone();
        again.name = "NIGHTLY".into();
        assert_eq!(
            save(&*kv, again.clone(), false).unwrap_err(),
            "entry `nightly` exists in flows (--replace overwrites)"
        );
        assert!(save(&*kv, again, true).unwrap());
        assert_eq!(load_for(&*kv, "flows").len(), 1);
        assert_eq!(find(&*kv, "flows", "nightly").unwrap().name, "NIGHTLY");
        move_collection(&*kv, "flows", "runs");
        assert!(load_for(&*kv, "flows").is_empty());
        assert_eq!(load_for(&*kv, "runs")[0].collection, "runs");
        assert_eq!(
            delete(&*kv, "runs", "nope").unwrap_err(),
            "no entry `nope` in runs (there are: NIGHTLY)"
        );
        drop_collection(&*kv, "runs");
        assert!(load_all(&*kv).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The JSON and the row mask a secret var, a secret header and a
    /// secret body field unless `reveal`; the `Debug` shows names only.
    #[test]
    fn json_and_row_mask_unless_revealed() {
        let mut e = entry(&[("FLOW_ID", "1234"), ("API_TOKEN", "tok-1")]);
        e.headers.insert("X-Api-Key".into(), "key-2".into());
        e.headers.insert("X-Tenant".into(), "acme".into());
        e.body = Some("{\"password\":\"pw-3\",\"a\":1}".into());
        e.body_kind = Some("json".into());
        let shown = e.json(false).to_string() + &e.row(false) + &format!("{e:?}");
        for s in ["tok-1", "key-2", "pw-3"] {
            assert!(!shown.contains(s), "{s} in {shown}");
        }
        assert_eq!(e.json(false)["masked"], true);
        assert_eq!(
            e.row(false),
            "nightly  API_TOKEN=******** FLOW_ID=1234  (2 headers, body)"
        );
        let rev = e.json(true);
        assert_eq!(rev["vars"]["API_TOKEN"], "tok-1");
        assert_eq!(rev["masked"], false);
    }
}
