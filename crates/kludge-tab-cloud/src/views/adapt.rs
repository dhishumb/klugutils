//! Adapt: the providers of the template gateway across its stores. Left:
//! the provider list (every `$LATEST` record joined by name with the
//! `<prefix>*` Valkey keys; runtime, last install and cache columns fill
//! in per visible row). Middle: the selected provider's sections. Right:
//! the section in the read-only viewer; `Enter` on a version diffs its
//! mappings against `$LATEST`, on an install / runtime row / cache field
//! / mapping / extra row opens it (Esc back). Every store is its own job;
//! a failed one says so in its section. Read-only, always.

use std::collections::HashMap;
use std::sync::Arc;

use kludge_buffer::json_view::JsonDoc;
use serde_json::Value;

use super::{Act, Base, Focus, View};
use crate::adapt::{
    self, AdaptConfig, Cache, CacheCol, Facts, Flag, Install, Loaded, Provider, Row, Runtime,
};
use crate::detail::Detail;
use crate::export::{ExportForm, Pending, file_name};
use crate::jobs::{AdaptData, AdaptPart, AdaptTag, AdaptWork, Job, Outcome, ViewId, size};

/// The list's columns (`header` names them; `row_label` fills them).
const W_NAME: usize = 15;
const W_ID: usize = 6;
const W_LATEST: usize = 4;
const W_CG: usize = 8;
const W_STATE: usize = 8;
const W_RUNTIME: usize = 8;
const W_INSTALL: usize = 14;

/// The list's column header (drawn above the panes).
pub fn header() -> String {
    format!(
        "{:<W_NAME$} {:<W_ID$} {:<W_LATEST$} {:<W_CG$} {:<W_STATE$} {:<W_RUNTIME$} {:<W_INSTALL$} {}",
        "name", "id", "ver", "change", "state", "runtime", "last install", "cache"
    )
}

/// The list's order (`s` on the list cycles it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    /// `updatedAt`, newest first.
    Updated,
    /// The last install's `createdAt`, newest first (rows not read yet last).
    LastInstall,
}

impl Sort {
    fn next(self) -> Sort {
        match self {
            Sort::Name => Sort::Updated,
            Sort::Updated => Sort::LastInstall,
            Sort::LastInstall => Sort::Name,
        }
    }

    /// The title's word.
    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Updated => "updated",
            Sort::LastInstall => "last install",
        }
    }
}

/// A section of the selected provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Overview,
    Access,
    Versions,
    Installs,
    Runtime,
    Cache,
    Mappings,
    Health,
    Artifact,
    /// `ADAPT_EXTRA_TABLES` entry `i`.
    Extra(usize),
}

/// What `A` (from the Valkey or the DynamoDB view) asks to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Name(String),
    Id(String),
}

/// A section line `Enter` opens.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Version(usize),
    Install(usize),
    Runtime(usize),
    CacheField(usize),
    Mapping(String),
    Extra(usize, usize),
}

/// The provider whose sections are up, and each store's answer.
#[derive(Clone, Debug)]
pub struct Selected {
    pub name: String,
    pub provider: Option<Provider>,
    /// The hash read for the Cache section.
    pub cache_key: String,
    /// Plain records by primary key, newest first (`$LATEST` included).
    pub versions: Loaded<Vec<Value>>,
    pub rbac: Loaded<Option<Value>>,
    pub installs: Loaded<Vec<Install>>,
    pub runtime: Loaded<Vec<Runtime>>,
    pub cache: Loaded<Option<Cache>>,
    pub extras: Vec<Loaded<Vec<Value>>>,
}

impl Selected {
    /// The `$LATEST` record as read by primary key (with `mappings`).
    pub fn latest_record(&self) -> Option<&Value> {
        self.versions.ready()?.iter().find(|v| adapt::is_latest(v))
    }

    /// The numbered versions, newest first.
    pub fn numbered(&self) -> Vec<&Value> {
        self.versions
            .ready()
            .map(|v| v.iter().filter(|x| !adapt::is_latest(x)).collect())
            .unwrap_or_default()
    }

    /// The derived health flags.
    pub fn flags(&self) -> Vec<Flag> {
        adapt::health(&Facts {
            provider: self.provider.as_ref(),
            runtime: &self.runtime,
            installs: &self.installs,
            cache: &self.cache,
            rbac: &self.rbac,
        })
    }
}

/// The Adapt view.
#[derive(Debug)]
pub struct AdaptView {
    pub base: Base,
    pub cfg: Option<Arc<AdaptConfig>>,
    pub providers: Loaded<Vec<Provider>>,
    pub keys: Loaded<Vec<String>>,
    /// Provider id -> its registry rows.
    pub registry: Loaded<HashMap<String, Vec<Runtime>>>,
    /// The list (pane row `i` = `rows[i]`).
    pub rows: Vec<Row>,
    /// Provider id -> its newest install (asked per visible row).
    pub last_install: HashMap<String, Loaded<Option<Install>>>,
    /// Hash key -> its `metadata.version` (asked per visible row).
    pub meta: HashMap<String, Loaded<Option<i64>>>,
    pub sort: Sort,
    pub sel: Option<Selected>,
    /// Bumped per selection: a section answer of an older one is dropped.
    pub generation: u64,
    pub sections: Vec<Section>,
    /// The section the detail shows, for which selection.
    shown: Option<(u64, Section)>,
    targets: Vec<(usize, Target)>,
    /// The section's detail while `Enter` opened a row over it.
    drill: Option<Detail>,
    pub pending_pick: Option<Pick>,
}

impl Default for AdaptView {
    fn default() -> Self {
        Self {
            base: Base::default(),
            cfg: None,
            providers: Loaded::Pending,
            keys: Loaded::Pending,
            registry: Loaded::Pending,
            rows: Vec::new(),
            last_install: HashMap::new(),
            meta: HashMap::new(),
            sort: Sort::Name,
            sel: None,
            generation: 0,
            sections: Vec::new(),
            shown: None,
            targets: Vec::new(),
            drill: None,
            pending_pick: None,
        }
    }
}

/// `s` cut to `w` columns (no ellipsis glyph: ASCII `~` marks a cut).
fn cut(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(w.saturating_sub(1)).collect();
        t.push('~');
        t
    }
}

/// A value as one line: strings as they are, arrays of strings joined.
fn shown_value(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "-".into(),
        Some(Value::String(s)) if s.is_empty() => "-".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => {
            if a.is_empty() {
                "-".into()
            } else {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        Some(other) => other.to_string(),
    }
}

/// A section's text and the lines `Enter` opens.
#[derive(Default)]
struct Doc {
    text: String,
    lines: usize,
    targets: Vec<(usize, Target)>,
}

impl Doc {
    fn line(&mut self, s: impl AsRef<str>) {
        for l in s.as_ref().split('\n') {
            self.text.push_str(l);
            self.text.push('\n');
            self.lines += 1;
        }
    }

    fn target(&mut self, s: impl AsRef<str>, t: Target) {
        self.targets.push((self.lines, t));
        self.line(s);
    }

    fn state<T>(&mut self, l: &Loaded<T>, store: &str) -> bool {
        match l {
            Loaded::Pending => self.line(format!("loading ({store})...")),
            Loaded::Failed(e) => {
                self.line(format!("{store} failed:"));
                self.line(format!("  {e}"));
                self.line("");
                self.line("(the other sections are read independently; R re-reads)");
            }
            Loaded::Skip(s) => self.line(s),
            Loaded::Ready(_) => return true,
        }
        false
    }
}

impl AdaptView {
    /// Take the profile's Adapt settings (`None`: not configured).
    pub fn set_config(&mut self, cfg: Option<AdaptConfig>) {
        self.cfg = cfg.map(Arc::new);
    }

    fn job(tag: AdaptTag, work: AdaptWork) -> Act {
        Act::Run(Job::Adapt { tag, work })
    }

    /// The list's three reads: the `$LATEST` records, the Valkey keys,
    /// the runtime registry (each its own job).
    fn list_jobs(&mut self) -> Act {
        let Some(cfg) = self.cfg.clone() else {
            return Act::None;
        };
        self.providers = Loaded::Pending;
        self.keys = Loaded::Pending;
        self.registry = Loaded::Pending;
        let escaped: String = cfg
            .live_prefix
            .chars()
            .flat_map(|c| {
                if matches!(c, '*' | '?' | '[' | ']' | '\\') {
                    vec!['\\', c]
                } else {
                    vec![c]
                }
            })
            .collect();
        Act::Batch(vec![
            Self::job(
                AdaptTag::Providers,
                AdaptWork::Query {
                    table: cfg.provider_table.clone(),
                    specs: vec![adapt::latest_query(&cfg)],
                    pages: adapt::LIST_PAGES,
                },
            ),
            Self::job(
                AdaptTag::CacheKeys,
                AdaptWork::Scan {
                    pattern: format!("{escaped}*"),
                },
            ),
            Self::job(
                AdaptTag::Registry,
                AdaptWork::Query {
                    table: cfg.runtime_table.clone(),
                    specs: adapt::SEGMENTS
                        .iter()
                        .map(|s| adapt::segment_query(&cfg, s))
                        .collect(),
                    pages: adapt::LIST_PAGES,
                },
            ),
        ])
    }

    /// The LIVE row of provider `id` in the registry.
    fn live_of(&self, id: &str) -> Option<&Runtime> {
        self.registry
            .ready()?
            .get(id)?
            .iter()
            .find(|r| r.segment == "LIVE")
    }

    /// The list row's text (the columns of [`header`]).
    pub fn row_label(&self, r: &Row, now: i64) -> String {
        let p = r.provider.as_ref();
        let id = p.map_or("-".to_string(), |p| cut(&p.id, W_ID));
        let latest = p
            .and_then(|p| p.latest)
            .map_or("-".to_string(), |v| format!("v{v}"));
        let cg = p.map_or("-".to_string(), |p| {
            if p.change_group.is_empty() {
                "-".into()
            } else {
                cut(&p.change_group, W_CG)
            }
        });
        let state = match p {
            Some(p) if p.disabled => "disabled",
            Some(_) => "active",
            None => "no row",
        };
        let runtime = match (&self.registry, r.id()) {
            (_, None) => "-".to_string(),
            (Loaded::Pending, _) => "...".into(),
            (Loaded::Failed(_) | Loaded::Skip(_), _) => "!".into(),
            (Loaded::Ready(m), Some(id)) => {
                let rows = m.get(id).map(Vec::as_slice).unwrap_or(&[]);
                let v = |x: &Runtime| x.version.map_or("?".into(), |v| format!("v{v}"));
                match (
                    rows.iter().find(|x| x.segment == "LIVE"),
                    rows.iter().find(|x| x.segment == "STAGING"),
                ) {
                    (Some(l), _) => format!("LIVE {}", v(l)),
                    (None, Some(s)) => format!("STG {}", v(s)),
                    _ => "-".into(),
                }
            }
        };
        let install = match r.id().map(|id| self.last_install.get(id)) {
            None => "-".to_string(),
            Some(None | Some(Loaded::Pending)) => "...".into(),
            Some(Some(Loaded::Failed(_) | Loaded::Skip(_))) => "!".into(),
            Some(Some(Loaded::Ready(None))) => "-".into(),
            Some(Some(Loaded::Ready(Some(i)))) => match i.created_at {
                Some(t) => format!("{} {}", i.status, adapt::age(t, now)),
                None => i.status.clone(),
            },
        };
        let cache = match &self.keys {
            Loaded::Failed(_) | Loaded::Skip(_) => "!",
            Loaded::Pending => CacheCol::Unknown.label(),
            Loaded::Ready(_) => {
                let live = r
                    .id()
                    .and_then(|id| self.live_of(id))
                    .and_then(|l| l.version);
                adapt::cache_col(
                    Some(r.cache_key.is_some()),
                    r.cache_key.as_ref().and_then(|k| self.meta.get(k)),
                    live,
                )
                .label()
            }
        };
        format!(
            "{:<W_NAME$} {:<W_ID$} {:<W_LATEST$} {:<W_CG$} {:<W_STATE$} {:<W_RUNTIME$} {:<W_INSTALL$} {}",
            cut(&r.name, W_NAME),
            id,
            latest,
            cg,
            state,
            cut(&runtime, W_RUNTIME),
            cut(&install, W_INSTALL),
            cache
        )
    }

    fn sort_rows(&mut self) {
        match self.sort {
            Sort::Name => {}
            Sort::Updated => self
                .rows
                .sort_by_key(|r| std::cmp::Reverse(r.provider.as_ref().and_then(|p| p.updated_at))),
            Sort::LastInstall => {
                let at = |r: &Row| {
                    r.id()
                        .and_then(|id| self.last_install.get(id))
                        .and_then(|l| l.ready().cloned().flatten())
                        .and_then(|i| i.created_at)
                };
                let mut keyed: Vec<(Option<i64>, Row)> =
                    self.rows.drain(..).map(|r| (at(&r), r)).collect();
                keyed.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
                self.rows = keyed.into_iter().map(|(_, r)| r).collect();
            }
        }
    }

    /// Join the list again (a store answered, or the sort changed), the
    /// cursor kept on its provider.
    fn rebuild(&mut self) -> Act {
        let Some(cfg) = self.cfg.clone() else {
            return Act::None;
        };
        let was = self
            .base
            .left
            .selected()
            .and_then(|i| self.rows.get(i))
            .map(|r| (r.id().map(str::to_string), r.name.clone()));
        let providers = self.providers.ready().cloned().unwrap_or_default();
        let keys = self.keys.ready().cloned().unwrap_or_default();
        self.rows = adapt::join(&providers, &keys, &cfg.live_prefix);
        self.sort_rows();
        self.relabel_all(false);
        if let Some((id, name)) = was
            && let Some(i) = self
                .rows
                .iter()
                .position(|r| r.id().map(str::to_string) == id && r.name == name)
        {
            self.base.left.select_row(i);
        }
        self.update_footer();
        self.try_pick()
    }

    fn relabel_all(&mut self, keep: bool) {
        let now = adapt::now_ms();
        if keep {
            for i in 0..self.rows.len() {
                let l = self.row_label(&self.rows[i], now);
                self.base.left.set_label(i, l);
            }
            return;
        }
        let labels = self.rows.iter().map(|r| self.row_label(r, now)).collect();
        let hay = self
            .rows
            .iter()
            .map(|r| {
                let p = r.provider.as_ref();
                format!(
                    "{} {} {}",
                    r.name,
                    p.map_or("", |p| p.id.as_str()),
                    p.map_or("", |p| p.change_group.as_str())
                )
                .to_ascii_lowercase()
            })
            .collect();
        self.base.left.set_rows_with(labels, hay, true);
    }

    fn update_footer(&mut self) {
        let mut parts = Vec::new();
        if let Loaded::Failed(e) = &self.providers {
            parts.push(format!("provider store: {e}"));
        }
        if let Loaded::Failed(e) = &self.keys {
            parts.push(format!("valkey: {e}"));
        }
        if let Loaded::Failed(e) = &self.registry {
            parts.push(format!("runtime registry: {e}"));
        }
        self.base.left.footer = (!parts.is_empty()).then(|| parts.join(" | "));
    }

    /// `A` from another view: open `p` (now, or once the list is in).
    pub fn pick(&mut self, p: Pick) -> Act {
        self.pending_pick = Some(p);
        match self.try_pick() {
            Act::None if self.pending_pick.is_some() => {
                Act::Note("Adapt: the provider opens once the list is read".into())
            }
            a => a,
        }
    }

    fn try_pick(&mut self) -> Act {
        let Some(p) = self.pending_pick.clone() else {
            return Act::None;
        };
        let at = match &p {
            Pick::Id(id) => self.rows.iter().position(|r| r.id() == Some(id.as_str())),
            Pick::Name(n) => self.rows.iter().position(|r| r.name == *n).or_else(|| {
                let l = n.to_ascii_lowercase();
                self.rows
                    .iter()
                    .position(|r| r.name.to_ascii_lowercase() == l)
            }),
        };
        match at {
            Some(i) => {
                self.pending_pick = None;
                if !self.base.left.shown.contains(&i) {
                    self.base.left.set_filter("");
                }
                self.base.left.select_row(i);
                self.select(i)
            }
            None if self.providers.pending() || self.keys.pending() => Act::None,
            None => {
                self.pending_pick = None;
                let what = match p {
                    Pick::Id(id) => format!("id {id}"),
                    Pick::Name(n) => n,
                };
                Act::Note(format!("Adapt: no provider {what} in the list"))
            }
        }
    }

    /// The jobs the visible rows still need: their newest install and
    /// their hash's `metadata` (each asked once; `R` on the list again).
    pub fn wanted(&mut self) -> Vec<Job> {
        let Some(cfg) = self.cfg.clone() else {
            return Vec::new();
        };
        let p = &self.base.left;
        if p.height == 0 {
            return Vec::new();
        }
        let visible: Vec<usize> = p.shown.iter().skip(p.top).take(p.height).copied().collect();
        let mut ids = Vec::new();
        let mut keys = Vec::new();
        for i in visible {
            let Some(r) = self.rows.get(i) else { continue };
            if let Some(id) = r.id()
                && !self.last_install.contains_key(id)
            {
                ids.push(id.to_string());
            }
            if let Some(k) = &r.cache_key
                && !self.meta.contains_key(k)
            {
                keys.push(k.clone());
            }
        }
        let mut jobs = Vec::new();
        if !ids.is_empty() {
            for id in &ids {
                self.last_install.insert(id.clone(), Loaded::Pending);
            }
            jobs.push(Job::Adapt {
                work: AdaptWork::Query {
                    table: cfg.install_table.clone(),
                    specs: ids
                        .iter()
                        .map(|id| adapt::installs_query(&cfg, id, 1))
                        .collect(),
                    pages: 1,
                },
                tag: AdaptTag::LastInstalls(ids),
            });
        }
        if !keys.is_empty() {
            for k in &keys {
                self.meta.insert(k.clone(), Loaded::Pending);
            }
            jobs.push(Job::Adapt {
                work: AdaptWork::Field {
                    keys: keys.clone(),
                    field: "metadata".into(),
                },
                tag: AdaptTag::CacheMeta(keys),
            });
        }
        jobs
    }

    /// `s` on the list: the next order.
    pub fn cycle_sort(&mut self) -> Act {
        self.sort = self.sort.next();
        let a = self.rebuild();
        let note = Act::Note(format!("sorted by {}", self.sort.label()));
        match a {
            Act::None => note,
            a => Act::Batch(vec![note, a]),
        }
    }

    /// Open list row `i`: its sections, each store read on its own job.
    fn select(&mut self, i: usize) -> Act {
        let (Some(cfg), Some(row)) = (self.cfg.clone(), self.rows.get(i).cloned()) else {
            return Act::None;
        };
        self.generation += 1;
        let generation = self.generation;
        let part = |p| AdaptTag::Part {
            generation,
            part: p,
        };
        let query = |table: &str, q| AdaptWork::Query {
            table: table.to_string(),
            specs: vec![q],
            pages: 1,
        };
        fn no_row<T>() -> Loaded<T> {
            Loaded::Skip("no provider-store record (only the Valkey hash)".into())
        }
        let mut sel = Selected {
            name: row.name.clone(),
            provider: row.provider.clone(),
            cache_key: row
                .cache_key
                .clone()
                .unwrap_or_else(|| cfg.cache_key(&row.name)),
            versions: Loaded::Pending,
            rbac: Loaded::Pending,
            installs: Loaded::Pending,
            runtime: Loaded::Pending,
            cache: Loaded::Pending,
            extras: vec![Loaded::Pending; cfg.extra.len()],
        };
        let mut jobs = Vec::new();
        match row.id() {
            Some(id) => {
                jobs.push(Self::job(
                    part(AdaptPart::Versions),
                    query(&cfg.provider_table, adapt::versions_query(id)),
                ));
                jobs.push(Self::job(
                    part(AdaptPart::Rbac),
                    query(&cfg.rbac_table, adapt::rbac_query(id)),
                ));
                jobs.push(Self::job(
                    part(AdaptPart::Installs),
                    query(
                        &cfg.install_table,
                        adapt::installs_query(&cfg, id, adapt::INSTALLS_LIMIT),
                    ),
                ));
                jobs.push(Self::job(
                    part(AdaptPart::Runtime),
                    query(&cfg.runtime_table, adapt::runtime_query(id)),
                ));
                for (n, x) in cfg.extra.iter().enumerate() {
                    jobs.push(Self::job(
                        part(AdaptPart::Extra(n)),
                        query(&x.table, adapt::extra_query(x, id)),
                    ));
                }
            }
            None => {
                sel.versions = no_row();
                sel.rbac = no_row();
                sel.installs = no_row();
                sel.runtime = no_row();
                for e in sel.extras.iter_mut() {
                    *e = no_row();
                }
            }
        }
        jobs.push(Self::job(
            part(AdaptPart::Cache),
            AdaptWork::Hash {
                key: sel.cache_key.clone(),
            },
        ));
        self.sel = Some(sel);
        let mut sections = vec![
            Section::Overview,
            Section::Access,
            Section::Versions,
            Section::Installs,
            Section::Runtime,
            Section::Cache,
            Section::Mappings,
            Section::Health,
            Section::Artifact,
        ];
        sections.extend((0..cfg.extra.len()).map(Section::Extra));
        let keep = self.base.mid.cursor.min(sections.len() - 1);
        self.sections = sections;
        self.relabel_sections(false);
        self.base.mid.home(false);
        self.base.mid.move_by(keep as isize);
        self.base.focus = Focus::Middle;
        self.drill = None;
        self.shown = None;
        self.show_section();
        Act::Batch(jobs)
    }

    fn section_label(&self, s: Section) -> String {
        let Some(sel) = &self.sel else {
            return String::new();
        };
        let n = |l: Option<usize>, pending: bool, failed: bool| {
            if pending {
                " ...".to_string()
            } else if failed {
                " !".into()
            } else {
                l.map(|n| format!(" {n}")).unwrap_or_default()
            }
        };
        let st = |pending: bool, failed: bool| (pending, failed);
        let (name, suffix) = match s {
            Section::Overview => ("Overview", String::new()),
            Section::Access => {
                let (p, f) = st(sel.rbac.pending(), matches!(sel.rbac, Loaded::Failed(_)));
                let roles = sel.rbac.ready().map(|r| {
                    r.as_ref()
                        .and_then(|r| r.get("rbac"))
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
                });
                ("Access", n(roles, p, f))
            }
            Section::Versions => {
                let (p, f) = st(
                    sel.versions.pending(),
                    matches!(sel.versions, Loaded::Failed(_)),
                );
                let c = sel.versions.ready().map(|_| sel.numbered().len());
                ("Versions", n(c, p, f))
            }
            Section::Installs => {
                let (p, f) = st(
                    sel.installs.pending(),
                    matches!(sel.installs, Loaded::Failed(_)),
                );
                ("Installs", n(sel.installs.ready().map(Vec::len), p, f))
            }
            Section::Runtime => {
                let s = match &sel.runtime {
                    Loaded::Pending => " ...".into(),
                    Loaded::Failed(_) => " !".into(),
                    Loaded::Skip(_) => String::new(),
                    Loaded::Ready(r) => match r.iter().find(|x| x.segment == "LIVE") {
                        Some(l) => l.version.map_or(" LIVE".into(), |v| format!(" v{v}")),
                        None => " -".into(),
                    },
                };
                ("Runtime", s)
            }
            Section::Cache => {
                let s = match &sel.cache {
                    Loaded::Pending => " ...".into(),
                    Loaded::Failed(_) => " !".into(),
                    Loaded::Skip(_) => String::new(),
                    Loaded::Ready(None) => " missing".into(),
                    Loaded::Ready(Some(_)) => " ok".into(),
                };
                ("Cache", s)
            }
            Section::Mappings => {
                let c = sel
                    .latest_record()
                    .and_then(|r| r.get("mappings"))
                    .and_then(Value::as_object)
                    .map(|m| m.len());
                let (p, f) = st(
                    sel.versions.pending(),
                    matches!(sel.versions, Loaded::Failed(_)),
                );
                ("Mappings", n(c, p, f))
            }
            Section::Health => {
                let w = adapt::warnings(&sel.flags());
                (
                    "Health",
                    if w > 0 {
                        format!(" {w}!")
                    } else {
                        String::new()
                    },
                )
            }
            Section::Artifact => ("Artifact", String::new()),
            Section::Extra(i) => {
                let label = self
                    .cfg
                    .as_ref()
                    .and_then(|c| c.extra.get(i))
                    .map_or("extra".to_string(), |x| x.label.clone());
                let l = sel.extras.get(i).cloned().unwrap_or(Loaded::Pending);
                let suffix = n(
                    l.ready().map(Vec::len),
                    l.pending(),
                    matches!(l, Loaded::Failed(_)),
                );
                return format!("{label}{suffix}");
            }
        };
        format!("{name}{suffix}")
    }

    fn relabel_sections(&mut self, keep: bool) {
        let labels: Vec<String> = self
            .sections
            .iter()
            .map(|s| self.section_label(*s))
            .collect();
        if keep && labels.len() == self.base.mid.rows.len() {
            for (i, l) in labels.into_iter().enumerate() {
                self.base.mid.set_label(i, l);
            }
        } else {
            let hay = labels.iter().map(|l| l.to_ascii_lowercase()).collect();
            self.base.mid.set_rows_with(labels, hay, true);
        }
    }

    /// The section under the middle cursor.
    pub fn section(&self) -> Option<Section> {
        self.base
            .mid
            .selected()
            .and_then(|i| self.sections.get(i))
            .copied()
    }

    /// Show the current section in the detail (again, when a store
    /// answered: the cursor stays).
    fn show_section(&mut self) {
        let (Some(sec), Some(sel)) = (self.section(), self.sel.as_ref()) else {
            return;
        };
        let doc = self.section_doc(sec);
        let title = format!("{}: {}", self.section_label(sec).trim(), sel.name);
        let meta = Some(format!(
            "{}{}",
            sel.provider
                .as_ref()
                .map_or("(Valkey only)", |p| p.id.as_str()),
            if sec == Section::Versions {
                "  Enter: diff vs $LATEST"
            } else {
                ""
            }
        ));
        self.targets = doc.targets;
        let body = Arc::new(JsonDoc::plain(doc.text, "txt"));
        let key = (self.generation, sec);
        let same = self.shown == Some(key);
        // While a row is open over the section, the section updates
        // underneath.
        let slot = if same && self.drill.is_some() {
            self.drill.as_mut()
        } else {
            self.drill = None;
            self.base.detail.as_mut()
        };
        match slot {
            Some(d) if same => {
                d.title = title;
                d.meta = meta;
                d.replace(body);
            }
            _ => {
                let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                let mut d = Detail::with_arc(title, meta, body);
                d.view.full = full;
                self.base.detail = Some(d);
            }
        }
        self.shown = Some(key);
    }

    fn section_doc(&self, s: Section) -> Doc {
        let mut d = Doc::default();
        let Some(sel) = &self.sel else {
            return d;
        };
        let now = adapt::now_ms();
        match s {
            Section::Overview => match &sel.provider {
                None => {
                    d.line(format!("provider     {}", sel.name));
                    d.line("");
                    d.line("no provider-store record: only the Valkey hash");
                    d.line(format!("  {}", sel.cache_key));
                    d.line("(no $LATEST record with this name on the version index)");
                }
                Some(p) => {
                    let r = &p.record;
                    let field = |k: &str| shown_value(r.get(k));
                    d.line(format!("provider     {}", p.name));
                    d.line(format!("id           {}", p.id));
                    d.line(format!("type         {}", field("type")));
                    if p.disabled {
                        d.line(format!(
                            "state        disabled by {} {}",
                            field("disabledBy"),
                            adapt::when(adapt::num(r, "disabledAt"), now)
                        ));
                    } else {
                        d.line("state        active");
                    }
                    d.line(format!(
                        "latest       {}  ($LATEST: the editable record, not an installed version)",
                        p.latest.map_or("-".into(), |v| format!("v{v}"))
                    ));
                    d.line(format!("checksum     {}", field("checksum")));
                    d.line(format!("change group {}", field("changeGroup")));
                    d.line(format!("acl          {}", field("acl")));
                    d.line(format!("workspaces   {}", field("workspaces")));
                    d.line(format!("notify       {}", field("installNotificationList")));
                    d.line(format!(
                        "created      {} by {}",
                        adapt::when(adapt::num(r, "createdAt"), now),
                        field("createdBy")
                    ));
                    d.line(format!(
                        "updated      {} by {}",
                        adapt::when(p.updated_at, now),
                        field("updatedBy")
                    ));
                    d.line(format!("cache key    {}", sel.cache_key));
                }
            },
            Section::Access => {
                if d.state(&sel.rbac, "RBAC store")
                    && let Loaded::Ready(r) = &sel.rbac
                {
                    match r {
                        None => d.line(format!(
                            "no RBAC record for {} (entityId)",
                            sel.provider.as_ref().map_or("-", |p| p.id.as_str())
                        )),
                        Some(r) => {
                            d.line(format!("entity  {}", shown_value(r.get("entityId"))));
                            d.line(format!("type    {}", shown_value(r.get("type"))));
                            d.line("");
                            let roles = r.get("rbac").and_then(Value::as_array);
                            for role in roles.into_iter().flatten() {
                                d.line(shown_value(role.get("role")));
                                d.line(format!("  users   {}", shown_value(role.get("users"))));
                                d.line(format!(
                                    "  groups  {}",
                                    shown_value(role.get("activeDirectoryGroups"))
                                ));
                            }
                        }
                    }
                }
            }
            Section::Versions => {
                if d.state(&sel.versions, "provider store") {
                    let v = sel.numbered();
                    if let Some(l) = sel.latest_record() {
                        d.line(format!(
                            "$LATEST      updated {} by {}  (the editable record)",
                            adapt::when(adapt::num(l, "updatedAt"), now),
                            shown_value(l.get("updatedBy"))
                        ));
                    }
                    d.line(format!(
                        "{} numbered version(s), newest first (Enter: diff its mappings against $LATEST)",
                        v.len()
                    ));
                    d.line("");
                    for (i, r) in v.iter().enumerate() {
                        d.target(
                            format!(
                                "v{:<5} {}  by {}  checksum {}",
                                adapt::num(r, "version").map_or("?".into(), |n| n.to_string()),
                                adapt::when(
                                    adapt::num(r, "createdAt")
                                        .or_else(|| adapt::num(r, "updatedAt")),
                                    now
                                ),
                                shown_value(r.get("createdBy").or_else(|| r.get("updatedBy"))),
                                shown_value(r.get("checksum"))
                            ),
                            Target::Version(i),
                        );
                    }
                }
            }
            Section::Installs => {
                if d.state(&sel.installs, "install store")
                    && let Loaded::Ready(list) = &sel.installs
                {
                    d.line(format!(
                        "{} install(s), newest first (Enter: the whole record)",
                        list.len()
                    ));
                    d.line("");
                    for (i, x) in list.iter().enumerate() {
                        let meta = x.record.get("metadata");
                        let cm = meta.and_then(|m| adapt::text(m, "cm_number"));
                        let emergency = meta
                            .and_then(|m| m.get("emergency_install"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        // What matters first (the pane is narrow): status,
                        // version, age, the error; then the ids and the stamp.
                        let mut line = format!(
                            "{:<11} {:<4} {:>8}",
                            x.status,
                            x.version.map_or("-".into(), |v| format!("v{v}")),
                            x.created_at.map_or("-".into(), |t| adapt::ago(t, now)),
                        );
                        if let Some(e) = &x.error {
                            line.push_str(&format!("  ! {}", cut(e, 80)));
                        }
                        if emergency {
                            line.push_str("  EMERGENCY");
                        }
                        line.push_str(&format!("  {}", x.id));
                        if let Some(cm) = cm {
                            line.push_str(&format!("  cm {cm}"));
                        }
                        if let Some(t) = x.created_at {
                            line.push_str(&format!("  {}", adapt::stamp(t)));
                        }
                        d.target(line, Target::Install(i));
                    }
                }
            }
            Section::Runtime => {
                if d.state(&sel.runtime, "runtime registry")
                    && let Loaded::Ready(rows) = &sel.runtime
                {
                    d.line("registry rows by segment (Enter: the whole row)");
                    d.line("");
                    for seg in adapt::SEGMENTS {
                        match rows.iter().position(|r| r.segment == seg) {
                            Some(i) => {
                                let r = &rows[i];
                                d.target(
                                    format!(
                                        "{seg:<8} {:<5} install {}  {}  {}",
                                        r.version.map_or("?".into(), |v| format!("v{v}")),
                                        if r.install_id.is_empty() {
                                            "-"
                                        } else {
                                            &r.install_id
                                        },
                                        adapt::when(r.created_at, now),
                                        r.name
                                    ),
                                    Target::Runtime(i),
                                );
                            }
                            None => d.line(format!("{seg:<8} (no row)")),
                        }
                    }
                }
            }
            Section::Cache => {
                let conn = self
                    .cfg
                    .as_ref()
                    .and_then(|c| c.valkey.clone())
                    .unwrap_or_else(|| "the Valkey view's".into());
                d.line(format!("key        {}  (connection {conn})", sel.cache_key));
                if d.state(&sel.cache, "valkey")
                    && let Loaded::Ready(c) = &sel.cache
                {
                    match c {
                        None => d.line("no hash at that key: the cache is missing"),
                        Some(c) => {
                            let total: usize = c.fields.iter().map(|(_, v)| v.len()).sum();
                            d.line(format!(
                                "fields     {}, {}",
                                c.fields.len(),
                                size(total as u64)
                            ));
                            d.line(format!(
                                "metadata   version {}",
                                c.metadata_version().map_or("?".into(), |v| format!("v{v}"))
                            ));
                            d.line("(Enter: the field's value)");
                            d.line("");
                            for (i, (f, v)) in c.fields.iter().enumerate() {
                                d.target(
                                    format!("{f:<14} {}", size(v.len() as u64)),
                                    Target::CacheField(i),
                                );
                            }
                        }
                    }
                }
            }
            Section::Mappings => {
                if d.state(&sel.versions, "provider store") {
                    match sel
                        .latest_record()
                        .and_then(|r| r.get("mappings"))
                        .and_then(Value::as_object)
                    {
                        None => d.line("the $LATEST record has no mappings"),
                        Some(m) => {
                            d.line(format!(
                                "$LATEST mappings, {} key(s) (Enter: open one; README as text)",
                                m.len()
                            ));
                            d.line("");
                            for k in adapt::mapping_keys(m) {
                                let n = adapt::mapping_text(&m[&k]).len();
                                d.target(
                                    format!("{k:<14} {}", size(n as u64)),
                                    Target::Mapping(k.clone()),
                                );
                            }
                        }
                    }
                }
            }
            Section::Health => {
                d.line("derived from the stores read; each store is independent");
                d.line("(a provider-store row is no proof the runtime or cache is current)");
                d.line("");
                for f in sel.flags() {
                    d.line(format!("{} {}", f.level.tag(), f.text));
                }
            }
            Section::Artifact => {
                d.line("Artifactory is not reachable from kludge: the ZIP path per version");
                d.line("(yy copies a line)");
                d.line("");
                match &sel.provider {
                    None => d.line("no provider id (Valkey only)"),
                    Some(p) => {
                        let path = |v: i64| format!("{}/{v}.zip", p.id);
                        if let Some(l) = sel
                            .runtime
                            .ready()
                            .and_then(|r| r.iter().find(|x| x.segment == "LIVE"))
                            .and_then(|l| l.version)
                        {
                            d.line(format!("LIVE      {}", path(l)));
                        }
                        if let Some(v) = p.latest {
                            d.line(format!("latest    {}", path(v)));
                        }
                        for r in sel.numbered() {
                            if let Some(v) = adapt::num(r, "version") {
                                d.line(format!("v{v:<8} {}", path(v)));
                            }
                        }
                    }
                }
            }
            Section::Extra(i) => {
                let Some(x) = self.cfg.as_ref().and_then(|c| c.extra.get(i)) else {
                    return d;
                };
                d.line(format!(
                    "{}: {} by {}{}",
                    x.label,
                    x.table,
                    x.key_attr,
                    x.index
                        .as_deref()
                        .map(|i| format!(" on {i}"))
                        .unwrap_or_default()
                ));
                let l = sel.extras.get(i).cloned().unwrap_or(Loaded::Pending);
                if d.state(&l, &x.table)
                    && let Loaded::Ready(items) = &l
                {
                    d.line(format!("{} row(s) (Enter: the whole row)", items.len()));
                    d.line("");
                    for (j, it) in items.iter().enumerate() {
                        d.target(cut(&it.to_string(), 200), Target::Extra(i, j));
                    }
                }
            }
        }
        d
    }

    /// `Enter` in the detail on line `line`: open that row over the
    /// section (Esc / h back). `None` when the line opens nothing.
    pub fn enter(&mut self, line: usize) -> Option<Act> {
        let t = self
            .targets
            .iter()
            .find(|(l, _)| *l == line)
            .map(|(_, t)| t.clone())?;
        let sel = self.sel.as_ref()?;
        let (title, doc) = match t {
            Target::Version(j) => {
                let rec = *sel.numbered().get(j)?;
                let v = adapt::num(rec, "version").map_or("?".into(), |n| format!("v{n}"));
                let latest = sel
                    .latest_record()
                    .map(adapt::mappings_doc)
                    .unwrap_or_default();
                let diff = adapt::unified(&adapt::mappings_doc(rec), &latest, &v, "$LATEST");
                (format!("diff {v} -> $LATEST"), JsonDoc::plain(diff, "diff"))
            }
            Target::Install(j) => {
                let x = sel.installs.ready()?.get(j)?;
                let text = format!(
                    "status        {}\nerrorMessage  {}\n\n{}",
                    x.status,
                    x.error.as_deref().unwrap_or("-"),
                    serde_json::to_string_pretty(&x.record).unwrap_or_default()
                );
                (format!("install {}", x.id), JsonDoc::plain(text, "txt"))
            }
            Target::Runtime(j) => {
                let r = sel.runtime.ready()?.get(j)?;
                (
                    format!("runtime {}", r.segment),
                    JsonDoc::build(&r.record.to_string(), &[]),
                )
            }
            Target::CacheField(j) => {
                let (f, v) = sel.cache.ready()?.as_ref()?.fields.get(j)?;
                (format!("cache field {f}"), JsonDoc::build(v, &[]))
            }
            Target::Mapping(k) => {
                let v = sel.latest_record()?.get("mappings")?.get(&k)?;
                let doc = match v {
                    Value::String(s) => JsonDoc::build(s, &[]),
                    other => JsonDoc::build(&other.to_string(), &[]),
                };
                (format!("mapping {k}"), doc)
            }
            Target::Extra(i, j) => {
                let it = sel.extras.get(i)?.ready()?.get(j)?;
                (
                    format!("row {}", j + 1),
                    JsonDoc::build(&it.to_string(), &[]),
                )
            }
        };
        let name = sel.name.clone();
        let saved = self.base.detail.take()?;
        let mut d = Detail::with_doc(title, Some(name), doc);
        d.view.full = saved.view.full;
        self.drill = Some(saved);
        self.base.detail = Some(d);
        Some(Act::Note("Esc / h: back to the section".into()))
    }

    /// Back from a row opened over the section. Returns whether one was.
    pub fn pop_drill(&mut self) -> bool {
        match self.drill.take() {
            Some(mut d) => {
                if let Some(cur) = &self.base.detail {
                    d.view.full = cur.view.full;
                }
                self.base.detail = Some(d);
                true
            }
            None => false,
        }
    }

    /// A row is open over the section.
    pub fn drilled(&self) -> bool {
        self.drill.is_some()
    }

    /// The section's text (export, copy).
    fn section_text(&self) -> String {
        self.section()
            .map(|s| self.section_doc(s).text)
            .unwrap_or_default()
    }

    /// The combined provider JSON.
    pub fn combined(&self) -> Option<Value> {
        let sel = self.sel.as_ref()?;
        Some(adapt::combined(
            &sel.name,
            &Facts {
                provider: sel.provider.as_ref(),
                runtime: &sel.runtime,
                installs: &sel.installs,
                cache: &sel.cache,
                rbac: &sel.rbac,
            },
            &sel.versions,
        ))
    }

    fn merge_part(&mut self, part: AdaptPart, r: Result<AdaptData, String>) {
        let Some(sel) = self.sel.as_mut() else {
            return;
        };
        let items = |r: Result<AdaptData, String>| -> Loaded<Vec<Value>> {
            match r {
                Ok(AdaptData::Items(mut v)) => Loaded::Ready(v.pop().unwrap_or_default()),
                Ok(_) => Loaded::Failed("unexpected answer".into()),
                Err(e) => Loaded::Failed(e),
            }
        };
        fn conv<T>(l: Loaded<Vec<Value>>, f: impl FnOnce(Vec<Value>) -> T) -> Loaded<T> {
            match l {
                Loaded::Ready(v) => Loaded::Ready(f(v)),
                Loaded::Failed(e) => Loaded::Failed(e),
                Loaded::Skip(s) => Loaded::Skip(s),
                Loaded::Pending => Loaded::Pending,
            }
        }
        match part {
            AdaptPart::Versions => sel.versions = items(r),
            AdaptPart::Rbac => sel.rbac = conv(items(r), |v| v.into_iter().next()),
            AdaptPart::Installs => {
                sel.installs = conv(items(r), |v| v.iter().map(Install::from_plain).collect())
            }
            AdaptPart::Runtime => {
                sel.runtime = conv(items(r), |v| {
                    v.iter().filter_map(Runtime::from_plain).collect()
                })
            }
            AdaptPart::Cache => {
                sel.cache = match r {
                    Ok(AdaptData::Hash(h)) => Loaded::Ready(h.map(|fields| Cache {
                        key: sel.cache_key.clone(),
                        fields,
                    })),
                    Ok(_) => Loaded::Failed("unexpected answer".into()),
                    Err(e) => Loaded::Failed(e),
                }
            }
            AdaptPart::Extra(i) => {
                if let Some(slot) = sel.extras.get_mut(i) {
                    *slot = items(r);
                }
            }
        }
        self.relabel_sections(true);
        self.show_section();
    }
}

impl View for AdaptView {
    fn id(&self) -> ViewId {
        ViewId::Adapt
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        // `initial_act` runs the three list reads; this is the first.
        match self.list_jobs() {
            Act::Batch(mut v) if !v.is_empty() => match v.remove(0) {
                Act::Run(j) => j,
                _ => Job::DdbTables,
            },
            _ => Job::DdbTables,
        }
    }

    fn initial_act(&mut self) -> Act {
        self.list_jobs()
    }

    fn widths(&self) -> [u16; 3] {
        // The list's columns when it has the keys; the detail's room
        // when a section has them.
        match self.base.focus {
            Focus::Left => [66, 12, 22],
            _ => [30, 14, 56],
        }
    }

    fn moved(&mut self, f: Focus) -> Act {
        if f == Focus::Middle {
            self.show_section();
        }
        Act::None
    }

    fn open_left(&mut self) -> Act {
        match self.base.left.selected() {
            Some(i) => self.select(i),
            None => Act::None,
        }
    }

    fn open_mid(&mut self) -> Act {
        if self.base.detail.is_some() {
            self.show_section();
            self.base.focus = Focus::Detail;
        }
        Act::None
    }

    fn up_mid(&mut self) -> Option<Act> {
        None
    }

    fn refresh(&mut self, f: Focus) -> Act {
        match f {
            Focus::Left => {
                self.last_install.clear();
                self.meta.clear();
                self.list_jobs()
            }
            _ => {
                let Some(sel) = &self.sel else {
                    return self.list_jobs();
                };
                let id = sel.provider.as_ref().map(|p| p.id.clone());
                let name = sel.name.clone();
                let at = self
                    .rows
                    .iter()
                    .position(|r| r.id().map(str::to_string) == id && r.name == name);
                let focus = self.base.focus;
                match at {
                    Some(i) => {
                        let a = self.select(i);
                        self.base.focus = focus;
                        a
                    }
                    None => Act::Note("the provider is no longer listed: R on the list".into()),
                }
            }
        }
    }

    fn next_page(&self) -> Option<Job> {
        None
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => self
                .base
                .left
                .selected()
                .and_then(|i| self.rows.get(i))
                .map(|r| r.id().unwrap_or(&r.name).to_string()),
            _ => Some(self.section_text()).filter(|t| !t.is_empty()),
        }
    }

    fn delete(&self) -> Act {
        Act::Note("the Adapt view is read-only".into())
    }

    fn put(&self) -> Act {
        self.delete()
    }

    fn export(&self, f: Focus) -> Act {
        if f == Focus::Left {
            return Act::Note("s sorts the list; on the sections s exports".into());
        }
        let (Some(sel), Some(all)) = (&self.sel, self.combined()) else {
            return Act::Note("open a provider first (Enter on the list)".into());
        };
        let section = match &self.base.detail {
            Some(d) if f == Focus::Detail => d.shown_text(),
            _ => self.section_text(),
        };
        Act::Export(ExportForm::new(
            format!("export provider {}", sel.name),
            &format!("{}.json", file_name(&sel.name)),
            Pending::Adapt {
                provider: Arc::new(serde_json::to_string_pretty(&all).unwrap_or_default()),
                section: Arc::new(section),
            },
        ))
    }

    fn merge(&mut self, o: Outcome) -> Act {
        let Outcome::Adapt { tag, result } = o else {
            return Act::None;
        };
        let items = |r: Result<AdaptData, String>| match r {
            Ok(AdaptData::Items(v)) => Ok(v),
            Ok(_) => Err("unexpected answer".to_string()),
            Err(e) => Err(e),
        };
        match tag {
            AdaptTag::Providers => {
                self.providers = match items(result) {
                    Ok(mut v) => Loaded::Ready(
                        v.pop()
                            .unwrap_or_default()
                            .iter()
                            .filter(|x| adapt::is_latest(x))
                            .filter_map(Provider::from_plain)
                            .collect(),
                    ),
                    Err(e) => Loaded::Failed(e),
                };
                self.base.loaded = true;
                self.rebuild()
            }
            AdaptTag::CacheKeys => {
                self.keys = match result {
                    Ok(AdaptData::Keys(k)) => Loaded::Ready(k),
                    Ok(_) => Loaded::Failed("unexpected answer".into()),
                    Err(e) => Loaded::Failed(e),
                };
                self.rebuild()
            }
            AdaptTag::Registry => {
                self.registry = match items(result) {
                    Ok(segs) => {
                        let mut m: HashMap<String, Vec<Runtime>> = HashMap::new();
                        for r in segs.iter().flatten().filter_map(Runtime::from_plain) {
                            m.entry(r.provider_id.clone()).or_default().push(r);
                        }
                        Loaded::Ready(m)
                    }
                    Err(e) => Loaded::Failed(e),
                };
                self.update_footer();
                self.relabel_all(true);
                Act::None
            }
            AdaptTag::LastInstalls(ids) => {
                match items(result) {
                    Ok(v) => {
                        for (id, list) in ids.into_iter().zip(v) {
                            let i = list.first().map(Install::from_plain);
                            self.last_install.insert(id, Loaded::Ready(i));
                        }
                    }
                    Err(e) => {
                        for id in ids {
                            self.last_install.insert(id, Loaded::Failed(e.clone()));
                        }
                    }
                }
                if self.sort == Sort::LastInstall {
                    return self.rebuild();
                }
                self.relabel_all(true);
                Act::None
            }
            AdaptTag::CacheMeta(keys) => {
                match result {
                    Ok(AdaptData::Fields(v)) => {
                        for (k, m) in keys.into_iter().zip(v) {
                            let ver = m.as_deref().and_then(adapt::metadata_version);
                            self.meta.insert(k, Loaded::Ready(ver));
                        }
                    }
                    Ok(_) | Err(_) => {
                        let e = match result {
                            Err(e) => e,
                            _ => "unexpected answer".into(),
                        };
                        for k in keys {
                            self.meta.insert(k, Loaded::Failed(e.clone()));
                        }
                    }
                }
                self.relabel_all(true);
                Act::None
            }
            AdaptTag::Part { generation, part } => {
                if generation == self.generation {
                    self.merge_part(part, result);
                }
                Act::None
            }
        }
    }

    fn left_title(&self) -> String {
        let n = self.rows.len();
        let only = self.rows.iter().filter(|r| r.provider.is_none()).count();
        let mut t = format!("providers {n}");
        if only > 0 {
            t.push_str(&format!(" ({only} valkey only)"));
        }
        t.push_str(&format!("  sort {}", self.sort.label()));
        t
    }

    fn mid_title(&self) -> String {
        match &self.sel {
            Some(s) => s.name.clone(),
            None => "sections".into(),
        }
    }

    fn mid_hint(&self) -> &'static str {
        "Enter on a provider opens it"
    }

    fn summary(&self) -> String {
        format!(
            "Adapt: {} providers{}",
            self.rows.len(),
            self.sel
                .as_ref()
                .map(|s| format!(", open: {}", s.name))
                .unwrap_or_default()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_and_a_row_line_up() {
        let v = AdaptView::default();
        let row = Row {
            name: "alpha".into(),
            provider: Provider::from_plain(&serde_json::json!({
                "id": "abcdef0123", "name": "alpha", "latestVersion": 3,
                "changeGroup": "cg-1", "version": adapt::LATEST_VERSION
            })),
            cache_key: None,
        };
        let l = v.row_label(&row, 0);
        let h = header();
        assert_eq!(h.find("id"), l.find("abcde~"), "{h}\n{l}");
        assert_eq!(h.find("ver"), l.find("v3"), "{h}\n{l}");
        assert_eq!(h.find("state"), l.find("active"), "{h}\n{l}");
        assert_eq!(h.find("cache"), l.rfind("..."), "{h}\n{l}");
    }
}
