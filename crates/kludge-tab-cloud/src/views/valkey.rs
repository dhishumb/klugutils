//! Valkey: the connections (the profile's own `VALKEY_*` one, then the
//! stored `cloud/valkey` rows; `@` = this session's, `Enter` connects)
//! and, once connected, the namespace tree (every `:` segment of the
//! keys seen so far: `adaptv2:` > `dev:` > ...; `Enter` / `l` expands or
//! lists a node's keys, `h` collapses, a one-child chain is one row) on
//! the left. A connect reads one bounded `SCAN` page to draw the tree and
//! lists the first group's keys - never every key; with no group the
//! keys pane says so and `*  all keys` stays one `Enter` away,
//! the keys `SCAN MATCH` finds in the middle (type and TTL filled in by a
//! follow-up job), the selected key's value on the right. `/` in the
//! middle filters the loaded keys live and, on `Enter`, becomes the
//! server-side `MATCH` (a bare word `*word*`, inside the namespace) with
//! the local filter kept on top. `?` searches the values of the listed
//! keys (at most `[cloud] value_search_max_keys`) on a worker; the middle
//! then shows only the hits. `w` in the keys watches them: every `[cloud]
//! valkey_watch_secs` the SCAN runs again and the open value is read
//! again, the cursor kept on its key by name ([`ValkeyView::watch_tick`]).
//! `R` refreshes the level of the pane it is pressed in and moves
//! nothing: the keys pane SCANs its pattern again (cursor by key name,
//! badges kept drawn until read again, the tree following the listing)
//! and re-reads the open value in place; the detail re-reads its value in
//! place (filters, zoom, search and place re-applied); the left pane
//! does the keys' level after the tab re-read the connections and the
//! profile.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{Act, Base, Focus, View, count};
use crate::connections::{ConnAuth, ConnEntry};
use crate::detail::Detail;
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::jobs::{Job, Outcome, ViewId, size, ttl_text};
use crate::valkey::{ScanCursor, Typed, badge};

/// The keys pane's footer while a cluster's topology is not readable.
pub const ONE_NODE: &str = "one node: topology not readable";

/// The keys pane's hint while no group is chosen (the connect's sample
/// found no `:` group, or the keyspace is empty).
pub const PICK_GROUP: &str = "pick a group, or * for all keys";

/// A cursor move in the key list opens the detail after this long
/// without another move (scrolling past keys reads none of them).
pub const PREVIEW_DELAY: Duration = Duration::from_millis(120);

/// The detail's title and the status when the open key no longer exists.
pub const KEY_GONE: &str = "(key gone)";

/// The badges' screenful before the first frame (the pane's height is
/// known after one).
const FIRST_SCREEN: usize = 50;

/// `w`: the keys (and the open value) read again every `every`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watch {
    pub every: Duration,
    /// When the next tick is due.
    pub next: Instant,
}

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
    /// A namespace node by its full prefix (`a:b:`; `*` = every key).
    Ns(String),
}

/// A namespace node: the keys under its prefix, and those whose last
/// `:` is its own (not under a deeper node).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NsNode {
    pub count: usize,
    pub direct: usize,
}

/// A row of the namespace tree as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// The node's full prefix (`adaptv2:dev:`): what its keys match.
    pub prefix: String,
    /// What the row shows: the prefix past its drawn parent's (a merged
    /// one-child chain shows the whole run, `adaptv2:rest:`).
    pub label: String,
    pub depth: usize,
    pub count: usize,
    /// Child rows (0: a leaf node).
    pub children: usize,
    /// Every drawn ancestor is expanded.
    pub visible: bool,
    /// The drawn parent's prefix.
    pub parent: Option<String>,
}

/// Count `key` into `nodes`: one node per `:`-terminated prefix.
pub fn add_to_tree(nodes: &mut BTreeMap<String, NsNode>, key: &str) {
    let mut last = None;
    for (i, _) in key.match_indices(':') {
        let p = &key[..=i];
        match nodes.get_mut(p) {
            Some(n) => n.count += 1,
            None => {
                nodes.insert(
                    p.to_string(),
                    NsNode {
                        count: 1,
                        direct: 0,
                    },
                );
            }
        }
        last = Some(i);
    }
    if let Some(i) = last
        && let Some(n) = nodes.get_mut(&key[..=i])
    {
        n.direct += 1;
    }
}

/// Take `key` out of `nodes` (it is gone): a node left with no key goes.
pub fn remove_from_tree(nodes: &mut BTreeMap<String, NsNode>, key: &str) {
    if let Some(i) = key.rfind(':')
        && let Some(n) = nodes.get_mut(&key[..=i])
    {
        n.direct = n.direct.saturating_sub(1);
    }
    for (i, _) in key.match_indices(':') {
        let p = &key[..=i];
        if let Some(n) = nodes.get_mut(p) {
            n.count = n.count.saturating_sub(1);
            if n.count == 0 {
                nodes.remove(p);
            }
        }
    }
}

/// The prefix one segment up (`a:b:` -> `a:`; a top-level node -> `*`).
fn parent_prefix(p: &str) -> &str {
    p.strip_suffix(':')
        .and_then(|s| s.rfind(':'))
        .map_or("*", |i| &p[..=i])
}

/// The tree's rows in order (the nodes' prefixes sort into a preorder):
/// a node with no keys of its own and exactly one child is merged into
/// that child's row. `expanded` holds the drawn rows' prefixes.
pub fn tree_rows(nodes: &BTreeMap<String, NsNode>, expanded: &HashSet<String>) -> Vec<TreeRow> {
    let list: Vec<(&str, &NsNode)> = nodes.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let depth = |p: &str| p.matches(':').count() - 1;
    // Pass 1: each node's child count (the parent is the stack's top).
    let mut children = vec![0usize; list.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (i, (p, _)) in list.iter().enumerate() {
        let d = depth(p);
        while stack.len() > d {
            stack.pop();
        }
        if let Some(&top) = stack.last()
            && p.starts_with(list[top].0)
        {
            children[top] += 1;
        }
        stack.push(i);
    }
    // Pass 2: merge one-child chains, place and show the rows.
    struct At {
        idx: usize,
        merged: bool,
        // For a merged node: what its child inherits.
        cut: usize,
        row_depth: usize,
        visible: bool,
        parent: Option<String>,
    }
    let mut out = Vec::new();
    let mut stack: Vec<At> = Vec::new();
    for (i, (p, n)) in list.iter().enumerate() {
        let d = depth(p);
        while stack.len() > d {
            stack.pop();
        }
        let (cut, row_depth, visible, parent) = match stack.last() {
            Some(top) if top.merged => (top.cut, top.row_depth, top.visible, top.parent.clone()),
            Some(top) => {
                let tp = list[top.idx].0;
                (
                    tp.len(),
                    top.row_depth + 1,
                    top.visible && expanded.contains(tp),
                    Some(tp.to_string()),
                )
            }
            None => (0, 0, true, None),
        };
        let merged = n.direct == 0 && children[i] == 1;
        if !merged {
            out.push(TreeRow {
                prefix: p.to_string(),
                label: p[cut..].to_string(),
                depth: row_depth,
                count: n.count,
                children: children[i],
                visible,
                parent: parent.clone(),
            });
        }
        stack.push(At {
            idx: i,
            merged,
            cut,
            row_depth,
            visible,
            parent,
        });
    }
    // A merged node's single child is the drawn row: its child count
    // already is the drawn row's.
    out
}

/// `s` with the `SCAN MATCH` glob characters escaped.
pub fn glob_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The Valkey view.
#[derive(Debug)]
pub struct ValkeyView {
    pub base: Base,
    /// The `SCAN MATCH` pattern in force (empty: nothing listed).
    pub pattern: String,
    /// The namespace chosen on the left (`*` = every key, `a:*` a group;
    /// empty: none chosen yet - nothing is listed).
    pub ns: String,
    /// A group to choose after the connect's sample when it is still
    /// there (the same connection again: [`ValkeyView::prefer_group`]).
    prefer: Option<String>,
    /// Where the next page continues ([`ScanCursor::START`] = complete).
    pub cursor: ScanCursor,
    /// A listing's note already shown (a cluster whose topology is not
    /// readable): said once per connection, not per page.
    scan_note: Option<String>,
    /// The middle rows' keys.
    keys: Vec<String>,
    index: HashMap<String, usize>,
    /// Namespace node (`user:`, `user:eu:`) -> keys seen under it.
    namespaces: BTreeMap<String, NsNode>,
    /// The drawn tree nodes that are expanded (by prefix).
    expanded: HashSet<String>,
    /// The tree as drawn last (`rebuild_left`), by prefix.
    tree: HashMap<String, TreeRow>,
    /// The left rows shown with no filter (the collapsed tree's).
    visible: HashSet<usize>,
    seen: HashSet<String>,
    ns_rows: Vec<LeftRow>,
    /// The connections listed first on the left (`set_conns`).
    conns: Vec<ConnEntry>,
    /// The `[aws]` header's text when it says more than the count (an
    /// empty section: where its rows come from).
    aws_header: Option<String>,
    /// The connection this session uses (`@`), when one is.
    pub connected: Option<String>,
    /// The key the detail pane is for.
    open_key: Option<String>,
    /// `TYPE` / `TTL` read per key, for the list's lifetime (scrolling
    /// back reads nothing again; `R` and a watch tick mark them `stale`:
    /// drawn until read again; a key gone takes its badge along).
    meta: HashMap<String, (String, i64)>,
    /// Keys whose badges are asked (in a batch not answered yet).
    asked: HashSet<String>,
    /// The badge batches in flight: a detail request cancels them.
    badge_cancels: Vec<Arc<AtomicBool>>,
    /// The detail request in force (an older answer is dropped).
    detail_req: u64,
    /// A cursor move's detail, due at that time.
    preview: Option<(Instant, String)>,
    pub vsearch: Option<ValueSearch>,
    vgen: u64,
    /// `w`: on while `Some` (this session's view only).
    pub watch: Option<Watch>,
    /// A re-read's pattern: when that SCAN answers, the cursor stays on
    /// the key it is on then, by name (the same row when the key is gone).
    keep: Option<String>,
    /// Badges read before a re-read (`R`, a watch tick): asked again for
    /// the rows on screen, the old ones drawn meanwhile.
    stale: HashSet<String>,
    /// The detail request that re-reads the open value in place.
    reread: Option<u64>,
    /// After a re-read's first page: the keys listed before under that
    /// pattern which it lacked. Each later page of the pattern takes its
    /// keys out; once the listing is complete the rest are gone and leave
    /// the tree.
    prune: Option<(String, HashSet<String>)>,
}

impl Default for ValkeyView {
    fn default() -> Self {
        Self {
            base: Base {
                focus: Focus::Middle,
                ..Base::default()
            },
            pattern: String::new(),
            ns: String::new(),
            prefer: None,
            cursor: ScanCursor::START,
            scan_note: None,
            keys: Vec::new(),
            index: HashMap::new(),
            namespaces: BTreeMap::new(),
            expanded: HashSet::new(),
            tree: HashMap::new(),
            visible: HashSet::new(),
            seen: HashSet::new(),
            ns_rows: Vec::new(),
            conns: Vec::new(),
            aws_header: None,
            connected: None,
            open_key: None,
            meta: HashMap::new(),
            asked: HashSet::new(),
            badge_cancels: Vec::new(),
            detail_req: 0,
            preview: None,
            vsearch: None,
            vgen: 0,
            watch: None,
            keep: None,
            stale: HashSet::new(),
            reread: None,
            prune: None,
        }
    }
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
    /// The SCAN of the pattern in force; with none (no group chosen) the
    /// one bounded sample page that draws the tree again.
    fn scan(&self) -> Job {
        if self.pattern.is_empty() {
            return Job::KvDiscover { pick: false };
        }
        Job::KvScan {
            cursor: ScanCursor::START,
            pattern: self.pattern.clone(),
            append: false,
        }
    }

    /// The SCAN again, the cursor to stay on its key by name.
    fn rescan(&mut self) -> Job {
        if !self.pattern.is_empty() {
            self.keep = Some(self.pattern.clone());
        }
        self.scan()
    }

    /// The group listed now (its prefix, `a:`), if one is: `None` for
    /// `*` or nothing chosen.
    pub fn group(&self) -> Option<String> {
        let g = self.ns.strip_suffix('*').filter(|g| !g.is_empty())?;
        let mut out = String::with_capacity(g.len());
        let mut esc = false;
        for c in g.chars() {
            if c == '\\' && !esc {
                esc = true;
                continue;
            }
            esc = false;
            out.push(c);
        }
        Some(out)
    }

    /// After the connect's sample, choose `group` instead of the first
    /// one when the sample still has it (a reconnect to the same
    /// connection keeps the user's group).
    pub fn prefer_group(&mut self, group: Option<String>) {
        self.prefer = group;
    }

    /// The group a connect lists: the preferred one when it is a row of
    /// the tree, else the first row (a top-level node).
    fn default_group(&mut self) -> Option<String> {
        if let Some(p) = self.prefer.take()
            && self.tree.contains_key(&p)
        {
            return Some(p);
        }
        tree_rows(&self.namespaces, &self.expanded)
            .into_iter()
            .next()
            .map(|r| r.prefix)
    }

    /// List the keys under `prefix` (`SCAN MATCH <prefix>*`), its row
    /// under the left cursor (its ancestors opened).
    fn list_group(&mut self, prefix: &str) -> Act {
        let mut up = self.tree.get(prefix).and_then(|r| r.parent.clone());
        let opened = up.is_some();
        while let Some(p) = up {
            up = self.tree.get(&p).and_then(|r| r.parent.clone());
            self.expanded.insert(p);
        }
        if opened {
            self.rebuild_left();
        }
        self.select_ns(prefix);
        self.ns = format!("{}*", glob_escape(prefix));
        self.pattern = self.ns.clone();
        self.base.mid.set_filter("");
        Act::Run(self.scan())
    }

    /// Nothing listed (no group chosen): the keys pane empties.
    fn unlist(&mut self) {
        self.set_keys(Vec::new(), false, false);
        self.cursor = ScanCursor::START;
        self.prune = None;
        self.keep = None;
    }

    /// The keys' level (`R` in the keys or the left pane, a watch tick):
    /// the pattern in force SCANned again, the cursor to stay on its key
    /// by name; the badges read so far stay drawn and are asked again for
    /// the rows on screen.
    fn refresh_keys(&mut self) -> Job {
        self.stale.extend(self.meta.keys().cloned());
        self.rescan()
    }

    /// The open value read again in place ([`Detail::keep_view`]: its
    /// filters, zoom, search and place re-applied on the new value).
    /// Not while it is still loading, nor - unless `force` (`R` in the
    /// detail) - while a cursor move's newer key is about to open.
    fn reread_detail(&mut self, force: bool) -> Option<Job> {
        let key = self.open_key.clone()?;
        if (self.preview.is_some() && !force)
            || !self.base.detail.as_ref().is_some_and(Detail::rereadable)
        {
            return None;
        }
        self.detail_req += 1;
        self.reread = Some(self.detail_req);
        Some(Job::KvInspect {
            key,
            request: self.detail_req,
        })
    }

    /// `w`: watch the keys every `every` (from `now`), or stop. Returns
    /// the status note.
    pub fn toggle_watch(&mut self, every: Duration, now: Instant) -> String {
        if self.watch.take().is_some() {
            return "watch off".into();
        }
        self.watch = Some(Watch {
            every,
            next: now + every,
        });
        format!("watch: every {}s (w stops)", every.as_secs())
    }

    /// `[cloud] valkey_watch_secs` changed: a running watch follows (`None`
    /// = 0: it stops).
    pub fn set_watch_every(&mut self, every: Option<Duration>) {
        match (every, self.watch.as_mut()) {
            (Some(e), Some(w)) if w.every != e => {
                w.next = w.next.checked_sub(w.every).map_or(w.next, |t| t + e);
                w.every = e;
            }
            (None, Some(_)) => self.watch = None,
            _ => {}
        }
    }

    /// The watch's work at `now`: once due, the keys' level and the open
    /// value - what `R` in the keys runs - unless a request is still in
    /// flight - then the tick is skipped. The next
    /// tick is `every` after this one (a long pause owes one tick, not a
    /// backlog).
    pub fn watch_tick(&mut self, now: Instant) -> Vec<Job> {
        let Some(w) = self.watch.as_mut() else {
            return Vec::new();
        };
        if now < w.next {
            return Vec::new();
        }
        w.next = now + w.every;
        if self.base.loading > 0 || self.base.paging {
            return Vec::new();
        }
        let mut jobs = vec![self.refresh_keys()];
        if let Some(j) = self.reread_detail(false) {
            jobs.push(j);
        }
        jobs
    }

    /// The connections to list (`entries`) and the one in use. With
    /// nothing connected the left pane takes the keys.
    pub fn set_conns(&mut self, entries: Vec<ConnEntry>, connected: Option<String>) {
        self.set_conns_with(entries, connected, None);
    }

    /// [`ValkeyView::set_conns`] with the `[aws]` header's text (`None`:
    /// `[aws]  N`).
    pub fn set_conns_with(
        &mut self,
        entries: Vec<ConnEntry>,
        connected: Option<String>,
        aws_header: Option<String>,
    ) {
        // The first rows to pick from (also when a profile load brings them
        // after the namespaces of no connection were drawn).
        let first = self.conns.is_empty() && (self.ns_rows.is_empty() || !self.base.loaded);
        self.conns = entries;
        self.connected = connected;
        self.aws_header = aws_header;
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
        // Two sections, both always listed once there is anything (or the
        // `[aws]` header has something to say): the legacy `profile` entry
        // sits under the one its keys imply.
        if !self.conns.is_empty() || self.aws_header.is_some() {
            for sec in ConnAuth::SECTIONS {
                let here: Vec<&ConnEntry> = self.conns.iter().filter(|c| c.auth == sec).collect();
                match (&self.aws_header, sec) {
                    (Some(h), ConnAuth::Aws) => rows.push(h.clone()),
                    _ => rows.push(format!("[{}]  {}", sec.section(), here.len())),
                }
                keys.push(LeftRow::Section(sec));
                for c in here {
                    let mark = if self.connected.as_deref() == Some(c.name.as_str()) {
                        '@'
                    } else {
                        ' '
                    };
                    // An `[aws]` row's id is `aws:<name>`: the name shows.
                    let name = c
                        .name
                        .strip_prefix(crate::elasticache::AWS_ID)
                        .unwrap_or(&c.name);
                    rows.push(format!("  {mark} {name}  {}", c.shown));
                    keys.push(LeftRow::Conn(c.name.clone()));
                }
            }
        }
        // Namespaces only mean something with a connection (or with no
        // connection list at all: the profile's own, as before).
        let mut visible: HashSet<usize> = (0..rows.len()).collect();
        self.tree.clear();
        if self.connected.is_some() || self.conns.is_empty() {
            visible.insert(rows.len());
            rows.push(format!("*  all keys  {}", self.seen.len()));
            keys.push(LeftRow::Ns("*".into()));
            for r in tree_rows(&self.namespaces, &self.expanded) {
                let mark = match (r.children, self.expanded.contains(&r.prefix)) {
                    (0, _) => ' ',
                    (_, true) => '-',
                    (_, false) => '+',
                };
                if r.visible {
                    visible.insert(rows.len());
                }
                rows.push(format!(
                    "{:indent$}{mark} {}  {}",
                    "",
                    r.label,
                    r.count,
                    indent = 2 * r.depth
                ));
                keys.push(LeftRow::Ns(r.prefix.clone()));
                self.tree.insert(r.prefix.clone(), r);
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
        self.visible = visible;
        self.base.left.set_rows_with(rows, hay, true);
        self.apply_tree_filter();
        // Keep the cursor's row (a namespace gone: its nearest node still
        // drawn); with none yet, start on the first connection rather
        // than a section header.
        let at = sel.and_then(|s| self.left_row_for(&s)).or_else(|| {
            self.ns_rows
                .iter()
                .position(|n| matches!(n, LeftRow::Conn(_)))
        });
        if let Some(i) = at {
            self.base.left.select_row(i);
        }
    }

    /// Where the left row `sel` is now. A namespace node that is no row
    /// any more: the row it was merged into (its one child's), else its
    /// parent's, up to `*`.
    fn left_row_for(&self, sel: &LeftRow) -> Option<usize> {
        if let Some(i) = self.ns_rows.iter().position(|n| n == sel) {
            return Some(i);
        }
        let LeftRow::Ns(prefix) = sel else {
            return None;
        };
        let mut p = prefix.as_str();
        while p != "*" {
            if self.namespaces.contains_key(p)
                && let Some(i) = self
                    .ns_rows
                    .iter()
                    .position(|r| matches!(r, LeftRow::Ns(q) if q != "*" && q.starts_with(p)))
            {
                return Some(i);
            }
            p = parent_prefix(p);
        }
        self.ns_rows
            .iter()
            .position(|r| matches!(r, LeftRow::Ns(q) if q == "*"))
    }

    /// Count `keys` into the tree; whether it grew.
    fn count_keys(&mut self, keys: &[String]) -> bool {
        let mut grew = false;
        for k in keys {
            if self.seen.insert(k.clone()) {
                add_to_tree(&mut self.namespaces, k);
                grew = true;
            }
        }
        grew
    }

    /// `keys` are gone: out of the tree and the badges; whether any was in.
    fn forget_keys(&mut self, keys: &HashSet<String>) -> bool {
        let mut shrank = false;
        for k in keys {
            if self.seen.remove(k) {
                remove_from_tree(&mut self.namespaces, k);
                shrank = true;
            }
            self.meta.remove(k);
            self.stale.remove(k);
        }
        shrank
    }

    fn add_keys(&mut self, keys: &[String]) {
        if self.count_keys(keys) || self.ns_rows.is_empty() {
            self.rebuild_left();
        }
    }

    /// The collapsed tree hides rows; a `/` filter searches every node.
    fn apply_tree_filter(&mut self) {
        let only = self
            .base
            .left
            .filter
            .is_empty()
            .then(|| self.visible.clone());
        self.base.left.set_only(only);
    }

    /// Tests: the expanded nodes (sorted), the badges read, the open key.
    #[cfg(test)]
    pub(crate) fn probe(&self) -> (Vec<String>, usize, Option<String>) {
        let mut e: Vec<String> = self.expanded.iter().cloned().collect();
        e.sort();
        (e, self.meta.len(), self.open_key.clone())
    }

    /// The tree rows (tests and the probe).
    pub fn tree(&self) -> Vec<TreeRow> {
        tree_rows(&self.namespaces, &self.expanded)
    }

    /// Count `keys` into the tree as a SCAN page would (the probe).
    #[doc(hidden)]
    pub fn add_keys_for_tests(&mut self, keys: &[String]) {
        self.add_keys(keys);
    }

    /// Put the left cursor on the namespace node `prefix`.
    fn select_ns(&mut self, prefix: &str) {
        if let Some(i) = self
            .ns_rows
            .iter()
            .position(|r| *r == LeftRow::Ns(prefix.to_string()))
        {
            self.base.left.select_row(i);
        }
    }

    fn set_keys(&mut self, keys: Vec<String>, append: bool, keep: bool) {
        let base = if append { self.keys.len() } else { 0 };
        if !append {
            self.keys.clear();
            self.index.clear();
            self.vsearch = None;
        }
        // One row per key in a listing: a cluster's SCAN that started
        // again (its primaries changed) or a key on two primaries (a slot
        // moving) lists a key twice.
        let mut fresh = HashSet::new();
        let keys: Vec<String> = keys
            .into_iter()
            .filter(|k| !self.index.contains_key(k) && fresh.insert(k.clone()))
            .collect();
        for (i, k) in keys.iter().enumerate() {
            self.index.insert(k.clone(), base + i);
        }
        self.keys.extend(keys.iter().cloned());
        let rows = keys
            .iter()
            .map(|k| match self.meta.get(k) {
                Some((t, ttl)) => key_row(k, Some(t), Some(*ttl)),
                None => key_row(k, None, None),
            })
            .collect();
        let hay = keys;
        if append {
            self.base.mid.extend_with(rows, hay);
        } else {
            self.base.mid.set_rows_with(rows, hay, keep);
        }
    }

    /// Ask for `key`'s detail now (`Enter`, or a settled cursor move):
    /// the badge batches not started yet are cancelled, so the detail is
    /// never behind them.
    pub fn request_detail(&mut self, key: String, focus: bool) -> Job {
        self.preview = None;
        self.reread = None;
        for c in self.badge_cancels.drain(..) {
            c.store(true, Ordering::Relaxed);
        }
        self.detail_req += 1;
        let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
        let mut d = Detail::loading(key.clone());
        d.view.full = full;
        self.base.detail = Some(d);
        if focus {
            self.base.focus = Focus::Detail;
        }
        self.open_key = Some(key.clone());
        Job::KvInspect {
            key,
            request: self.detail_req,
        }
    }

    /// The badges of the rows on screen not read or asked yet: one batch
    /// (one pipeline) per screenful.
    fn badge_job(&mut self) -> Option<Job> {
        let p = &self.base.mid;
        let h = if p.height == 0 {
            FIRST_SCREEN
        } else {
            p.height
        };
        let keys: Vec<String> = p
            .shown
            .iter()
            .skip(p.top)
            .take(h)
            .filter_map(|&i| self.keys.get(i))
            .filter(|k| {
                (!self.meta.contains_key(*k) || self.stale.contains(*k)) && !self.asked.contains(*k)
            })
            .cloned()
            .collect();
        if keys.is_empty() {
            return None;
        }
        for k in &keys {
            self.asked.insert(k.clone());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.badge_cancels.push(cancel.clone());
        Some(Job::KvMeta { keys, cancel })
    }

    /// A cursor move's detail is waiting for its delay.
    pub fn preview_pending(&self) -> bool {
        self.preview.is_some()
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

    /// One bounded sample page, never the whole keyspace: its merge
    /// draws the tree and lists the first group (or the preferred one).
    fn initial(&mut self) -> Job {
        Job::KvDiscover { pick: true }
    }

    fn open_left(&mut self) -> Act {
        let ns = match self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i).cloned())
        {
            Some(LeftRow::Ns(ns)) if ns == "*" => ns,
            Some(LeftRow::Ns(prefix)) => {
                let row = self.tree.get(&prefix).cloned();
                // A collapsed node with children: expand it (a second
                // `Enter` lists its keys).
                if let Some(r) = &row
                    && r.children > 0
                    && !self.expanded.contains(&prefix)
                    && self.base.left.filter.is_empty()
                {
                    self.expanded.insert(prefix.clone());
                    self.rebuild_left();
                    self.select_ns(&prefix);
                    return Act::None;
                }
                // Found through a filter: open its ancestors, so it is
                // still in view once the filter is cleared.
                let mut up = row.and_then(|r| r.parent);
                while let Some(p) = up {
                    self.expanded.insert(p.clone());
                    up = self.tree.get(&p).and_then(|r| r.parent.clone());
                }
                format!("{}*", glob_escape(&prefix))
            }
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
        Act::Run(self.request_detail(key, true))
    }

    fn moved(&mut self, f: Focus) -> Act {
        if f == Focus::Middle {
            let key = self
                .base
                .mid
                .selected()
                .and_then(|i| self.keys.get(i).cloned());
            self.preview = match key {
                Some(k) if self.open_key.as_ref() != Some(&k) => {
                    Some((Instant::now() + PREVIEW_DELAY, k))
                }
                _ => None,
            };
        }
        Act::None
    }

    fn wanted(&mut self) -> Vec<Job> {
        let mut jobs = Vec::new();
        if let Some((due, key)) = self.preview.clone()
            && Instant::now() >= due
        {
            jobs.push(self.request_detail(key, false));
        }
        if let Some(j) = self.badge_job() {
            jobs.push(j);
        }
        jobs
    }

    fn busy(&self) -> bool {
        self.preview_pending()
    }

    fn up_mid(&mut self) -> Option<Act> {
        None
    }

    fn left_back(&mut self) -> bool {
        let Some(LeftRow::Ns(prefix)) = self
            .base
            .left
            .selected()
            .and_then(|i| self.ns_rows.get(i).cloned())
        else {
            return false;
        };
        let Some(row) = self.tree.get(&prefix).cloned() else {
            return false;
        };
        let target = if row.children > 0 && self.expanded.remove(&prefix) {
            prefix
        } else if let Some(p) = row.parent {
            self.expanded.remove(&p);
            p
        } else {
            return false;
        };
        self.rebuild_left();
        self.select_ns(&target);
        true
    }

    fn filter_changed(&mut self, f: Focus) {
        if f == Focus::Left {
            self.apply_tree_filter();
        }
    }

    /// `R`: the pane's level, nothing moved. The detail: its value again
    /// in place. The keys (and the left pane, after the tab's connection
    /// and profile re-read): the keys' level and the open value in place.
    fn refresh(&mut self, f: Focus) -> Act {
        if f == Focus::Detail
            && let Some(k) = self.open_key.clone()
        {
            return match self.reread_detail(true) {
                Some(j) => Act::Run(j),
                // Still loading: ask again (nothing on screen to keep).
                None => Act::Run(self.request_detail(k, true)),
            };
        }
        let scan = Act::Run(self.refresh_keys());
        match self.reread_detail(false) {
            Some(j) => Act::Batch(vec![scan, Act::Run(j)]),
            None => scan,
        }
    }

    fn next_page(&self) -> Option<Job> {
        self.cursor.more().then(|| Job::KvScan {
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
        if self.pattern.is_empty() {
            self.unlist();
            return Act::None;
        }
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
                self.apply_tree_filter();
            }
            return Act::None;
        }
        self.base.mid.set_filter("");
        if self.pattern != self.ns {
            self.pattern = self.ns.clone();
            if self.pattern.is_empty() {
                // No group chosen: back to nothing listed, never a scan
                // of everything.
                self.unlist();
                return Act::None;
            }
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
                // A re-read: the key under the cursor now (it may have moved
                // while the SCAN ran) stays under it.
                let keep = !append && self.keep.take().is_some_and(|p| p == pattern);
                let at = keep
                    .then(|| self.base.mid.selected().and_then(|i| self.keys.get(i)))
                    .flatten()
                    .cloned();
                // The tree follows a re-read: what this pattern listed
                // before and the fresh listing lacks is gone - once the
                // listing is complete (a later page may still hold it).
                if keep {
                    let fresh: HashSet<&str> = page.keys.iter().map(String::as_str).collect();
                    let missing = self
                        .keys
                        .iter()
                        .filter(|k| !fresh.contains(k.as_str()))
                        .cloned()
                        .collect();
                    self.prune = Some((pattern.clone(), missing));
                } else if !append {
                    self.prune = None;
                } else if let Some((p, missing)) = self.prune.as_mut()
                    && *p == pattern
                {
                    for k in &page.keys {
                        missing.remove(k);
                    }
                }
                let mut tree = self.count_keys(&page.keys);
                if !page.cursor.more()
                    && let Some((p, missing)) = self.prune.take()
                    && p == pattern
                {
                    tree |= self.forget_keys(&missing);
                }
                // A value search's hits follow their keys to the new rows.
                let hits: Option<HashSet<String>> = keep
                    .then(|| {
                        let v = self.vsearch.as_ref()?;
                        Some(
                            v.hits
                                .iter()
                                .filter_map(|&i| self.keys.get(i).cloned())
                                .collect(),
                        )
                    })
                    .flatten();
                let search = if keep { self.vsearch.take() } else { None };
                self.set_keys(page.keys, append, keep);
                if let (Some(mut v), Some(h)) = (search, hits) {
                    v.hits = h
                        .iter()
                        .filter_map(|k| self.index.get(k).copied())
                        .collect();
                    self.base.mid.set_only(Some(v.hits.clone()));
                    self.vsearch = Some(v);
                }
                if let Some(&i) = at.as_ref().and_then(|k| self.index.get(k)) {
                    self.base.mid.select_row(i);
                }
                if tree || self.ns_rows.is_empty() {
                    self.rebuild_left();
                }
                self.cursor = page.cursor;
                self.base.loaded = true;
                // The badges follow for the rows on screen (`wanted`).
                if page.note.is_some() {
                    // The keys pane's border keeps saying it (the full
                    // text went to the status line).
                    self.base.mid.footer = Some(ONE_NODE.into());
                }
                match page.note {
                    Some(n) if self.scan_note.as_ref() != Some(&n) => {
                        self.scan_note = Some(n.clone());
                        Act::Note(n)
                    }
                    _ => Act::None,
                }
            }
            Outcome::KvDiscover { page, pick } => {
                if self.count_keys(&page.keys) || self.ns_rows.is_empty() {
                    self.rebuild_left();
                }
                self.base.loaded = true;
                if page.note.is_some() {
                    self.base.mid.footer = Some(ONE_NODE.into());
                }
                let mut acts = Vec::new();
                if let Some(n) = page.note
                    && self.scan_note.as_ref() != Some(&n)
                {
                    self.scan_note = Some(n.clone());
                    acts.push(Act::Note(n));
                }
                // The connect's sample: the first group's keys (a pick made
                // meanwhile wins). No group: nothing listed, the left pane
                // takes the keys so one is picked there.
                if pick && self.ns.is_empty() {
                    match self.default_group() {
                        Some(g) => acts.push(self.list_group(&g)),
                        None => {
                            self.prefer = None;
                            if self.base.focus == Focus::Middle {
                                self.base.focus = Focus::Left;
                            }
                        }
                    }
                }
                match acts.len() {
                    0 => Act::None,
                    1 => acts.remove(0),
                    _ => Act::Batch(acts),
                }
            }
            Outcome::KvMeta { meta, skipped } => {
                self.badge_cancels.retain(|c| !c.load(Ordering::Relaxed));
                for k in skipped {
                    self.asked.remove(&k);
                }
                for (k, t, ttl) in meta {
                    self.asked.remove(&k);
                    self.stale.remove(&k);
                    if let Some(&i) = self.index.get(&k) {
                        self.base.mid.set_label(i, key_row(&k, Some(&t), Some(ttl)));
                    }
                    self.meta.insert(k, (t, ttl));
                }
                Act::None
            }
            Outcome::KvDetail {
                request,
                typed,
                doc,
                table,
            } if request == self.detail_req
                && self.open_key.as_deref() == Some(typed.key.as_str()) =>
            {
                let meta = meta_line(&typed);
                let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                let gone = typed.kind == "none";
                let key = typed.key.clone();
                let mut d = Detail::with_arc(typed.key, Some(meta), doc);
                if let Some(t) = table {
                    d = d.with_table(t);
                }
                d.view.full = full;
                let reread = self.reread.take() == Some(request);
                let mut note = None;
                if gone {
                    // The one change a re-read makes to the view.
                    let was = self
                        .base
                        .detail
                        .as_ref()
                        .is_some_and(|o| o.title.ends_with(KEY_GONE));
                    d.title = format!("{key}  {KEY_GONE}");
                    note = (!was).then(|| format!("{key}: {KEY_GONE}"));
                } else if reread && let Some(old) = self.base.detail.as_ref() {
                    // A re-read (`R`, the watch): the place in the value
                    // stays, filters and zoom re-applied on the new value.
                    note = d.keep_view(old);
                }
                self.base.detail = Some(d);
                note.map_or(Act::None, Act::Note)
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
        let top = self.tree.values().filter(|r| r.parent.is_none()).count();
        if self.conns.is_empty() {
            format!("namespaces  {top}")
        } else {
            format!("connections {}  namespaces {top}", self.conns.len())
        }
    }

    fn mid_title(&self) -> String {
        if self.pattern.is_empty() {
            return "keys".into();
        }
        let mut t = format!(
            "keys  match {}  {}",
            self.pattern,
            count(self.keys.len(), self.cursor.more())
        );
        if let Some(v) = &self.vsearch {
            let state = if v.running { "..." } else { "" };
            t.push_str(&format!("  ?{}: {} hits{state}", v.query, v.hits.len()));
        }
        if let Some(w) = &self.watch {
            t.push_str(&format!("  watch {}s", w.every.as_secs()));
        }
        t
    }

    fn mid_hint(&self) -> &'static str {
        if self.connected.is_none() && !self.conns.is_empty() {
            "(not connected)  Enter on a connection connects  n adds one"
        } else if self.pattern.is_empty() {
            PICK_GROUP
        } else {
            "(no keys match)  R re-reads"
        }
    }

    fn summary(&self) -> String {
        if self.pattern.is_empty() {
            return "Valkey: no group chosen (no keys listed)".into();
        }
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
