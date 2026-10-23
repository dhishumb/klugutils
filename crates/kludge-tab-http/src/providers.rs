//! The sidebar's providers checkbox (`[http.providers]`): provider names
//! read from Valkey, each saved as a request to the one `runprovider`
//! endpoint.
//!
//! ```text
//! +- Collections | Profiles --------+
//! | [x] providers  (3)              |
//! |   [x] AddressValidation         |
//! |   [ ] RepAvailability           |
//! |   [ ] getMarketMovers           |
//! | + api  (4)                      |
//! ```
//!
//! The block sits above the collections tree with a cursor of its own
//! (`ProvidersState::cursor`; `None` = the tree has it): `k` on the tree's
//! first row goes up into it, `j` past its last row comes back. `m` /
//! `Enter` on the providers row toggles it; on lists the keys
//! (`SCAN <prefix>*` through the session's [`ValkeyReader`]), one child row
//! per provider name - the text after the prefix up to the next `:` or `/`
//! - marked `[x]` when the `providers` collection has a request of that
//! name. `r` (or `R`) lists again. `Enter` on an unsaved provider reads its
//! sample body (`TYPE <prefix><name>`: a hash -> `HGET .. <schema_field>`,
//! else `GET <prefix><name>:<schema_field>`, then `/<schema_field>`) and
//! saves a `POST <url>` request whose body is `{"input": <the sample with
//! every string blanked>, "providername": "<name>"}`, then opens it; on a
//! saved one it opens the request without reading Valkey. `<url>` is
//! `[http.providers] url`, or, when that is empty, the URL of the
//! collection's runprovider request (`template_url`); with neither,
//! nothing is read or saved and the status line says so.
//!
//! The shared header: the `providers` collection carries a collection-level
//! header `<header>: {{<header>}}` and a collection variable `<header>`
//! whose value is `[http.providers] security_context` (the config is the
//! source: the copy on the row is refreshed on `config_changed` and on
//! every toggle-on, so the headless runner resolves it too). A request
//! overrides it by setting the same header itself (inheritance: the
//! request's wins). The value never reaches a status line.
//!
//! The listing and the reads run on the reader's worker; `poll` merges
//! them (`poll_providers`), never `render`.

use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use crossterm::event::{KeyCode, KeyEvent};
use kludge_config::ProvidersConfig;
use kludge_tab_api::valkey::{Reply, ValkeyReader};
use kludge_tab_api::{HelpSection, HereKey};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{BodyKind, HttpTab, KvPair, Pane, StatusKind};

/// The `?` Here table while the providers block has the cursor.
pub(crate) const HTTP_PROVIDERS_HERE: &[HereKey] = &[
    (
        "j / k",
        "move",
        "Rows of the providers list; k on the tree's first row comes up here, j past the last goes back",
    ),
    (
        "m / Enter",
        "toggle",
        "On the providers row: list the providers from Valkey ([http.providers]), or collapse the list",
    ),
    (
        "Enter / l / o",
        "open / save",
        "A provider: open its saved request, or read its sample body from Valkey and save a new request (strings blanked) to fill in",
    ),
    (
        "r",
        "list again",
        "Read the provider keys from Valkey again",
    ),
    (
        "security_context",
        "shared",
        "security_context comes from [http.providers] security_context; to override for one request, set the header on the request",
    ),
    ("] / [", "area", "Leave the sidebar"),
];

/// Keys the providers block hands on to the tab: the area keys (`] [`),
/// the request tabs (`} { x`), send / save (`s S`), new collection (`A`),
/// the sidebar views (`H L E C`), the URL yank (`Y`) and history (`'`).
const PASS_KEYS: &str = "][}{xsSAHLECY'";

/// A provider's sample body, being read.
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

/// The providers block's per-session state.
#[derive(Default)]
pub(crate) struct ProvidersState {
    /// The checkbox.
    pub(crate) on: bool,
    /// `Some(0)` = the providers row, `Some(i + 1)` = provider `i`; `None`
    /// = the collections tree has the cursor.
    pub(crate) cursor: Option<usize>,
    /// The provider names of the last listing, sorted.
    pub(crate) names: Vec<String>,
    pub(crate) cfg: ProvidersConfig,
    pub(crate) reader: Option<Arc<dyn ValkeyReader>>,
    listing: Option<Reply<Vec<String>>>,
    reading: Option<SchemaRead>,
    /// The first child row drawn (scrolling).
    top: usize,
}

impl ProvidersState {
    /// Rows in the block: the providers row, then (on) one per provider.
    fn rows(&self) -> usize {
        1 + if self.on { self.names.len() } else { 0 }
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

/// The request body for provider `name` from its schema text: `(body,
/// sample for the docs, blanked string count, whether it was JSON)`.
pub(crate) fn body_from_schema(name: &str, schema: Option<&str>) -> (String, String, usize, bool) {
    let quoted = serde_json::to_string(name).unwrap_or_else(|_| format!("\"{name}\""));
    let Some(text) = schema.map(str::trim) else {
        let body = format!("{{\"input\": {{}}, \"providername\": {quoted}}}");
        return (pretty(&body), String::new(), 0, true);
    };
    if crate::json::error_at(text).is_some() {
        return (text.to_string(), text.to_string(), 0, false);
    }
    let input = match crate::json::value_range(text, &[crate::asserts::Seg::Key("input".into())]) {
        Some((s, e)) if text[s..e].starts_with('{') => &text[s..e],
        _ => text,
    };
    let (blank, n) = blank_strings(input);
    let body = format!("{{\"input\": {blank}, \"providername\": {quoted}}}");
    (pretty(&body), pretty(input), n, true)
}

/// The URL of `collection`'s template request, for a provider request when
/// `[http.providers] url` is empty: the first request whose URL's last
/// path segment is `runprovider` (any case, a trailing `/`, query and
/// fragment ignored), else the first whose name contains `runprovider`
/// (any case), else the first request. Requests with a blank URL are
/// skipped; `None` when no request has one.
pub(crate) fn template_url(collection: &crate::Collection) -> Option<String> {
    let with_url = || {
        collection
            .requests
            .iter()
            .filter(|r| !r.url.trim().is_empty())
    };
    let last_segment = |url: &str| {
        let path = url.trim().split(['?', '#']).next().unwrap_or("");
        path.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_lowercase()
    };
    with_url()
        .find(|r| last_segment(&r.url) == "runprovider")
        .or_else(|| with_url().find(|r| r.name.to_lowercase().contains("runprovider")))
        .or_else(|| with_url().next())
        .map(|r| r.url.trim().to_string())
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

impl HttpTab {
    /// Hand the tab a Valkey reader (kludge-core's, over the Cloud hub):
    /// without one the providers row says the Cloud addon is needed.
    pub fn with_valkey(mut self, reader: Arc<dyn ValkeyReader>) -> Self {
        self.providers.reader = Some(reader);
        self
    }

    /// `[http.providers]` (from `config_changed`): keep the providers
    /// collection's shared variable in step with it.
    pub(crate) fn providers_config(&mut self, cfg: &ProvidersConfig) {
        self.providers.cfg = cfg.clone();
        self.sync_providers_collection();
    }

    /// The providers collection's index, by name (any case).
    pub(crate) fn providers_col(&self) -> Option<usize> {
        let want = self.providers.cfg.collection.trim();
        self.collections
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(want))
    }

    /// The saved request of provider `name`: `(collection, request)`.
    fn provider_request(&self, name: &str) -> Option<(usize, usize)> {
        let col = self.providers_col()?;
        let req = self.collections[col]
            .requests
            .iter()
            .position(|r| r.name == name)?;
        Some((col, req))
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

    /// Refresh the providers collection's copy of the security context
    /// (and its header) when it exists; a store write only on a change.
    fn sync_providers_collection(&mut self) {
        let Some(col) = self.providers_col() else {
            return;
        };
        if self.provider_setup(col)
            && let Err(e) = self.save_collection(col)
        {
            self.set_status(format!("providers: save failed: {e}"), StatusKind::Error);
        }
        self.sync_coll_vars();
    }

    /// The headless runner: the providers collection's variable from the
    /// config when the row's copy is empty (in memory; nothing saved).
    pub(crate) fn providers_fill_headless(&mut self, cfg: &ProvidersConfig) {
        self.providers.cfg = cfg.clone();
        let Some(col) = self.providers_col() else {
            return;
        };
        let header = cfg.header.trim().to_string();
        let c = &mut self.collections[col];
        match c.vars.iter_mut().find(|v| v.key == header) {
            Some(v) if v.value.is_empty() => v.value = cfg.security_context.clone(),
            Some(_) => {}
            None if !header.is_empty() => c.vars.push(KvPair {
                key: header,
                value: cfg.security_context.clone(),
                enabled: true,
                secret: false,
            }),
            None => {}
        }
    }

    /// The URL a new provider request gets: `[http.providers] url` when
    /// set, else the providers collection's template request's
    /// (`template_url`); `Err` = the status line for provider `name`.
    fn provider_url(&self, name: &str) -> Result<String, String> {
        let cfg = &self.providers.cfg;
        let url = cfg.url.trim();
        if !url.is_empty() {
            return Ok(url.to_string());
        }
        self.providers_col()
            .and_then(|c| template_url(&self.collections[c]))
            .ok_or_else(|| {
                format!(
                    "provider {name}: no URL - set [http.providers] url, or put the runprovider request in the {} collection first",
                    cfg.collection.trim()
                )
            })
    }

    /// Why the checkbox can't work, if it can't.
    fn providers_unavailable(&self) -> Option<String> {
        if self.providers.reader.is_none() {
            return Some("needs the Cloud addon".into());
        }
        let missing = self.providers.cfg.missing();
        (!missing.is_empty()).then(|| format!("set [http.providers] {}", missing.join(", ")))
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
        self.sync_providers_collection();
        self.list_providers();
    }

    /// SCAN `<prefix>*` (on, `r`).
    fn list_providers(&mut self) {
        let Some(reader) = self.providers.reader.clone() else {
            return;
        };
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

    /// `Enter` on provider `i`: open its request, or read its schema.
    fn open_provider(&mut self, i: usize) {
        let Some(name) = self.providers.names.get(i).cloned() else {
            return;
        };
        if let Some((col, req)) = self.provider_request(&name) {
            self.open_request_tab(col, req);
            self.set_status(format!("provider {name}: opened"), StatusKind::Info);
            return;
        }
        let Some(reader) = self.providers.reader.clone() else {
            return;
        };
        // No URL to save it to: say so before reading Valkey.
        if let Err(e) = self.provider_url(&name) {
            self.set_status(e, StatusKind::Error);
            return;
        }
        if self.providers.reading.is_some() {
            self.set_status(
                "providers: a schema read is in flight".into(),
                StatusKind::Info,
            );
            return;
        }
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
            KeyCode::Enter | KeyCode::Char('l' | 'o') | KeyCode::Right if at > 0 => {
                self.open_provider(at - 1)
            }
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
        let mut changed = false;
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
                            self.providers.top = 0;
                            let n = self.providers.names.len();
                            if let Some(c) = self.providers.cursor {
                                self.providers.cursor = Some(c.min(self.providers.rows() - 1));
                            }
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
        let first_get = matches!(read.step, Step::Get { slash: false, .. });
        let next = match got {
            Err(e) => {
                self.set_status(format!("provider {}: {e}", read.name), StatusKind::Error);
                return true;
            }
            Ok(Got::Type(t)) if t == "hash" => {
                Step::Hget(reader.read(&conn, &read.base, Some(&field)))
            }
            Ok(Got::Type(_)) => Step::Get {
                slash: false,
                rx: reader.read(&conn, &format!("{}:{field}", read.base), None),
            },
            Ok(Got::Value(None)) if first_get => Step::Get {
                slash: true,
                rx: reader.read(&conn, &format!("{}/{field}", read.base), None),
            },
            Ok(Got::Value(v)) => {
                self.save_provider(&read.name, v.as_deref());
                return true;
            }
        };
        read.step = next;
        self.providers.reading = Some(read);
        true
    }

    /// Save provider `name`'s request (its body from `schema`) in the
    /// providers collection - created with the shared header and variable
    /// on the first save - and open it. Its URL is `provider_url`'s; with
    /// none, nothing is saved or created.
    fn save_provider(&mut self, name: &str, schema: Option<&str>) {
        let cfg = self.providers.cfg.clone();
        let url = match self.provider_url(name) {
            Ok(u) => u,
            Err(e) => {
                self.set_status(e, StatusKind::Error);
                return;
            }
        };
        let (body, sample, n, json) = body_from_schema(name, schema);
        let col = match self.providers_col() {
            Some(c) => c,
            None => {
                let c = crate::Collection {
                    name: cfg.collection.trim().to_string(),
                    ..crate::Collection::default()
                };
                self.collections.push(c);
                self.expanded.push(true);
                let i = self.collections.len() - 1;
                self.provider_setup(i);
                i
            }
        };
        self.provider_setup(col);
        let mut r = crate::import::blank_request(name, "POST");
        // Inherit (`blank_request` gives `None`, which inherits nothing):
        // the collection's or a folder's auth / token applies. The
        // template's own auth is not copied.
        r.auth.kind = crate::AuthKind::Inherit;
        r.url = url;
        r.body_kind = BodyKind::Json;
        r.body = body;
        r.notes = sample;
        self.collections[col].requests.push(r);
        if let Err(e) = self.save_collection(col) {
            self.collections[col].requests.pop();
            self.set_status(
                format!("provider {name}: save failed: {e}"),
                StatusKind::Error,
            );
            return;
        }
        // A new collection re-sorts the list: find both again by name.
        self.refresh_collections();
        let Some((col, req)) = self.provider_request(name) else {
            return;
        };
        if let Some(e) = self.expanded.get_mut(col) {
            *e = true;
        }
        self.open_request_tab(col, req);
        self.sync_coll_vars();
        let msg = match (schema, json) {
            (None, _) => format!(
                "provider {name}: no {} under {}{name} - saved with an empty input",
                cfg.schema_field, cfg.prefix
            ),
            (Some(_), false) => format!(
                "provider {name}: {} is not JSON - saved as text",
                cfg.schema_field
            ),
            (Some(_), true) => format!("provider {name}: {n} input field(s) to fill"),
        };
        self.set_status(msg, StatusKind::Info);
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
            p.names
                .len()
                .max(usize::from(p.listing.is_some()))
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
        let mut lines = Vec::with_capacity(1 + children);
        let head = match self.providers_unavailable() {
            Some(why) => Line::from(vec![
                Span::styled("[ ] providers", sel(cursor == Some(0)).fg(Color::DarkGray)),
                Span::styled(format!(" ({why})"), Style::default().fg(Color::DarkGray)),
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
                if p.on && p.listing.is_some() {
                    v.push(Span::styled(
                        "  listing...",
                        Style::default().fg(Color::DarkGray),
                    ));
                } else if p.on {
                    v.push(Span::styled(
                        format!("  ({})", p.names.len()),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                Line::from(v)
            }
        };
        lines.push(head);
        if p.on {
            for (i, name) in p.names.iter().enumerate().skip(p.top).take(children) {
                let saved = self.provider_request(name).is_some();
                let mark = if saved { "[x] " } else { "[ ] " };
                let style = sel(cursor == Some(i + 1));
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
        frame.render_widget(Paragraph::new(lines), Rect { height: h, ..area });
        Rect {
            y: area.y + h,
            height: area.height - h,
            ..area
        }
    }

    /// The glyph guard's providers states (kludge-core), over a mock
    /// reader: `off`, `list` (three providers, the cursor on the first),
    /// `unconfigured`.
    pub fn show_providers_sample(&mut self, which: &str) {
        let m = Arc::new(kludge_tab_api::MockValkeyReader::new());
        for name in ["RepAvailability", "AddressValidation", "getMarketMovers"] {
            m.set_string(
                &format!("sample:{name}:schema"),
                "{\"input\": {\"a\": \"b\"}}",
            );
        }
        self.providers = ProvidersState {
            reader: Some(m),
            ..ProvidersState::default()
        };
        let cfg = match which {
            "unconfigured" => ProvidersConfig::default(),
            _ => ProvidersConfig {
                url: "https://example.invalid/runprovider".into(),
                valkey: "sample".into(),
                prefix: "sample:".into(),
                ..ProvidersConfig::default()
            },
        };
        self.providers_config(&cfg);
        self.focused = Pane::Sidebar;
        self.side_view = crate::profiles::SideView::Collections;
        self.providers.cursor = Some(0);
        if which == "list" {
            self.toggle_providers();
            for _ in 0..4 {
                self.poll_providers();
            }
            self.providers.cursor = Some(1);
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
