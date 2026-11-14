//! The main menu's shape (3.22.0, plan `docs/plans/pluck-menu-browser.md`):
//! "i also think it would be a good time to maybe organize the dmenu a
//! little since it is getting big. we should also maybe rename the items
//! to more generic terms rather than products that i have" (the user).
//!
//! ```text
//! Clipboard          copy history
//! Notes              quick notes
//! Browser            tabs, panes, search the web
//! Code             › repos, search code, ask, knowledge notes, open the editor
//! Data & cloud     › cloud storage, databases, HTTP requests
//! Run              › projects, containers, artifacts
//! System           › windows, processes, settings
//! ```
//!
//! Names and grouping are presentation, so they live here, in one table;
//! the sources keep their logic (and `SourceId::log_name`, so the log
//! reads as before). An entry is a source, or Kludge opened at one of its
//! nodes (`Start`: Kludge's state stays one, shared by Code, Cloud,
//! Databases and Check tools). A member whose tool is missing is absent,
//! and a group with none is hidden. Each entry has aliases (the product
//! names and obvious synonyms): a root search that matches one shows the
//! entry with the alias dim after it (`Cloud · kludge`).

use super::{Registry, SourceId};
use crate::app::Row;

/// Where Kludge opens (3.22.0: its old top level is no longer a screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Start {
    /// The code index's verbs (`kg`).
    KgTop,
    /// S3, DynamoDB, Valkey, Vault, Account, Help.
    Cloud,
    /// The store's tables (`db list`).
    Db,
    /// Kludge's notes.
    KludgeNotes,
    /// Ask (notes and code, by meaning and text).
    Ask,
    /// The Ply sessions to open the editor in.
    OpenEditor,
    /// Check tools (Kludge's calls as Pluck makes them), its view.
    Check,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupId {
    Code,
    Data,
    Run,
    System,
}

/// What an entry opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Source(SourceId),
    At(SourceId, Start),
    /// The Settings window.
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryId {
    Clipboard,
    Notes,
    Browser,
    Repos,
    SearchCode,
    Ask,
    KnowledgeNotes,
    OpenEditor,
    Cloud,
    Databases,
    Http,
    Projects,
    Containers,
    Artifacts,
    Windows,
    Processes,
    Settings,
    CheckTools,
}

pub struct Entry {
    pub id: EntryId,
    pub label: &'static str,
    pub hint: &'static str,
    pub aliases: &'static [&'static str],
    pub target: Target,
}

pub struct Group {
    pub id: GroupId,
    pub label: &'static str,
    pub hint: &'static str,
    pub aliases: &'static [&'static str],
    pub members: &'static [Entry],
}

/// A row of the menu: an entry or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    Entry(EntryId),
    Group(GroupId),
}

const fn entry(
    id: EntryId,
    label: &'static str,
    hint: &'static str,
    aliases: &'static [&'static str],
    target: Target,
) -> Entry {
    Entry {
        id,
        label,
        hint,
        aliases,
        target,
    }
}

/// The entries at the root, before the groups.
pub const DIRECT: [Entry; 3] = [
    entry(
        EntryId::Clipboard,
        "Clipboard",
        "copy history",
        &["copy", "paste", "history"],
        Target::Source(SourceId::Clipboard),
    ),
    entry(
        EntryId::Notes,
        "Notes",
        "quick notes",
        &[],
        Target::Source(SourceId::Notes),
    ),
    entry(
        EntryId::Browser,
        "Browser",
        "tabs, panes, search the web",
        &["ermine", "web", "google", "confluence"],
        Target::Source(SourceId::Browser),
    ),
];

/// The groups, in root order, each with its members in order.
pub const GROUPS: [Group; 4] = [
    Group {
        id: GroupId::Code,
        label: "Code",
        hint: "repos, search code, ask, knowledge notes, open the editor",
        aliases: &["kludge"],
        members: &[
            // 3.29.0: "a sort of ghgrab in pluck" (the user). In Code, not
            // at the root: the root with a pending menu fits the panel's
            // 8 rows (3.22.0), and a ninth would scroll.
            entry(
                EntryId::Repos,
                "Repos",
                "browse a GitHub repo without cloning",
                &["github", "gh", "ghgrab", "repository", "download"],
                Target::Source(SourceId::Repos),
            ),
            entry(
                EntryId::SearchCode,
                "Search code",
                "search, symbols, hubs, deps, roots, index",
                &["kg", "code index"],
                Target::At(SourceId::Kludge, Start::KgTop),
            ),
            entry(
                EntryId::Ask,
                "Ask",
                "notes and code, by meaning and text",
                &["question"],
                Target::At(SourceId::Kludge, Start::Ask),
            ),
            entry(
                EntryId::KnowledgeNotes,
                "Knowledge notes",
                "search and browse the notes in the store",
                &["wiki"],
                Target::At(SourceId::Kludge, Start::KludgeNotes),
            ),
            entry(
                EntryId::OpenEditor,
                "Open editor",
                "in one of your terminal sessions",
                &["ply", "terminal"],
                Target::At(SourceId::Kludge, Start::OpenEditor),
            ),
        ],
    },
    Group {
        id: GroupId::Data,
        label: "Data & cloud",
        hint: "cloud storage, databases, HTTP requests",
        aliases: &["data"],
        members: &[
            entry(
                EntryId::Cloud,
                "Cloud",
                "S3, DynamoDB, Valkey, Vault, the account",
                &[
                    "kludge", "aws", "s3", "dynamodb", "valkey", "vault", "profile",
                ],
                Target::At(SourceId::Kludge, Start::Cloud),
            ),
            entry(
                EntryId::Databases,
                "Databases",
                "the store's tables and their rows",
                &["kludge", "db", "sql", "table"],
                Target::At(SourceId::Kludge, Start::Db),
            ),
            entry(
                EntryId::Http,
                "HTTP",
                "requests, tokens, history, providers",
                &["api", "rest", "curl", "request"],
                Target::Source(SourceId::Http),
            ),
        ],
    },
    Group {
        id: GroupId::Run,
        label: "Run",
        hint: "projects, containers, artifacts",
        aliases: &[],
        members: &[
            entry(
                EntryId::Projects,
                "Projects",
                "env, launches, stories, the work token",
                &["issei", "launch"],
                Target::Source(SourceId::Issei),
            ),
            entry(
                EntryId::Containers,
                "Containers",
                "running and stopped, the Podman machine",
                &["docker", "podman"],
                Target::Source(SourceId::Containers),
            ),
            entry(
                EntryId::Artifacts,
                "Artifacts",
                "deleted packages to restore",
                &["artifactory", "trash", "package"],
                Target::Source(SourceId::Artifactory),
            ),
        ],
    },
    Group {
        id: GroupId::System,
        label: "System",
        hint: "windows, processes, settings",
        aliases: &[],
        members: &[
            entry(
                EntryId::Windows,
                "Windows",
                "every window, by workspace",
                &["tatami", "workspace"],
                Target::Source(SourceId::Tatami),
            ),
            entry(
                EntryId::Processes,
                "Processes",
                "yours; Enter ends one",
                &["ps", "kill"],
                Target::Source(SourceId::Processes),
            ),
            entry(
                EntryId::Settings,
                "Settings",
                "opens Settings (Ctrl+,)",
                &["preferences", "config", "pluck"],
                Target::Settings,
            ),
            entry(
                EntryId::CheckTools,
                "Check tools",
                "the tools' calls as Pluck makes them: exit codes, times",
                &["doctor", "check"],
                Target::At(SourceId::Kludge, Start::Check),
            ),
        ],
    },
];

/// The entry `id` stands for.
pub fn entry_of(id: EntryId) -> &'static Entry {
    DIRECT
        .iter()
        .chain(GROUPS.iter().flat_map(|g| g.members.iter()))
        .find(|e| e.id == id)
        .expect("every EntryId is in the table")
}

pub fn group_of(id: GroupId) -> &'static Group {
    GROUPS
        .iter()
        .find(|g| g.id == id)
        .expect("every GroupId is in the table")
}

/// The group an entry is in (None: at the root).
pub fn group_holding(id: EntryId) -> Option<GroupId> {
    GROUPS
        .iter()
        .find(|g| g.members.iter().any(|e| e.id == id))
        .map(|g| g.id)
}

/// The entry that opens `source` (at `start`), for back navigation.
pub fn entry_for(source: SourceId, start: Option<Start>) -> Option<EntryId> {
    DIRECT
        .iter()
        .chain(GROUPS.iter().flat_map(|g| g.members.iter()))
        .find(|e| match (e.target, start) {
            (Target::Source(s), None) => s == source,
            (Target::At(s, at), Some(st)) => s == source && at == st,
            _ => false,
        })
        .map(|e| e.id)
}

/// Whether `t` can be opened with these sources.
fn present(reg: &Registry, t: Target) -> bool {
    match t {
        Target::Settings => true,
        Target::Source(id) | Target::At(id, _) => reg.get(id).is_some(),
    }
}

/// A group's members present.
pub fn members(reg: &Registry, g: GroupId) -> Vec<EntryId> {
    group_of(g)
        .members
        .iter()
        .filter(|e| present(reg, e.target))
        .map(|e| e.id)
        .collect()
}

/// The root with no search: the pending menu first, the direct entries
/// present, then each group with a member present.
pub fn nodes(reg: &Registry) -> Vec<Node> {
    let mut v: Vec<Node> = DIRECT
        .iter()
        .filter(|e| present(reg, e.target))
        .map(|e| Node::Entry(e.id))
        .collect();
    v.extend(
        GROUPS
            .iter()
            .filter(|g| !members(reg, g.id).is_empty())
            .map(|g| Node::Group(g.id)),
    );
    v
}

/// A menu row (`alias`: the alias a search matched, drawn dim after it).
pub fn row(node: Node, alias: Option<&'static str>) -> Row {
    Row::Menu { node, alias }
}

/// The root's rows with no search.
pub fn root_rows(reg: &Registry) -> Vec<Row> {
    let mut v = Vec::new();
    if reg.menu.is_some() {
        v.push(Row::Source(SourceId::Menu));
    }
    v.extend(nodes(reg).into_iter().map(|n| row(n, None)));
    v
}

/// A group's rows: its members present.
pub fn group_rows(reg: &Registry, g: GroupId, q: &str) -> Vec<Row> {
    let q = q.trim().to_lowercase();
    members(reg, g)
        .into_iter()
        .filter_map(|id| {
            let e = entry_of(id);
            if q.is_empty() || e.label.to_lowercase().contains(&q) {
                Some(row(Node::Entry(id), None))
            } else {
                e.aliases
                    .iter()
                    .find(|a| a.contains(q.as_str()))
                    .map(|a| row(Node::Entry(id), Some(*a)))
            }
        })
        .collect()
}

/// The entries and groups a root search matches (`q` lowercased): by
/// label first, else by an alias (shown dim after the label).
pub fn search(reg: &Registry, q: &str) -> Vec<Row> {
    let mut out = Vec::new();
    if q.is_empty() {
        return out;
    }
    let hit = |label: &str, aliases: &'static [&'static str]| -> Option<Option<&'static str>> {
        if label.to_lowercase().contains(q) {
            Some(None)
        } else {
            aliases.iter().find(|a| a.contains(q)).map(|a| Some(*a))
        }
    };
    let mut add = |node: Node, label: &str, aliases: &'static [&'static str]| {
        if let Some(alias) = hit(label, aliases) {
            out.push(row(node, alias));
        }
    };
    for e in DIRECT.iter().filter(|e| present(reg, e.target)) {
        add(Node::Entry(e.id), e.label, e.aliases);
    }
    for g in GROUPS.iter() {
        let m = members(reg, g.id);
        if m.is_empty() {
            continue;
        }
        add(Node::Group(g.id), g.label, g.aliases);
        for id in m {
            let e = entry_of(id);
            add(Node::Entry(id), e.label, e.aliases);
        }
    }
    out
}

/// A node's label and hint.
pub fn label(node: Node) -> (&'static str, &'static str) {
    match node {
        Node::Entry(id) => {
            let e = entry_of(id);
            (e.label, e.hint)
        }
        Node::Group(g) => {
            let g = group_of(g);
            (g.label, g.hint)
        }
    }
}

/// The root's rows when the panel opens on it, for the native show path
/// (no registry there): the entries and groups present with what was
/// detected, and the pending menu.
pub fn len_on_show(found: impl Fn(SourceId) -> bool, menu: bool) -> usize {
    let present = |t: Target| match t {
        Target::Settings => true,
        Target::Source(id) | Target::At(id, _) => found(id),
    };
    let direct = DIRECT.iter().filter(|e| present(e.target)).count();
    let groups = GROUPS
        .iter()
        .filter(|g| g.members.iter().any(|e| present(e.target)))
        .count();
    direct + groups + usize::from(menu)
}

/// A group's rows when its hotkey opens it (`kludge_hotkey`: Code).
pub fn group_len_on_show(found: impl Fn(SourceId) -> bool, g: GroupId) -> usize {
    group_of(g)
        .members
        .iter()
        .filter(|e| match e.target {
            Target::Settings => true,
            Target::Source(id) | Target::At(id, _) => found(id),
        })
        .count()
}
