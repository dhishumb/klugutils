//! The Vault view (`4 Vault`): HashiCorp Vault KV v2 over AWS IAM auth,
//! strictly read-only. Left: the applications typed this session (`a`
//! asks for an ap number; `d` forgets one) and, under `--- all ---`, the
//! top level when the policy lets it be listed. Middle: the tree under
//! the open application - lazy, one `LIST` per opened folder. Right: the
//! secret as a `key | value` table in the read-only viewer, every value
//! masked until `v` (the row) / `V` (all) reveals it; a reveal lasts
//! until the secret is left (another secret, a version step, the focus
//! leaving the detail, another view). `[` / `]` step versions, `m`
//! shows the metadata JSON. A yank copies the real value of the one
//! revealed row under the cursor; `Y` is refused while anything is
//! masked. No write, no export: the view replaces reading a secret in a
//! debugger, nothing more.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use kludge_buffer::json_view::JsonDoc;
use serde_json::Value;

use crate::detail::{Detail, cell};
use crate::jobs::{Job, Outcome, VaultData, VaultWork, ViewId};
use crate::vault::{self, SecretData, VaultConfig};
use crate::views::{Act, Base, Focus, View};
use crate::window::Prompt;

/// A masked value.
pub const MASK: &str = "********";
/// The divider between the typed applications and the top level.
pub const DIVIDER: &str = "--- all ---";
/// The left pane's lines when the top level may not be listed.
pub const FORBIDDEN: [&str; 2] = ["(top-level list not permitted;", " type an ap number)"];
/// The table's first two lines (column names, rule) before the rows.
const TABLE_HEAD: usize = 2;
/// The key column is padded to the widest key, at most this.
const KEY_MAX: usize = 40;

/// The top level, as far as it is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Top {
    #[default]
    Waiting,
    Listed(Vec<String>),
    Forbidden,
    Failed,
}

/// A left-pane row.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LeftRow {
    /// Typed this session.
    App(String),
    Divider,
    /// From the top-level list (`ap000001/`, or a secret at the top).
    Top(String),
    Hint,
}

/// A folder's listing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Folder {
    Loading,
    Listed(Vec<String>),
    Failed,
}

/// A middle-pane row: a folder or a secret under the open application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The KV path (`ap000001/plat/`, `ap000001/plat/tenant01/db`).
    pub path: String,
    pub name: String,
    /// 0 = directly under the application.
    pub depth: usize,
    pub folder: bool,
}

/// The secret in the detail.
#[derive(Clone, Debug)]
pub struct Open {
    pub path: String,
    pub data: SecretData,
    /// The metadata endpoint's `data`, or why not.
    pub meta: Result<Value, String>,
    /// `current_version` and the versions the metadata lists.
    pub current: Option<u64>,
    pub versions: Vec<u64>,
    /// Rows revealed (`v`), and `V`.
    pub revealed: HashSet<usize>,
    pub all: bool,
    /// `m`: the metadata JSON instead of the table.
    pub showing_meta: bool,
}

impl Open {
    fn shown(&self, row: usize) -> bool {
        self.all || self.revealed.contains(&row)
    }

    fn masked_any(&self) -> bool {
        !self.all && (0..self.data.pairs.len()).any(|i| !self.revealed.contains(&i))
    }

    /// The version shown.
    pub fn version(&self) -> Option<u64> {
        self.data.version
    }

    /// The newest version: `current_version`, else the one shown.
    fn newest(&self) -> Option<u64> {
        self.current.or(self.data.version)
    }
}

/// The view's state (per session).
#[derive(Debug, Default)]
pub struct VaultView {
    pub base: Base,
    /// From the profile ([`VaultView::set_config`]).
    cfg: Option<Result<VaultConfig, String>>,
    /// Typed this session, in order.
    apps: Vec<String>,
    top: Top,
    /// The lease left after the login (the header).
    lease: Option<Duration>,
    left_rows: Vec<LeftRow>,
    /// The open application's folder (`ap000001/`).
    root: Option<String>,
    folders: HashMap<String, Folder>,
    expanded: HashSet<String>,
    nodes: Vec<Node>,
    visible: HashSet<usize>,
    next_req: u64,
    top_req: u64,
    tree_req: u64,
    secret_req: u64,
    secret: Option<Open>,
}

impl VaultView {
    /// The profile's Vault settings (`None`: `VAULT_ADDRESS` is unset).
    pub fn set_config(&mut self, cfg: Option<Result<VaultConfig, String>>) {
        self.cfg = cfg;
        self.rebuild_left();
    }

    fn bump(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    /// The row above the panes: the address, the role, the lease.
    pub fn header(&self) -> Option<String> {
        let cfg = self.cfg.as_ref()?.as_ref().ok()?;
        let lease = match &self.top {
            Top::Listed(_) | Top::Forbidden => format!("  lease {}", vault::lease_text(self.lease)),
            Top::Waiting | Top::Failed => String::new(),
        };
        Some(format!(
            "Vault: {}  role {}{lease}",
            cfg.address,
            cfg.role_label()
        ))
    }

    /// The typed applications (tests).
    pub fn apps(&self) -> &[String] {
        &self.apps
    }

    /// The open application's folder (tests).
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }

    /// The middle rows (tests and the probe).
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The secret shown (tests).
    pub fn secret(&self) -> Option<&Open> {
        self.secret.as_ref()
    }

    /// Is the masked table what the detail shows (so `v` / `V` / `Y` /
    /// a yank are the view's)?
    pub fn table_shown(&self) -> bool {
        self.secret
            .as_ref()
            .is_some_and(|o| !o.showing_meta && o.data.deleted.is_none())
            && self.base.detail.is_some()
    }

    /// `a`: the prompt for an application.
    pub fn prompt_app(&mut self) {
        self.base.focus = Focus::Left;
        self.base.left.prompt = Some((Prompt::App, String::new()));
    }

    /// `Enter` in the `a` prompt: remember `raw` for the session and
    /// list it.
    pub fn add_app(&mut self, raw: &str) -> Act {
        let name = raw.trim().trim_matches('/').to_string();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Act::Note("a: type an application (an ap number, e.g. ap000001)".into());
        }
        if !self.apps.contains(&name) {
            self.apps.push(name.clone());
        }
        self.open_app(&name)
    }

    /// `d` on a typed application: forget it.
    pub fn forget_selected(&mut self) -> Act {
        let row = self
            .base
            .left
            .selected()
            .and_then(|i| self.left_rows.get(i))
            .cloned();
        let Some(LeftRow::App(name)) = row else {
            return Act::Note("d forgets a typed application: move to one".into());
        };
        self.apps.retain(|a| *a != name);
        if self.root.as_deref() == Some(format!("{name}/").as_str()) {
            self.close_app();
        }
        self.rebuild_left();
        Act::Note(format!("forgot {name} (for this session)"))
    }

    fn close_app(&mut self) {
        self.root = None;
        self.folders.clear();
        self.expanded.clear();
        self.nodes.clear();
        self.visible.clear();
        self.base.mid.set_rows(Vec::new(), false);
        self.secret = None;
        self.base.detail = None;
        self.tree_req = self.bump();
        self.secret_req = self.bump();
    }

    fn open_app(&mut self, name: &str) -> Act {
        self.close_app();
        let root = format!("{name}/");
        self.root = Some(root.clone());
        self.folders.insert(root.clone(), Folder::Loading);
        self.rebuild_left();
        self.rebuild_mid(None);
        self.base.focus = Focus::Middle;
        Act::Run(self.list_job(root))
    }

    fn list_job(&self, path: String) -> Job {
        Job::Vault {
            request: self.tree_req,
            work: VaultWork::List { path },
        }
    }

    fn top_job(&mut self, fresh: bool) -> Job {
        self.top_req = self.bump();
        Job::Vault {
            request: self.top_req,
            work: VaultWork::Top { fresh },
        }
    }

    fn rebuild_left(&mut self) {
        let mut rows = Vec::new();
        let mut labels = Vec::new();
        let open = self.root.as_deref().map(|r| r.trim_end_matches('/'));
        for a in &self.apps {
            let mark = if open == Some(a.as_str()) { '*' } else { ' ' };
            labels.push(format!("{mark} {a}"));
            rows.push(LeftRow::App(a.clone()));
        }
        labels.push(DIVIDER.to_string());
        rows.push(LeftRow::Divider);
        match &self.top {
            Top::Waiting => {
                labels.push("(listing the top level...)".into());
                rows.push(LeftRow::Hint);
            }
            Top::Forbidden => {
                for l in FORBIDDEN {
                    labels.push(l.to_string());
                    rows.push(LeftRow::Hint);
                }
            }
            Top::Failed => {
                labels.push("(the login failed: R retries)".into());
                rows.push(LeftRow::Hint);
            }
            Top::Listed(v) if v.is_empty() => {
                labels.push("(nothing at the top level)".into());
                rows.push(LeftRow::Hint);
            }
            Top::Listed(v) => {
                for k in v {
                    let mark = if open == Some(k.trim_end_matches('/')) {
                        '*'
                    } else {
                        ' '
                    };
                    labels.push(format!("{mark} {k}"));
                    rows.push(LeftRow::Top(k.clone()));
                }
            }
        }
        self.left_rows = rows;
        self.base.left.set_rows(labels, true);
        // Start on something openable.
        if self.base.left.cursor == 0 && self.apps.is_empty() && self.left_rows.len() > 1 {
            self.base.left.cursor = 1.min(self.base.left.shown.len().saturating_sub(1));
        }
    }

    /// The middle rows from the folders read so far: every loaded node
    /// (so `/` finds any), the collapsed ones hidden.
    fn rebuild_mid(&mut self, keep: Option<String>) {
        let keep = keep.or_else(|| self.selected_node().map(|n| n.path.clone()));
        let mut nodes = Vec::new();
        let mut visible = HashSet::new();
        if let Some(root) = self.root.clone() {
            self.walk(&root, 0, true, &mut nodes, &mut visible);
        }
        let labels: Vec<String> = nodes.iter().map(|n| self.label(n)).collect();
        let hay: Vec<String> = nodes.iter().map(|n| n.path.to_ascii_lowercase()).collect();
        self.nodes = nodes;
        self.visible = visible;
        self.base.mid.set_rows_with(labels, hay, true);
        self.apply_tree_filter();
        if let Some(p) = keep
            && let Some(i) = self.nodes.iter().position(|n| n.path == p)
        {
            self.base.mid.select_row(i);
        }
    }

    fn walk(
        &self,
        folder: &str,
        depth: usize,
        shown: bool,
        nodes: &mut Vec<Node>,
        visible: &mut HashSet<usize>,
    ) {
        let Some(Folder::Listed(children)) = self.folders.get(folder) else {
            return;
        };
        for c in children {
            let path = format!("{folder}{c}");
            let is_folder = c.ends_with('/');
            if shown {
                visible.insert(nodes.len());
            }
            nodes.push(Node {
                path: path.clone(),
                name: c.clone(),
                depth,
                folder: is_folder,
            });
            if is_folder {
                let open = shown && self.expanded.contains(&path);
                self.walk(&path, depth + 1, open, nodes, visible);
            }
        }
    }

    fn label(&self, n: &Node) -> String {
        let indent = "  ".repeat(n.depth);
        if !n.folder {
            return format!("{indent}  {}", n.name);
        }
        let mark = if self.expanded.contains(&n.path) {
            '-'
        } else {
            '+'
        };
        let state = match self.folders.get(&n.path) {
            Some(Folder::Loading) => "  ...",
            Some(Folder::Failed) => "  !",
            _ => "",
        };
        format!("{indent}{mark} {}{state}", n.name)
    }

    fn apply_tree_filter(&mut self) {
        let only = self
            .base
            .mid
            .filter
            .is_empty()
            .then(|| self.visible.clone());
        self.base.mid.set_only(only);
    }

    fn selected_node(&self) -> Option<&Node> {
        self.base.mid.selected().and_then(|i| self.nodes.get(i))
    }

    fn parent(path: &str) -> Option<String> {
        let t = path.trim_end_matches('/');
        t.rfind('/').map(|i| t[..=i].to_string())
    }

    fn open_secret(&mut self, path: String, version: Option<u64>) -> Act {
        self.secret_req = self.bump();
        let mut d = Detail::loading(path.clone());
        if let Some(old) = &self.base.detail {
            d.view.full = old.view.full;
        }
        self.base.detail = Some(d);
        self.secret = None;
        self.base.focus = Focus::Detail;
        Act::Run(Job::Vault {
            request: self.secret_req,
            work: VaultWork::Secret { path, version },
        })
    }

    /// The table (masked except what is revealed) or the deleted note.
    fn secret_text(o: &Open) -> String {
        if let Some(why) = &o.data.deleted {
            let v = o.version().map_or("?".into(), |v| v.to_string());
            return format!(
                "version {v} is {}: no data\n\n[ / ] another version   m metadata",
                if why == "destroyed" {
                    "destroyed".to_string()
                } else {
                    format!("deleted ({why})")
                }
            );
        }
        if o.data.pairs.is_empty() {
            return "(no keys)".into();
        }
        let w = o
            .data
            .pairs
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(3)
            .clamp(3, KEY_MAX);
        let mut t = format!(
            "{:<w$} | value\n{}-+-{}\n",
            "key",
            "-".repeat(w),
            "-".repeat(8)
        );
        for (i, (k, v)) in o.data.pairs.iter().enumerate() {
            let shown = if o.shown(i) { cell(v) } else { MASK.into() };
            let k: String = k.chars().take(KEY_MAX).collect();
            t.push_str(&format!("{k:<w$} | {shown}\n"));
        }
        t.pop();
        t
    }

    /// The state first (a narrow pane cuts the path, not the state).
    fn title(o: &Open) -> String {
        if o.showing_meta {
            return format!("metadata {}", o.path);
        }
        let n = o.data.pairs.len();
        let state = if o.data.deleted.is_some() || n == 0 {
            "secret".to_string()
        } else if !o.masked_any() {
            "(revealed)".into()
        } else if o.revealed.is_empty() {
            "(masked)".into()
        } else {
            format!("({} of {n} revealed)", o.revealed.len())
        };
        format!("{state} {}", o.path)
    }

    fn meta_line(o: &Open) -> String {
        let v = o.version().map_or("?".into(), |v| v.to_string());
        let m = o.newest().map_or("?".into(), |v| v.to_string());
        let created = o
            .data
            .created
            .as_deref()
            .map(|c| c.chars().take(19).collect::<String>().replace('T', " "))
            .map(|c| format!("  created {c}"))
            .unwrap_or_default();
        format!("version {v} of {m}{created}")
    }

    /// The metadata JSON `m` shows: the metadata endpoint's, else the
    /// version's own.
    fn meta_doc(o: &Open) -> JsonDoc {
        let v = match &o.meta {
            Ok(m) => m.clone(),
            Err(e) => serde_json::json!({
                "version_metadata": o.data.meta,
                "metadata_endpoint": e,
            }),
        };
        JsonDoc::build(&serde_json::to_string_pretty(&v).unwrap_or_default(), &[])
    }

    /// Lay the detail out again (a reveal, `m`), keeping the cursor.
    fn redraw(&mut self) {
        let Some(o) = &self.secret else { return };
        let doc = if o.showing_meta {
            Self::meta_doc(o)
        } else {
            JsonDoc::plain(Self::secret_text(o), "txt")
        };
        let (title, meta) = (Self::title(o), Self::meta_line(o));
        match self.base.detail.as_mut() {
            Some(d) => {
                d.replace(Arc::new(doc));
                d.title = title;
                d.meta = Some(meta);
            }
            None => self.base.detail = Some(Detail::with_doc(title, Some(meta), doc)),
        }
    }

    /// The row of the table under the detail's cursor.
    fn cursor_row(&self) -> Option<usize> {
        let o = self.secret.as_ref()?;
        let line = self.base.detail.as_ref()?.view.cursor;
        let r = line.checked_sub(TABLE_HEAD)?;
        (r < o.data.pairs.len()).then_some(r)
    }

    /// `v` / `V` / `m` / `Y` / `[` / `]` in the detail: `None` when the
    /// key is not the view's here (the viewer takes it).
    pub fn detail_key(&mut self, c: char) -> Option<Act> {
        self.secret.as_ref()?;
        let table = self.table_shown();
        let row = self.cursor_row();
        Some(match c {
            'v' if table => {
                let Some(r) = row else {
                    return Some(Act::Note(
                        "v reveals the row under the cursor: move to one".into(),
                    ));
                };
                let o = self.secret.as_mut()?;
                let key = o.data.pairs[r].0.clone();
                let note = if o.all {
                    // Out of "all": every other row stays revealed.
                    o.all = false;
                    o.revealed = (0..o.data.pairs.len()).filter(|i| *i != r).collect();
                    format!("{key} masked")
                } else if o.revealed.remove(&r) {
                    format!("{key} masked")
                } else {
                    o.revealed.insert(r);
                    format!("{key} revealed (until you leave this secret)")
                };
                self.redraw();
                Act::Note(note)
            }
            'V' if table => {
                let o = self.secret.as_mut()?;
                let note = if o.masked_any() {
                    o.all = true;
                    "every value revealed (until you leave this secret)"
                } else {
                    o.all = false;
                    o.revealed.clear();
                    "every value masked"
                };
                self.redraw();
                Act::Note(note.into())
            }
            'Y' if table => {
                let o = self.secret.as_ref()?;
                if o.masked_any() {
                    Act::Note("Y: values are masked - V reveals every row first".into())
                } else {
                    let obj: serde_json::Map<String, Value> = o
                        .data
                        .pairs
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect();
                    let text =
                        serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default();
                    let n = o.data.pairs.len();
                    Act::CopyAs(text, format!("the whole secret ({n} keys, real values)"))
                }
            }
            'm' => {
                let o = self.secret.as_mut()?;
                o.showing_meta = !o.showing_meta;
                o.revealed.clear();
                o.all = false;
                let note = if o.showing_meta {
                    "metadata (m: back to the values, masked)"
                } else {
                    "the values, masked (m: metadata)"
                };
                self.redraw();
                Act::Note(note.into())
            }
            '[' | ']' => self.step(c == ']'),
            _ => return None,
        })
    }

    /// A yank in the table: the real value of the revealed row under the
    /// cursor (never a masked one).
    pub fn yank(&self) -> Act {
        let Some(o) = &self.secret else {
            return Act::None;
        };
        let Some(r) = self.cursor_row() else {
            return Act::Note("y: move to a row".into());
        };
        let (k, v) = &o.data.pairs[r];
        if !o.shown(r) {
            return Act::Note(format!("y: `{k}` is masked - v reveals it first"));
        }
        Act::CopyAs(
            v.clone(),
            format!("the real value of `{k}` ({} bytes)", v.len()),
        )
    }

    /// `[` older / `]` newer.
    fn step(&mut self, newer: bool) -> Act {
        let Some(o) = &self.secret else {
            return Act::Note("[ / ] step versions of an open secret".into());
        };
        let Some(v) = o.version() else {
            return Act::Note("this secret has no version number".into());
        };
        let target = if newer {
            match o.newest() {
                Some(m) if v < m => v + 1,
                _ => return Act::Note(format!("version {v} is the newest")),
            }
        } else if v > 1 {
            v - 1
        } else {
            return Act::Note("version 1 is the oldest".into());
        };
        let path = o.path.clone();
        let a = self.open_secret(path, Some(target));
        Act::Batch(vec![a, Act::Note(format!("version {target}..."))])
    }

    /// The secret was left (the focus moved off the detail, another view):
    /// mask it again.
    pub fn leave_secret(&mut self) {
        if let Some(o) = self.secret.as_mut()
            && (o.all || !o.revealed.is_empty())
        {
            o.all = false;
            o.revealed.clear();
            self.redraw();
        }
    }

    fn merge_secret(&mut self, path: String, r: Result<VaultData, String>) -> Act {
        match r {
            Ok(VaultData::Secret { data, meta }) => {
                let meta = meta.map_err(|e| e.text);
                let (current, versions) = match &meta {
                    Ok(m) => vault::versions_of(m),
                    Err(_) => (None, Vec::new()),
                };
                let deleted = data.deleted.is_some();
                self.secret = Some(Open {
                    path,
                    data,
                    meta,
                    current,
                    versions,
                    revealed: HashSet::new(),
                    all: false,
                    showing_meta: false,
                });
                let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
                self.base.detail = None;
                self.redraw();
                if let Some(d) = self.base.detail.as_mut() {
                    d.view.full = full;
                    // On the first row of values.
                    if !deleted {
                        d.view.cursor = TABLE_HEAD;
                    }
                }
                Act::None
            }
            Ok(_) => Act::None,
            Err(e) => {
                if let Some(d) = self.base.detail.as_mut() {
                    d.error(&e);
                }
                Act::Error(e)
            }
        }
    }
}

impl View for VaultView {
    fn id(&self) -> ViewId {
        ViewId::Vault
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        self.top = Top::Waiting;
        self.rebuild_left();
        self.top_job(false)
    }

    fn widths(&self) -> [u16; 3] {
        [30, 30, 40]
    }

    fn filter_changed(&mut self, f: Focus) {
        if f == Focus::Middle {
            self.apply_tree_filter();
        }
    }

    fn open_left(&mut self) -> Act {
        let row = self
            .base
            .left
            .selected()
            .and_then(|i| self.left_rows.get(i))
            .cloned();
        match row {
            Some(LeftRow::App(a)) => self.open_app(&a),
            Some(LeftRow::Top(k)) if k.ends_with('/') => self.open_app(k.trim_end_matches('/')),
            Some(LeftRow::Top(k)) => self.open_secret(k, None),
            _ => Act::Note("a types an application (an ap number); Enter lists it".into()),
        }
    }

    fn open_mid(&mut self) -> Act {
        let Some(n) = self.selected_node().cloned() else {
            return Act::Note("a types an application (an ap number)".into());
        };
        if !n.folder {
            return self.open_secret(n.path, None);
        }
        match self.folders.get(&n.path) {
            Some(Folder::Listed(_)) => {
                self.expanded.insert(n.path.clone());
                self.rebuild_mid(Some(n.path));
                Act::None
            }
            Some(Folder::Loading) => Act::Note(format!("listing {}...", n.path)),
            _ => {
                self.expanded.insert(n.path.clone());
                self.folders.insert(n.path.clone(), Folder::Loading);
                self.rebuild_mid(Some(n.path.clone()));
                Act::Run(self.list_job(n.path))
            }
        }
    }

    fn up_mid(&mut self) -> Option<Act> {
        let n = self.selected_node()?.clone();
        if n.folder && self.expanded.remove(&n.path) {
            self.rebuild_mid(Some(n.path));
            return Some(Act::None);
        }
        let parent = Self::parent(&n.path)?;
        if Some(&parent) == self.root.as_ref() {
            return None;
        }
        self.expanded.remove(&parent);
        self.rebuild_mid(Some(parent));
        Some(Act::None)
    }

    fn refresh(&mut self, f: Focus) -> Act {
        match f {
            // A new login, the top level again, and the open application.
            Focus::Left => {
                self.top = Top::Waiting;
                self.lease = None;
                self.rebuild_left();
                let mut acts = vec![Act::Run(self.top_job(true))];
                if let Some(r) = self.root.clone() {
                    self.tree_req = self.bump();
                    self.folders.clear();
                    self.folders.insert(r.clone(), Folder::Loading);
                    self.rebuild_mid(None);
                    acts.push(Act::Run(self.list_job(r)));
                }
                Act::Batch(acts)
            }
            // The tree again: the application and every opened folder.
            Focus::Middle => {
                let Some(r) = self.root.clone() else {
                    return Act::Note("a types an application first".into());
                };
                self.tree_req = self.bump();
                let mut paths: Vec<String> = self
                    .expanded
                    .iter()
                    .filter(|p| p.starts_with(&r))
                    .cloned()
                    .collect();
                paths.sort();
                paths.insert(0, r);
                self.folders.clear();
                for p in &paths {
                    self.folders.insert(p.clone(), Folder::Loading);
                }
                self.rebuild_mid(None);
                Act::Batch(
                    paths
                        .into_iter()
                        .map(|p| Act::Run(self.list_job(p)))
                        .collect(),
                )
            }
            Focus::Detail => match &self.secret {
                Some(o) => {
                    let (p, v) = (o.path.clone(), o.version());
                    self.open_secret(p, v)
                }
                None => Act::None,
            },
        }
    }

    fn next_page(&self) -> Option<Job> {
        None
    }

    fn copy_row(&self, f: Focus) -> Option<String> {
        match f {
            Focus::Left => match self
                .base
                .left
                .selected()
                .and_then(|i| self.left_rows.get(i))
            {
                Some(LeftRow::App(a)) => Some(a.clone()),
                Some(LeftRow::Top(k)) => Some(k.clone()),
                _ => None,
            },
            Focus::Middle => self.selected_node().map(|n| n.path.clone()),
            Focus::Detail => None,
        }
    }

    fn delete(&self) -> Act {
        Act::Note("the Vault view is read-only".into())
    }

    fn put(&self) -> Act {
        Act::Note("the Vault view is read-only".into())
    }

    fn export(&self, _f: Focus) -> Act {
        Act::Note("the Vault view is read-only: nothing is exported".into())
    }

    fn merge(&mut self, out: Outcome) -> Act {
        let Outcome::Vault {
            request,
            work,
            result,
        } = out
        else {
            return Act::None;
        };
        match work {
            VaultWork::Top { .. } => {
                if request != self.top_req {
                    return Act::None;
                }
                let act = match result {
                    Ok(VaultData::Top { lease, list }) => {
                        self.lease = lease;
                        match list {
                            Ok(keys) => {
                                self.top = Top::Listed(keys);
                                Act::None
                            }
                            Err(e) if e.forbidden() => {
                                self.top = Top::Forbidden;
                                Act::None
                            }
                            Err(e) => {
                                self.top = Top::Listed(Vec::new());
                                Act::Error(e.text)
                            }
                        }
                    }
                    Ok(_) => Act::None,
                    Err(e) => {
                        self.top = Top::Failed;
                        Act::Error(e.text)
                    }
                };
                self.rebuild_left();
                act
            }
            VaultWork::List { path } => {
                if request != self.tree_req {
                    return Act::None;
                }
                let act = match result {
                    Ok(VaultData::Keys(keys)) => {
                        let note = (Some(&path) == self.root.as_ref() && keys.is_empty())
                            .then(|| format!("nothing under {path} (or no permission to list it)"));
                        self.folders.insert(path, Folder::Listed(keys));
                        note.map_or(Act::None, Act::Note)
                    }
                    Ok(_) => Act::None,
                    Err(e) => {
                        self.folders.insert(path, Folder::Failed);
                        Act::Error(e.text)
                    }
                };
                self.rebuild_mid(None);
                act
            }
            VaultWork::Secret { path, .. } => {
                if request != self.secret_req {
                    return Act::None;
                }
                self.merge_secret(path, result.map_err(|e| e.text))
            }
        }
    }

    fn left_title(&self) -> String {
        format!("applications {}", self.apps.len())
    }

    fn mid_title(&self) -> String {
        match &self.root {
            Some(r) => format!("{}  {}", r.trim_end_matches('/'), self.nodes.len()),
            None => "secrets".into(),
        }
    }

    fn mid_hint(&self) -> &'static str {
        if self.root.is_some() {
            "(empty)"
        } else {
            "a types an application (ap number); Enter lists it"
        }
    }

    fn summary(&self) -> String {
        let app = self
            .root
            .as_deref()
            .map(|r| format!(", application {}", r.trim_end_matches('/')))
            .unwrap_or_default();
        let secret = self
            .secret
            .as_ref()
            .map(|o| {
                format!(
                    ", secret {} ({} keys, values not shared)",
                    o.path,
                    o.data.pairs.len()
                )
            })
            .unwrap_or_default();
        format!("Vault view (read-only){app}{secret}")
    }
}
