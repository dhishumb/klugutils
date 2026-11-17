//! The sidebar's providers checkbox (`[http.providers]`): provider names
//! read from Valkey; `Enter` on one fills the body of the one
//! `runprovider` request in place.
//!
//! ```text
//! +- Collections | Profiles --------+
//! | [x] providers  2 of 3  /add     |
//! |   [x] AddressValidation         |
//! |   [ ] getMarketMovers           |
//! | + api  (4)                      |
//! ```
//!
//! The block sits above the collections tree with a cursor of its own
//! (`ProvidersState::cursor`; `None` = the tree has it): `k` on the tree's
//! first row goes up into it, `j` past its last row comes back. `m` /
//! `Enter` on the providers row toggles it; on lists the keys
//! (`SCAN <prefix>*` through the session's [`ValkeyReader`]), one child row
//! per provider name (the text after the prefix up to the next `:` or
//! `/`), marked `[x]` when the provider has a saved entry
//! (`http/providers`). `r` lists again; `/` narrows the rows.
//!
//! **The target** is the one runprovider request (`provider_target`): the
//! request tab in front when its URL's last path segment is `runprovider`,
//! else another open tab's, else the first such request of the
//! `[http.providers] collection` collection, else of any collection (then
//! opened in a tab). `Enter` on a provider puts a body into it - the
//! provider's saved entry, else a sample generated from its schema
//! (`TYPE <prefix><name>`: a hash -> `HGET .. <schema_field>`, else `GET
//! <prefix><name>:<schema_field>`, then `/<schema_field>`; the sample by
//! [`schema::sample`]) - and marks the tab modified, like a hand edit. No
//! request is created or saved; `s` saves the target's body as the
//! provider's entry, `d` deletes the entry.
//!
//! The shared header: the target's collection carries a collection-level
//! header `<header>: {{<header>}}` and a collection variable `<header>`
//! whose value is `[http.providers] security_context` (the config is the
//! source: the copy on the row is refreshed on `config_changed` and on
//! every toggle-on, so the headless runner resolves it too). A request
//! overrides it by setting the same header itself (an entry keeps that
//! override). The value never reaches a status line.
//!
//! The listing and the reads run on the reader's worker; `poll` merges
//! them (`poll_providers`), never `render`.

mod schema;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::TryRecvError;

use crossterm::event::{KeyCode, KeyEvent};
use kludge_config::ProvidersConfig;
use kludge_storage::KvStore;
use kludge_tab_api::valkey::{Reply, ValkeyReader};
use kludge_tab_api::{HelpSection, HereKey};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use serde::{Deserialize, Serialize};

use crate::{BodyKind, HttpTab, KvPair, Pane, Prompt, SidebarRef, StatusKind};

use schema::Json;

/// The saved provider entries: one row per provider (key = its name).
pub(crate) const TREE_PROVIDERS: &str = "http/providers";

/// The `?` Here table while the providers block has the cursor.
pub(crate) const HTTP_PROVIDERS_HERE: &[HereKey] = &[
    (
        "j / k",
        "move",
        "Rows of the providers list (the shown ones); k on the tree's first row comes up here, j past the last goes back",
    ),
    (
        "m / Enter",
        "toggle",
        "On the providers row: list the providers from Valkey ([http.providers]), or collapse the list",
    ),
    (
        "Enter / l / o",
        "fill",
        "A provider: put its body into the runprovider request (the tab in front, another open tab, or the first in a collection) - its saved entry, else a sample from its schema; the tab is marked modified, nothing is saved",
    ),
    (
        "s",
        "save entry",
        "Save the runprovider request's current body (and its own security_context header) as this provider's entry: [x]",
    ),
    (
        "d",
        "delete entry",
        "Delete this provider's saved entry (y confirms)",
    ),
    (
        "/",
        "filter",
        "Narrow the provider rows (any case); Enter keeps the filter, Esc clears it",
    ),
    (
        "r",
        "list again",
        "Read the provider keys from Valkey (and the saved entries) again; the filter stays",
    ),
    (
        "security_context",
        "shared",
        "security_context comes from [http.providers] security_context; to override for one request, set the header on the request",
    ),
    ("] / [", "area", "Leave the sidebar"),
];

/// The Here rows while the `/` filter is typed.
pub(crate) const HTTP_PROVIDERS_FILTER_HINTS: &[(&str, &str)] = &[
    ("type", "narrow the rows"),
    ("Enter", "keep the filter"),
    ("Esc", "clear the filter"),
];

/// Keys the providers block hands on to the tab: the area keys (`] [`),
/// the request tabs (`} { x`), send / save (`s S`; `s` on a provider row
/// is the block's), new collection (`A`), the sidebar views (`H L E C`),
/// the URL yank (`Y`) and history (`'`).
const PASS_KEYS: &str = "][}{xsSAHLECY'";

/// A provider's saved body (`http/providers`, key = the name).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProviderEntry {
    #[serde(default = "entry_version")]
    pub(crate) v: u32,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) body: String,
    /// The request's own `<header>` value when it set one; `None` = the
    /// collection's applies.
    #[serde(default)]
    pub(crate) header: Option<String>,
    /// Unix seconds.
    #[serde(default)]
    pub(crate) saved_at: u64,
}

fn entry_version() -> u32 {
    1
}

static PROVIDERS_GEN: AtomicU64 = AtomicU64::new(0);

/// Bumped by every provider-entry write in this process (the tab's `s` /
/// `d`, [`store_provider_entry`]); every HTTP tab re-reads its entries on
/// `poll` when it moved, so a save through the server shows its `[x]`
/// without `r`.
pub fn providers_generation() -> u64 {
    PROVIDERS_GEN.load(Ordering::Relaxed)
}

fn bump_providers() {
    PROVIDERS_GEN.fetch_add(1, Ordering::Relaxed);
}

/// What [`store_provider_entry`] did (never the body).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSaved {
    pub name: String,
    /// There was an entry already.
    pub replaced: bool,
    /// The stored body's length in bytes.
    pub bytes: usize,
}

/// Save `body` as provider `name`'s entry (`kludge http providers save`,
/// 8.4): the row the tab's `s` writes - `v` 1, the name, the body as
/// given (`{{KEY}}` kept), `saved_at` now - with the existing entry's
/// `header` kept (a new entry: none). The caller checks the name.
pub fn store_provider_entry(
    kv: &dyn KvStore,
    name: &str,
    body: &str,
) -> Result<ProviderSaved, String> {
    let old = kv
        .get(TREE_PROVIDERS, name.as_bytes())
        .map_err(|e| format!("provider {name}: {e}"))?;
    let header = old
        .as_deref()
        .and_then(|b| serde_json::from_slice::<ProviderEntry>(b).ok())
        .and_then(|e| e.header);
    let entry = ProviderEntry {
        v: 1,
        name: name.to_string(),
        body: body.to_string(),
        header,
        saved_at: now_secs(),
    };
    let bytes = serde_json::to_vec(&entry).map_err(|e| format!("provider {name}: {e}"))?;
    kv.put(TREE_PROVIDERS, name.as_bytes(), &bytes)
        .map_err(|e| format!("provider {name}: save failed: {e}"))?;
    let _ = kv.flush();
    bump_providers();
    Ok(ProviderSaved {
        name: name.to_string(),
        replaced: old.is_some(),
        bytes: body.len(),
    })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Every saved entry, by name; a row that does not parse is skipped.
pub(crate) fn load_entries(kv: &dyn KvStore) -> BTreeMap<String, ProviderEntry> {
    kv.iter(TREE_PROVIDERS, 0, usize::MAX)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let e: ProviderEntry = serde_json::from_slice(&v).ok()?;
            let key = String::from_utf8(k).ok()?;
            Some((key, e))
        })
        .collect()
}

/// A provider's schema, being read.
struct SchemaRead {
    name: String,
    /// `<prefix><name>`.
    base: String,
    step: Step,
}

/// A schema read's answer.
enum Got {
    Type(String),
    Value(Option<String>),
}

enum Step {
    Type(Reply<String>),
    Hget(Reply<Option<String>>),
    /// `GET <base>:<field>` (`slash` false) or `GET <base>/<field>`.
    Get {
        slash: bool,
        rx: Reply<Option<String>>,
    },
}

/// What a schema read does after an answer.
enum After {
    /// Read this next.
    Read(Step),
    /// The schema text (`None`: there is none).
    Done(Option<String>),
}

/// The schema read's order, one answer at a time: `TYPE <base>` -> a hash:
/// `HGET <base> <field>`; else `GET <base>:<field>`, then (nothing there)
/// `GET <base>/<field>`. `step` is the read `got` answered.
fn schema_after(
    reader: &dyn ValkeyReader,
    conn: &str,
    base: &str,
    field: &str,
    step: &Step,
    got: Got,
) -> After {
    let first_get = matches!(step, Step::Get { slash: false, .. });
    match got {
        Got::Type(t) if t == "hash" => {
            After::Read(Step::Hget(reader.read(conn, base, Some(field))))
        }
        Got::Type(_) => After::Read(Step::Get {
            slash: false,
            rx: reader.read(conn, &format!("{base}:{field}"), None),
        }),
        Got::Value(None) if first_get => After::Read(Step::Get {
            slash: true,
            rx: reader.read(conn, &format!("{base}/{field}"), None),
        }),
        Got::Value(v) => After::Done(v),
    }
}

/// Provider `name`'s schema text, read in [`schema_after`]'s order,
/// waiting on each answer (the CLI: `kludge http providers show`).
pub(crate) fn read_schema_blocking(
    reader: &dyn ValkeyReader,
    cfg: &ProvidersConfig,
    name: &str,
) -> Result<Option<String>, String> {
    fn wait<T>(rx: &Reply<T>) -> Result<T, String> {
        rx.recv().map_err(|_| "the reader stopped".to_string())?
    }
    let conn = cfg.valkey.trim();
    let base = format!("{}{name}", cfg.prefix);
    let mut step = Step::Type(reader.key_type(conn, &base));
    loop {
        let got = match &step {
            Step::Type(rx) => Got::Type(wait(rx)?),
            Step::Hget(rx) | Step::Get { rx, .. } => Got::Value(wait(rx)?),
        };
        match schema_after(reader, conn, &base, &cfg.schema_field, &step, got) {
            After::Read(next) => step = next,
            After::Done(v) => return Ok(v),
        }
    }
}

/// The providers block's per-session state.
#[derive(Default)]
pub(crate) struct ProvidersState {
    /// The checkbox.
    pub(crate) on: bool,
    /// `Some(0)` = the providers row, `Some(i + 1)` = shown row `i`;
    /// `None` = the collections tree has the cursor.
    pub(crate) cursor: Option<usize>,
    /// The provider names of the last listing, sorted.
    pub(crate) names: Vec<String>,
    /// Indexes into `names` of the rows shown (the filter's).
    pub(crate) shown: Vec<usize>,
    /// The kept `/` filter.
    pub(crate) filter: String,
    /// The `/` filter being typed.
    pub(crate) query: Option<String>,
    /// The saved entries, by provider name.
    pub(crate) entries: BTreeMap<String, ProviderEntry>,
    /// [`providers_generation`] when `entries` was read.
    pub(crate) seen_gen: u64,
    pub(crate) cfg: ProvidersConfig,
    pub(crate) reader: Option<Arc<dyn ValkeyReader>>,
    listing: Option<Reply<Vec<String>>>,
    reading: Option<SchemaRead>,
    /// The first child row drawn (scrolling).
    top: usize,
}

impl ProvidersState {
    /// Rows in the block: the providers row, then (on) one per shown
    /// provider.
    fn rows(&self) -> usize {
        1 + if self.on { self.shown.len() } else { 0 }
    }

    /// What narrows the rows: the query being typed, else the kept filter.
    fn needle(&self) -> &str {
        self.query.as_deref().unwrap_or(&self.filter)
    }

    /// The name on shown row `i`.
    fn shown_name(&self, i: usize) -> Option<&str> {
        self.shown
            .get(i)
            .and_then(|&n| self.names.get(n))
            .map(String::as_str)
    }

    /// Recompute the shown rows (case-insensitive substring) and keep the
    /// cursor on a row.
    pub(crate) fn refilter(&mut self) {
        let needle = self.needle().to_lowercase();
        self.shown = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, n)| needle.is_empty() || n.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
        self.top = 0;
        let last = self.rows() - 1;
        if let Some(c) = self.cursor {
            self.cursor = Some(c.min(last));
        }
    }
}

/// The provider names under `prefix` in `keys`: the text after the prefix
/// up to the next `:` or `/`, each once, sorted (any case).
pub(crate) fn provider_names(keys: &[String], prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = keys
        .iter()
        .filter_map(|k| k.strip_prefix(prefix))
        .map(|rest| rest.split([':', '/']).next().unwrap_or(""))
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect();
    out.sort_by_key(|n| (n.to_lowercase(), n.clone()));
    out.dedup();
    out
}

/// `src` (valid JSON) with every string *value* replaced by `""` (object
/// keys kept), in the source's order and spelling; and how many strings it
/// blanked.
pub(crate) fn blank_strings(src: &str) -> (String, usize) {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut n = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'"' {
            // Copy up to the next string (ASCII delimiters only).
            let start = i;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        let start = i;
        i += 1;
        while i < b.len() && b[i] != b'"' {
            if b[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        i = (i + 1).min(b.len());
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if b.get(j) == Some(&b':') {
            out.push_str(&src[start..i]);
        } else {
            out.push_str("\"\"");
            n += 1;
        }
    }
    (out, n)
}

/// Where a provider's body came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filled {
    /// A JSON Schema's sample.
    Schema,
    /// A sample body with its strings blanked.
    Sample,
    /// Not JSON: the text as it is.
    Text,
    /// No schema: an empty input.
    Empty,
}

/// The request body for provider `name` from its schema text: `(body,
/// the leaf values in its input, where it came from)`. A JSON Schema gives
/// [`schema::sample`]; other JSON is a sample with every string blanked.
/// When that is an object with an `input` key, its `input` is the input;
/// the body is `{"input": <input>, "providername": "<name>"}`, pretty.
pub(crate) fn body_from_schema(name: &str, schema: Option<&str>) -> (String, usize, Filled) {
    let Some(text) = schema.map(str::trim) else {
        return (body_of(name, Json::Obj(Vec::new())), 0, Filled::Empty);
    };
    let Some(parsed) = Json::parse(text) else {
        return (text.to_string(), 0, Filled::Text);
    };
    let (value, filled) = if schema::is_json_schema(&parsed) {
        (schema::sample(&parsed), Filled::Schema)
    } else {
        let (blank, _) = blank_strings(text);
        (Json::parse(&blank).unwrap_or(parsed), Filled::Sample)
    };
    let input = match value.get("input") {
        Some(i) => i.clone(),
        None => value,
    };
    let n = input.leaves();
    (body_of(name, input), n, filled)
}

fn body_of(name: &str, input: Json) -> String {
    let body = Json::Obj(vec![
        ("input".into(), input),
        ("providername".into(), Json::Str(name.to_string())),
    ]);
    pretty(&body.to_text())
}

/// Whether `url`'s last path segment is `runprovider` (any case; a
/// trailing `/`, the query and the fragment ignored).
pub(crate) fn is_runprovider(url: &str) -> bool {
    let path = url.trim().split(['?', '#']).next().unwrap_or("");
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("runprovider"))
}

fn pretty(src: &str) -> String {
    crate::json::pretty(src).map_or_else(|| src.to_string(), |p| p.text)
}

/// `s` cut to `max` characters with `...` (a long value - the security
/// context - is never drawn whole).
pub(crate) fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.to_string(),
    }
}

/// `conn` as a status line may show it: a URL's user info masked.
fn conn_label(conn: &str) -> String {
    match (conn.find("://"), conn.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}***{}", &conn[..s + 3], &conn[at..]),
        _ => conn.to_string(),
    }
}

/// Where the runprovider request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// Open in request tab `i`.
    Slot(usize),
    /// Saved, not open: `(collection, request)`.
    Saved(usize, usize),
}

/// What an apply does to the request's own `<header>`.
pub(crate) enum HeaderSet {
    Keep,
    Set(String),
    Remove,
}

impl HttpTab {
    /// Hand the tab a Valkey reader (kludge-core's, over the Cloud hub):
    /// without one the providers row says the Cloud addon is needed.
    pub fn with_valkey(mut self, reader: Arc<dyn ValkeyReader>) -> Self {
        self.providers.reader = Some(reader);
        self
    }

    /// `[http.providers]` (from `config_changed`): keep the shared
    /// variable of every collection carrying the header in step with it.
    pub(crate) fn providers_config(&mut self, cfg: &ProvidersConfig) {
        self.providers.cfg = cfg.clone();
        self.sync_providers_collection();
    }

    /// Read the saved entries again (construction, `r`).
    pub(crate) fn load_provider_entries(&mut self) {
        self.providers.seen_gen = providers_generation();
        self.providers.entries = load_entries(&*self.kv);
    }

    /// The `[http.providers] collection` collection's index, by name (any
    /// case).
    pub(crate) fn providers_col(&self) -> Option<usize> {
        let want = self.providers.cfg.collection.trim();
        self.collections
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(want))
    }

    /// The collections carrying the shared header (`<h>: {{<h>}}`): the
    /// ones a provider was put into.
    fn provider_cols(&self) -> Vec<usize> {
        let header = self.providers.cfg.header.trim();
        if header.is_empty() {
            return Vec::new();
        }
        let placeholder = format!("{{{{{header}}}}}");
        (0..self.collections.len())
            .filter(|&i| {
                self.collections[i]
                    .headers
                    .iter()
                    .any(|h| h.key.eq_ignore_ascii_case(header) && h.value == placeholder)
            })
            .collect()
    }

    /// Give collection `col` the shared header (`<h>: {{<h>}}`, unless it
    /// has one of that name) and the variable `<h>` = the configured
    /// security context. Whether anything changed.
    fn provider_setup(&mut self, col: usize) -> bool {
        let header = self.providers.cfg.header.trim().to_string();
        let value = self.providers.cfg.security_context.clone();
        let Some(c) = self.collections.get_mut(col) else {
            return false;
        };
        if header.is_empty() {
            return false;
        }
        let mut changed = false;
        if !c
            .headers
            .iter()
            .any(|h| h.key.eq_ignore_ascii_case(&header))
        {
            c.headers.push(KvPair {
                key: header.clone(),
                value: format!("{{{{{header}}}}}"),
                enabled: true,
                secret: false,
            });
            changed = true;
        }
        match c.vars.iter_mut().find(|v| v.key == header) {
            Some(v) if v.value == value => {}
            Some(v) => {
                v.value = value;
                changed = true;
            }
            None => {
                c.vars.push(KvPair {
                    key: header,
                    value,
                    enabled: true,
                    secret: false,
                });
                changed = true;
            }
        }
        changed
    }

    /// Refresh the copy of the security context on every collection that
    /// carries the shared header; a store write only on a change.
    fn sync_providers_collection(&mut self) {
        for col in self.provider_cols() {
            if self.provider_setup(col)
                && let Err(e) = self.save_collection(col)
            {
                self.set_status(format!("providers: save failed: {e}"), StatusKind::Error);
            }
        }
        self.sync_coll_vars();
    }

    /// The headless runner: the shared variable from the config on every
    /// collection carrying the header (and the `[http.providers]
    /// collection`) when the row's copy is empty (in memory; nothing
    /// saved).
    pub(crate) fn providers_fill_headless(&mut self, cfg: &ProvidersConfig) {
        self.providers.cfg = cfg.clone();
        let mut cols = self.provider_cols();
        if let Some(c) = self.providers_col()
            && !cols.contains(&c)
        {
            cols.push(c);
        }
        let header = cfg.header.trim().to_string();
        if header.is_empty() {
            return;
        }
        for col in cols {
            let c = &mut self.collections[col];
            match c.vars.iter_mut().find(|v| v.key == header) {
                Some(v) if v.value.is_empty() => v.value = cfg.security_context.clone(),
                Some(_) => {}
                None => c.vars.push(KvPair {
                    key: header.clone(),
                    value: cfg.security_context.clone(),
                    enabled: true,
                    secret: false,
                }),
            }
        }
    }

    /// The runprovider request, without opening anything: the tab in
    /// front, another open tab (tab order), the first in the `[http.
    /// providers] collection` collection, the first in any collection.
    /// Only a tab showing a saved request counts (the header goes on its
    /// collection).
    fn find_provider_target(&self) -> Option<Target> {
        let saved = |r: Option<SidebarRef>| matches!(r, Some(SidebarRef::Request { .. }));
        if saved(self.current) && is_runprovider(&self.url) {
            return Some(Target::Slot(self.active_slot));
        }
        if let Some(i) = (0..self.slots.len()).find(|&i| {
            i != self.active_slot
                && saved(self.slots[i].current)
                && is_runprovider(&self.slots[i].url)
        }) {
            return Some(Target::Slot(i));
        }
        let first_in = |col: usize| {
            self.collections[col]
                .requests
                .iter()
                .position(|r| is_runprovider(&r.url))
                .map(|req| Target::Saved(col, req))
        };
        if let Some(t) = self.providers_col().and_then(first_in) {
            return Some(t);
        }
        (0..self.collections.len()).find_map(first_in)
    }

    /// The runprovider request, brought to the front (its tab, or opened in
    /// one): `(collection, request)`; `Err` = the status line for provider
    /// `name`.
    fn provider_target(&mut self, name: &str) -> Result<(usize, usize), String> {
        let none = || {
            format!(
                "provider {name}: no runprovider request open or in a collection - make one first (POST {{{{BASE}}}}/runprovider)"
            )
        };
        match self.find_provider_target().ok_or_else(none)? {
            Target::Slot(i) => {
                if i != self.active_slot {
                    self.switch_slot(i);
                    self.strip_touched = Some(std::time::Instant::now());
                }
            }
            Target::Saved(col, req) => {
                self.open_request_tab(col, req);
                if self.current != Some(SidebarRef::Request { col, req }) {
                    // `open_request_tab` said why (twelve tabs open).
                    let why = self.status.take().map(|(m, _)| m).unwrap_or_default();
                    return Err(format!("provider {name}: {why}"));
                }
            }
        }
        match self.current {
            Some(SidebarRef::Request { col, req }) => Ok((col, req)),
            _ => Err(none()),
        }
    }

    /// Put `body` into the runprovider request in front (`col`): JSON, the
    /// shared header on its collection, its own header as `header` says;
    /// marked modified when that changed anything (a hand edit's rule).
    fn apply_provider_body(&mut self, col: usize, body: String, header: HeaderSet) {
        self.apply_provider_body_to(col, body, header, true);
    }

    /// [`Self::apply_provider_body`]; `persist` false (the CLI's send)
    /// changes the collection in memory only - nothing is saved.
    pub(crate) fn apply_provider_body_to(
        &mut self,
        col: usize,
        body: String,
        header: HeaderSet,
        persist: bool,
    ) {
        if self.provider_setup(col) && persist {
            if let Err(e) = self.save_collection(col) {
                self.set_status(format!("providers: save failed: {e}"), StatusKind::Error);
            }
            self.sync_coll_vars();
        }
        let mut changed = self.body != body || self.body_kind != BodyKind::Json;
        self.body = body;
        self.body_kind = BodyKind::Json;
        let key = self.providers.cfg.header.trim().to_string();
        if !key.is_empty() {
            let own = self
                .headers
                .iter()
                .position(|h| h.key.eq_ignore_ascii_case(&key));
            match (header, own) {
                (HeaderSet::Keep, _) | (HeaderSet::Remove, None) => {}
                (HeaderSet::Remove, Some(i)) => {
                    self.headers.remove(i);
                    self.headers_cursor = self
                        .headers_cursor
                        .min(self.headers.len().saturating_sub(1));
                    changed = true;
                }
                (HeaderSet::Set(v), Some(i)) => {
                    let h = &mut self.headers[i];
                    if h.value != v || !h.enabled {
                        h.value = v;
                        h.enabled = true;
                        changed = true;
                    }
                }
                (HeaderSet::Set(v), None) => {
                    self.headers.push(KvPair {
                        key,
                        value: v,
                        enabled: true,
                        secret: false,
                    });
                    changed = true;
                }
            }
        }
        if changed {
            self.dirty = true;
            self.strip_touched = Some(std::time::Instant::now());
        }
    }

    /// Why the checkbox can't work, if it can't.
    fn providers_unavailable(&self) -> Option<String> {
        if self.providers.reader.is_none() {
            return Some("needs the Cloud addon".into());
        }
        let missing = self.providers.cfg.missing();
        (!missing.is_empty()).then(|| format!("set [http.providers] {}", missing.join(", ")))
    }

    /// The provider names as the row lists them (one `SCAN <prefix>*`,
    /// waited on: the CLI), each with whether it has a saved entry.
    pub(crate) fn provider_names_blocking(&mut self) -> Result<Vec<(String, bool)>, String> {
        if let Some(why) = self.providers_unavailable() {
            return Err(format!("providers ({why})"));
        }
        let Some(reader) = self.providers.reader.clone() else {
            return Err("providers (needs the Cloud addon)".into());
        };
        self.load_provider_entries();
        let cfg = &self.providers.cfg;
        reader.set_profile(&self.app_profile);
        let keys = reader
            .scan(cfg.valkey.trim(), &format!("{}*", cfg.prefix))
            .recv()
            .map_err(|_| "providers: the reader stopped".to_string())?
            .map_err(|e| format!("providers: {e}"))?;
        Ok(provider_names(&keys, &cfg.prefix)
            .into_iter()
            .map(|n| {
                let saved = self.providers.entries.contains_key(&n);
                (n, saved)
            })
            .collect())
    }

    /// The body `Enter` on provider `name` puts in, waited on (the CLI):
    /// its saved entry's (and that entry's header), else one built from
    /// its schema. `(body, header, source)`, the source `saved`, `schema`,
    /// `sample`, `text` or `empty` ([`Filled`]).
    pub(crate) fn provider_body_blocking(
        &mut self,
        name: &str,
    ) -> Result<(String, HeaderSet, &'static str), String> {
        self.load_provider_entries();
        if let Some(e) = self.providers.entries.get(name).cloned() {
            let header = match e.header {
                Some(v) => HeaderSet::Set(v),
                None => HeaderSet::Remove,
            };
            return Ok((e.body, header, "saved"));
        }
        if let Some(why) = self.providers_unavailable() {
            return Err(format!("provider {name} ({why})"));
        }
        let Some(reader) = self.providers.reader.clone() else {
            return Err(format!("provider {name} (needs the Cloud addon)"));
        };
        reader.set_profile(&self.app_profile);
        let schema = read_schema_blocking(&*reader, &self.providers.cfg, name)
            .map_err(|e| format!("provider {name}: {e}"))?;
        let (body, _, filled) = body_from_schema(name, schema.as_deref());
        let source = match filled {
            Filled::Schema => "schema",
            Filled::Sample => "sample",
            Filled::Text => "text",
            Filled::Empty => "empty",
        };
        Ok((body, HeaderSet::Keep, source))
    }

    /// `m` / `Enter` on the providers row.
    fn toggle_providers(&mut self) {
        if let Some(why) = self.providers_unavailable() {
            self.set_status(format!("providers: {why}"), StatusKind::Error);
            return;
        }
        if self.providers.on {
            self.providers.on = false;
            self.providers.cursor = Some(0);
            self.set_status("providers: off".into(), StatusKind::Info);
            return;
        }
        self.providers.on = true;
        self.providers.refilter();
        self.sync_providers_collection();
        self.list_providers();
    }

    /// SCAN `<prefix>*` (on, `r`); the saved entries read again.
    fn list_providers(&mut self) {
        let Some(reader) = self.providers.reader.clone() else {
            return;
        };
        self.load_provider_entries();
        let cfg = &self.providers.cfg;
        let pattern = format!("{}*", cfg.prefix);
        let conn = cfg.valkey.trim().to_string();
        reader.set_profile(&self.app_profile);
        self.providers.listing = Some(reader.scan(&conn, &pattern));
        self.set_status(
            format!("providers: listing {pattern} on {}...", conn_label(&conn)),
            StatusKind::Info,
        );
    }

    /// `Enter` on shown row `i`: the provider's entry into the runprovider
    /// request, or read its schema for a sample.
    fn open_provider(&mut self, i: usize) {
        let Some(name) = self.providers.shown_name(i).map(str::to_string) else {
            return;
        };
        if self.providers.reading.is_some() {
            self.set_status(
                "providers: a schema read is in flight".into(),
                StatusKind::Info,
            );
            return;
        }
        // No request to fill: say so before reading Valkey.
        let (col, _) = match self.provider_target(&name) {
            Ok(t) => t,
            Err(e) => {
                self.set_status(e, StatusKind::Error);
                return;
            }
        };
        if let Some(e) = self.providers.entries.get(&name).cloned() {
            let header = match e.header {
                Some(v) => HeaderSet::Set(v),
                None => HeaderSet::Remove,
            };
            self.apply_provider_body(col, e.body, header);
            self.set_status(
                format!("provider {name}: body from the saved entry"),
                StatusKind::Info,
            );
            return;
        }
        let Some(reader) = self.providers.reader.clone() else {
            return;
        };
        let base = format!("{}{name}", self.providers.cfg.prefix);
        reader.set_profile(&self.app_profile);
        let rx = reader.key_type(self.providers.cfg.valkey.trim(), &base);
        self.set_status(
            format!("provider {name}: reading {base}..."),
            StatusKind::Info,
        );
        self.providers.reading = Some(SchemaRead {
            name,
            base,
            step: Step::Type(rx),
        });
    }

    /// The schema read finished: its sample into the runprovider request
    /// (found again: the tabs may have moved meanwhile).
    fn fill_from_schema(&mut self, name: &str, schema: Option<&str>) {
        let (col, _) = match self.provider_target(name) {
            Ok(t) => t,
            Err(e) => {
                self.set_status(e, StatusKind::Error);
                return;
            }
        };
        let (body, n, filled) = body_from_schema(name, schema);
        self.apply_provider_body(col, body, HeaderSet::Keep);
        let cfg = &self.providers.cfg;
        let msg = match filled {
            Filled::Empty => format!(
                "provider {name}: no {} under {}{name} - empty input",
                cfg.schema_field, cfg.prefix
            ),
            Filled::Text => format!(
                "provider {name}: {} is not JSON - put in as text",
                cfg.schema_field
            ),
            Filled::Schema | Filled::Sample => format!(
                "provider {name}: body from the schema ({n} fields; s saves it as the entry)"
            ),
        };
        self.set_status(msg, StatusKind::Info);
    }

    /// `s` on shown row `i`: the runprovider request's current body (and
    /// its own `<header>`) saved as the provider's entry.
    fn save_provider_entry(&mut self, i: usize) {
        let Some(name) = self.providers.shown_name(i).map(str::to_string) else {
            return;
        };
        let Some(target) = self.find_provider_target() else {
            self.set_status(
                format!(
                    "provider {name}: no runprovider request open or in a collection - make one first (POST {{{{BASE}}}}/runprovider)"
                ),
                StatusKind::Error,
            );
            return;
        };
        let (body, headers) = match target {
            Target::Slot(s) if s == self.active_slot => (self.body.clone(), self.headers.clone()),
            Target::Slot(s) => (self.slots[s].body.clone(), self.slots[s].headers.clone()),
            Target::Saved(c, r) => {
                let r = &self.collections[c].requests[r];
                (r.body.clone(), r.headers.clone())
            }
        };
        let key = self.providers.cfg.header.trim();
        let header = (!key.is_empty())
            .then(|| {
                headers
                    .iter()
                    .find(|h| h.enabled && h.key.eq_ignore_ascii_case(key))
                    .map(|h| h.value.clone())
            })
            .flatten();
        let entry = ProviderEntry {
            v: 1,
            name: name.clone(),
            body,
            header,
            saved_at: now_secs(),
        };
        let bytes = match serde_json::to_vec(&entry) {
            Ok(b) => b,
            Err(e) => {
                self.set_status(format!("provider {name}: {e}"), StatusKind::Error);
                return;
            }
        };
        if let Err(e) = self.kv.put(TREE_PROVIDERS, name.as_bytes(), &bytes) {
            self.set_status(
                format!("provider {name}: save failed: {e}"),
                StatusKind::Error,
            );
            return;
        }
        let _ = self.kv.flush();
        bump_providers();
        let n = entry.body.len();
        self.providers.entries.insert(name.clone(), entry);
        self.set_status(
            format!("provider {name}: entry saved ({n} bytes)"),
            StatusKind::Info,
        );
    }

    /// `d` on shown row `i`: ask before deleting the provider's entry.
    fn ask_delete_provider_entry(&mut self, i: usize) {
        let Some(name) = self.providers.shown_name(i).map(str::to_string) else {
            return;
        };
        if !self.providers.entries.contains_key(&name) {
            self.set_status(format!("provider {name}: no saved entry"), StatusKind::Info);
            return;
        }
        self.prompt = Some(Prompt::ProviderDelete(name));
    }

    /// `y` on the delete question.
    pub(crate) fn delete_provider_entry(&mut self, name: &str) {
        if let Err(e) = self.kv.delete(TREE_PROVIDERS, name.as_bytes()) {
            self.set_status(
                format!("provider {name}: delete failed: {e}"),
                StatusKind::Error,
            );
            return;
        }
        let _ = self.kv.flush();
        bump_providers();
        self.providers.entries.remove(name);
        self.set_status(format!("provider {name}: entry deleted"), StatusKind::Info);
    }

    /// Whether the `/` filter is being typed (it owns every key).
    pub(crate) fn providers_typing(&self) -> bool {
        self.providers.query.is_some()
    }

    /// A key while the `/` filter is typed: text narrows, `Enter` keeps,
    /// `Esc` clears.
    pub(crate) fn providers_query_key(&mut self, code: KeyCode) {
        let p = &mut self.providers;
        let Some(q) = p.query.as_mut() else {
            return;
        };
        match code {
            KeyCode::Char(c) => q.push(c),
            KeyCode::Backspace => {
                q.pop();
            }
            KeyCode::Enter => {
                p.filter = p.query.take().unwrap_or_default();
            }
            KeyCode::Esc => {
                p.query = None;
                p.filter.clear();
            }
            _ => return,
        }
        p.refilter();
    }

    /// A key in the Collections view: the providers block's, when it has
    /// the cursor (every key but the area / global ones), or `k` on the
    /// tree's first row. `true` when it took the key.
    pub(crate) fn providers_key(&mut self, key: KeyEvent) -> bool {
        let Some(at) = self.providers.cursor else {
            let tree_rows = self.tree_rows().len();
            let up = matches!(key.code, KeyCode::Char('k') | KeyCode::Up);
            let down = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
            if (up && self.sidebar_cursor == 0) || (tree_rows == 0 && (up || down)) {
                self.providers.cursor = Some(self.providers.rows() - 1);
                return true;
            }
            return false;
        };
        let last = self.providers.rows() - 1;
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if at < last {
                    self.providers.cursor = Some(at + 1);
                } else if !self.tree_rows().is_empty() {
                    self.providers.cursor = None;
                    self.sidebar_cursor = 0;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => self.providers.cursor = Some(at.saturating_sub(1)),
            KeyCode::Char('g') | KeyCode::Home => self.providers.cursor = Some(0),
            KeyCode::Char('G') | KeyCode::End => self.providers.cursor = Some(last),
            KeyCode::Char('m') | KeyCode::Enter if at == 0 => self.toggle_providers(),
            KeyCode::Char('r' | 'R') => {
                if self.providers.on && self.providers_unavailable().is_none() {
                    self.list_providers();
                } else {
                    self.set_status("providers: off (m turns it on)".into(), StatusKind::Info);
                }
            }
            KeyCode::Char('/') => {
                if self.providers.on {
                    self.providers.query = Some(self.providers.filter.clone());
                } else {
                    self.set_status("providers: off (m turns it on)".into(), StatusKind::Info);
                }
            }
            KeyCode::Esc if !self.providers.filter.is_empty() => {
                self.providers.filter.clear();
                self.providers.refilter();
            }
            KeyCode::Enter | KeyCode::Char('l' | 'o') | KeyCode::Right if at > 0 => {
                self.open_provider(at - 1)
            }
            KeyCode::Char('s') if at > 0 => self.save_provider_entry(at - 1),
            KeyCode::Char('d') if at > 0 => self.ask_delete_provider_entry(at - 1),
            // The area keys and the tab's globals still work here (passed
            // on, not bound: the tab's own arms handle them).
            KeyCode::Char(c) if PASS_KEYS.contains(c) => return false,
            KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab => return false,
            _ => {}
        }
        true
    }

    /// Merge the listing and the schema reads. Whether anything changed.
    pub(crate) fn poll_providers(&mut self) -> bool {
        // An entry written anywhere in this process (`kludge http
        // providers save` through the server, another session's `s`).
        let mut changed = self.providers.seen_gen != providers_generation();
        if changed {
            self.load_provider_entries();
        }
        if let Some(rx) = &self.providers.listing {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.providers.listing = None;
                    changed = true;
                }
                Ok(r) => {
                    self.providers.listing = None;
                    changed = true;
                    match r {
                        Ok(keys) => {
                            let prefix = self.providers.cfg.prefix.clone();
                            self.providers.names = provider_names(&keys, &prefix);
                            self.providers.refilter();
                            let n = self.providers.names.len();
                            self.set_status(
                                format!("providers: {n} under {prefix}"),
                                StatusKind::Info,
                            );
                        }
                        Err(e) => self.set_status(format!("providers: {e}"), StatusKind::Error),
                    }
                }
            }
        }
        changed | self.poll_schema()
    }

    fn poll_schema(&mut self) -> bool {
        let Some(mut read) = self.providers.reading.take() else {
            return false;
        };
        let Some(reader) = self.providers.reader.clone() else {
            return false;
        };
        fn recv<T>(rx: &Reply<T>) -> Option<Result<T, String>> {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the reader stopped".into())),
                Ok(r) => Some(r),
            }
        }
        let got = match &read.step {
            Step::Type(rx) => recv(rx).map(|r| r.map(Got::Type)),
            Step::Hget(rx) | Step::Get { rx, .. } => recv(rx).map(|r| r.map(Got::Value)),
        };
        let Some(got) = got else {
            self.providers.reading = Some(read);
            return false;
        };
        let field = self.providers.cfg.schema_field.clone();
        let conn = self.providers.cfg.valkey.trim().to_string();
        let next = match got {
            Err(e) => {
                self.set_status(format!("provider {}: {e}", read.name), StatusKind::Error);
                return true;
            }
            Ok(got) => match schema_after(&*reader, &conn, &read.base, &field, &read.step, got) {
                After::Read(step) => step,
                After::Done(v) => {
                    self.fill_from_schema(&read.name, v.as_deref());
                    return true;
                }
            },
        };
        read.step = next;
        self.providers.reading = Some(read);
        true
    }

    /// Draw the block at the top of the Collections view; the area left
    /// for the tree.
    pub(crate) fn render_providers(&mut self, frame: &mut Frame, area: Rect) -> Rect {
        if area.height < 3 {
            return area;
        }
        let focused = self.focused == Pane::Sidebar;
        let sel = |on: bool| {
            if on && focused {
                Style::default()
                    .bg(Color::LightMagenta)
                    .fg(Color::Black)
                    .bold()
            } else if on {
                Style::default().bg(Color::DarkGray).fg(Color::Gray)
            } else {
                Style::default()
            }
        };
        let p = &self.providers;
        let cursor = p.cursor;
        // The children get at most half the sidebar; they scroll.
        let room = (area.height / 2).saturating_sub(1).max(1) as usize;
        let children = if p.on {
            p.shown
                .len()
                .max(usize::from(p.listing.is_some() && p.names.is_empty()))
                .min(room)
        } else {
            0
        };
        if let Some(c) = cursor.filter(|c| *c > 0) {
            let i = c - 1;
            if i < self.providers.top {
                self.providers.top = i;
            } else if i >= self.providers.top + children.max(1) {
                self.providers.top = i + 1 - children.max(1);
            }
        }
        let p = &self.providers;
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines = Vec::with_capacity(1 + children);
        let head = match self.providers_unavailable() {
            Some(why) => Line::from(vec![
                Span::styled("[ ] providers", sel(cursor == Some(0)).fg(Color::DarkGray)),
                Span::styled(format!(" ({why})"), dim),
            ]),
            None => {
                let mut v = vec![Span::styled(
                    if p.on {
                        "[x] providers"
                    } else {
                        "[ ] providers"
                    },
                    sel(cursor == Some(0)).fg(Color::LightYellow),
                )];
                let needle = p.needle();
                if p.on && p.listing.is_some() {
                    v.push(Span::styled("  listing...", dim));
                } else if p.on && (p.query.is_some() || !needle.is_empty()) {
                    v.push(Span::styled(
                        format!("  {} of {}  ", p.shown.len(), p.names.len()),
                        dim,
                    ));
                    v.push(Span::styled(
                        format!("/{}", cut(needle, 40)),
                        Style::default().fg(Color::LightCyan),
                    ));
                    if p.query.is_some() {
                        v.push(kludge_tab_api::cursor_mark());
                    }
                } else if p.on {
                    v.push(Span::styled(format!("  ({})", p.names.len()), dim));
                }
                Line::from(v)
            }
        };
        lines.push(head);
        if p.on {
            for (row, &n) in p.shown.iter().enumerate().skip(p.top).take(children) {
                let name = &p.names[n];
                let saved = p.entries.contains_key(name);
                let mark = if saved { "[x] " } else { "[ ] " };
                let style = sel(cursor == Some(row + 1));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        format!("{mark}{name}"),
                        style.fg(if saved {
                            Color::LightGreen
                        } else {
                            Color::Gray
                        }),
                    ),
                ]));
            }
        }
        let h = (lines.len() as u16).min(area.height);
        let block = Rect { height: h, ..area };
        if self.providers.query.is_some() {
            kludge_tab_api::place_cursor_at_mark(frame, block, &lines, false);
        }
        frame.render_widget(Paragraph::new(lines), block);
        Rect {
            y: area.y + h,
            height: area.height - h,
            ..area
        }
    }

    /// The glyph guard's providers states (kludge-core), over a mock
    /// reader: `off`, `list` (three providers, one with an entry, the
    /// cursor on the first), `filter` (`/add` typed), `delete` (the
    /// entry's delete question), `unconfigured`.
    pub fn show_providers_sample(&mut self, which: &str) {
        let m = Arc::new(kludge_tab_api::MockValkeyReader::new());
        for name in ["RepAvailability", "AddressValidation", "getMarketMovers"] {
            m.set_string(
                &format!("sample:{name}:schema"),
                "{\"type\": \"object\", \"properties\": {\"a\": {\"type\": \"string\"}}}",
            );
        }
        self.providers = ProvidersState {
            reader: Some(m),
            seen_gen: providers_generation(),
            ..ProvidersState::default()
        };
        self.prompt = None;
        let cfg = match which {
            "unconfigured" => ProvidersConfig::default(),
            _ => ProvidersConfig {
                valkey: "sample".into(),
                prefix: "sample:".into(),
                ..ProvidersConfig::default()
            },
        };
        self.providers_config(&cfg);
        self.focused = Pane::Sidebar;
        self.side_view = crate::profiles::SideView::Collections;
        self.providers.cursor = Some(0);
        if matches!(which, "list" | "filter" | "delete") {
            self.toggle_providers();
            for _ in 0..4 {
                self.poll_providers();
            }
            // In memory only: the sample writes nothing.
            self.providers.entries.insert(
                "AddressValidation".into(),
                ProviderEntry {
                    v: 1,
                    name: "AddressValidation".into(),
                    body: "{}".into(),
                    header: None,
                    saved_at: 0,
                },
            );
            self.providers.cursor = Some(1);
        }
        match which {
            "filter" => {
                self.providers.query = Some("add".into());
                self.providers.refilter();
            }
            "delete" => self.prompt = Some(Prompt::ProviderDelete("AddressValidation".into())),
            _ => {}
        }
    }

    /// The `?` modal's providers section.
    pub(crate) fn providers_help() -> HelpSection {
        HelpSection {
            title: "HTTP - providers",
            bindings: HTTP_PROVIDERS_HERE
                .iter()
                .map(|(k, _, full)| (*k, *full))
                .collect(),
        }
    }
}

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;
