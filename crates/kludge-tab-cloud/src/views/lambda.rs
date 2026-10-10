//! The Lambda view (`5 Lambda`): the account's functions and one of
//! them read, strictly read-only (no invoke, no write). Left: the
//! functions (name, runtime, memory, timeout, last modified; `/`
//! filters; `LAMBDA_FUNCTIONS` names them without `ListFunctions`).
//! Middle: the open function's sections - `Config`, `Environment`,
//! `Tags`, `Versions`, `Aliases`, `Policy`, `Logs` - each filled as its
//! job lands (opening runs all five reads at once; Config shows first).
//! Right: the read-only viewer - JSON for Config / Tags / Versions /
//! Aliases / Policy (environment values masked in every one), a `key |
//! value` table for Environment with every value masked until `v` (the
//! row) / `V` (all) reveals it, the last log lines for Logs (`R`
//! re-fetches, `/` searches). A reveal lasts until the section is left
//! (another section or function, the focus leaving the detail, another
//! view) - the Vault rule. `s` exports the section as shown: the
//! environment masked unless revealed.

use std::collections::HashSet;
use std::sync::Arc;

use kludge_buffer::json_view::JsonDoc;
use serde_json::{Value, json};

use crate::detail::{Detail, cell};
use crate::export::{ExportForm, ExportSpec, Pending, file_name};
use crate::jobs::{Job, LambdaData, LambdaWork, Outcome, ViewId};
use crate::lambda::{self, FunctionInfo, FunctionSummary, LogTail};
use crate::scoped;
use crate::views::vault::MASK;
use crate::views::{Act, Base, Focus, View};

/// The table's first two lines (column names, rule) before the rows.
const TABLE_HEAD: usize = 2;
/// The key column is padded to the widest key, at most this.
const KEY_MAX: usize = 40;
/// A function name's column in the list, at most this wide.
const NAME_MAX: usize = 28;

/// A section of the open function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Config,
    Environment,
    Tags,
    Versions,
    Aliases,
    Policy,
    Logs,
}

impl Section {
    /// Every section, in the middle pane's order.
    pub const ALL: [Section; 7] = [
        Section::Config,
        Section::Environment,
        Section::Tags,
        Section::Versions,
        Section::Aliases,
        Section::Policy,
        Section::Logs,
    ];

    /// The row's name.
    pub fn label(self) -> &'static str {
        match self {
            Section::Config => "Config",
            Section::Environment => "Environment",
            Section::Tags => "Tags",
            Section::Versions => "Versions",
            Section::Aliases => "Aliases",
            Section::Policy => "Policy",
            Section::Logs => "Logs",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Section::Config => "config",
            Section::Environment => "env",
            Section::Tags => "tags",
            Section::Versions => "versions",
            Section::Aliases => "aliases",
            Section::Policy => "policy",
            Section::Logs => "logs",
        }
    }
}

/// One section's read.
#[derive(Clone, Debug, Default)]
pub enum Part<T> {
    #[default]
    Loading,
    Ready(T),
    /// Refused or absent, said in words (not an error).
    Note(String),
    Failed(String),
}

impl<T> Part<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Part::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// The function in the middle pane.
#[derive(Clone, Debug, Default)]
pub struct Open {
    pub name: String,
    pub info: Part<Box<FunctionInfo>>,
    pub versions: Part<Vec<Value>>,
    pub aliases: Part<Vec<Value>>,
    pub policy: Part<Option<Value>>,
    pub logs: Part<LogTail>,
    /// The environment's real values (shown masked).
    pub env: Vec<(String, String)>,
    /// Rows revealed (`v`), and `V`.
    pub revealed: HashSet<usize>,
    pub all: bool,
    /// The jobs' request: an answer for another open is dropped.
    request: u64,
}

impl Open {
    fn shown(&self, row: usize) -> bool {
        self.all || self.revealed.contains(&row)
    }

    fn masked_any(&self) -> bool {
        !self.all && (0..self.env.len()).any(|i| !self.revealed.contains(&i))
    }

    fn mask(&mut self) -> bool {
        let any = self.all || !self.revealed.is_empty();
        self.all = false;
        self.revealed.clear();
        any
    }
}

/// The function list, as far as it is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum ListState {
    #[default]
    Waiting,
    Listed,
    Failed,
}

/// The view's state (per session).
#[derive(Debug)]
pub struct LambdaView {
    pub base: Base,
    functions: Vec<FunctionSummary>,
    configured: bool,
    list: ListState,
    list_req: u64,
    next_req: u64,
    open: Option<Open>,
    /// The section in the detail.
    shown: Option<Section>,
    /// `[cloud] lambda_log_lines`.
    log_lines: usize,
}

impl Default for LambdaView {
    fn default() -> Self {
        Self {
            base: Base::default(),
            functions: Vec::new(),
            configured: false,
            list: ListState::Waiting,
            list_req: 0,
            next_req: 0,
            open: None,
            shown: None,
            log_lines: kludge_config::CloudConfig::default().lambda_log_lines,
        }
    }
}

impl LambdaView {
    /// `[cloud] lambda_log_lines` (the next Logs read asks for this many).
    pub fn set_log_lines(&mut self, n: usize) {
        self.log_lines = n.max(1);
    }

    fn bump(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    /// The functions listed (tests and the probe).
    pub fn functions(&self) -> &[FunctionSummary] {
        &self.functions
    }

    /// The open function (tests).
    pub fn open(&self) -> Option<&Open> {
        self.open.as_ref()
    }

    /// The section in the detail (tests, the Here table).
    pub fn shown(&self) -> Option<Section> {
        self.shown
    }

    /// Is the masked environment table what the detail shows (so `v` /
    /// `V` / `Y` / a yank are the view's)?
    pub fn table_shown(&self) -> bool {
        self.shown == Some(Section::Environment)
            && self
                .open
                .as_ref()
                .is_some_and(|o| o.info.ready().is_some() && !o.env.is_empty())
            && self.base.detail.is_some()
    }

    /// The function list's rows (`/` matches the name and the runtime).
    fn rebuild_left(&mut self) {
        let w = self
            .functions
            .iter()
            .map(|f| f.name.chars().count())
            .max()
            .unwrap_or(8)
            .clamp(8, NAME_MAX);
        let open = self.open.as_ref().map(|o| o.name.clone());
        let mut labels = Vec::with_capacity(self.functions.len());
        let mut hay = Vec::with_capacity(self.functions.len());
        for f in &self.functions {
            let mark = if open.as_deref() == Some(f.name.as_str()) {
                '*'
            } else {
                ' '
            };
            labels.push(format!("{mark} {}", f.row(w)));
            hay.push(format!("{} {}", f.name, f.runtime).to_ascii_lowercase());
        }
        self.base.left.set_rows_with(labels, hay, true);
    }

    fn section_label(o: &Open, s: Section) -> String {
        let n = |k: usize| format!("  {k}");
        let state = |loading: bool, failed: bool, note: bool| {
            if loading {
                "  ..."
            } else if failed {
                "  !"
            } else if note {
                "  -"
            } else {
                ""
            }
        };
        fn flags<T>(p: &Part<T>) -> (bool, bool, bool) {
            (
                matches!(p, Part::Loading),
                matches!(p, Part::Failed(_)),
                matches!(p, Part::Note(_)),
            )
        }
        let (count, (l, f, nt)) = match s {
            Section::Config => (String::new(), flags(&o.info)),
            Section::Environment => (
                o.info.ready().map(|_| n(o.env.len())).unwrap_or_default(),
                flags(&o.info),
            ),
            Section::Tags => (
                o.info.ready().map(|i| n(i.tags.len())).unwrap_or_default(),
                flags(&o.info),
            ),
            Section::Versions => (
                o.versions.ready().map(|v| n(v.len())).unwrap_or_default(),
                flags(&o.versions),
            ),
            Section::Aliases => (
                o.aliases.ready().map(|v| n(v.len())).unwrap_or_default(),
                flags(&o.aliases),
            ),
            Section::Policy => (
                match o.policy.ready() {
                    Some(None) => "  none".into(),
                    _ => String::new(),
                },
                flags(&o.policy),
            ),
            Section::Logs => (
                o.logs
                    .ready()
                    .map(|t| n(t.events.len()))
                    .unwrap_or_default(),
                flags(&o.logs),
            ),
        };
        format!("{}{count}{}", s.label(), state(l, f, nt))
    }

    fn rebuild_mid(&mut self) {
        let labels = match &self.open {
            Some(o) => Section::ALL
                .iter()
                .map(|s| Self::section_label(o, *s))
                .collect(),
            None => Vec::new(),
        };
        self.base.mid.set_rows(labels, true);
    }

    fn selected_section(&self) -> Option<Section> {
        self.open.as_ref()?;
        self.base
            .mid
            .selected()
            .and_then(|i| Section::ALL.get(i).copied())
    }

    fn jobs_for(&self, o: &Open, sections: &[Section]) -> Vec<Act> {
        let name = o.name.clone();
        let mut works = Vec::new();
        let mut info = false;
        for s in sections {
            let w = match s {
                Section::Config | Section::Environment | Section::Tags => {
                    if info {
                        continue;
                    }
                    info = true;
                    LambdaWork::Function { name: name.clone() }
                }
                Section::Versions => LambdaWork::Versions { name: name.clone() },
                Section::Aliases => LambdaWork::Aliases { name: name.clone() },
                Section::Policy => LambdaWork::Policy { name: name.clone() },
                Section::Logs => LambdaWork::Logs {
                    name: name.clone(),
                    lines: self.log_lines,
                },
            };
            works.push(w);
        }
        works
            .into_iter()
            .map(|work| {
                Act::Run(Job::Lambda {
                    request: o.request,
                    work,
                })
            })
            .collect()
    }

    /// Open `name`: every section loading, Config in the detail, the five
    /// reads at once.
    fn open_function(&mut self, name: String) -> Act {
        let request = self.bump();
        let o = Open {
            name,
            request,
            ..Open::default()
        };
        let acts = self.jobs_for(&o, &Section::ALL);
        self.open = Some(o);
        self.rebuild_left();
        self.rebuild_mid();
        self.base.mid.home(false);
        self.base.focus = Focus::Middle;
        self.show(Section::Config);
        Act::Batch(acts)
    }

    /// The environment table (masked except what is revealed).
    fn env_text(o: &Open) -> String {
        if o.env.is_empty() {
            return "(no environment variables)".into();
        }
        let w = o
            .env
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
        for (i, (k, v)) in o.env.iter().enumerate() {
            let shown = if o.shown(i) { cell(v) } else { MASK.into() };
            let k: String = k.chars().take(KEY_MAX).collect();
            t.push_str(&format!("{k:<w$} | {shown}\n"));
        }
        t.pop();
        t
    }

    fn env_title(o: &Open) -> String {
        let n = o.env.len();
        let state = if n == 0 {
            "env".to_string()
        } else if !o.masked_any() {
            "(revealed) env".into()
        } else if o.revealed.is_empty() {
            "(masked) env".into()
        } else {
            format!("({} of {n} revealed) env", o.revealed.len())
        };
        format!("{state} {}", o.name)
    }

    /// The JSON a section shows (and exports): the environment's values
    /// masked everywhere they appear, the code location's query dropped.
    fn section_json(o: &Open, s: Section) -> Option<Value> {
        match s {
            Section::Config => {
                let i = o.info.ready()?;
                let mut c = lambda::mask_config(&i.config);
                if let Some(obj) = c.as_object_mut() {
                    obj.insert("Code".into(), lambda::mask_code(&i.code));
                    if let Some(cc) = &i.concurrency {
                        obj.insert("Concurrency".into(), cc.clone());
                    }
                }
                Some(c)
            }
            Section::Tags => Some(Value::Object(o.info.ready()?.tags.clone())),
            Section::Versions => Some(Value::Array(
                o.versions
                    .ready()?
                    .iter()
                    .map(lambda::mask_config)
                    .collect(),
            )),
            Section::Aliases => Some(Value::Array(o.aliases.ready()?.clone())),
            Section::Policy => o.policy.ready()?.clone(),
            Section::Environment => {
                o.info.ready()?;
                let obj: serde_json::Map<String, Value> = o
                    .env
                    .iter()
                    .enumerate()
                    .map(|(i, (k, v))| {
                        let v = if o.shown(i) { v.clone() } else { MASK.into() };
                        (k.clone(), Value::String(v))
                    })
                    .collect();
                Some(Value::Object(obj))
            }
            Section::Logs => None,
        }
    }

    fn config_meta(i: &FunctionInfo) -> String {
        let f = FunctionSummary::from_config(&i.config);
        let mem = f.memory.map_or("-".into(), |m| format!("{m}MB"));
        let to = f.timeout.map_or("-".into(), |t| format!("{t}s"));
        format!(
            "{}  {mem}  {to}  modified {}",
            if f.runtime.is_empty() {
                "-"
            } else {
                &f.runtime
            },
            f.modified_short()
        )
    }

    /// The detail for `s` of the open function.
    fn detail_for(&self, s: Section) -> Option<Detail> {
        let o = self.open.as_ref()?;
        let title = match s {
            Section::Environment => Self::env_title(o),
            Section::Logs => format!("logs {}", lambda::log_group(&o.name)),
            _ => format!("{} {}", s.slug(), o.name),
        };
        let part_state = |loading: bool, msg: Option<&String>| -> Option<Detail> {
            if loading {
                return Some(Detail::loading(title.clone()));
            }
            msg.map(|m| Detail::with_doc(title.clone(), None, JsonDoc::plain(m.clone(), "txt")))
        };
        fn state<T>(p: &Part<T>) -> (bool, Option<&String>) {
            match p {
                Part::Loading => (true, None),
                Part::Note(m) | Part::Failed(m) => (false, Some(m)),
                Part::Ready(_) => (false, None),
            }
        }
        let (loading, msg) = match s {
            Section::Config | Section::Environment | Section::Tags => state(&o.info),
            Section::Versions => state(&o.versions),
            Section::Aliases => state(&o.aliases),
            Section::Policy => state(&o.policy),
            Section::Logs => state(&o.logs),
        };
        if let Some(d) = part_state(loading, msg) {
            return Some(d);
        }
        Some(match s {
            Section::Environment => {
                let i = o.info.ready()?;
                let mut meta = format!("{} variables (v reveals a row, V all)", o.env.len());
                if let Some(e) = lambda::env_error(&i.config) {
                    meta = format!("{meta}  error: {e}");
                }
                Detail::with_doc(title, Some(meta), JsonDoc::plain(Self::env_text(o), "txt"))
            }
            Section::Logs => {
                let t = o.logs.ready()?;
                let mut meta = format!(
                    "{} lines, last {} (R re-reads, / searches)",
                    t.events.len(),
                    lambda::window_text(t.window)
                );
                if t.truncated {
                    meta.push_str(&format!(
                        "  more than {} pages: the newest may be missing",
                        lambda::LOG_PAGES
                    ));
                }
                let text = if t.events.is_empty() {
                    format!(
                        "(no log lines in the last {})",
                        lambda::window_text(t.window)
                    )
                } else {
                    t.text()
                };
                Detail::with_doc(title, Some(meta), JsonDoc::plain(text, "txt"))
            }
            Section::Policy if matches!(o.policy.ready(), Some(None)) => Detail::with_doc(
                title,
                None,
                JsonDoc::plain("(no resource-based policy)".into(), "txt"),
            ),
            _ => {
                let v = Self::section_json(o, s)?;
                let meta = match s {
                    Section::Config => o.info.ready().map(|i| Self::config_meta(i)),
                    Section::Versions | Section::Aliases => {
                        v.as_array().map(|a| format!("{} entries", a.len()))
                    }
                    _ => None,
                };
                let text = serde_json::to_string_pretty(&v).unwrap_or_default();
                Detail::with_doc(title, meta, JsonDoc::build(&text, &[]))
            }
        })
    }

    /// Put `s` in the detail (a new section starts masked).
    fn show(&mut self, s: Section) {
        if self.shown != Some(s)
            && let Some(o) = self.open.as_mut()
        {
            o.mask();
        }
        self.shown = Some(s);
        let full = self.base.detail.as_ref().is_some_and(|d| d.view.full);
        self.base.detail = self.detail_for(s).map(|mut d| {
            d.view.full = full;
            if s == Section::Environment && !d.loading {
                d.view.cursor = TABLE_HEAD.min(d.doc().lines().saturating_sub(1));
            }
            d
        });
    }

    /// Lay the shown section out again keeping the cursor (a reveal).
    fn redraw(&mut self) {
        let Some(s) = self.shown else { return };
        let Some(new) = self.detail_for(s) else {
            return;
        };
        match self.base.detail.as_mut() {
            Some(d) if !d.loading => {
                d.replace(new.doc());
                d.title = new.title;
                d.meta = new.meta;
            }
            _ => self.show(s),
        }
    }

    /// The row of the environment table under the detail's cursor.
    fn cursor_row(&self) -> Option<usize> {
        let o = self.open.as_ref()?;
        let line = self.base.detail.as_ref()?.view.cursor;
        let r = line.checked_sub(TABLE_HEAD)?;
        (r < o.env.len()).then_some(r)
    }

    /// `v` / `V` / `Y` over the environment table: `None` when the key is
    /// not the view's here (the viewer takes it).
    pub fn detail_key(&mut self, c: char) -> Option<Act> {
        if !self.table_shown() {
            return None;
        }
        let row = self.cursor_row();
        Some(match c {
            'v' => {
                let Some(r) = row else {
                    return Some(Act::Note(
                        "v reveals the row under the cursor: move to one".into(),
                    ));
                };
                let o = self.open.as_mut()?;
                let key = o.env[r].0.clone();
                let note = if o.all {
                    o.all = false;
                    o.revealed = (0..o.env.len()).filter(|i| *i != r).collect();
                    format!("{key} masked")
                } else if o.revealed.remove(&r) {
                    format!("{key} masked")
                } else {
                    o.revealed.insert(r);
                    format!("{key} revealed (until you leave this section)")
                };
                self.redraw();
                Act::Note(note)
            }
            'V' => {
                let o = self.open.as_mut()?;
                let note = if o.masked_any() {
                    o.all = true;
                    "every value revealed (until you leave this section)"
                } else {
                    o.mask();
                    "every value masked"
                };
                self.redraw();
                Act::Note(note.into())
            }
            'Y' => {
                let o = self.open.as_ref()?;
                if o.masked_any() {
                    Act::Note("Y: values are masked - V reveals every row first".into())
                } else {
                    let obj: serde_json::Map<String, Value> = o
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect();
                    let text =
                        serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default();
                    Act::CopyAs(
                        text,
                        format!("the whole environment ({} keys, real values)", o.env.len()),
                    )
                }
            }
            _ => return None,
        })
    }

    /// A yank in the environment table: the real value of the revealed
    /// row under the cursor (never a masked one).
    pub fn yank(&self) -> Act {
        let Some(o) = &self.open else {
            return Act::None;
        };
        let Some(r) = self.cursor_row() else {
            return Act::Note("y: move to a row".into());
        };
        let (k, v) = &o.env[r];
        if !o.shown(r) {
            return Act::Note(format!("y: `{k}` is masked - v reveals it first"));
        }
        Act::CopyAs(
            v.clone(),
            format!("the real value of `{k}` ({} bytes)", v.len()),
        )
    }

    /// The section was left (the focus moved off the detail, another
    /// view): mask the environment again.
    pub fn leave_env(&mut self) {
        if let Some(o) = self.open.as_mut()
            && o.mask()
            && self.shown == Some(Section::Environment)
        {
            self.redraw();
        }
    }

    /// A refusal / absence said in words, else the error.
    fn part_err<T>(e: String, permission: &str, resource: &str) -> Part<T> {
        if scoped::is_access_denied(&e) {
            Part::Note(format!(
                "not permitted: the role needs {permission} on {resource}\n\n{e}"
            ))
        } else {
            Part::Failed(e)
        }
    }

    fn merge_part(&mut self, work: LambdaWork, r: Result<LambdaData, String>) -> Act {
        let Some(o) = self.open.as_mut() else {
            return Act::None;
        };
        let name = o.name.clone();
        let mut act = Act::None;
        let landed = match (work, r) {
            (LambdaWork::Function { .. }, Ok(LambdaData::Function(i))) => {
                o.env = lambda::env_pairs(&i.config);
                o.revealed.clear();
                o.all = false;
                let summary = FunctionSummary::from_config(&i.config);
                o.info = Part::Ready(i);
                // A configured name gets its row filled in.
                if let Some(f) = self.functions.iter_mut().find(|f| f.name == name)
                    && !summary.name.is_empty()
                {
                    *f = FunctionSummary { name, ..summary };
                }
                self.rebuild_left();
                &[Section::Config, Section::Environment, Section::Tags][..]
            }
            (LambdaWork::Function { .. }, Err(e)) => {
                act = Act::Error(e.clone());
                o.info = Self::part_err(e, "lambda:GetFunction", &name);
                &[Section::Config, Section::Environment, Section::Tags][..]
            }
            (LambdaWork::Versions { .. }, r) => {
                o.versions = match r {
                    Ok(LambdaData::Versions(v)) => Part::Ready(v),
                    Ok(_) => Part::Failed("unexpected answer".into()),
                    Err(e) => Self::part_err(e, "lambda:ListVersionsByFunction", &name),
                };
                &[Section::Versions][..]
            }
            (LambdaWork::Aliases { .. }, r) => {
                o.aliases = match r {
                    Ok(LambdaData::Aliases(v)) => Part::Ready(v),
                    Ok(_) => Part::Failed("unexpected answer".into()),
                    Err(e) => Self::part_err(e, "lambda:ListAliases", &name),
                };
                &[Section::Aliases][..]
            }
            (LambdaWork::Policy { .. }, r) => {
                o.policy = match r {
                    Ok(LambdaData::Policy(p)) => Part::Ready(p),
                    Ok(_) => Part::Failed("unexpected answer".into()),
                    Err(e) => Self::part_err(e, "lambda:GetPolicy", &name),
                };
                &[Section::Policy][..]
            }
            (LambdaWork::Logs { .. }, r) => {
                let group = lambda::log_group(&name);
                o.logs = match r {
                    Ok(LambdaData::Logs(t)) => Part::Ready(t),
                    Ok(_) => Part::Failed("unexpected answer".into()),
                    Err(e) if lambda::is_not_found(&e) => Part::Note(format!(
                        "no log group {group} (never invoked, or it logs elsewhere)"
                    )),
                    Err(e) => Self::part_err(e, "logs:FilterLogEvents", &group),
                };
                &[Section::Logs][..]
            }
            (_, _) => &[][..],
        };
        self.rebuild_mid();
        if let Some(s) = self.shown
            && landed.contains(&s)
        {
            self.show(s);
        }
        act
    }
}

impl View for LambdaView {
    fn id(&self) -> ViewId {
        ViewId::Lambda
    }
    fn base(&self) -> &Base {
        &self.base
    }
    fn base_mut(&mut self) -> &mut Base {
        &mut self.base
    }

    fn initial(&mut self) -> Job {
        self.list = ListState::Waiting;
        self.list_req = self.bump();
        Job::Lambda {
            request: self.list_req,
            work: LambdaWork::List,
        }
    }

    fn widths(&self) -> [u16; 3] {
        [46, 15, 39]
    }

    fn moved(&mut self, f: Focus) -> Act {
        if f == Focus::Middle
            && let Some(s) = self.selected_section()
        {
            self.show(s);
        }
        Act::None
    }

    fn open_left(&mut self) -> Act {
        let Some(f) = self
            .base
            .left
            .selected()
            .and_then(|i| self.functions.get(i))
        else {
            return Act::Note("no function under the cursor".into());
        };
        let name = f.name.clone();
        self.open_function(name)
    }

    fn open_mid(&mut self) -> Act {
        let Some(s) = self.selected_section() else {
            return Act::Note("Enter on a function opens it".into());
        };
        self.show(s);
        if self.base.detail.is_some() {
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
                let job = self.initial();
                Act::Run(job)
            }
            Focus::Middle => match self.open.as_ref().map(|o| o.name.clone()) {
                Some(name) => {
                    let keep = self.base.mid.cursor;
                    let shown = self.shown;
                    let a = self.open_function(name);
                    self.base.mid.cursor = keep;
                    self.base.focus = Focus::Middle;
                    if let Some(s) = shown {
                        self.show(s);
                    }
                    a
                }
                None => Act::Note("Enter on a function opens it first".into()),
            },
            Focus::Detail => {
                let (Some(s), Some(o)) = (self.shown, self.open.as_mut()) else {
                    return Act::None;
                };
                match s {
                    Section::Config | Section::Environment | Section::Tags => {
                        o.info = Part::Loading
                    }
                    Section::Versions => o.versions = Part::Loading,
                    Section::Aliases => o.aliases = Part::Loading,
                    Section::Policy => o.policy = Part::Loading,
                    Section::Logs => o.logs = Part::Loading,
                }
                let o = o.clone();
                let acts = self.jobs_for(&o, &[s]);
                self.rebuild_mid();
                self.show(s);
                Act::Batch(
                    std::iter::once(Act::Note(format!("reading {} again...", s.label())))
                        .chain(acts)
                        .collect(),
                )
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
                .and_then(|i| self.functions.get(i))
                .map(|f| f.name.clone()),
            Focus::Middle => self.open.as_ref().map(|o| o.name.clone()),
            Focus::Detail => None,
        }
    }

    fn delete(&self) -> Act {
        Act::Note("the Lambda view is read-only".into())
    }

    fn put(&self) -> Act {
        Act::Note("the Lambda view is read-only".into())
    }

    fn export(&self, f: Focus) -> Act {
        if f == Focus::Left {
            if self.functions.is_empty() {
                return Act::Note("no functions to export".into());
            }
            let list: Vec<Value> = self
                .functions
                .iter()
                .map(|x| {
                    json!({
                        "name": x.name,
                        "runtime": x.runtime,
                        "memory": x.memory,
                        "timeout": x.timeout,
                        "last_modified": x.last_modified,
                    })
                })
                .collect();
            return Act::Export(ExportForm::new(
                "export the function list",
                "lambda-functions.json",
                Pending::Fixed(ExportSpec::Text {
                    text: Arc::new(serde_json::to_string_pretty(&list).unwrap_or_default()),
                }),
            ));
        }
        let (Some(o), Some(s)) = (self.open.as_ref(), self.shown) else {
            return Act::Note("Enter on a function opens it first".into());
        };
        let text = match s {
            Section::Logs => o.logs.ready().map(LogTail::text),
            Section::Policy if matches!(o.policy.ready(), Some(None)) => None,
            _ => Self::section_json(o, s)
                .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
        };
        let Some(text) = text else {
            return Act::Note(format!("{}: nothing read to export", s.label()));
        };
        let ext = if s == Section::Logs { "log" } else { "json" };
        let masked = if s == Section::Environment && o.masked_any() {
            " (masked values stay masked)"
        } else {
            ""
        };
        Act::Export(ExportForm::new(
            format!("export {} {}{masked}", s.label(), o.name),
            &format!(
                "{}-{}.{ext}",
                file_name(lambda::short_name(&o.name)),
                s.slug()
            ),
            Pending::Fixed(ExportSpec::Text {
                text: Arc::new(text),
            }),
        ))
    }

    fn merge(&mut self, out: Outcome) -> Act {
        let Outcome::Lambda {
            request,
            work,
            result,
        } = out
        else {
            return Act::None;
        };
        if work == LambdaWork::List {
            if request != self.list_req {
                return Act::None;
            }
            return match result {
                Ok(LambdaData::Functions { list, configured }) => {
                    self.functions = list;
                    self.configured = configured;
                    self.list = ListState::Listed;
                    self.rebuild_left();
                    Act::None
                }
                Ok(_) => Act::None,
                Err(e) => {
                    self.list = ListState::Failed;
                    self.functions.clear();
                    self.rebuild_left();
                    Act::Error(e)
                }
            };
        }
        if self.open.as_ref().map(|o| o.request) != Some(request) {
            return Act::None;
        }
        self.merge_part(work, result)
    }

    fn left_title(&self) -> String {
        let n = self.functions.len();
        if self.configured {
            format!("functions {n} (configured)")
        } else {
            format!("functions {n}")
        }
    }

    fn mid_title(&self) -> String {
        match &self.open {
            Some(o) => lambda::short_name(&o.name).to_string(),
            None => "sections".into(),
        }
    }

    fn mid_hint(&self) -> &'static str {
        match self.list {
            ListState::Failed => "list failed: R",
            ListState::Listed if self.functions.is_empty() => "no functions",
            _ => "Enter opens one",
        }
    }

    fn summary(&self) -> String {
        let f = self
            .open
            .as_ref()
            .map(|o| {
                format!(
                    ", function {}{} (environment values not shared)",
                    o.name,
                    self.shown
                        .map(|s| format!(", section {}", s.label()))
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        format!(
            "Lambda view (read-only), {} functions{f}",
            self.functions.len()
        )
    }
}
