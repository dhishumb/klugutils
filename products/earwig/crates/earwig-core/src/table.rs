//! Sorting, filtering and searching rows: the logic behind both the
//! session's query methods and the UI's tables, kept free of UI types.
//!
//! Filter syntax (per column, case-insensitive):
//! - `text`: the cell contains `text`
//! - `!text`: the cell does not contain `text`
//! - `>N`, `>=N`, `<N`, `<=N`, `=N`: numeric comparison against the
//!   column's sort value (bytes, port, duration in ms, level rank)
//!
//! Search: every whitespace-separated term must appear somewhere in the
//! row's search text.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::model::{
    AllocSite, Connection, Flow, FlowKind, FunctionTime, HeapTypeStat, LogRecord, Millis,
    ModuleTime,
};

/// A value to sort a column by.
#[derive(Clone, Debug, PartialEq)]
pub enum SortKey {
    Num(i64),
    Text(String),
    /// No value: sorts after everything else in either direction.
    Missing,
}

impl SortKey {
    fn num(&self) -> Option<i64> {
        match self {
            SortKey::Num(n) => Some(*n),
            _ => None,
        }
    }
}

fn cmp_keys(a: &SortKey, b: &SortKey) -> Ordering {
    match (a, b) {
        (SortKey::Num(x), SortKey::Num(y)) => x.cmp(y),
        (SortKey::Text(x), SortKey::Text(y)) => x.cmp(y),
        (SortKey::Num(_), SortKey::Text(_)) => Ordering::Less,
        (SortKey::Text(_), SortKey::Num(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    pub fn flip(self) -> SortDir {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }
}

/// Something that can be shown as a table row.
pub trait Tabular: Clone {
    type Column: Copy + Eq + Hash + Debug + Send + Sync + 'static;

    /// All columns, in display order.
    fn columns() -> &'static [Self::Column];
    fn column_title(col: Self::Column) -> &'static str;
    /// Stable identity, used to replace a row when an update arrives.
    fn row_id(&self) -> u64;
    /// Display text of a cell. `now_ms` is for columns that depend on the
    /// time (durations of open connections).
    fn cell(&self, col: Self::Column, now_ms: Millis) -> String;
    fn sort_key(&self, col: Self::Column, now_ms: Millis) -> SortKey;
    /// Text the free-text search looks in. Defaults to every cell.
    fn search_text(&self, now_ms: Millis) -> String {
        Self::columns()
            .iter()
            .map(|c| self.cell(*c, now_ms))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Bytes a [`TableData`] of these rows may hold (by
    /// [`Tabular::heap_bytes`]) before it drops detail from its oldest
    /// rows ([`Tabular::shed_detail`]), then the oldest rows. Unbounded by
    /// default: the row cap is the only bound.
    const BYTE_BUDGET: usize = usize::MAX;

    /// About how many bytes the row holds (its strings and buffers), for
    /// [`Tabular::BYTE_BUDGET`]. An estimate, cheap to compute.
    fn heap_bytes(&self) -> usize {
        0
    }

    /// Drop the row's bulky detail (bodies, previews), keeping what the
    /// table shows. Returns false when there was nothing to drop.
    fn shed_detail(&mut self) -> bool {
        false
    }

    /// When the row last changed, for tables that let go of rows nobody
    /// has updated for a day ([`TableData::expire`]). `None`: never.
    fn touched_ms(&self) -> Option<Millis> {
        None
    }
}

/// The length of an optional string.
pub(crate) fn opt_len(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, String::len)
}

/// Sort, per-column filters and search over a [`Tabular`] type.
#[derive(Clone, Debug, PartialEq)]
pub struct Query<C> {
    pub sort: Option<(C, SortDir)>,
    pub filters: Vec<(C, String)>,
    pub search: String,
}

impl<C> Default for Query<C> {
    fn default() -> Self {
        Query {
            sort: None,
            filters: Vec::new(),
            search: String::new(),
        }
    }
}

impl<C: Copy + Eq> Query<C> {
    pub fn sorted(mut self, col: C, dir: SortDir) -> Self {
        self.sort = Some((col, dir));
        self
    }

    pub fn filter(mut self, col: C, text: impl Into<String>) -> Self {
        self.set_filter(col, text);
        self
    }

    pub fn search(mut self, text: impl Into<String>) -> Self {
        self.search = text.into();
        self
    }

    /// Set (or, with empty text, remove) the filter on one column.
    pub fn set_filter(&mut self, col: C, text: impl Into<String>) {
        let text = text.into();
        self.filters.retain(|(c, _)| *c != col);
        if !text.trim().is_empty() {
            self.filters.push((col, text));
        }
    }

    /// Header click: sort by `col` ascending, or flip if already sorted by it.
    pub fn toggle_sort(&mut self, col: C) {
        self.sort = match self.sort {
            Some((c, dir)) if c == col => Some((c, dir.flip())),
            _ => Some((col, SortDir::Asc)),
        };
    }

    pub fn is_empty(&self) -> bool {
        self.filters.is_empty() && self.search.trim().is_empty()
    }
}

enum Matcher {
    Contains(String),
    NotContains(String),
    Cmp(Ordering, bool, i64),
}

fn matcher(text: &str) -> Matcher {
    let t = text.trim();
    let num = |s: &str| s.trim().parse::<i64>().ok();
    if let Some(n) = t.strip_prefix(">=").and_then(num) {
        return Matcher::Cmp(Ordering::Greater, true, n);
    }
    if let Some(n) = t.strip_prefix("<=").and_then(num) {
        return Matcher::Cmp(Ordering::Less, true, n);
    }
    if let Some(n) = t.strip_prefix('>').and_then(num) {
        return Matcher::Cmp(Ordering::Greater, false, n);
    }
    if let Some(n) = t.strip_prefix('<').and_then(num) {
        return Matcher::Cmp(Ordering::Less, false, n);
    }
    if let Some(n) = t.strip_prefix('=').and_then(num) {
        return Matcher::Cmp(Ordering::Equal, true, n);
    }
    if let Some(rest) = t.strip_prefix('!') {
        return Matcher::NotContains(rest.to_lowercase());
    }
    Matcher::Contains(t.to_lowercase())
}

impl Matcher {
    fn test<T: Tabular>(&self, row: &T, col: T::Column, now_ms: Millis) -> bool {
        match self {
            Matcher::Contains(s) => row.cell(col, now_ms).to_lowercase().contains(s),
            Matcher::NotContains(s) => !row.cell(col, now_ms).to_lowercase().contains(s),
            Matcher::Cmp(ord, or_equal, n) => match row.sort_key(col, now_ms).num() {
                Some(v) => {
                    let o = v.cmp(n);
                    o == *ord || (*or_equal && o == Ordering::Equal)
                }
                None => false,
            },
        }
    }
}

/// Indices of `rows` that pass `query`, in query order. Rows that compare
/// equal keep their original (arrival) order.
pub fn select<T: Tabular>(rows: &[T], query: &Query<T::Column>, now_ms: Millis) -> Vec<usize> {
    let matchers: Vec<(T::Column, Matcher)> = query
        .filters
        .iter()
        .map(|(c, t)| (*c, matcher(t)))
        .collect();
    let terms: Vec<String> = query
        .search
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut idx: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matchers.iter().all(|(c, m)| m.test(*r, *c, now_ms)))
        .filter(|(_, r)| {
            if terms.is_empty() {
                return true;
            }
            let hay = r.search_text(now_ms).to_lowercase();
            terms.iter().all(|t| hay.contains(t.as_str()))
        })
        .map(|(i, _)| i)
        .collect();
    if let Some((col, dir)) = query.sort {
        let keys: HashMap<usize, SortKey> = idx
            .iter()
            .map(|&i| (i, rows[i].sort_key(col, now_ms)))
            .collect();
        idx.sort_by(|a, b| {
            let (ka, kb) = (&keys[a], &keys[b]);
            match (ka, kb) {
                (SortKey::Missing, SortKey::Missing) => Ordering::Equal,
                (SortKey::Missing, _) => Ordering::Greater,
                (_, SortKey::Missing) => Ordering::Less,
                _ => match dir {
                    SortDir::Asc => cmp_keys(ka, kb),
                    SortDir::Desc => cmp_keys(kb, ka),
                },
            }
        });
    }
    idx
}

/// Rows keyed by [`Tabular::row_id`], in arrival order, capped in size:
/// at most `cap` rows, and at most [`Tabular::BYTE_BUDGET`] bytes (the
/// oldest rows lose their detail first, then go). [`TableData::dropped`]
/// and [`TableData::shed`] count what the bounds took, so a view can say
/// so.
#[derive(Clone, Debug)]
pub struct TableData<T: Tabular> {
    rows: Vec<T>,
    index: HashMap<u64, usize>,
    cap: usize,
    version: u64,
    layout: u64,
    /// [`Tabular::heap_bytes`] of every row (budgeted types only).
    bytes: usize,
    /// Rows before this index have had their detail dropped.
    shed_to: usize,
    dropped: u64,
    shed: u64,
}

impl<T: Tabular> TableData<T> {
    /// Keep at most `cap` rows; the oldest are dropped first.
    pub fn new(cap: usize) -> Self {
        TableData {
            rows: Vec::new(),
            index: HashMap::new(),
            cap: cap.max(1),
            version: 0,
            layout: 0,
            bytes: 0,
            shed_to: 0,
            dropped: 0,
            shed: 0,
        }
    }

    fn budgeted() -> bool {
        T::BYTE_BUDGET != usize::MAX
    }

    fn weight(row: &T) -> usize {
        if Self::budgeted() {
            row.heap_bytes() + std::mem::size_of::<T>()
        } else {
            0
        }
    }

    /// Insert a row, or replace the row with the same id. Returns true when
    /// the row is new.
    pub fn upsert(&mut self, row: T) -> bool {
        self.version += 1;
        let id = row.row_id();
        let w = Self::weight(&row);
        if let Some(&i) = self.index.get(&id) {
            self.bytes = self.bytes.saturating_sub(Self::weight(&self.rows[i])) + w;
            self.rows[i] = row;
            self.keep_budget();
            return false;
        }
        self.index.insert(id, self.rows.len());
        self.rows.push(row);
        self.bytes += w;
        if self.rows.len() > self.cap {
            self.drop_oldest((self.cap / 10).max(1));
        }
        self.keep_budget();
        true
    }

    /// Drop the `n` oldest rows.
    fn drop_oldest(&mut self, n: usize) {
        let n = n.min(self.rows.len());
        if n == 0 {
            return;
        }
        if Self::budgeted() {
            let gone: usize = self.rows[..n].iter().map(Self::weight).sum();
            self.bytes = self.bytes.saturating_sub(gone);
        }
        self.rows.drain(..n);
        self.shed_to = self.shed_to.saturating_sub(n);
        self.dropped += n as u64;
        self.reindex();
    }

    fn reindex(&mut self) {
        self.layout += 1;
        self.index = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.row_id(), i))
            .collect();
    }

    /// Over the byte budget: drop the detail of the oldest rows until
    /// under it, and when every row is down to its summary, the oldest
    /// rows.
    fn keep_budget(&mut self) {
        if self.bytes <= T::BYTE_BUDGET {
            return;
        }
        // Down to 90%, so this runs now and then rather than per row.
        let target = T::BYTE_BUDGET / 10 * 9;
        while self.bytes > target && self.shed_to < self.rows.len() {
            let i = self.shed_to;
            let before = Self::weight(&self.rows[i]);
            if self.rows[i].shed_detail() {
                self.shed += 1;
                self.bytes = self.bytes.saturating_sub(before) + Self::weight(&self.rows[i]);
            }
            self.shed_to += 1;
        }
        while self.bytes > target && self.rows.len() > 1 {
            self.drop_oldest((self.rows.len() / 10).max(1));
        }
    }

    /// Let go of the rows nobody has updated since `before_ms`
    /// ([`Tabular::touched_ms`]); returns how many went.
    pub fn expire(&mut self, before_ms: Millis) -> usize {
        let n = self.rows.len();
        self.rows
            .retain(|r| r.touched_ms().is_none_or(|t| t >= before_ms));
        let gone = n - self.rows.len();
        if gone > 0 {
            self.version += 1;
            self.dropped += gone as u64;
            self.shed_to = 0;
            self.bytes = self.rows.iter().map(Self::weight).sum();
            self.reindex();
            if self.rows.len() < self.rows.capacity() / 4 {
                self.rows.shrink_to_fit();
            }
        }
        gone
    }

    /// Remove the rows with these ids (the user's "remove this row"):
    /// their memory goes with them, and they are not counted as dropped.
    /// Returns how many went.
    pub fn remove(&mut self, ids: &std::collections::HashSet<u64>) -> usize {
        let n = self.rows.len();
        self.rows.retain(|r| !ids.contains(&r.row_id()));
        let gone = n - self.rows.len();
        if gone > 0 {
            self.version += 1;
            self.shed_to = 0;
            self.bytes = self.rows.iter().map(Self::weight).sum();
            self.reindex();
            if self.rows.len() < self.rows.capacity() / 4 {
                self.rows.shrink_to_fit();
            }
        }
        gone
    }

    pub fn clear(&mut self) {
        self.version += 1;
        self.layout += 1;
        self.rows = Vec::new();
        self.index = HashMap::new();
        self.bytes = 0;
        self.shed_to = 0;
    }

    /// Rows the bounds dropped (the row cap, the byte budget, the day
    /// unused): not counting [`TableData::clear`].
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The row cap.
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Rows whose detail the byte budget dropped.
    pub fn shed(&self) -> u64 {
        self.shed
    }

    /// The rows' [`Tabular::heap_bytes`] (0 for types without a budget).
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn rows(&self) -> &[T] {
        &self.rows
    }

    pub fn get(&self, id: u64) -> Option<&T> {
        self.index.get(&id).map(|&i| &self.rows[i])
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Changes on every upsert and clear; lets a view skip recomputing.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Changes when row indices shift (clear, or the oldest rows dropped
    /// at the cap). Indices from [`TableData::select`] are only valid for
    /// the layout they were computed under.
    pub fn layout(&self) -> u64 {
        self.layout
    }

    /// Indices of matching rows, in query order.
    pub fn select(&self, query: &Query<T::Column>, now_ms: Millis) -> Vec<usize> {
        select(&self.rows, query, now_ms)
    }

    /// Matching rows, cloned, in query order.
    pub fn query(&self, query: &Query<T::Column>, now_ms: Millis) -> Vec<T> {
        self.select(query, now_ms)
            .into_iter()
            .map(|i| self.rows[i].clone())
            .collect()
    }
}

/// Columns of the Connections table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnColumn {
    Time,
    Host,
    Port,
    Protocol,
    Service,
    State,
    BytesIn,
    BytesOut,
    Duration,
}

/// Columns of the Traffic table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowColumn {
    Time,
    Kind,
    Host,
    Request,
    Status,
    Service,
    BytesIn,
    BytesOut,
    Duration,
    /// The client process (`curl (4242)`), for proxy-only sessions whose
    /// flows come from many programs. Last in [`Tabular::columns`] so
    /// existing column positions do not move.
    Process,
    /// A short reading of the request body ([`Flow::body_summary`]): the
    /// JSON-RPC method, GraphQL operation, `action=...`, ... Shown after
    /// Request.
    Summary,
}

/// Columns of the Logs table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogColumn {
    Time,
    Level,
    Source,
    Message,
}

/// Columns of the profile's function table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuncColumn {
    Function,
    Module,
    SelfTime,
    SelfPct,
    TotalTime,
    TotalPct,
}

/// Columns of the profile's module rollup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleColumn {
    Module,
    Functions,
    SelfTime,
    SelfPct,
    TotalTime,
    TotalPct,
}

/// Columns of the live heap by type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeapTypeColumn {
    Type,
    Kind,
    Binary,
    Count,
    Bytes,
    Average,
}

/// Columns of the allocation sites table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllocColumn {
    Function,
    Module,
    Source,
    Count,
    Bytes,
}

/// `HH:MM:SS.mmm` in local time.
pub fn clock(ms: Millis) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%H:%M:%S%.3f").to_string(),
        None => String::new(),
    }
}

/// `HH:MM:SS` in local time (for headings, where milliseconds are noise).
pub fn clock_secs(ms: Millis) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%H:%M:%S").to_string(),
        None => String::new(),
    }
}

/// `YYYY-MM-DD HH:MM` in local time.
pub fn date_time(ms: Millis) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// `1.2 KB`, `3.4 MB`.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// `850ms`, `12.3s`, `4m05s`, `2h03m`.
pub fn human_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms < 3_600_000 {
        format!("{}m{:02}s", ms / 60_000, (ms / 1000) % 60)
    } else {
        format!("{}h{:02}m", ms / 3_600_000, (ms / 60_000) % 60)
    }
}

/// `450µs`, `12.3ms`, `1.25s`: an estimated (sampled) time.
pub fn human_us(us: u64) -> String {
    if us < 1000 {
        format!("{us}µs")
    } else if us < 100_000 {
        format!("{:.1}ms", us as f64 / 1000.0)
    } else if us < 1_000_000 {
        format!("{}ms", us / 1000)
    } else {
        format!("{:.2}s", us as f64 / 1_000_000.0)
    }
}

fn pct_cell(p: f64) -> String {
    if p >= 10.0 {
        format!("{p:.0}%")
    } else {
        format!("{p:.1}%")
    }
}

/// A stable row id from text (rows without a numeric id).
fn text_id(parts: &[&str]) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

fn opt_num(v: Option<u64>) -> SortKey {
    v.map(|n| SortKey::Num(n as i64))
        .unwrap_or(SortKey::Missing)
}

impl Tabular for Connection {
    type Column = ConnColumn;

    fn touched_ms(&self) -> Option<Millis> {
        Some(self.closed_ms.unwrap_or(self.last_seen_ms))
    }

    fn columns() -> &'static [ConnColumn] {
        use ConnColumn::*;
        &[
            Time, Host, Port, Protocol, Service, State, BytesIn, BytesOut, Duration,
        ]
    }

    fn column_title(col: ConnColumn) -> &'static str {
        match col {
            ConnColumn::Time => "Time",
            ConnColumn::Host => "Host",
            ConnColumn::Port => "Port",
            ConnColumn::Protocol => "Proto",
            ConnColumn::Service => "Service",
            ConnColumn::State => "State",
            ConnColumn::BytesIn => "Bytes in",
            ConnColumn::BytesOut => "Bytes out",
            ConnColumn::Duration => "Duration",
        }
    }

    fn row_id(&self) -> u64 {
        self.id
    }

    fn cell(&self, col: ConnColumn, now_ms: Millis) -> String {
        match col {
            ConnColumn::Time => clock(self.first_seen_ms),
            ConnColumn::Host => match &self.host {
                Some(h) => format!("{h} ({})", self.remote.ip()),
                None => self.remote.ip().to_string(),
            },
            ConnColumn::Port => self.service_port().to_string(),
            ConnColumn::Protocol => self.protocol.as_str().to_string(),
            ConnColumn::Service => self.service.as_ref().map(|s| s.label()).unwrap_or_default(),
            ConnColumn::State => self.state.as_str().to_string(),
            ConnColumn::BytesIn => self.bytes_in.map(human_bytes).unwrap_or_default(),
            ConnColumn::BytesOut => self.bytes_out.map(human_bytes).unwrap_or_default(),
            ConnColumn::Duration => human_duration(self.duration_ms(now_ms)),
        }
    }

    fn sort_key(&self, col: ConnColumn, now_ms: Millis) -> SortKey {
        match col {
            ConnColumn::Time => SortKey::Num(self.first_seen_ms as i64),
            ConnColumn::Port => SortKey::Num(i64::from(self.service_port())),
            ConnColumn::BytesIn => opt_num(self.bytes_in),
            ConnColumn::BytesOut => opt_num(self.bytes_out),
            ConnColumn::Duration => SortKey::Num(self.duration_ms(now_ms) as i64),
            ConnColumn::Service if self.service.is_none() => SortKey::Missing,
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }

    fn search_text(&self, now_ms: Millis) -> String {
        format!(
            "{} {} {} {}",
            Self::columns()
                .iter()
                .map(|c| self.cell(*c, now_ms))
                .collect::<Vec<_>>()
                .join(" "),
            self.local,
            self.process,
            match self.direction {
                crate::model::Direction::Inbound => "inbound",
                crate::model::Direction::Outbound => "outbound",
            }
        )
    }
}

/// How much of each body the Traffic search looks in.
const SEARCH_BODY_MAX: usize = 4 * 1024;

/// At most `max` bytes of `s`, cut at a character boundary.
fn head(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl Flow {
    /// The "Request" column: `GET /path` for HTTP/1 and HTTP/2,
    /// `gRPC pkg.Service/Method` for gRPC, the SNI for TLS, the payload
    /// preview for other flows.
    pub fn summary(&self) -> String {
        match self.kind {
            FlowKind::Grpc => match &self.grpc {
                Some(c) => format!("gRPC {}/{}", c.service, c.method),
                None => "gRPC".into(),
            },
            FlowKind::Http | FlowKind::Http2 | FlowKind::AccessLog => match &self.http {
                Some(r) => format!(
                    "{} {}",
                    r.method.as_deref().unwrap_or("?"),
                    r.path.as_deref().unwrap_or("")
                ),
                None => "(response only)".into(),
            },
            FlowKind::Tls => match (&self.sni, self.alpn.is_empty()) {
                (Some(s), true) => format!("TLS {s}"),
                (Some(s), false) => format!("TLS {s} [{}]", self.alpn.join(",")),
                (None, _) => "TLS (no SNI)".into(),
            },
            _ => self
                .preview
                .as_deref()
                .map(|p| {
                    p.chars()
                        .take(80)
                        .collect::<String>()
                        .replace(['\r', '\n'], " ")
                })
                .unwrap_or_default(),
        }
    }
}

/// Traffic tables hold at most this much: past it, the oldest rows lose
/// their bodies, then go.
pub const FLOW_BYTES: usize = 64 << 20;
/// Log tables hold at most this much (long lines mean fewer rows).
pub const LOG_BYTES: usize = 64 << 20;

fn pairs_len(p: &[(String, String)]) -> usize {
    p.iter()
        .map(|(k, v)| k.len() + v.len() + std::mem::size_of::<(String, String)>())
        .sum()
}

fn message_bytes(m: &crate::model::HttpMessage) -> usize {
    std::mem::size_of::<crate::model::HttpMessage>()
        + opt_len(&m.method)
        + opt_len(&m.path)
        + m.version.len()
        + pairs_len(&m.headers)
        + pairs_len(&m.trailers)
        + opt_len(&m.body_preview)
}

fn proto_bytes(f: &[crate::model::ProtoField]) -> usize {
    f.iter()
        .map(|f| {
            std::mem::size_of::<crate::model::ProtoField>() + f.value.len() + proto_bytes(&f.fields)
        })
        .sum()
}

fn grpc_messages_bytes(m: &[crate::model::GrpcMessage]) -> usize {
    m.iter()
        .map(|m| {
            std::mem::size_of::<crate::model::GrpcMessage>()
                + opt_len(&m.note)
                + opt_len(&m.hex)
                + proto_bytes(&m.fields)
        })
        .sum()
}

impl Tabular for Flow {
    type Column = FlowColumn;

    const BYTE_BUDGET: usize = FLOW_BYTES;

    fn heap_bytes(&self) -> usize {
        let mut n = opt_len(&self.sni)
            + opt_len(&self.preview)
            + opt_len(&self.host)
            + opt_len(&self.note)
            + opt_len(&self.process)
            + opt_len(&self.body_summary)
            + self.alpn.iter().map(String::len).sum::<usize>();
        n += self.http.as_ref().map_or(0, message_bytes);
        n += self.response.as_ref().map_or(0, message_bytes);
        if let Some(g) = &self.grpc {
            n += g.service.len()
                + g.method.len()
                + opt_len(&g.message)
                + grpc_messages_bytes(&g.requests)
                + grpc_messages_bytes(&g.responses);
        }
        // The AWS reading: a few names and numbers.
        if self.aws.is_some() {
            n += 512;
        }
        n
    }

    /// Bodies and gRPC messages go; the headers, sizes, status and the
    /// body summary stay, so the row still reads the same in the table.
    fn shed_detail(&mut self) -> bool {
        let mut shed = false;
        for m in [self.http.as_mut(), self.response.as_mut()]
            .into_iter()
            .flatten()
        {
            shed |= m.body_preview.take().is_some();
        }
        if let Some(g) = &mut self.grpc
            && (!g.requests.is_empty() || !g.responses.is_empty())
        {
            g.requests = Vec::new();
            g.responses = Vec::new();
            shed = true;
        }
        if shed {
            self.detail_dropped = true;
        }
        shed
    }

    fn touched_ms(&self) -> Option<Millis> {
        Some(self.end_ms.unwrap_or(self.ts_ms).max(self.ts_ms))
    }

    fn columns() -> &'static [FlowColumn] {
        use FlowColumn::*;
        &[
            Time, Kind, Host, Request, Summary, Status, Service, BytesIn, BytesOut, Duration,
            Process,
        ]
    }

    fn column_title(col: FlowColumn) -> &'static str {
        match col {
            FlowColumn::Time => "Time",
            FlowColumn::Kind => "Kind",
            FlowColumn::Host => "Host",
            FlowColumn::Request => "Request",
            FlowColumn::Status => "Status",
            FlowColumn::Service => "Service",
            FlowColumn::BytesIn => "Bytes in",
            FlowColumn::BytesOut => "Bytes out",
            FlowColumn::Duration => "Duration",
            FlowColumn::Process => "Process",
            FlowColumn::Summary => "Summary",
        }
    }

    fn row_id(&self) -> u64 {
        self.id
    }

    fn cell(&self, col: FlowColumn, now_ms: Millis) -> String {
        match col {
            FlowColumn::Time => clock(self.ts_ms),
            // A request the app logged: no packets, so no byte counts
            // (only the response size, when logged) and no timing unless
            // logged.
            FlowColumn::Kind if self.kind == FlowKind::AccessLog => "from access log".into(),
            FlowColumn::BytesIn if self.kind == FlowKind::AccessLog => String::new(),
            FlowColumn::BytesOut if self.kind == FlowKind::AccessLog => self
                .response
                .as_ref()
                .and_then(|r| r.body_len)
                .map(human_bytes)
                .unwrap_or_default(),
            FlowColumn::Duration
                if self.kind == FlowKind::AccessLog && self.duration_ms(now_ms) == 0 =>
            {
                String::new()
            }
            FlowColumn::Kind => {
                // Words, not arrows: they read the same in every font and
                // terminal ("in http", "out tls").
                let dir = match self.direction {
                    crate::model::Direction::Inbound => "in",
                    crate::model::Direction::Outbound => "out",
                };
                // Lock: contents encrypted; open lock: decrypted by
                // earwig's proxy.
                let lock = if self.decrypted {
                    " \u{1F513}"
                } else if self.kind == FlowKind::Tls {
                    " \u{1F512}"
                } else {
                    ""
                };
                // Seen through the inbound tap, not captured.
                let tap = if self.tapped { " tap" } else { "" };
                format!("{dir} {}{lock}{tap}", self.kind.as_str())
            }
            FlowColumn::Host => format!("{}:{}", self.host_or_ip(), self.remote.port()),
            FlowColumn::Request => self.summary(),
            FlowColumn::Status => match (&self.response, &self.note) {
                // gRPC: the call's status, not HTTP's (always 200).
                _ if let Some(name) = self.grpc.as_ref().and_then(|c| c.status_name()) => {
                    name.to_string()
                }
                (Some(r), _) => r.status.map(|s| s.to_string()).unwrap_or_default(),
                (None, Some(_)) if self.kind.is_http() => "!".into(),
                _ if self.kind.is_http() && self.end_ms.is_none() => "…".into(),
                _ => String::new(),
            },
            // Known by its address, else the AWS service its request names
            // (S3 against a local emulator).
            FlowColumn::Service => match (&self.service, &self.aws) {
                (Some(s), _) => s.label(),
                (None, Some(a)) => a.service.clone(),
                (None, None) => String::new(),
            },
            FlowColumn::BytesIn => human_bytes(self.bytes_in),
            FlowColumn::BytesOut => human_bytes(self.bytes_out),
            FlowColumn::Duration => {
                if self.kind.is_http() && self.end_ms.is_none() {
                    String::new()
                } else {
                    human_duration(self.duration_ms(now_ms))
                }
            }
            FlowColumn::Summary => self.body_summary.clone().unwrap_or_default(),
            FlowColumn::Process => match (&self.process, self.pid) {
                (Some(name), Some(pid)) => format!("{name} ({pid})"),
                (Some(name), None) => name.clone(),
                (None, Some(pid)) => format!("pid {pid}"),
                (None, None) => String::new(),
            },
        }
    }

    fn sort_key(&self, col: FlowColumn, now_ms: Millis) -> SortKey {
        match col {
            FlowColumn::Time => SortKey::Num(self.ts_ms as i64),
            FlowColumn::Status => match self.response.as_ref().and_then(|r| r.status) {
                Some(s) => SortKey::Num(i64::from(s)),
                None => SortKey::Missing,
            },
            FlowColumn::BytesIn => SortKey::Num(self.bytes_in as i64),
            FlowColumn::BytesOut => SortKey::Num(self.bytes_out as i64),
            FlowColumn::Duration => SortKey::Num(self.duration_ms(now_ms) as i64),
            FlowColumn::Service if self.service.is_none() && self.aws.is_none() => SortKey::Missing,
            FlowColumn::Summary => match &self.body_summary {
                Some(s) => SortKey::Text(s.to_lowercase()),
                None => SortKey::Missing,
            },
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }

    fn search_text(&self, now_ms: Millis) -> String {
        let mut s = Self::columns()
            .iter()
            .map(|c| self.cell(*c, now_ms))
            .collect::<Vec<_>>()
            .join(" ");
        s.push(' ');
        s.push_str(&self.remote.ip().to_string());
        for m in [&self.http, &self.response].into_iter().flatten() {
            for (k, v) in m.headers.iter().chain(&m.trailers) {
                s.push(' ');
                s.push_str(k);
                s.push_str(": ");
                s.push_str(v);
            }
        }
        // The start of each body: rows that differ only in what they
        // send (`POST /invocations`) are found by it. Bounded so a search
        // over many rows stays cheap.
        for m in [&self.http, &self.response].into_iter().flatten() {
            if let Some(b) = &m.body_preview {
                s.push(' ');
                s.push_str(head(b, SEARCH_BODY_MAX));
            }
        }
        if let Some(a) = &self.aws {
            s.push(' ');
            s.push_str(&a.title());
            if let Some(c) = &a.error_code {
                s.push(' ');
                s.push_str(c);
            }
        }
        if let Some(c) = &self.grpc {
            s.push_str(&format!(
                " {}/{} {}",
                c.service,
                c.method,
                c.status_name().unwrap_or("")
            ));
            if let Some(m) = &c.message {
                s.push(' ');
                s.push_str(m);
            }
        }
        if self.decrypted {
            s.push_str(" decrypted");
        }
        if self.proxied {
            s.push_str(" proxied");
        }
        if let Some(n) = &self.note {
            s.push(' ');
            s.push_str(n);
        }
        s
    }
}

impl Tabular for LogRecord {
    type Column = LogColumn;

    const BYTE_BUDGET: usize = LOG_BYTES;

    fn heap_bytes(&self) -> usize {
        self.message.len()
            + self.raw.len()
            + opt_len(&self.target)
            + self
                .fields
                .iter()
                .map(|(k, v)| k.len() + v.len() + 64)
                .sum::<usize>()
            + self.access.as_ref().map_or(0, |a| {
                std::mem::size_of::<crate::model::AccessLog>()
                    + a.method.len()
                    + a.path.len()
                    + opt_len(&a.client)
                    + a.format.len()
            })
    }

    fn touched_ms(&self) -> Option<Millis> {
        Some(self.ts_ms)
    }

    fn columns() -> &'static [LogColumn] {
        &[
            LogColumn::Time,
            LogColumn::Level,
            LogColumn::Source,
            LogColumn::Message,
        ]
    }

    fn column_title(col: LogColumn) -> &'static str {
        match col {
            LogColumn::Time => "Time",
            LogColumn::Level => "Level",
            LogColumn::Source => "Source",
            LogColumn::Message => "Message",
        }
    }

    fn row_id(&self) -> u64 {
        self.id
    }

    fn cell(&self, col: LogColumn, _now_ms: Millis) -> String {
        match col {
            LogColumn::Time => clock(self.ts_ms),
            LogColumn::Level => self.level.as_str().to_string(),
            LogColumn::Source => self.source_label(),
            LogColumn::Message => self.message.clone(),
        }
    }

    fn sort_key(&self, col: LogColumn, now_ms: Millis) -> SortKey {
        match col {
            // Ties (same millisecond) keep arrival order: the sort is stable.
            LogColumn::Time => SortKey::Num(self.ts_ms as i64),
            LogColumn::Level => SortKey::Num(self.level as i64),
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }

    fn search_text(&self, _now_ms: Millis) -> String {
        let mut s = format!(
            "{} {} {} {}",
            self.level.as_str(),
            self.source_label(),
            self.source.short(),
            self.raw
        );
        for (k, v) in &self.fields {
            s.push(' ');
            s.push_str(k);
            s.push('=');
            s.push_str(v);
        }
        s
    }
}

impl Tabular for FunctionTime {
    type Column = FuncColumn;

    fn columns() -> &'static [FuncColumn] {
        use FuncColumn::*;
        &[Function, Module, SelfTime, SelfPct, TotalTime, TotalPct]
    }

    fn column_title(col: FuncColumn) -> &'static str {
        match col {
            FuncColumn::Function => "Function",
            FuncColumn::Module => "Module",
            FuncColumn::SelfTime => "Self",
            FuncColumn::SelfPct => "Self %",
            FuncColumn::TotalTime => "Total",
            FuncColumn::TotalPct => "Total %",
        }
    }

    fn row_id(&self) -> u64 {
        text_id(&[&self.module, &self.function])
    }

    fn cell(&self, col: FuncColumn, _now_ms: Millis) -> String {
        match col {
            FuncColumn::Function => {
                let mut f = self.function.clone();
                if self.waiting {
                    f.push_str("  (waiting)");
                }
                f
            }
            FuncColumn::Module => self
                .namespace
                .clone()
                .unwrap_or_else(|| self.module.clone()),
            FuncColumn::SelfTime => human_us(self.self_us),
            FuncColumn::SelfPct => pct_cell(self.self_pct()),
            FuncColumn::TotalTime => human_us(self.total_us),
            FuncColumn::TotalPct => pct_cell(self.total_pct()),
        }
    }

    fn sort_key(&self, col: FuncColumn, now_ms: Millis) -> SortKey {
        match col {
            FuncColumn::SelfTime | FuncColumn::SelfPct => SortKey::Num(self.self_samples as i64),
            FuncColumn::TotalTime | FuncColumn::TotalPct => SortKey::Num(self.total_samples as i64),
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }

    fn search_text(&self, _now_ms: Millis) -> String {
        format!(
            "{} {} {} {}{}",
            self.function,
            self.module,
            self.namespace.as_deref().unwrap_or(""),
            self.source.as_deref().unwrap_or(""),
            if self.waiting { " waiting" } else { "" }
        )
    }
}

impl Tabular for ModuleTime {
    type Column = ModuleColumn;

    fn columns() -> &'static [ModuleColumn] {
        use ModuleColumn::*;
        &[Module, Functions, SelfTime, SelfPct, TotalTime, TotalPct]
    }

    fn column_title(col: ModuleColumn) -> &'static str {
        match col {
            ModuleColumn::Module => "Module",
            ModuleColumn::Functions => "Functions",
            ModuleColumn::SelfTime => "Self",
            ModuleColumn::SelfPct => "Self %",
            ModuleColumn::TotalTime => "Total",
            ModuleColumn::TotalPct => "Total %",
        }
    }

    fn row_id(&self) -> u64 {
        text_id(&[&self.name, &format!("{:?}", self.kind)])
    }

    fn cell(&self, col: ModuleColumn, _now_ms: Millis) -> String {
        match col {
            ModuleColumn::Module => self.name.clone(),
            ModuleColumn::Functions => self.functions.to_string(),
            ModuleColumn::SelfTime => human_us(self.self_us),
            ModuleColumn::SelfPct => pct_cell(self.self_pct()),
            ModuleColumn::TotalTime => human_us(self.total_us),
            ModuleColumn::TotalPct => pct_cell(self.total_pct()),
        }
    }

    fn sort_key(&self, col: ModuleColumn, now_ms: Millis) -> SortKey {
        match col {
            ModuleColumn::Functions => SortKey::Num(self.functions as i64),
            ModuleColumn::SelfTime | ModuleColumn::SelfPct => {
                SortKey::Num(self.self_samples as i64)
            }
            ModuleColumn::TotalTime | ModuleColumn::TotalPct => {
                SortKey::Num(self.total_samples as i64)
            }
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }
}

impl Tabular for HeapTypeStat {
    type Column = HeapTypeColumn;

    fn columns() -> &'static [HeapTypeColumn] {
        use HeapTypeColumn::*;
        &[Type, Kind, Binary, Count, Bytes, Average]
    }

    fn column_title(col: HeapTypeColumn) -> &'static str {
        match col {
            HeapTypeColumn::Type => "Type",
            HeapTypeColumn::Kind => "Kind",
            HeapTypeColumn::Binary => "Binary",
            HeapTypeColumn::Count => "Count",
            HeapTypeColumn::Bytes => "Bytes",
            HeapTypeColumn::Average => "Avg",
        }
    }

    fn row_id(&self) -> u64 {
        text_id(&[&self.name, self.module.as_deref().unwrap_or("")])
    }

    fn cell(&self, col: HeapTypeColumn, _now_ms: Millis) -> String {
        match col {
            HeapTypeColumn::Type => self.name.clone(),
            HeapTypeColumn::Kind => self.kind.clone().unwrap_or_default(),
            HeapTypeColumn::Binary => self.module.clone().unwrap_or_default(),
            HeapTypeColumn::Count => self.count.to_string(),
            HeapTypeColumn::Bytes => human_bytes(self.bytes),
            HeapTypeColumn::Average => human_bytes(self.bytes / self.count.max(1)),
        }
    }

    fn sort_key(&self, col: HeapTypeColumn, now_ms: Millis) -> SortKey {
        match col {
            HeapTypeColumn::Count => SortKey::Num(self.count as i64),
            HeapTypeColumn::Bytes => SortKey::Num(self.bytes as i64),
            HeapTypeColumn::Average => SortKey::Num((self.bytes / self.count.max(1)) as i64),
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }
}

impl Tabular for AllocSite {
    type Column = AllocColumn;

    fn columns() -> &'static [AllocColumn] {
        use AllocColumn::*;
        &[Function, Module, Source, Count, Bytes]
    }

    fn column_title(col: AllocColumn) -> &'static str {
        match col {
            AllocColumn::Function => "Allocated in",
            AllocColumn::Module => "Module",
            AllocColumn::Source => "Line",
            AllocColumn::Count => "Live blocks",
            AllocColumn::Bytes => "Live bytes",
        }
    }

    fn row_id(&self) -> u64 {
        text_id(&[&self.module, &self.function])
    }

    fn cell(&self, col: AllocColumn, _now_ms: Millis) -> String {
        match col {
            AllocColumn::Function => self.function.clone(),
            AllocColumn::Module => self
                .namespace
                .clone()
                .unwrap_or_else(|| self.module.clone()),
            AllocColumn::Source => self.source.clone().unwrap_or_default(),
            AllocColumn::Count => self.count.to_string(),
            AllocColumn::Bytes => human_bytes(self.bytes),
        }
    }

    fn sort_key(&self, col: AllocColumn, now_ms: Millis) -> SortKey {
        match col {
            AllocColumn::Count => SortKey::Num(self.count as i64),
            AllocColumn::Bytes => SortKey::Num(self.bytes as i64),
            other => SortKey::Text(self.cell(other, now_ms).to_lowercase()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use std::collections::BTreeMap;

    #[test]
    fn an_aws_call_to_a_local_emulator_names_its_service() {
        // S3 against LocalStack on 127.0.0.1: no known service by address,
        // but the request says it is S3 (the Profile pane says so too).
        let f = Flow {
            aws: Some(Box::new(crate::aws::AwsCall {
                service: "S3".into(),
                operation: Some("GetObject".into()),
                ..Default::default()
            })),
            ..Flow::default()
        };
        assert_eq!(f.cell(FlowColumn::Service, 0), "S3");
        assert!(matches!(
            f.sort_key(FlowColumn::Service, 0),
            SortKey::Text(ref t) if t == "s3"
        ));
        assert_eq!(Flow::default().cell(FlowColumn::Service, 0), "");
    }

    fn log(id: u64, ts: u64, level: Level, target: &str, msg: &str) -> LogRecord {
        LogRecord {
            id,
            pid: 1,
            ts_ms: ts,
            level,
            source: LogSource::Stdout,
            target: (!target.is_empty()).then(|| target.to_string()),
            message: msg.to_string(),
            fields: BTreeMap::new(),
            format: LineFormat::Text,
            raw: msg.to_string(),
            access: None,
        }
    }

    fn conn(
        id: u64,
        port: u16,
        bytes_in: Option<u64>,
        first: u64,
        closed: Option<u64>,
    ) -> Connection {
        Connection {
            id,
            pid: 1,
            process: "app".into(),
            protocol: Protocol::Tcp,
            local: "127.0.0.1:50000".parse().unwrap(),
            remote: format!("10.0.0.{id}:{port}").parse().unwrap(),
            host: None,
            host_source: None,
            service: crate::services::port_service(port, Protocol::Tcp),
            state: ConnState::Established,
            direction: Direction::Outbound,
            bytes_in,
            bytes_out: Some(0),
            first_seen_ms: first,
            last_seen_ms: first,
            closed_ms: closed,
        }
    }

    fn sample_logs() -> TableData<LogRecord> {
        let mut t = TableData::new(100);
        t.upsert(log(1, 300, Level::Info, "web", "GET / 200"));
        t.upsert(log(2, 100, Level::Error, "db", "connection refused"));
        t.upsert(log(3, 200, Level::Warn, "web", "slow request"));
        t.upsert(log(4, 200, Level::Debug, "", "tick"));
        t
    }

    fn ids(t: &TableData<LogRecord>, q: &Query<LogColumn>) -> Vec<u64> {
        t.query(q, 0).iter().map(|r| r.id).collect()
    }

    #[test]
    fn sorts_by_level_severity_and_time() {
        let t = sample_logs();
        assert_eq!(ids(&t, &Query::default()), vec![1, 2, 3, 4]);
        let q = Query::default().sorted(LogColumn::Level, SortDir::Desc);
        assert_eq!(ids(&t, &q), vec![2, 3, 1, 4]);
        // Stable: rows 3 and 4 share ts 200 and keep arrival order.
        let q = Query::default().sorted(LogColumn::Time, SortDir::Asc);
        assert_eq!(ids(&t, &q), vec![2, 3, 4, 1]);
        let q = Query::default().sorted(LogColumn::Source, SortDir::Asc);
        assert_eq!(ids(&t, &q), vec![2, 4, 1, 3]);
    }

    #[test]
    fn filters_and_search() {
        let t = sample_logs();
        let q = Query::default().filter(LogColumn::Source, "WEB");
        assert_eq!(ids(&t, &q), vec![1, 3]);
        let q = Query::default().filter(LogColumn::Source, "!web");
        assert_eq!(ids(&t, &q), vec![2, 4]);
        // level rank: Warn and above
        let q = Query::default().filter(LogColumn::Level, format!(">={}", Level::Warn as i64));
        assert_eq!(ids(&t, &q), vec![2, 3]);
        let q = Query::default().search("refused DB");
        assert_eq!(ids(&t, &q), vec![2]);
        let q = Query::default().search("web slow");
        assert_eq!(ids(&t, &q), vec![3]);
        // clearing a filter with empty text
        let mut q = Query::default().filter(LogColumn::Source, "web");
        q.set_filter(LogColumn::Source, "");
        assert!(q.is_empty());
    }

    #[test]
    fn flow_search_looks_in_the_start_of_bodies() {
        use crate::model::HttpMessage;
        let call = |id: u64, body: String| Flow {
            id,
            kind: FlowKind::Http,
            http: Some(HttpMessage {
                is_request: true,
                method: Some("POST".into()),
                path: Some("/invocations".into()),
                body_preview: Some(body),
                ..HttpMessage::default()
            }),
            ..Flow::default()
        };
        let rows = vec![
            call(1, r#"{"flow":"addition","x":2}"#.into()),
            call(2, r#"{"flow":"react-agent"}"#.into()),
            // Past the bound: not searched.
            call(3, format!("{}é needle", "x".repeat(SEARCH_BODY_MAX - 1))),
        ];
        let ids = |q: &str| -> Vec<u64> {
            select(&rows, &Query::default().search(q), 0)
                .into_iter()
                .map(|i| rows[i].id)
                .collect()
        };
        assert_eq!(ids("react-agent"), vec![2]);
        assert_eq!(ids("invocations addition"), vec![1]);
        assert!(ids("needle").is_empty());
    }

    #[test]
    fn toggle_sort_flips() {
        let mut q: Query<LogColumn> = Query::default();
        q.toggle_sort(LogColumn::Time);
        assert_eq!(q.sort, Some((LogColumn::Time, SortDir::Asc)));
        q.toggle_sort(LogColumn::Time);
        assert_eq!(q.sort, Some((LogColumn::Time, SortDir::Desc)));
        q.toggle_sort(LogColumn::Level);
        assert_eq!(q.sort, Some((LogColumn::Level, SortDir::Asc)));
    }

    #[test]
    fn connections_numeric_columns_and_missing_values() {
        let mut t = TableData::new(100);
        t.upsert(conn(1, 5432, Some(500), 1000, None));
        t.upsert(conn(2, 443, None, 2000, Some(2500)));
        t.upsert(conn(3, 6379, Some(10), 3000, None));
        let q = Query::default().sorted(ConnColumn::BytesIn, SortDir::Desc);
        let got: Vec<u64> = t.query(&q, 4000).iter().map(|c| c.id).collect();
        // Missing byte counts sort last in either direction.
        assert_eq!(got, vec![1, 3, 2]);
        let q = Query::default().sorted(ConnColumn::BytesIn, SortDir::Asc);
        let got: Vec<u64> = t.query(&q, 4000).iter().map(|c| c.id).collect();
        assert_eq!(got, vec![3, 1, 2]);
        // Duration: open ones run to `now`, closed ones stop.
        let q = Query::default().sorted(ConnColumn::Duration, SortDir::Asc);
        let got: Vec<u64> = t.query(&q, 4000).iter().map(|c| c.id).collect();
        assert_eq!(got, vec![2, 3, 1]);
        let q = Query::default().filter(ConnColumn::Port, ">1000");
        let got: Vec<u64> = t.query(&q, 4000).iter().map(|c| c.id).collect();
        assert_eq!(got, vec![1, 3]);
        let q = Query::default().filter(ConnColumn::Service, "redis");
        assert_eq!(t.query(&q, 4000).len(), 1);
    }

    #[test]
    fn upsert_replaces_and_cap_evicts_oldest() {
        let mut t = TableData::new(10);
        for i in 0..10 {
            t.upsert(log(i, i, Level::Info, "", "x"));
        }
        assert!(!t.upsert(log(5, 5, Level::Error, "", "changed")));
        assert_eq!(t.get(5).unwrap().level, Level::Error);
        assert!(t.upsert(log(10, 10, Level::Info, "", "x")));
        assert_eq!(t.len(), 10);
        assert!(t.get(0).is_none());
        assert_eq!(t.get(10).unwrap().id, 10);
        assert_eq!(t.get(5).unwrap().message, "changed");
        assert_eq!(t.layout(), 1, "eviction shifts indices");
        let v = t.version();
        t.clear();
        assert!(t.is_empty() && t.version() > v && t.layout() == 2);
    }

    /// A row with a body and a 10 KB budget, to see the budget work.
    #[derive(Clone, Debug)]
    struct Blob {
        id: u64,
        at: Millis,
        body: Option<String>,
    }

    impl Tabular for Blob {
        type Column = u8;
        const BYTE_BUDGET: usize = 10_000;
        fn columns() -> &'static [u8] {
            &[0]
        }
        fn column_title(_: u8) -> &'static str {
            "id"
        }
        fn row_id(&self) -> u64 {
            self.id
        }
        fn cell(&self, _: u8, _: Millis) -> String {
            self.id.to_string()
        }
        fn sort_key(&self, _: u8, _: Millis) -> SortKey {
            SortKey::Num(self.id as i64)
        }
        fn heap_bytes(&self) -> usize {
            opt_len(&self.body)
        }
        fn shed_detail(&mut self) -> bool {
            self.body.take().is_some()
        }
        fn touched_ms(&self) -> Option<Millis> {
            Some(self.at)
        }
    }

    fn blob(id: u64, at: Millis, body: usize) -> Blob {
        Blob {
            id,
            at,
            body: Some("x".repeat(body)),
        }
    }

    #[test]
    fn over_the_byte_budget_the_oldest_rows_lose_their_bodies_first() {
        let mut t = TableData::new(1000);
        for i in 0..20 {
            t.upsert(blob(i, i, 1000));
        }
        assert!(t.bytes() <= Blob::BYTE_BUDGET, "{} bytes", t.bytes());
        assert_eq!(t.len(), 20, "no row dropped while bodies can go");
        assert_eq!(t.dropped(), 0);
        assert!(t.shed() > 0);
        assert!(t.get(0).unwrap().body.is_none(), "the oldest shed first");
        assert!(t.get(19).unwrap().body.is_some(), "the newest keep theirs");
        // Summaries only: now rows go, the oldest first.
        for i in 20..2000 {
            t.upsert(blob(i, i, 1000));
        }
        assert!(t.bytes() <= Blob::BYTE_BUDGET, "{} bytes", t.bytes());
        assert!(t.dropped() > 0 && t.get(0).is_none() && t.get(1999).is_some());
        assert_eq!(
            t.bytes(),
            t.rows()
                .iter()
                .map(TableData::<Blob>::weight)
                .sum::<usize>(),
            "the running total matches the rows"
        );
    }

    #[test]
    fn rows_nobody_touched_for_a_day_expire() {
        let day = crate::aging::UNUSED_MS;
        let mut t = TableData::new(100);
        t.upsert(blob(1, 0, 10));
        t.upsert(blob(2, day, 10));
        t.upsert(blob(3, 0, 10));
        t.upsert(blob(3, day + 5, 10)); // updated: touched again
        let layout = t.layout();
        assert_eq!(t.expire(1), 1);
        assert!(t.get(1).is_none() && t.get(2).is_some() && t.get(3).is_some());
        assert_eq!(t.dropped(), 1);
        assert!(t.layout() > layout, "indices moved");
        assert_eq!(t.expire(day), 0, "nothing more to let go");
        assert_eq!(t.bytes(), 2 * (10 + std::mem::size_of::<Blob>()));
    }

    #[test]
    fn a_flows_detail_is_its_bodies_and_the_row_says_so() {
        use crate::model::HttpMessage;
        let mut f = Flow {
            id: 1,
            kind: FlowKind::Http,
            http: Some(HttpMessage {
                is_request: true,
                body_preview: Some("x".repeat(5000)),
                ..HttpMessage::default()
            }),
            response: Some(HttpMessage {
                body_preview: Some("y".repeat(7000)),
                ..HttpMessage::default()
            }),
            ..Flow::default()
        };
        let before = f.heap_bytes();
        assert!(before >= 12_000);
        assert!(f.shed_detail() && f.detail_dropped);
        assert!(f.heap_bytes() < 1000, "{}", f.heap_bytes());
        assert!(!f.shed_detail(), "nothing left to drop");
    }

    #[test]
    fn profile_rows_sort_by_samples() {
        let f = |name: &str, s: u64, t: u64| FunctionTime {
            module: "app".into(),
            function: name.into(),
            self_samples: s,
            total_samples: t,
            self_us: s * 1000,
            total_us: t * 1000,
            namespace: Some("app::m".into()),
            source: None,
            sample_count: 200,
            waiting: false,
            missing_symbols: false,
            origin: None,
        };
        let mut t = TableData::new(10);
        t.upsert(f("a", 5, 100));
        t.upsert(f("b", 50, 60));
        t.upsert(f("c", 1, 1));
        let q = Query::default().sorted(FuncColumn::SelfTime, SortDir::Desc);
        let got: Vec<String> = t.query(&q, 0).into_iter().map(|r| r.function).collect();
        assert_eq!(got, ["b", "a", "c"]);
        let q = Query::default().sorted(FuncColumn::TotalPct, SortDir::Desc);
        assert_eq!(t.query(&q, 0)[0].function, "a");
        assert_eq!(t.rows()[1].cell(FuncColumn::SelfPct, 0), "25%");
        assert_eq!(t.rows()[0].cell(FuncColumn::SelfPct, 0), "2.5%");
        assert_eq!(t.rows()[0].cell(FuncColumn::Module, 0), "app::m");
        // Same function again replaces the row.
        assert!(!t.upsert(f("a", 6, 101)));
        let q = Query::default().filter(FuncColumn::SelfTime, ">10");
        assert_eq!(t.query(&q, 0).len(), 1);
    }

    #[test]
    fn formatting() {
        assert_eq!(human_us(450), "450µs");
        assert_eq!(human_us(12_345), "12.3ms");
        assert_eq!(human_us(321_000), "321ms");
        assert_eq!(human_us(1_250_000), "1.25s");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_duration(850), "850ms");
        assert_eq!(human_duration(65_000), "1m05s");
    }
}
