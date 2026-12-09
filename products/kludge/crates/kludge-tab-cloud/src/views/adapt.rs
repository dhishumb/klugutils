//! Adapt: one provider, opened by `A` on its Valkey hash and joined by
//! the hash's `metadata.provider_id` across the five stores. Left: the
//! sections (Provider, Access, Installs, Runtime, People, Cache,
//! Health). Middle: the section's items (versions, roles, installs,
//! segments, people, hash fields, flags). Right: the item in the
//! read-only viewer; `d` on a numbered version diffs its mappings
//! against `LATEST` (Esc back). Each store is its own job; a failed one
//! says so in its section. Read-only, always.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use kludge_buffer::json_view::JsonDoc;
use serde_json::{Value, json};

use super::{Act, Base, Focus, View};
use crate::adapt::{
    self, AdaptConfig, Facts, Flag, Hash, Install, Loaded, Person, Role, Runtime, Tables,
};
use crate::detail::Detail;
use crate::export::{ExportForm, Pending, file_name};
use crate::jobs::{AdaptData, AdaptPart, AdaptTag, AdaptWork, Job, Outcome, ViewId, size};

/// The width the README is laid out at (the detail does not re-flow it).
pub const README_WIDTH: usize = 100;

/// A section of the open provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Provider,
    Access,
    Installs,
    Runtime,
    People,
    Cache,
    Health,
}

impl Section {
    /// Every section, in order (the left pane's rows).
    pub const ALL: [Section; 7] = [
        Section::Provider,
        Section::Access,
        Section::Installs,
        Section::Runtime,
        Section::People,
        Section::Cache,
        Section::Health,
    ];

    /// The name.
    pub fn name(self) -> &'static str {
        match self {
            Section::Provider => "Provider",
            Section::Access => "Access",
            Section::Installs => "Installs",
            Section::Runtime => "Runtime",
            Section::People => "People",
            Section::Cache => "Cache",
            Section::Health => "Health",
        }
    }
}

/// A middle-pane row of the section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// `versions[i]` (`LATEST` first).
    Version(usize),
    /// RBAC role `i`.
    Role(usize),
    /// The provider's `acl` / BU, change group, workspaces.
    Acl,
    /// `installs[i]` (newest first).
    Install(usize),
    /// `SEGMENTS[i]`.
    Segment(usize),
    /// A user id.
    User(String),
    /// Hash field `i`.
    Field(usize),
    /// Health flag `i`.
    Flag(usize),
    /// Why there is nothing (loading, failed, no table).
    Message(String),
}

/// The provider the view is open on, and each store's answer.
#[derive(Clone, Debug)]
pub struct Open {
    pub key: String,
    /// The Valkey connection the hash was read over (a stored name,
    /// `aws:<cache>`, or `profile`).
    pub conn: String,
    pub name: String,
    pub env: String,
    pub pid: String,
    /// The hash `A` read (the Cache section).
    pub hash: Hash,
    pub tables: Loaded<Tables>,
    /// Plain records by primary key, `LATEST` first, then newest first.
    pub versions: Loaded<Vec<Value>>,
    pub rbac: Loaded<Option<Value>>,
    pub runtime: Loaded<Vec<Runtime>>,
    pub installs: Loaded<Vec<Install>>,
    /// Install records the registry names, by `GetItem`.
    pub by_id: HashMap<String, Loaded<Option<Install>>>,
    /// User records by id (`None`: not in the user store).
    pub users: BTreeMap<String, Loaded<Option<Person>>>,
}

impl Open {
    /// The `LATEST` record, when the provider store answered.
    pub fn latest(&self) -> Loaded<Option<Value>> {
        match &self.versions {
            Loaded::Ready(v) => Loaded::Ready(v.iter().find(|x| adapt::is_latest(x)).cloned()),
            Loaded::Pending => Loaded::Pending,
            Loaded::Failed(e) => Loaded::Failed(e.clone()),
            Loaded::Skip(s) => Loaded::Skip(s.clone()),
        }
    }

    /// An install record by id: the page's, else the `GetItem`'s.
    pub fn install(&self, id: &str) -> Loaded<Option<Install>> {
        if let Some(i) = self
            .installs
            .ready()
            .and_then(|l| l.iter().find(|x| x.id == id))
        {
            return Loaded::Ready(Some(i.clone()));
        }
        match self.by_id.get(id) {
            Some(l) => l.clone(),
            None => Loaded::Pending,
        }
    }

    /// A user's record state.
    pub fn user(&self, id: &str) -> Loaded<Option<Person>> {
        self.users.get(id).cloned().unwrap_or(Loaded::Pending)
    }

    /// `Given Family (a000001)`, or the id alone.
    pub fn who(&self, id: &str) -> String {
        match self
            .users
            .get(id)
            .and_then(|u| u.ready().cloned().flatten())
        {
            Some(p) if !p.name.is_empty() => format!("{} ({id})", p.name),
            _ => id.to_string(),
        }
    }

    /// Every install record read (page + by id), for People.
    fn all_installs(&self) -> Vec<&Install> {
        let mut out: Vec<&Install> = self
            .installs
            .ready()
            .map_or(Vec::new(), |l| l.iter().collect());
        for i in self.by_id.values().filter_map(|l| l.ready()).flatten() {
            if !out.iter().any(|x| x.id == i.id) {
                out.push(i);
            }
        }
        out
    }

    /// The user ids met so far, with their tags.
    pub fn people(&self) -> Vec<(String, adapt::Tags)> {
        let latest = self.latest();
        let installs = self.all_installs();
        adapt::people(
            latest.ready().and_then(Option::as_ref),
            &installs,
            self.rbac.ready().and_then(Option::as_ref),
        )
    }

    /// The derived health flags.
    pub fn flags(&self, now: i64) -> Vec<Flag> {
        let latest = self.latest();
        let install = |id: &str| self.install(id);
        let user = |id: &str| self.user(id);
        adapt::health(&Facts {
            latest: &latest,
            runtime: &self.runtime,
            install: &install,
            installs: &self.installs,
            cache: Some(&self.hash),
            rbac: &self.rbac,
            user: &user,
            now,
        })
    }
}

/// The Adapt view.
#[derive(Debug)]
pub struct AdaptView {
    pub base: Base,
    pub cfg: Arc<AdaptConfig>,
    /// The DynamoDB table list, read once per session (on the first open
    /// that needs it).
    pub table_list: Option<Loaded<Vec<String>>>,
    pub open: Option<Open>,
    /// Bumped per open: a store answer of an older one is dropped.
    pub generation: u64,
    /// The last `A` / `R` asked (an older answer is dropped).
    request: u64,
    /// The middle rows' items.
    items: Vec<Item>,
    /// What the detail shows: (generation, section, item, revision of
    /// what it is built from).
    shown: Option<(u64, Section, Item, u64)>,
    /// Bumped when a store answers ([`Store`]): an item's detail is
    /// rebuilt only when a store it reads moved.
    revs: [u64; 6],
    /// The item's detail while a version diff is open over it.
    drill: Option<Detail>,
}

impl Default for AdaptView {
    fn default() -> Self {
        Self {
            base: Base::default(),
            cfg: Arc::new(AdaptConfig::default()),
            table_list: None,
            open: None,
            generation: 0,
            request: 0,
            items: Vec::new(),
            shown: None,
            revs: [0; 6],
            drill: None,
        }
    }
}

/// An id for a narrow row: its first 8 characters and `..`.
fn short_id(id: &str) -> String {
    if id.chars().count() <= 10 {
        id.to_string()
    } else {
        format!("{}..", id.chars().take(8).collect::<String>())
    }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// One line for a store's state that is not in.
fn message<T>(l: &Loaded<T>, store: &str) -> Option<String> {
    match l {
        Loaded::Pending => Some(format!("loading ({store})...")),
        Loaded::Failed(e) => Some(format!("{store} failed: {e}")),
        Loaded::Skip(s) => Some(s.clone()),
        Loaded::Ready(_) => None,
    }
}

/// The stores an item's detail is built from (`revs` indexes).
#[derive(Clone, Copy)]
enum Store {
    Versions = 0,
    Rbac = 1,
    Installs = 2,
    Runtime = 3,
    ById = 4,
    Users = 5,
}

impl Item {
    fn reads(&self) -> &'static [Store] {
        use Store::*;
        match self {
            Item::Version(_) => &[Versions],
            Item::Role(_) => &[Rbac, Users],
            Item::Acl => &[Versions, Rbac],
            Item::Install(_) => &[Installs, Users],
            Item::Segment(_) => &[Runtime, Installs, ById, Users],
            Item::User(_) => &[Users, Versions, Rbac, Installs, ById],
            Item::Field(_) => &[],
            Item::Flag(_) | Item::Message(_) => &[Versions, Rbac, Installs, Runtime, ById, Users],
        }
    }
}

impl AdaptView {
    /// Take the profile's overrides.
    pub fn set_config(&mut self, cfg: AdaptConfig) {
        self.cfg = Arc::new(cfg);
    }

    fn job(tag: AdaptTag, work: AdaptWork) -> Act {
        Act::Run(Job::Adapt { tag, work })
    }

    /// `A` on Valkey key `key` (or `R`): read its hash; the view opens
    /// once it is known to be a provider's.
    pub fn request_open(&mut self, key: &str) -> Act {
        self.request += 1;
        Self::job(
            AdaptTag::Open {
                key: key.to_string(),
                request: self.request,
                conn: String::new(),
            },
            AdaptWork::Hash {
                key: key.to_string(),
            },
        )
    }

    /// The header row above the panes: `Adapt: <name> (<env>)  valkey
    /// <conn>  provider_id ..  key ..` - the Valkey connection the hash
    /// came from (an `[aws]` row without its `aws:` prefix, the
    /// profile's own as `profile`) before the long id and key, so a
    /// narrow row still shows it.
    pub fn header(&self) -> Option<String> {
        let o = self.open.as_ref()?;
        let env = if o.env.is_empty() {
            String::new()
        } else {
            format!(" ({})", o.env)
        };
        let conn = o
            .conn
            .strip_prefix(crate::elasticache::AWS_ID)
            .unwrap_or(&o.conn);
        let via = if conn.is_empty() {
            String::new()
        } else {
            format!("  valkey {conn}")
        };
        Some(format!(
            "Adapt: {}{env}{via}  provider_id {}  key {}",
            o.name, o.pid, o.key
        ))
    }

    /// Open the provider of hash `hash` (its id known).
    fn start(
        &mut self,
        key: String,
        fields: Vec<(String, String)>,
        pid: String,
        conn: String,
    ) -> Act {
        self.generation += 1;
        let (name, env) = adapt::key_parts(&key);
        let hash = Hash {
            key: key.clone(),
            fields,
        };
        let mut acts = vec![Act::Show(ViewId::Adapt)];
        let tables = if !self.cfg.needs_list() {
            Loaded::Ready(adapt::discover(&[], &self.cfg, &env))
        } else {
            match &self.table_list {
                Some(Loaded::Ready(names)) => {
                    Loaded::Ready(adapt::discover(names, &self.cfg, &env))
                }
                Some(Loaded::Failed(e)) => Loaded::Ready(Tables::failed(e, &self.cfg)),
                Some(_) => Loaded::Pending,
                None => {
                    self.table_list = Some(Loaded::Pending);
                    acts.push(Self::job(AdaptTag::Tables, AdaptWork::Tables));
                    Loaded::Pending
                }
            }
        };
        self.open = Some(Open {
            key,
            conn,
            name,
            env,
            pid,
            hash,
            tables,
            versions: Loaded::Pending,
            rbac: Loaded::Pending,
            runtime: Loaded::Pending,
            installs: Loaded::Pending,
            by_id: HashMap::new(),
            users: BTreeMap::new(),
        });
        let labels = Section::ALL.iter().map(|s| s.name().to_string()).collect();
        let hay = Section::ALL
            .iter()
            .map(|s| s.name().to_ascii_lowercase())
            .collect();
        self.base.left.set_rows_with(labels, hay, true);
        if self.base.left.selected().is_none() {
            self.base.left.home(false);
        }
        self.base.focus = Focus::Left;
        self.drill = None;
        self.shown = None;
        self.base.detail = None;
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.tables.ready().is_some())
        {
            acts.push(self.store_jobs());
        }
        self.refresh(&Section::ALL);
        Act::Batch(acts)
    }

    /// One job per store whose table is known (a missing one marks its
    /// section instead).
    fn store_jobs(&mut self) -> Act {
        let generation = self.generation;
        let cfg = self.cfg.clone();
        let Some(o) = self.open.as_mut() else {
            return Act::None;
        };
        let Some(t) = o.tables.ready().cloned() else {
            return Act::None;
        };
        let part = |p| AdaptTag::Part {
            generation,
            part: p,
        };
        let query = |table: &str, q| AdaptWork::Query {
            table: table.to_string(),
            specs: vec![q],
            pages: 1,
        };
        let mut jobs = Vec::new();
        let pid = o.pid.clone();
        match t.of(Role::Provider) {
            Ok(table) => jobs.push(Self::job(
                part(AdaptPart::Versions),
                query(table, adapt::versions_query(&pid)),
            )),
            Err(e) => o.versions = Loaded::Skip(e.clone()),
        }
        match t.of(Role::Rbac) {
            Ok(table) => jobs.push(Self::job(
                part(AdaptPart::Rbac),
                AdaptWork::Get {
                    table: table.clone(),
                    keys: vec![adapt::rbac_key(&pid)],
                },
            )),
            Err(e) => o.rbac = Loaded::Skip(e.clone()),
        }
        match t.of(Role::Install) {
            Ok(table) => jobs.push(Self::job(
                part(AdaptPart::Installs),
                query(table, adapt::installs_query(&cfg, &pid)),
            )),
            Err(e) => o.installs = Loaded::Skip(e.clone()),
        }
        match t.of(Role::Runtime) {
            Ok(table) => jobs.push(Self::job(
                part(AdaptPart::Runtime),
                query(table, adapt::runtime_query(&pid)),
            )),
            Err(e) => o.runtime = Loaded::Skip(e.clone()),
        }
        let mut acts = jobs;
        if let Some(n) = t.note.clone() {
            acts.push(Act::Note(n));
        }
        Act::Batch(acts)
    }

    /// The user records not asked for yet (one `GetItem` job for the
    /// new ids), and the install records the registry names.
    fn follow_ups(&mut self) -> Act {
        let generation = self.generation;
        let Some(o) = self.open.as_mut() else {
            return Act::None;
        };
        let Some(t) = o.tables.ready().cloned() else {
            return Act::None;
        };
        let part = |p| AdaptTag::Part {
            generation,
            part: p,
        };
        let mut acts = Vec::new();
        // The registry's install ids, each once (the page may not hold
        // them: a LIVE row always resolves to its record).
        if let Loaded::Ready(rows) = &o.runtime {
            let ids: Vec<String> = rows
                .iter()
                .map(|r| r.install_id.clone())
                .filter(|i| !i.is_empty() && !o.by_id.contains_key(i))
                .fold(Vec::new(), |mut v, i| {
                    if !v.contains(&i) {
                        v.push(i);
                    }
                    v
                });
            if !ids.is_empty() {
                match t.of(Role::Install) {
                    Ok(table) => {
                        for i in &ids {
                            o.by_id.insert(i.clone(), Loaded::Pending);
                        }
                        acts.push(Self::job(
                            part(AdaptPart::RuntimeInstalls(ids.clone())),
                            AdaptWork::Get {
                                table: table.clone(),
                                keys: ids.iter().map(|i| adapt::install_key(i)).collect(),
                            },
                        ));
                    }
                    Err(e) => {
                        for i in ids {
                            o.by_id.insert(i, Loaded::Skip(e.clone()));
                        }
                    }
                }
            }
        }
        let new: Vec<String> = o
            .people()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| !o.users.contains_key(id))
            .collect();
        if !new.is_empty() {
            match t.of(Role::User) {
                Ok(table) => {
                    for id in &new {
                        o.users.insert(id.clone(), Loaded::Pending);
                    }
                    acts.push(Self::job(
                        part(AdaptPart::Users(new.clone())),
                        AdaptWork::Get {
                            table: table.clone(),
                            keys: new.iter().map(|i| adapt::user_key(i)).collect(),
                        },
                    ));
                }
                Err(e) => {
                    for id in new {
                        o.users.insert(id, Loaded::Skip(e.clone()));
                    }
                }
            }
        }
        Act::Batch(acts)
    }

    fn section_label(&self, s: Section) -> String {
        let Some(o) = &self.open else {
            return s.name().into();
        };
        fn st<T>(l: &Loaded<T>, n: impl Fn(&T) -> String) -> String {
            match l {
                Loaded::Pending => "...".into(),
                Loaded::Failed(_) => "!".into(),
                Loaded::Skip(_) => "-".into(),
                Loaded::Ready(t) => n(t),
            }
        }
        let suffix = match s {
            Section::Provider => st(&o.versions, |v| v.len().to_string()),
            Section::Access => st(&o.rbac, |r| match r {
                Some(r) => adapt::roles(r).len().to_string(),
                None => "none".into(),
            }),
            Section::Installs => st(&o.installs, |v| v.len().to_string()),
            Section::Runtime => st(&o.runtime, |r| {
                match r.iter().find(|x| x.segment == "LIVE") {
                    Some(l) => l.version.map_or("LIVE".into(), |v| format!("LIVE v{v}")),
                    None => "no LIVE".into(),
                }
            }),
            Section::People => {
                let n = o.people().len();
                let failed = o.users.values().any(|u| matches!(u, Loaded::Failed(_)));
                let pending = o.users.values().any(Loaded::pending);
                if failed {
                    format!("{n} !")
                } else if pending {
                    format!("{n} ...")
                } else {
                    n.to_string()
                }
            }
            Section::Cache => o.hash.fields.len().to_string(),
            Section::Health => {
                let w = adapt::warnings(&o.flags(adapt::now_ms()));
                if w > 0 { format!("{w}!") } else { "ok".into() }
            }
        };
        format!("{:<9}{suffix}", s.name())
    }

    /// The section under the left cursor.
    pub fn section(&self) -> Option<Section> {
        self.base
            .left
            .selected()
            .and_then(|i| Section::ALL.get(i))
            .copied()
    }

    /// The item under the middle cursor.
    pub fn item(&self) -> Option<&Item> {
        self.base.mid.selected().and_then(|i| self.items.get(i))
    }

    /// The section's rows: `(label, item)`.
    pub fn items_of(&self, s: Section) -> Vec<(String, Item)> {
        let Some(o) = &self.open else {
            return Vec::new();
        };
        let now = adapt::now_ms();
        let msg = |t: String| vec![(t.clone(), Item::Message(t))];
        match s {
            Section::Provider => {
                if let Some(m) = message(&o.versions, "provider store") {
                    return msg(m);
                }
                let v = o.versions.ready().cloned().unwrap_or_default();
                if v.is_empty() {
                    return msg(format!("no record with id {} in the provider store", o.pid));
                }
                v.iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let at = adapt::num(r, "updatedAt").or_else(|| adapt::num(r, "createdAt"));
                        let by = adapt::text(r, "updatedBy")
                            .or_else(|| adapt::text(r, "createdBy"))
                            .map(|u| format!("  by {}", o.who(&u)))
                            .unwrap_or_default();
                        (
                            format!(
                                "{:<7} {:>8}{by}",
                                adapt::version_label(r),
                                at.map_or("-".into(), |t| adapt::ago(t, now))
                            ),
                            Item::Version(i),
                        )
                    })
                    .collect()
            }
            Section::Access => {
                if let Some(m) = message(&o.rbac, "RBAC store") {
                    let mut out = msg(m);
                    out.push(("BU / acl".into(), Item::Acl));
                    return out;
                }
                let mut out: Vec<(String, Item)> = match o.rbac.ready().cloned().flatten() {
                    None => vec![(
                        format!("no RBAC record for {}", o.pid),
                        Item::Message(format!("no RBAC record (entityId {})", o.pid)),
                    )],
                    Some(r) => adapt::roles(&r)
                        .iter()
                        .enumerate()
                        .map(|(i, x)| {
                            let n = x.users.len();
                            (
                                format!("{:<8} {n} user{}", x.role, if n == 1 { "" } else { "s" }),
                                Item::Role(i),
                            )
                        })
                        .collect(),
                };
                out.push(("BU / acl".into(), Item::Acl));
                out
            }
            Section::Installs => {
                if let Some(m) = message(&o.installs, "install store") {
                    return msg(m);
                }
                let list = o.installs.ready().cloned().unwrap_or_default();
                if list.is_empty() {
                    return msg("no install on the provider-id index".into());
                }
                list.iter()
                    .enumerate()
                    .map(|(i, x)| (self.install_line(o, x, now), Item::Install(i)))
                    .collect()
            }
            Section::Runtime => {
                if let Some(m) = message(&o.runtime, "runtime registry") {
                    return msg(m);
                }
                let rows = o.runtime.ready().cloned().unwrap_or_default();
                adapt::SEGMENTS
                    .iter()
                    .enumerate()
                    .map(|(i, seg)| {
                        let label = match rows.iter().find(|r| r.segment == *seg) {
                            None => format!("{seg:<8} (none)"),
                            Some(r) => format!(
                                "{seg:<8} {:<5} install {}  {}",
                                r.version.map_or("?".into(), |v| format!("v{v}")),
                                if r.install_id.is_empty() {
                                    "-".to_string()
                                } else {
                                    short_id(&r.install_id)
                                },
                                r.created_at.map_or("-".into(), |t| adapt::ago(t, now))
                            ),
                        };
                        (label, Item::Segment(i))
                    })
                    .collect()
            }
            Section::People => {
                let people = o.people();
                if people.is_empty() {
                    let pending = o.versions.pending() || o.rbac.pending() || o.installs.pending();
                    return msg(if pending {
                        "loading (the stores that name people)...".into()
                    } else {
                        "nobody is named in what was read".into()
                    });
                }
                people
                    .iter()
                    .map(|(id, tags)| {
                        let who = match o.user(id) {
                            Loaded::Ready(Some(p)) if !p.name.is_empty() => p.name.clone(),
                            Loaded::Ready(Some(_)) => "-".into(),
                            Loaded::Ready(None) => "(not in the user store)".into(),
                            Loaded::Pending => "...".into(),
                            Loaded::Failed(_) => "(user store failed)".into(),
                            Loaded::Skip(_) => "(no user store)".into(),
                        };
                        (
                            format!("{id:<9} {who}  {}", tags.label()),
                            Item::User(id.clone()),
                        )
                    })
                    .collect()
            }
            Section::Cache => {
                if o.hash.fields.is_empty() {
                    return msg("the hash has no fields".into());
                }
                o.hash
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, (f, v))| {
                        let preview: String = v
                            .chars()
                            .take(60)
                            .map(|c| if c.is_control() { ' ' } else { c })
                            .collect();
                        (
                            format!("{f:<10} {:>8}  {preview}", size(v.len() as u64)),
                            Item::Field(i),
                        )
                    })
                    .collect()
            }
            Section::Health => o
                .flags(now)
                .iter()
                .enumerate()
                .map(|(i, f)| (format!("{} {}", f.level.tag(), f.text), Item::Flag(i)))
                .collect(),
        }
    }

    fn install_line(&self, o: &Open, x: &Install, now: i64) -> String {
        let mut line = format!(
            "{:<11} {:<4} {:>8}",
            x.status,
            x.version.map_or("-".into(), |v| format!("v{v}")),
            x.created_at.map_or("-".into(), |t| adapt::ago(t, now)),
        );
        if let Some(u) = &x.installed_by {
            line.push_str(&format!("  by {}", o.who(u)));
        }
        if x.error.is_some() {
            line.push_str("  !");
        }
        line
    }

    /// The item's detail: title, meta line, doc, and whether `mappings`
    /// starts folded.
    fn detail_of(&self, item: &Item) -> (String, Option<String>, JsonDoc, bool) {
        let Some(o) = &self.open else {
            return (
                String::new(),
                None,
                JsonDoc::plain(String::new(), "txt"),
                false,
            );
        };
        let now = adapt::now_ms();
        let plain = |t: String| JsonDoc::plain(t, "txt");
        match item {
            Item::Message(m) => ("Adapt".into(), None, plain(format!("{m}\n")), false),
            Item::Version(i) => {
                let Some(r) = o.versions.ready().and_then(|v| v.get(*i)) else {
                    return ("version".into(), None, plain("-\n".into()), false);
                };
                let label = adapt::version_label(r);
                let meta = if adapt::is_latest(r) {
                    "LATEST: the editable record, not an installed version (z a opens mappings)"
                        .to_string()
                } else {
                    "d: diff its mappings against LATEST  (z a opens mappings)".to_string()
                };
                (
                    format!("{label}: {}", o.name),
                    Some(meta),
                    JsonDoc::build(&r.to_string(), &[]),
                    true,
                )
            }
            Item::Role(i) => {
                let r = o.rbac.ready().cloned().flatten().unwrap_or(Value::Null);
                let roles = adapt::roles(&r);
                let Some(x) = roles.get(*i) else {
                    return ("role".into(), None, plain("-\n".into()), false);
                };
                let mut t = format!("{}  {} user(s)\n\n", x.role, x.users.len());
                for u in &x.users {
                    t.push_str(&format!("  {}\n", self.person_line(o, u)));
                }
                t.push_str("\nactive directory groups\n");
                if x.groups.is_empty() {
                    t.push_str("  -\n");
                }
                for g in &x.groups {
                    t.push_str(&format!("  {g}\n"));
                }
                (format!("Access {}", x.role), None, plain(t), false)
            }
            Item::Acl => {
                let latest = o.latest();
                let l = latest.ready().cloned().flatten().unwrap_or(Value::Null);
                let v = json!({
                    "acl": l.get("acl").cloned().unwrap_or(Value::Null),
                    "changeGroup": l.get("changeGroup").cloned().unwrap_or(Value::Null),
                    "workspaces": l.get("workspaces").cloned().unwrap_or(Value::Null),
                    "rbac_groups": o.rbac.ready().cloned().flatten().map(|r| {
                        adapt::roles(&r)
                            .into_iter()
                            .map(|x| json!({"role": x.role, "groups": x.groups}))
                            .collect::<Vec<_>>()
                    }),
                });
                (
                    "BU / acl".into(),
                    Some("from the LATEST record".into()),
                    JsonDoc::build(&v.to_string(), &[]),
                    false,
                )
            }
            Item::Install(i) => {
                let Some(x) = o.installs.ready().and_then(|l| l.get(*i)) else {
                    return ("install".into(), None, plain("-\n".into()), false);
                };
                (
                    format!("install {}", x.id),
                    None,
                    plain(self.install_text(o, x, now)),
                    false,
                )
            }
            Item::Segment(i) => {
                let seg = adapt::SEGMENTS[*i];
                let rows = o.runtime.ready().cloned().unwrap_or_default();
                let Some(r) = rows.iter().find(|r| r.segment == seg) else {
                    return (
                        format!("runtime {seg}"),
                        None,
                        plain(format!("no {seg} row in the runtime registry\n")),
                        false,
                    );
                };
                let mut t = format!(
                    "{seg}  {}  install {}  {}\n\n",
                    r.version.map_or("?".into(), |v| format!("v{v}")),
                    if r.install_id.is_empty() {
                        "-"
                    } else {
                        &r.install_id
                    },
                    adapt::when(r.created_at, now)
                );
                t.push_str(&pretty(&r.record));
                t.push_str(&format!("\n\n== install {} ==\n", r.install_id));
                match o.install(&r.install_id) {
                    Loaded::Ready(Some(x)) => t.push_str(&self.install_text(o, &x, now)),
                    Loaded::Ready(None) => t.push_str("no install record with this install_id\n"),
                    l => t.push_str(&format!("{}\n", l.why("install store"))),
                }
                (format!("runtime {seg}"), None, plain(t), false)
            }
            Item::User(id) => (
                format!("user {id}"),
                Some("apiKey masked, the session token shown as its claims".into()),
                plain(self.user_text(o, id, now)),
                false,
            ),
            Item::Field(i) => {
                let Some((f, v)) = o.hash.fields.get(*i) else {
                    return ("field".into(), None, plain("-\n".into()), false);
                };
                let meta = Some(format!("{}  {}", o.key, size(v.len() as u64)));
                let doc = if f.eq_ignore_ascii_case("readme") {
                    let r = kludge_buffer::markdown::layout(v, README_WIDTH);
                    JsonDoc::plain(r.text, "md")
                } else {
                    JsonDoc::build(v, &[])
                };
                (format!("cache field {f}"), meta, doc, false)
            }
            Item::Flag(_) => {
                let mut t = String::from(
                    "derived from the stores read; each store is independent\n\
                     (a provider-store row is no proof the runtime or cache is current)\n\n",
                );
                for f in o.flags(now) {
                    t.push_str(&format!("{} {}\n", f.level.tag(), f.text));
                }
                ("Health".into(), None, plain(t), false)
            }
        }
    }

    fn person_line(&self, o: &Open, id: &str) -> String {
        match o.user(id) {
            Loaded::Ready(Some(p)) => p.line(),
            Loaded::Ready(None) => format!("{id}  (not in the user store)"),
            l => format!("{id}  ({})", l.why("user store")),
        }
    }

    fn install_text(&self, o: &Open, x: &Install, now: i64) -> String {
        let mut t = String::new();
        if let Some(e) = &x.error {
            t.push_str(&format!("errorMessage  {e}\n"));
        }
        t.push_str(&format!("status        {}\n", x.status));
        t.push_str(&format!(
            "version       {}\n",
            x.version.map_or("-".into(), |v| format!("v{v}"))
        ));
        t.push_str(&format!(
            "installed     {}{}\n",
            adapt::when(x.created_at, now),
            x.installed_by
                .as_ref()
                .map(|u| format!(" by {}", o.who(u)))
                .unwrap_or_default()
        ));
        t.push_str(&format!("install_id    {}\n\n", x.id));
        t.push_str(&pretty(&x.record));
        t.push('\n');
        t
    }

    fn user_text(&self, o: &Open, id: &str, now: i64) -> String {
        let tags = o
            .people()
            .into_iter()
            .find(|(x, _)| x == id)
            .map(|(_, t)| t.label())
            .unwrap_or_default();
        let mut t = format!("user        {id}\nroles       {tags}\n");
        match o.user(id) {
            Loaded::Ready(None) => t.push_str("\nnot in the user store\n"),
            Loaded::Ready(Some(p)) => {
                let date = |ms: Option<i64>| match ms {
                    Some(ms) => format!(
                        "{}{}",
                        adapt::when(Some(ms), now),
                        if ms < now { "  EXPIRED" } else { "" }
                    ),
                    None => "-".into(),
                };
                let or = |s: &str| {
                    if s.is_empty() {
                        "-".to_string()
                    } else {
                        s.to_string()
                    }
                };
                t.push_str(&format!("name        {}\n", or(&p.name)));
                t.push_str(&format!("email       {}\n", or(&p.email)));
                t.push_str(&format!("department  {}\n", or(&p.department)));
                t.push_str(&format!(
                    "employeeid  {}\n",
                    p.masked
                        .get("session")
                        .and_then(|s| s.get("jwt_claims"))
                        .and_then(|c| adapt::text(c, "employeeid"))
                        .unwrap_or_else(|| "-".into())
                ));
                t.push_str(&format!(
                    "api key     {MASKED_NOTE}\n",
                    MASKED_NOTE = adapt::MASKED
                ));
                t.push_str(&format!("  expires   {}\n", date(p.api_key_expires)));
                t.push_str(&format!(
                    "session     expires {}\n",
                    date(p.session_expires)
                ));
                t.push_str(&format!("  token exp {}\n", date(p.jwt_exp)));
                t.push_str(&format!("groups      {}\n", p.groups.len()));
                for g in &p.groups {
                    t.push_str(&format!("  {g}\n"));
                }
                t.push_str("\nrecord (masked)\n");
                t.push_str(&pretty(&p.masked));
                t.push('\n');
            }
            l => t.push_str(&format!("\n{}\n", l.why("user store"))),
        }
        t
    }

    /// Relabel the sections, and redraw the middle and the detail when
    /// the shown section is among `touched`.
    fn refresh(&mut self, touched: &[Section]) {
        for (i, s) in Section::ALL.iter().enumerate() {
            let l = self.section_label(*s);
            self.base.left.set_label(i, l);
        }
        let Some(sec) = self.section() else {
            return;
        };
        if touched.contains(&sec) || self.items.is_empty() {
            self.show_items(true);
        }
    }

    /// The section's items into the middle pane (`keep`: the cursor
    /// stays), then the item into the detail.
    fn show_items(&mut self, keep: bool) {
        let Some(sec) = self.section() else {
            return;
        };
        let rows = self.items_of(sec);
        let (labels, items): (Vec<String>, Vec<Item>) = rows.into_iter().unzip();
        let hay = labels.iter().map(|l| l.to_ascii_lowercase()).collect();
        let was = self.item().cloned();
        self.items = items;
        self.base.mid.set_rows_with(labels, hay, keep);
        // Keep the cursor on the same item when it is still there.
        if let Some(w) = was
            && let Some(i) = self.items.iter().position(|x| *x == w)
        {
            self.base.mid.select_row(i);
        }
        self.show_item();
    }

    /// The item under the middle cursor into the detail (again, when its
    /// section changed: the cursor stays).
    fn show_item(&mut self) {
        let (Some(sec), Some(item)) = (self.section(), self.item().cloned()) else {
            return;
        };
        let rev = item.reads().iter().map(|s| self.revs[*s as usize]).sum();
        let key = (self.generation, sec, item.clone(), rev);
        if self.shown.as_ref() == Some(&key) {
            return;
        }
        let same_item = self
            .shown
            .as_ref()
            .is_some_and(|(g, s, i, _)| *g == key.0 && *s == sec && *i == item);
        let (title, meta, doc, fold) = self.detail_of(&item);
        let body = Arc::new(doc);
        let slot = if same_item && self.drill.is_some() {
            self.drill.as_mut()
        } else {
            self.drill = None;
            self.base.detail.as_mut()
        };
        match slot {
            Some(d) if same_item => {
                d.title = title;
                d.meta = meta;
                // The same text: keep the view (folds, cursor, search).
                if d.doc().text != body.text {
                    d.replace(body);
                }
            }
            _ => {
                let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                let mut d = Detail::with_arc(title, meta, body.clone());
                d.view.full = full;
                if fold {
                    fold_mappings(&mut d, &body);
                }
                self.base.detail = Some(d);
            }
        }
        self.shown = Some(key);
    }

    /// `d` on a numbered version: its mappings against `LATEST`, over the
    /// detail (Esc back).
    pub fn diff(&mut self) -> Act {
        let Some(o) = &self.open else {
            return Act::None;
        };
        let (Some(Section::Provider), Some(Item::Version(i))) = (self.section(), self.item())
        else {
            return Act::Note("d: on a numbered version (Provider) diffs it against LATEST".into());
        };
        let Some(r) = o.versions.ready().and_then(|v| v.get(*i)) else {
            return Act::None;
        };
        if adapt::is_latest(r) {
            return Act::Note("d: pick a numbered version to diff against LATEST".into());
        }
        let latest = o.latest().ready().cloned().flatten();
        let Some(l) = latest else {
            return Act::Note("d: no LATEST record to diff against".into());
        };
        let label = adapt::version_label(r);
        let diff = adapt::unified(
            &adapt::mappings_doc(r),
            &adapt::mappings_doc(&l),
            &label,
            "LATEST",
        );
        let name = o.name.clone();
        let mut d = Detail::with_doc(
            format!("diff {label} -> LATEST"),
            Some(name),
            JsonDoc::plain(diff, "diff"),
        );
        if self.drill.is_none() {
            let Some(saved) = self.base.detail.take() else {
                return Act::None;
            };
            d.view.full = saved.view.full;
            self.drill = Some(saved);
        }
        self.base.detail = Some(d);
        self.base.focus = Focus::Detail;
        Act::Note("Esc / h: back to the version".into())
    }

    /// Back from the diff. Returns whether one was open.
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

    /// A diff is open over the item.
    pub fn drilled(&self) -> bool {
        self.drill.is_some()
    }

    /// The joined JSON the export writes (`apiKey` masked, the raw `jwt`
    /// replaced by its claims, the hash as field sizes + its metadata).
    pub fn combined(&self) -> Option<Value> {
        let o = self.open.as_ref()?;
        let now = adapt::now_ms();
        fn state<T>(l: &Loaded<T>, f: impl Fn(&T) -> Value) -> Value {
            match l {
                Loaded::Ready(t) => f(t),
                Loaded::Pending => json!({"pending": true}),
                Loaded::Failed(e) => json!({"error": e}),
                Loaded::Skip(s) => json!({"skipped": s}),
            }
        }
        let tables = state(&o.tables, |t| {
            let mut m = serde_json::Map::new();
            for r in Role::ALL {
                m.insert(
                    r.label().into(),
                    match t.of(r) {
                        Ok(n) => Value::String(n.clone()),
                        Err(e) => json!({"error": e}),
                    },
                );
            }
            Value::Object(m)
        });
        let users: serde_json::Map<String, Value> = o
            .users
            .iter()
            .map(|(id, u)| {
                (
                    id.clone(),
                    state(u, |p| match p {
                        Some(p) => p.masked.clone(),
                        None => json!({"missing": "not in the user store"}),
                    }),
                )
            })
            .collect();
        let by_id: serde_json::Map<String, Value> = o
            .by_id
            .iter()
            .map(|(id, l)| {
                (
                    id.clone(),
                    state(l, |i| i.as_ref().map_or(Value::Null, |i| i.record.clone())),
                )
            })
            .collect();
        let sizes: BTreeMap<&str, usize> = o
            .hash
            .fields
            .iter()
            .map(|(f, v)| (f.as_str(), v.len()))
            .collect();
        Some(json!({
            "key": o.key,
            "name": o.name,
            "env": o.env,
            "provider_id": o.pid,
            "tables": tables,
            "versions": state(&o.versions, |v| Value::Array(v.clone())),
            "rbac": state(&o.rbac, |r| r.clone().unwrap_or(Value::Null)),
            "runtime": state(&o.runtime, |r| Value::Array(r.iter().map(|x| x.record.clone()).collect())),
            "installs": state(&o.installs, |i| Value::Array(i.iter().map(|x| x.record.clone()).collect())),
            "runtime_installs": by_id,
            "users": users,
            "cache": {
                "key": o.hash.key,
                "field_sizes": sizes,
                "metadata": o.hash.metadata().unwrap_or(Value::Null),
            },
            "health": o.flags(now).iter().map(|f| json!({
                "level": f.level.word(),
                "text": f.text,
            })).collect::<Vec<_>>(),
        }))
    }

    fn merge_part(&mut self, part: AdaptPart, r: Result<AdaptData, String>) -> Act {
        let now = adapt::now_ms();
        if self.open.is_none() {
            return Act::None;
        }
        let items = |r: Result<AdaptData, String>| -> Loaded<Vec<Value>> {
            match r {
                Ok(AdaptData::Items(mut v)) => Loaded::Ready(v.pop().unwrap_or_default()),
                Ok(_) => Loaded::Failed("unexpected answer".into()),
                Err(e) => Loaded::Failed(e),
            }
        };
        let got = |r: Result<AdaptData, String>| -> Result<Vec<Option<Value>>, String> {
            match r {
                Ok(AdaptData::Got(v)) => Ok(v),
                Ok(_) => Err("unexpected answer".into()),
                Err(e) => Err(e),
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
        use Section as S;
        let store = match &part {
            AdaptPart::Versions => Store::Versions,
            AdaptPart::Rbac => Store::Rbac,
            AdaptPart::Installs => Store::Installs,
            AdaptPart::Runtime => Store::Runtime,
            AdaptPart::RuntimeInstalls(_) => Store::ById,
            AdaptPart::Users(_) => Store::Users,
        };
        self.revs[store as usize] += 1;
        let Some(o) = self.open.as_mut() else {
            return Act::None;
        };
        let touched: &[Section] = match part {
            AdaptPart::Versions => {
                o.versions = conv(items(r), |mut v| {
                    // LATEST first, then newest first.
                    v.sort_by_key(|x| {
                        std::cmp::Reverse(if adapt::is_latest(x) {
                            i64::MAX
                        } else {
                            adapt::num(x, "version").unwrap_or(0)
                        })
                    });
                    v
                });
                &[S::Provider, S::Access, S::People, S::Health]
            }
            AdaptPart::Rbac => {
                o.rbac = match got(r) {
                    Ok(mut v) => Loaded::Ready(v.pop().flatten()),
                    Err(e) => Loaded::Failed(e),
                };
                &[S::Access, S::People, S::Health]
            }
            AdaptPart::Installs => {
                o.installs = conv(items(r), |v| v.iter().map(Install::from_plain).collect());
                &[S::Installs, S::Runtime, S::People, S::Health]
            }
            AdaptPart::Runtime => {
                o.runtime = conv(items(r), |v| {
                    v.iter().filter_map(Runtime::from_plain).collect()
                });
                &[S::Runtime, S::Health]
            }
            AdaptPart::RuntimeInstalls(ids) => {
                match got(r) {
                    Ok(v) => {
                        for (id, it) in ids.into_iter().zip(v) {
                            o.by_id
                                .insert(id, Loaded::Ready(it.as_ref().map(Install::from_plain)));
                        }
                    }
                    Err(e) => {
                        for id in ids {
                            o.by_id.insert(id, Loaded::Failed(e.clone()));
                        }
                    }
                }
                &[S::Runtime, S::People, S::Health]
            }
            AdaptPart::Users(ids) => {
                match got(r) {
                    Ok(v) => {
                        for (id, it) in ids.into_iter().zip(v) {
                            let p = it.as_ref().map(|x| Person::from_record(&id, x, now));
                            o.users.insert(id, Loaded::Ready(p));
                        }
                    }
                    Err(e) => {
                        for id in ids {
                            o.users.insert(id, Loaded::Failed(e.clone()));
                        }
                    }
                }
                &[S::Provider, S::Access, S::Installs, S::People, S::Health]
            }
        };
        let follow = self.follow_ups();
        self.refresh(touched);
        follow
    }
}

/// Close the `"mappings": {` fold of a record's pretty JSON (the README
/// alone can be megabytes): the record reads at a glance, `z a` opens it.
fn fold_mappings(d: &mut Detail, doc: &JsonDoc) {
    let Some(row) = (0..doc.lines()).find(|&i| {
        let l = doc.line(i).trim_start();
        l.starts_with("\"mappings\":") && l.trim_end().ends_with('{')
    }) else {
        return;
    };
    d.view.cursor = row;
    d.view.fold('a');
    d.view.cursor = 0;
    d.view.top = 0;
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
        // Never asked: `initial_act` lists nothing (the view opens from `A`).
        Job::DdbTables
    }

    fn initial_act(&mut self) -> Act {
        Act::None
    }

    fn widths(&self) -> [u16; 3] {
        [18, 38, 44]
    }

    fn moved(&mut self, f: Focus) -> Act {
        match f {
            Focus::Left => self.show_items(false),
            Focus::Middle => self.show_item(),
            Focus::Detail => {}
        }
        Act::None
    }

    fn filter_changed(&mut self, f: Focus) {
        // A `/` on the sections moves the cursor: show what it is on.
        match f {
            Focus::Left if self.open.is_some() => self.show_items(false),
            Focus::Middle => self.show_item(),
            _ => {}
        }
    }

    fn open_left(&mut self) -> Act {
        if self.open.is_some() {
            self.show_items(true);
            self.base.focus = Focus::Middle;
        }
        Act::None
    }

    fn open_mid(&mut self) -> Act {
        if self.base.detail.is_some() {
            self.show_item();
            self.base.focus = Focus::Detail;
        }
        Act::None
    }

    fn up_mid(&mut self) -> Option<Act> {
        None
    }

    fn refresh(&mut self, _f: Focus) -> Act {
        // The table list too (the tab drops the shared cache's copy).
        if !self.table_list.as_ref().is_some_and(Loaded::pending) {
            self.table_list = None;
        }
        match &self.open {
            Some(o) => {
                let key = o.key.clone();
                let a = self.request_open(&key);
                Act::Batch(vec![Act::Note(format!("reading {key} again...")), a])
            }
            None => Act::Note("A on a Valkey hash opens a provider".into()),
        }
    }

    fn next_page(&self) -> Option<Job> {
        None
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => self.open.as_ref().map(|o| o.pid.clone()),
            _ => match self.item()? {
                Item::User(id) => Some(id.clone()),
                Item::Install(i) => self
                    .open
                    .as_ref()?
                    .installs
                    .ready()?
                    .get(*i)
                    .map(|x| x.id.clone()),
                _ => self
                    .base
                    .mid
                    .selected()
                    .and_then(|i| self.base.mid.rows.get(i).cloned()),
            },
        }
    }

    fn delete(&self) -> Act {
        Act::Note("the Adapt view is read-only".into())
    }

    fn put(&self) -> Act {
        self.delete()
    }

    fn export(&self, f: Focus) -> Act {
        let (Some(o), Some(all)) = (&self.open, self.combined()) else {
            return Act::Note("A on a Valkey hash opens a provider first".into());
        };
        let section = match &self.base.detail {
            Some(d) if f == Focus::Detail => d.shown_text(),
            Some(d) => d.shown_text(),
            None => String::new(),
        };
        Act::Export(ExportForm::new(
            format!("export provider {}", o.name),
            &format!("{}.json", file_name(&o.name)),
            Pending::Adapt {
                provider: Arc::new(serde_json::to_string_pretty(&all).unwrap_or_default()),
                section: Arc::new(section),
            },
        ))
    }

    fn merge(&mut self, out: Outcome) -> Act {
        let Outcome::Adapt { tag, result } = out else {
            return Act::None;
        };
        match tag {
            AdaptTag::Open { key, request, conn } => {
                if request != self.request {
                    return Act::None;
                }
                let fields = match result {
                    Ok(AdaptData::Hash(Some(f))) => f,
                    Ok(AdaptData::Hash(None)) => {
                        return Act::Note(format!(
                            "A: {key} is no hash: not an Adapt provider hash (no metadata.provider_id)"
                        ));
                    }
                    Ok(_) => return Act::Note("A: unexpected answer".into()),
                    Err(e) => return Act::Note(format!("A: {key}: {e}")),
                };
                let hash = Hash {
                    key: key.clone(),
                    fields,
                };
                match hash.provider_id() {
                    Some(pid) => self.start(key, hash.fields, pid, conn),
                    None => {
                        Act::Note("A: not an Adapt provider hash (no metadata.provider_id)".into())
                    }
                }
            }
            AdaptTag::Tables => {
                self.table_list = Some(match result {
                    Ok(AdaptData::Tables(t)) => Loaded::Ready(t),
                    Ok(_) => Loaded::Failed("unexpected answer".into()),
                    Err(e) => Loaded::Failed(e),
                });
                let cfg = self.cfg.clone();
                let Some(o) = self.open.as_mut() else {
                    return Act::None;
                };
                if !o.tables.pending() {
                    return Act::None;
                }
                o.tables = Loaded::Ready(match &self.table_list {
                    Some(Loaded::Ready(names)) => adapt::discover(names, &cfg, &o.env),
                    Some(Loaded::Failed(e)) => Tables::failed(e, &cfg),
                    _ => Tables::failed("not read", &cfg),
                });
                let a = self.store_jobs();
                for r in self.revs.iter_mut() {
                    *r += 1;
                }
                self.refresh(&Section::ALL);
                a
            }
            AdaptTag::Part { generation, part } => {
                if generation != self.generation {
                    return Act::None;
                }
                self.merge_part(part, result)
            }
        }
    }

    fn left_title(&self) -> String {
        "sections".into()
    }

    fn mid_title(&self) -> String {
        match self.section() {
            Some(s) if self.open.is_some() => format!("{}  {}", s.name(), self.items.len()),
            _ => "items".into(),
        }
    }

    fn mid_hint(&self) -> &'static str {
        "A on a Valkey provider hash opens it here"
    }

    fn summary(&self) -> String {
        match &self.open {
            Some(o) => format!("Adapt: provider {} ({}), id {}", o.name, o.env, o.pid),
            None => "Adapt: nothing open".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_labels_line_up() {
        let v = AdaptView::default();
        for s in Section::ALL {
            assert!(v.section_label(s).starts_with(s.name()));
        }
    }
}
