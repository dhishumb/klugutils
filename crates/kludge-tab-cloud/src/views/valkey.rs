//! Valkey: the connections (the profile's own `VALKEY_*` one, then the
//! stored `cloud/valkey` rows; `@` = this session's, `Enter` connects)
//! and, once connected, the namespaces (`user:*`, from the keys seen so
//! far) on the left,
//! the keys `SCAN MATCH` finds in the middle (type and TTL filled in by a
//! follow-up job), the selected key's value on the right. `/` in the
//! middle filters the loaded keys live and, on `Enter`, becomes the
//! server-side `MATCH` (a bare word `*word*`, inside the namespace) with
//! the local filter kept on top. `?` searches the values of the listed
//! keys (at most `[cloud] value_search_max_keys`) on a worker; the middle
//! then shows only the hits.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::{Act, Base, Focus, View, count};
use crate::connections::{ConnAuth, ConnEntry};
use crate::detail::Detail;
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::jobs::{Job, Outcome, ViewId, size, ttl_text};
use crate::valkey::{Typed, badge};

/// A `?` value search.
#[derive(Debug)]
pub struct ValueSearch {
    pub query: String,
    pub checked: usize,
    pub total: usize,
    /// Row indexes of the keys whose value matched.
    pub hits: HashSet<usize>,
    pub running: bool,
    pub cancelled: bool,
    /// More keys were listed than `value_search_max_keys`.
    pub capped: bool,
    pub cancel: Arc<AtomicBool>,
    search_id: u64,
}

/// A left-pane row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeftRow {
    /// A section header: `[aws]` (IAM token from the profile's cloud
    /// credentials) or `[manual]` (user / password typed).
    Section(ConnAuth),
    /// A connection, by name.
    Conn(String),
    /// A namespace (`*` = every key).
    Ns(String),
}

/// The Valkey view.
#[derive(Debug)]
pub struct ValkeyView {
    pub base: Base,
    /// The `SCAN MATCH` pattern in force.
    pub pattern: String,
    /// The namespace chosen on the left (`*` = every key).
    pub ns: String,
    /// Where the next page continues (`0` = complete).
    pub cursor: u64,
    /// The middle rows' keys.
    keys: Vec<String>,
    index: HashMap<String, usize>,
    /// Namespace (`user:*`) -> keys seen in it.
    namespaces: BTreeMap<String, usize>,
    seen: HashSet<String>,
    ns_rows: Vec<LeftRow>,
    /// The connections listed first on the left (`set_conns`).
    conns: Vec<ConnEntry>,
    /// The connection this session uses (`@`), when one is.
    pub connected: Option<String>,
    /// The key the detail pane is for.
    open_key: Option<String>,
    pub vsearch: Option<ValueSearch>,
    vgen: u64,
}

impl Default for ValkeyView {
    fn default() -> Self {
        Self {
            base: Base {
                focus: Focus::Middle,
                ..Base::default()
            },
            pattern: "*".into(),
            ns: "*".into(),
            cursor: 0,
            keys: Vec::new(),
            index: HashMap::new(),
            namespaces: BTreeMap::new(),
            seen: HashSet::new(),
            ns_rows: Vec::new(),
            conns: Vec::new(),
            connected: None,
            open_key: None,
            vsearch: None,
            vgen: 0,
        }
    }
}

fn namespace(key: &str) -> Option<String> {
    key.find(':').map(|i| format!("{}*", &key[..=i]))
}

/// A key's row: the type badge (blank until `TYPE` answers), the key,
/// the TTL.
pub fn key_row(key: &str, kind: Option<&str>, ttl: Option<i64>) -> String {
    let b = kind.map(badge).unwrap_or("");
    match ttl {
        Some(t) => format!("{b:<4} {key}  {}", ttl_text(t)),
        None => format!("{b:<4} {key}"),
    }
}

/// The detail's header line: `type  ttl  encoding  memory  length`
/// (what the server would not say is left out).
pub fn meta_line(t: &Typed) -> String {
    let mut parts = vec![t.kind.clone(), ttl_text(t.ttl)];
    if let Some(e) = &t.encoding {
        parts.push(e.clone());
    }
    if let Some(m) = t.memory {
        parts.push(size(m.max(0) as u64));
    }
    if let Some(n) = t.len {
        let unit = match t.kind.as_str() {
            "string" => "bytes",
            "hash" => "fields",
            "stream" => "entries",
            "zset" | "set" => "members",
            _ => "items",
        };
        parts.push(format!("{n} {unit}"));
    }
    parts.join("  ")
}

impl ValkeyView {
    fn scan(&self) -> Job {
        Job::KvScan {
            cursor: 0,
            pattern: self.pattern.clone(),
            append: false,
        }
    }

    /// The connections to list (`entries`) and the one in use. With
    /// nothing connected the left pane takes the keys.
    pub fn set_conns(&mut self, entries: Vec<ConnEntry>, connected: Option<String>) {
        let first = self.conns.is_empty() && self.ns_rows.is_empty();
        self.conns = entries;
        self.connected = connected;
        if self.connected.is_none() && !self.conns.is_empty() && first {
            self.base.focus = Focus::Left;
        }
        self.rebuild_left();
    }

    /// The connection under the left cursor, if that row is one.
    pub fn selected_conn(&self) -> Option<&ConnEntry> {
        match self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i))?
        {
            LeftRow::Conn(n) => self.conns.iter().find(|c| c.name == *n),
            LeftRow::Section(_) | LeftRow::Ns(_) => None,
        }
    }

    /// The section under the left cursor: its header, or the section of
    /// the connection there. `n` adds into it.
    pub fn selected_section(&self) -> Option<ConnAuth> {
        match self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i))?
        {
            LeftRow::Section(a) => Some(*a),
            LeftRow::Conn(n) => self.conns.iter().find(|c| c.name == *n).map(|c| c.auth),
            LeftRow::Ns(_) => None,
        }
    }

    /// How many connections the left pane lists.
    pub fn conn_count(&self) -> usize {
        self.conns.len()
    }

    fn rebuild_left(&mut self) {
        let sel = self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i).cloned())
            .or_else(|| self.connected.clone().map(LeftRow::Conn));
        let mut rows = Vec::new();
        let mut keys = Vec::new();
        // Two sections, both always listed once there is anything: the
        // legacy `profile` entry sits under the one its keys imply.
        if !self.conns.is_empty() {
            for sec in ConnAuth::SECTIONS {
                let here: Vec<&ConnEntry> = self.conns.iter().filter(|c| c.auth == sec).collect();
                rows.push(format!("[{}]  {}", sec.section(), here.len()));
                keys.push(LeftRow::Section(sec));
                for c in here {
                    let mark = if self.connected.as_deref() == Some(c.name.as_str()) {
                        '@'
                    } else {
                        ' '
                    };
                    rows.push(format!("  {mark} {}  {}", c.name, c.shown));
                    keys.push(LeftRow::Conn(c.name.clone()));
                }
            }
        }
        // Namespaces only mean something with a connection (or with no
        // connection list at all: the profile's own, as before).
        if self.connected.is_some() || self.conns.is_empty() {
            rows.push(format!("*  all keys  {}", self.seen.len()));
            keys.push(LeftRow::Ns("*".into()));
            for (n, c) in &self.namespaces {
                rows.push(format!("{n}  {c}"));
                keys.push(LeftRow::Ns(n.clone()));
            }
        }
        let hay = keys
            .iter()
            .map(|k| match k {
                LeftRow::Section(a) => format!("[{}]", a.section()),
                LeftRow::Conn(n) | LeftRow::Ns(n) => n.to_ascii_lowercase(),
            })
            .collect();
        let ns = keys;
        self.ns_rows = ns;
        self.base.left.set_rows_with(rows, hay, true);
        // Keep the cursor's row; with none yet, start on the first
        // connection rather than a section header.
        let at = sel
            .and_then(|s| self.ns_rows.iter().position(|n| *n == s))
            .or_else(|| {
                self.ns_rows
                    .iter()
                    .position(|n| matches!(n, LeftRow::Conn(_)))
            });
        if let Some(i) = at {
            self.base.left.select_row(i);
        }
    }

    fn add_keys(&mut self, keys: &[String]) {
        for k in keys {
            if self.seen.insert(k.clone())
                && let Some(n) = namespace(k)
            {
                *self.namespaces.entry(n).or_default() += 1;
            }
        }
        self.rebuild_left();
    }

    fn set_keys(&mut self, keys: Vec<String>, append: bool) {
        let base = if append { self.keys.len() } else { 0 };
        if !append {
            self.keys.clear();
            self.index.clear();
            self.vsearch = None;
        }
        for (i, k) in keys.iter().enumerate() {
            self.index.insert(k.clone(), base + i);
        }
        self.keys.extend(keys.iter().cloned());
        let rows = keys.iter().map(|k| key_row(k, None, None)).collect();
        let hay = keys;
        if append {
            self.base.mid.extend_with(rows, hay);
        } else {
            self.base.mid.set_rows_with(rows, hay, false);
        }
    }

    /// The keys the middle pane lists (filter and hits applied).
    pub fn listed(&self) -> Vec<String> {
        self.base
            .mid
            .shown_rows()
            .iter()
            .filter_map(|&i| self.keys.get(i).cloned())
            .collect()
    }

    /// `?` submitted: search the values of the listed keys (at most
    /// `max`), on a worker.
    pub fn start_value_search(&mut self, query: &str, max: usize) -> Act {
        let query = query.trim().to_string();
        if query.is_empty() {
            return Act::Note("value search: type what to look for".into());
        }
        if let Some(v) = &self.vsearch
            && v.running
        {
            return Act::Note("a value search is running: Esc cancels it".into());
        }
        // Search the whole list, not the last search's hits.
        self.base.mid.set_only(None);
        let mut keys = self.listed();
        let capped = keys.len() > max;
        keys.truncate(max);
        if keys.is_empty() {
            return Act::Note("value search: no keys listed".into());
        }
        self.vgen += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.vsearch = Some(ValueSearch {
            query: query.clone(),
            checked: 0,
            total: keys.len(),
            hits: HashSet::new(),
            running: true,
            cancelled: false,
            capped,
            cancel: cancel.clone(),
            search_id: self.vgen,
        });
        self.base.mid.set_only(Some(HashSet::new()));
        self.base.focus = Focus::Middle;
        Act::Run(Job::KvValueSearch {
            keys,
            query,
            cancel,
            search_id: self.vgen,
        })
    }

    /// `Esc` while a value search runs: stop it (the hits so far stay).
    pub fn cancel_value_search(&mut self) -> bool {
        match &mut self.vsearch {
            Some(v) if v.running => {
                v.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }
}

impl View for ValkeyView {
    fn id(&self) -> ViewId {
        ViewId::Valkey
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        self.scan()
    }

    fn open_left(&mut self) -> Act {
        let ns = match self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i).cloned())
        {
            Some(LeftRow::Ns(ns)) => ns,
            Some(LeftRow::Conn(name)) => return Act::Connect(name),
            Some(LeftRow::Section(a)) => {
                return Act::Note(format!(
                    "[{}]: n adds a connection here, Enter on one connects",
                    a.section()
                ));
            }
            None => return Act::None,
        };
        self.ns = ns.clone();
        self.pattern = ns;
        self.base.mid.set_filter("");
        self.base.focus = Focus::Middle;
        Act::Run(self.scan())
    }

    fn open_mid(&mut self) -> Act {
        let Some(key) = self
            .base
            .mid
            .selected()
            .and_then(|i| self.keys.get(i).cloned())
        else {
            return Act::None;
        };
        self.base.detail = Some(Detail::loading(key.clone()));
        self.base.focus = Focus::Detail;
        self.open_key = Some(key.clone());
        Act::Run(Job::KvInspect { key })
    }

    fn up_mid(&mut self) -> Option<Act> {
        None
    }

    fn refresh(&mut self, f: Focus) -> Act {
        match (f, &self.open_key) {
            (Focus::Detail, Some(k)) => Act::Run(Job::KvInspect { key: k.clone() }),
            _ => Act::Run(self.scan()),
        }
    }

    fn next_page(&self) -> Option<Job> {
        (self.cursor != 0).then(|| Job::KvScan {
            cursor: self.cursor,
            pattern: self.pattern.clone(),
            append: true,
        })
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => match self
                .base
                .left
                .selected()
                .and_then(|i| self.ns_rows.get(i))?
            {
                LeftRow::Ns(n) => Some(n.clone()),
                // A connection's name (never its URL: it may hold a password).
                LeftRow::Conn(n) => Some(n.clone()),
                LeftRow::Section(_) => None,
            },
            _ => self
                .base
                .mid
                .selected()
                .and_then(|i| self.keys.get(i).cloned()),
        }
    }

    fn delete(&self) -> Act {
        Act::Note("the Valkey view has no writes".into())
    }

    fn put(&self) -> Act {
        self.delete()
    }

    fn filter_done(&mut self, f: Focus) -> Act {
        if f != Focus::Middle {
            return Act::None;
        }
        let q = self.base.mid.filter.trim().to_string();
        let pattern = if q.is_empty() {
            self.ns.clone()
        } else if q.contains(['*', '?', '[']) {
            q
        } else {
            format!("{}*{q}*", self.ns.trim_end_matches('*'))
        };
        if pattern == self.pattern {
            return Act::None;
        }
        self.pattern = pattern;
        Act::Run(self.scan())
    }

    fn clear(&mut self, f: Focus) -> Act {
        if f == Focus::Middle && self.vsearch.take().is_some() {
            self.base.mid.set_only(None);
            return Act::Note("value search cleared".into());
        }
        if f != Focus::Middle {
            if !self.base.left.filter.is_empty() {
                self.base.left.set_filter("");
            }
            return Act::None;
        }
        self.base.mid.set_filter("");
        if self.pattern != self.ns {
            self.pattern = self.ns.clone();
            return Act::Run(self.scan());
        }
        Act::None
    }

    fn export(&self, f: Focus) -> Act {
        match f {
            Focus::Detail => match &self.open_key {
                Some(k) => Act::Export(ExportForm::new(
                    format!("export the value of {k}"),
                    &format!("{}.txt", file_name(k)),
                    Pending::Fixed(ExportSpec::KvValue { key: k.clone() }),
                )),
                None => Act::None,
            },
            Focus::Middle => {
                let keys = self.listed();
                if keys.is_empty() {
                    return Act::Note("nothing listed to export".into());
                }
                Act::Export(ExportForm::new(
                    format!(
                        "export {} listed keys as {{key, type, ttl, value}}",
                        keys.len()
                    ),
                    "valkey-keys.json",
                    Pending::KvKeys { keys },
                ))
            }
            Focus::Left => Act::Note("s exports keys (middle) or a value (detail)".into()),
        }
    }

    fn merge(&mut self, o: Outcome) -> Act {
        match o {
            Outcome::KvScan {
                pattern,
                page,
                append,
            } if pattern == self.pattern => {
                self.add_keys(&page.keys);
                let meta = page.keys.clone();
                self.set_keys(page.keys, append);
                self.cursor = page.cursor;
                self.base.loaded = true;
                if meta.is_empty() {
                    Act::None
                } else {
                    Act::Run(Job::KvMeta { keys: meta })
                }
            }
            Outcome::KvMeta(m) => {
                for (k, t, ttl) in m {
                    if let Some(&i) = self.index.get(&k) {
                        self.base.mid.set_label(i, key_row(&k, Some(&t), Some(ttl)));
                    }
                }
                Act::None
            }
            Outcome::KvDetail { typed, doc, table }
                if self.open_key.as_deref() == Some(typed.key.as_str()) =>
            {
                let meta = meta_line(&typed);
                let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                let mut d = Detail::with_arc(typed.key, Some(meta), doc);
                if let Some(t) = table {
                    d = d.with_table(t);
                }
                d.view.full = full;
                self.base.detail = Some(d);
                Act::None
            }
            Outcome::KvMore { key, shape, next } if self.open_key.as_deref() == Some(&key) => {
                if let Some(d) = self.base.detail.as_mut() {
                    d.more_rows(shape, next);
                    if let Some((_, n)) = d.table_rows() {
                        return Act::Note(format!("{n} read"));
                    }
                }
                Act::None
            }
            Outcome::KvValueHits {
                search_id,
                checked,
                total,
                hits,
                done,
                cancelled,
            } => {
                let Some(v) = self.vsearch.as_mut().filter(|v| v.search_id == search_id) else {
                    return Act::None;
                };
                v.checked = checked;
                v.total = total;
                v.hits
                    .extend(hits.iter().filter_map(|k| self.index.get(k).copied()));
                if done {
                    v.running = false;
                    v.cancelled = cancelled;
                }
                let only = v.hits.clone();
                let checked = if done {
                    format!(" in {checked}")
                } else {
                    format!(", {checked}")
                };
                let note = format!(
                    "value search \"{}\": {} hit(s){checked}/{total} key(s){}{}",
                    v.query,
                    v.hits.len(),
                    if done { "" } else { " checked" },
                    match (v.cancelled, v.capped) {
                        (true, true) => " (cancelled; the first {total} listed)",
                        (true, false) => " (cancelled)",
                        (false, true) => " (the first {total} listed)",
                        _ => "",
                    }
                    .replace("{total}", &total.to_string()),
                );
                self.base.mid.set_only(Some(only));
                Act::Note(note)
            }
            _ => Act::None,
        }
    }

    fn left_title(&self) -> String {
        if self.conns.is_empty() {
            format!("namespaces  {}", self.namespaces.len())
        } else {
            format!(
                "connections {}  namespaces {}",
                self.conns.len(),
                self.namespaces.len()
            )
        }
    }

    fn mid_title(&self) -> String {
        let mut t = format!(
            "keys  match {}  {}",
            self.pattern,
            count(self.keys.len(), self.cursor != 0)
        );
        if let Some(v) = &self.vsearch {
            let state = if v.running { "..." } else { "" };
            t.push_str(&format!("  ?{}: {} hits{state}", v.query, v.hits.len()));
        }
        t
    }

    fn mid_hint(&self) -> &'static str {
        if self.connected.is_none() && !self.conns.is_empty() {
            "(not connected)  Enter on a connection connects  n adds one"
        } else {
            "(no keys match)  R re-reads"
        }
    }

    fn summary(&self) -> String {
        format!(
            "Valkey: {} keys matching {}{}",
            self.keys.len(),
            self.pattern,
            self.open_key
                .as_deref()
                .map(|k| format!(", open: {k}"))
                .unwrap_or_default()
        )
    }
}
