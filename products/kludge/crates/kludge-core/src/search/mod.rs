//! Workspace search modal — one shell overlay, reachable from every
//! tab, that searches the workspace five ways: **Files** (fuzzy path),
//! **Text** (grep), **Vector** (plain nearest neighbours: every indexed
//! root's chunks and every note by cosine, merged), **RAG** (the code
//! graph's neighbourhood of the query, packed to a token budget: what
//! the chat's RAG sends) and **Ask** (a one-shot answer over the same
//! pack, sources cited).
//!
//! Per session: it lives on `App`, never on `ChatPane` / `Services`,
//! because every result answers "for whom?". Every backend runs on a
//! worker thread and reports over `std::sync::mpsc`; [`SearchModal::poll`]
//! (called from the app loop's tick) drains those channels and
//! [`render::render`] only reads state. Dropping the modal drops every
//! receiver, so workers stop on their next send, and cancels an Ask.

pub mod ask;
pub mod files;
pub mod filter;
pub mod grep;
pub mod index_job;
pub mod rag;
pub mod render;
pub mod root;
pub mod vector;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_kg::{Packed, Section, SectionKind};
use kludge_tab_api::SearchMode;
use ratatui::style::Style;

pub use ask::AskContext;
pub use ask::AskDeps as SearchDeps;
use ask::{AskState, should_submit};
use files::{Ranked, Ranker, WalkMsg};
use filter::{FilterSpec, ParsedQuery, PathFilter, parse_query};
use grep::{GrepHit, GrepMsg};
use index_job::IndexJob;
use kludge_tab_api::form::{Form, FormOutcome};
use rag::{RagFilters, RagOutcome};
pub use root::SearchSession;
use root::{RootForm, RootOutcome};
use vector::{VecKind, VecRow, VectorOutcome};

/// Debounce between the last keystroke and a Text search.
pub const TEXT_DEBOUNCE: Duration = Duration::from_millis(150);

/// Lines a preview window holds.
const PREVIEW_WINDOW: usize = 400;
/// Largest file a preview reads.
const PREVIEW_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Each mode's keys as a [`HelpTable`](kludge_tab_api::HelpTable): the
/// modal's footer hints, its Here section in `?` (what `F1` opens on) and
/// its section of the key reference (`global_help::tables`).
const FILES_TABLE: kludge_tab_api::HelpTable = kludge_tab_api::HelpTable {
    title: "Workspace search - Files",
    here: "Here: search - Files",
    keys: files::FILES_HERE,
};
const TEXT_TABLE: kludge_tab_api::HelpTable = kludge_tab_api::HelpTable {
    title: "Workspace search - Text",
    here: "Here: search - Text",
    keys: grep::TEXT_HERE,
};
const VECTOR_TABLE: kludge_tab_api::HelpTable = kludge_tab_api::HelpTable {
    title: "Workspace search - Vector",
    here: "Here: search - Vector",
    keys: vector::VECTOR_HERE,
};
const RAG_TABLE: kludge_tab_api::HelpTable = kludge_tab_api::HelpTable {
    title: "Workspace search - RAG",
    here: "Here: search - RAG",
    keys: rag::RAG_HERE,
};
const ASK_TABLE: kludge_tab_api::HelpTable = kludge_tab_api::HelpTable {
    title: "Workspace search - Ask",
    here: "Here: search - Ask",
    keys: ask::ASK_HERE,
};

/// A mode's key table.
pub fn help_table(mode: SearchMode) -> &'static kludge_tab_api::HelpTable {
    match mode {
        SearchMode::Files => &FILES_TABLE,
        SearchMode::Text => &TEXT_TABLE,
        SearchMode::Vector => &VECTOR_TABLE,
        SearchMode::Rag => &RAG_TABLE,
        SearchMode::Ask => &ASK_TABLE,
    }
}

/// The `?` modal's section title for a mode's keys: what `F1` in the
/// search modal opens on.
pub fn help_title(mode: SearchMode) -> &'static str {
    help_table(mode).title
}

/// Footer hints `<key> <short> | ...` for the keys of `table` named in
/// `pick`, in `pick`'s order, with a trailing space.
pub(crate) fn footer_from(table: &[kludge_tab_api::HereKey], pick: &[&str]) -> String {
    let out: Vec<String> = pick
        .iter()
        .filter_map(|k| table.iter().find(|(key, _, _)| key == k))
        .map(|(key, short, _)| format!("{key} {short}"))
        .collect();
    format!("{} ", out.join(" | "))
}

/// The short block Files and Text show over an empty query: what to
/// type, the filter tokens, and the two forms - each line cut to the
/// results pane, so the most useful words lead.
pub const EMPTY_QUERY_HINT: &[&str] = &[
    "type to search  (F1 help)",
    "narrow: in:src/  t:py  g:*.rs  !g:*_test.py",
    "F6 another folder  F7 filter form",
];

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub enum SearchKeyOutcome {
    /// Handled inside the modal (every key the modal doesn't act on is
    /// still swallowed — nothing leaks to the shell or the tab).
    Consumed,
    /// Close the modal.
    Close,
    /// Close the modal and open this in the Editor tab.
    Open(OpenTarget),
    /// Close the modal, focus chat, and queue this Ask as context for
    /// the session's next turn (`F2` on a finished answer, or on RAG's
    /// packed sections).
    SendToChat(AskContext),
    /// Close the modal and apply this project replace in the Editor
    /// (`Enter` in the Text-mode replace preview).
    Replace(kludge_tab_api::ReplaceSpec),
    /// Close the modal and run this chat command on this session's chat
    /// (`TabAction::RunChatCommand`): RAG's `w` (`!why <target>`) and
    /// `d` (`!design <query>`).
    RunChat(String),
    /// Close the modal and show this note (its id) in the Notes tab:
    /// `Enter` on a Vector note row.
    OpenNote(String),
    /// Keep the modal and open the `?` modal over it on this section
    /// (`F1`: [`help_title`] of the mode).
    Help(&'static str),
}

/// The footer note `Enter` on a note section leaves.
pub const NOTES_IN_NOTES: &str = "notes open in the Notes tab";

/// Text mode's project replace: `F2` opens it over the hits. While
/// typing, keys edit the replacement; `Enter` switches to reviewing, where
/// `t` excludes / includes the selected hit and `Enter` applies.
pub struct ReplaceState {
    pub text: String,
    pub reviewing: bool,
    /// Indexes into `TextState::hits` left out.
    pub excluded: HashSet<usize>,
    /// The query as the search ran it (`None`: it doesn't compile).
    re: Option<regex::Regex>,
    pattern: grep::TextPattern,
}

impl ReplaceState {
    /// `line` with the replacement applied (`None` when unchanged).
    pub fn preview(&self, line: &str) -> Option<String> {
        let re = self.re.as_ref()?;
        let new = re.replace_all(line, self.text.as_str()).into_owned();
        (new != line).then_some(new)
    }
}

/// A selection to open: an absolute path and a 1-based position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTarget {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// `true` when a message tagged `tag` still belongs to the query at
/// generation `current`.
pub fn is_current(tag: u64, current: u64) -> bool {
    tag == current
}

/// The mode after `m` in `Tab` order (`back` for `S-Tab`).
pub fn cycle_mode(m: SearchMode, back: bool) -> SearchMode {
    use SearchMode::*;
    let order = [Files, Text, Vector, Rag, Ask];
    let i = order.iter().position(|x| *x == m).unwrap_or(0);
    let n = order.len();
    order[if back { (i + n - 1) % n } else { (i + 1) % n }]
}

/// Files mode's state.
#[derive(Default)]
pub struct FilesState {
    /// Root-relative paths, walk order.
    pub paths: Vec<String>,
    /// `paths` narrowed by the include filters (`None`: no filter).
    pub view: Option<Vec<String>>,
    /// `(filter signature, paths.len())` the view was built for.
    view_key: (String, usize),
    pub walk_rx: Option<Receiver<WalkMsg>>,
    pub walk_elapsed: Option<Duration>,
    pub capped: bool,
    ranker: Ranker,
    pub ranked: Vec<Ranked>,
    ranked_query: String,
    ranked_len: usize,
    last_rank_at: Option<Instant>,
    /// How long the last ranking took — the per-keystroke cost.
    pub last_rank: Duration,
}

impl FilesState {
    /// The paths ranked: the filtered view, or every walked path.
    pub fn visible(&self) -> &[String] {
        self.view.as_deref().unwrap_or(&self.paths)
    }
}

/// A form open over the modal (it gets every key until it closes).
pub enum Overlay {
    /// `F6`: search another folder.
    Root(RootForm),
    /// `F7`: types / include globs / exclude globs / path prefix.
    Filter(Form),
}

/// Text mode's state.
#[derive(Default)]
pub struct TextState {
    pub hits: Vec<GrepHit>,
    pub rx: Option<Receiver<(u64, GrepMsg)>>,
    /// Generation the in-flight search was fired for.
    pub generation: u64,
    pub fired_for: Option<String>,
    pub used_rg: Option<bool>,
    pub started: Option<Instant>,
    pub first_hit: Option<Duration>,
    pub elapsed: Option<Duration>,
    pub error: Option<String>,
}

/// RAG mode's state.
#[derive(Default)]
pub struct RagState {
    /// Every answered query, for the modal's lifetime.
    pub cache: HashMap<String, RagOutcome>,
    pub rx: Option<Receiver<(u64, String, RagOutcome)>>,
    pub fired_for: Option<String>,
    /// What's on screen: the outcome for `shown_for`.
    pub shown: Option<RagOutcome>,
    pub shown_for: Option<String>,
    /// `shown`'s neighbourhood packed to the modal's budget (re-packed
    /// on the UI side when either changes: microseconds).
    pub packed: Option<Packed>,
    pub started: Option<Instant>,
    pub elapsed: Option<Duration>,
}

/// Vector mode's state.
#[derive(Default)]
pub struct VectorState {
    /// Every answered query, for the modal's lifetime.
    pub cache: HashMap<String, VectorOutcome>,
    pub rx: Option<Receiver<(u64, String, VectorOutcome)>>,
    pub fired_for: Option<String>,
    /// What's on screen, and the run key it answers.
    pub shown: Option<VectorOutcome>,
    pub shown_for: Option<String>,
    pub started: Option<Instant>,
    pub elapsed: Option<Duration>,
}

/// Where a preview window starts, per file.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct PreviewKey {
    pub path: PathBuf,
    /// 0-based first line of the window.
    pub start: usize,
}

/// One preview window, highlighted on a worker.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub start: usize,
    pub lines: Vec<Vec<(String, Style)>>,
    /// Shown instead of lines (binary, unreadable, too large).
    pub note: Option<String>,
}

/// The modal.
pub struct SearchModal {
    pub mode: SearchMode,
    /// The workspace being searched — fixed at open.
    pub root: PathBuf,
    pub query: String,
    pub selected: usize,
    pub preview_scroll: u16,
    deps: SearchDeps,
    /// Bumped on every query edit; results tagged with an older one are
    /// dropped.
    pub generation: u64,
    last_edit: Option<Instant>,
    pub files: FilesState,
    pub text: TextState,
    pub rag: RagState,
    pub vector: VectorState,
    pub ask: AskState,
    /// Agent Ask would use, resolved at open for the footer.
    pub ask_agent: Option<String>,
    pub previews: HashMap<PreviewKey, Preview>,
    preview_pending: HashSet<PreviewKey>,
    preview_tx: Sender<(PreviewKey, Preview)>,
    preview_rx: Receiver<(PreviewKey, Preview)>,
    /// Text mode skips `rg` (tests / the fallback measurement).
    pub force_inproc: bool,
    /// Recent roots and the filter form, carried between opens by `App`.
    pub session: SearchSession,
    pub overlay: Option<Overlay>,
    /// The query split into text + filter tokens (kept in step with
    /// `query` by [`SearchModal::reparse`]).
    parsed: ParsedQuery,
    /// The form's filter with the query's tokens on top.
    effective: FilterSpec,
    filter: PathFilter,
    /// `i` in RAG / Ask: indexing the root.
    pub indexing: Option<IndexJob>,
    /// A one-line note for the footer: the last index run, a bad root.
    pub notice: Option<String>,
    /// A footer note for one key: the next key clears it
    /// ([`NOTES_IN_NOTES`]).
    pub hint: Option<String>,
    /// Text mode's project replace, while open.
    pub replace: Option<ReplaceState>,
    /// The token budget RAG / Ask pack to: `[search] rag_budget_tokens`
    /// (else the chat's) at open, `=` / `-` for this open only.
    pub rag_budget: usize,
    /// RAG: the rows have the keys (`Down` / `Up` from the query, `Esc`
    /// back), so `j k w d = -` act instead of being typed.
    pub rag_rows: bool,
}

impl SearchModal {
    /// Open over `root` in `mode`, optionally pre-filled with `query`.
    /// Starts the Files walk at once — it's what makes Files instant.
    /// (Tests; the shell opens with [`SearchModal::with_session`].)
    #[cfg(test)]
    pub fn new(deps: SearchDeps, root: PathBuf, mode: SearchMode, query: Option<String>) -> Self {
        Self::with_session(deps, root, mode, query, SearchSession::default())
    }

    /// [`SearchModal::new`] carrying a session's recent roots and filter.
    pub fn with_session(
        deps: SearchDeps,
        root: PathBuf,
        mode: SearchMode,
        query: Option<String>,
        session: SearchSession,
    ) -> Self {
        let (preview_tx, preview_rx) = mpsc::channel();
        let ask_agent = deps.config.search_ask_agent().map(|a| a.name.clone());
        let rag_budget = deps.config.search_rag_budget();
        let files = FilesState {
            walk_rx: Some(files::spawn_walk(
                root.clone(),
                files::MAX_PATHS,
                deps.config.search.exclude.clone(),
            )),
            ..FilesState::default()
        };
        let now = Instant::now();
        let prefilled = query.as_ref().is_some_and(|q| !q.is_empty());
        let mut m = Self {
            mode,
            root,
            query: query.unwrap_or_default(),
            selected: 0,
            preview_scroll: 0,
            deps,
            generation: 1,
            // A pre-filled query (`:grep foo`) should fire at once, not
            // after a debounce nobody typed into.
            last_edit: prefilled.then(|| now.checked_sub(Duration::from_secs(5)).unwrap_or(now)),
            files,
            text: TextState::default(),
            rag: RagState::default(),
            vector: VectorState::default(),
            ask: AskState::default(),
            ask_agent,
            previews: HashMap::new(),
            preview_pending: HashSet::new(),
            preview_tx,
            preview_rx,
            force_inproc: false,
            session,
            overlay: None,
            parsed: ParsedQuery::default(),
            effective: FilterSpec::default(),
            filter: PathFilter::default(),
            indexing: None,
            notice: None,
            hint: None,
            replace: None,
            rag_budget,
            rag_rows: false,
        };
        m.reparse();
        m.fire_due(now);
        m
    }

    /// Re-split the query and recompile the effective filter.
    fn reparse(&mut self) {
        self.parsed = parse_query(&self.query);
        self.effective = self.session.filter.overlay(&self.parsed.tokens);
        self.filter = PathFilter::new(&self.effective);
    }

    /// The query text the backends search for (filter tokens removed).
    pub fn query_text(&self) -> &str {
        &self.parsed.text
    }

    /// Header chips for the filter in force; an unknown type gets a `?`.
    pub fn chips(&self) -> Vec<String> {
        let mut out = self.effective.chips();
        for c in out.iter_mut() {
            if let Some(t) = c.strip_prefix("t:")
                && self.filter.unknown_types.iter().any(|u| u == t)
            {
                c.push('?');
            }
        }
        out
    }

    /// What a Text / RAG result is cached and de-duplicated by: the
    /// query (tokens included) and the form's filter.
    pub fn run_key(&self) -> String {
        format!("{}\n{}", self.query, self.session.filter.signature())
    }

    fn exclude_patterns(&self) -> Vec<String> {
        self.deps.config.search.exclude.clone()
    }

    fn rag_filters(&self) -> RagFilters {
        RagFilters {
            spec: self.effective.clone(),
            exclude: self.exclude_patterns(),
        }
    }

    /// Put `outcome` (for the run key `key`) on screen in RAG mode and
    /// pack it to the budget.
    pub fn show_rag(&mut self, key: String, outcome: RagOutcome) {
        self.rag.shown = Some(outcome);
        self.rag.shown_for = Some(key);
        self.repack();
    }

    /// Re-pack the shown neighbourhood to [`SearchModal::rag_budget`].
    fn repack(&mut self) {
        self.rag.packed = match &self.rag.shown {
            Some(RagOutcome::Found(n)) => Some(n.pack(self.rag_budget)),
            _ => None,
        };
        if self.mode == SearchMode::Rag {
            self.clamp_selection();
        }
    }

    /// `=` (`up`) / `-`: move the budget a step and re-pack.
    pub fn step_budget(&mut self, up: bool) {
        self.rag_budget = if up {
            rag::raise_budget(self.rag_budget)
        } else {
            let full = match &self.rag.shown {
                Some(RagOutcome::Found(n)) if self.rag_budget == 0 => n.pack(0).tokens,
                _ => 0,
            };
            rag::lower_budget(self.rag_budget, full)
        };
        self.repack();
    }

    /// RAG's packed sections on screen (`None` for degraded states).
    pub fn rag_packed(&self) -> Option<&Packed> {
        self.rag.packed.as_ref()
    }

    /// The section under the selection: RAG's packed one, or Ask's
    /// source.
    pub fn selected_section(&self) -> Option<&Section> {
        match self.mode {
            SearchMode::Rag => self.rag_packed()?.sections.get(self.selected),
            SearchMode::Ask => self.ask.sources.get(self.selected),
            _ => None,
        }
    }

    /// Vector's rows on screen (empty for degraded states).
    pub fn vector_rows(&self) -> &[VecRow] {
        match &self.vector.shown {
            Some(VectorOutcome::Found(rows)) => rows,
            _ => &[],
        }
    }

    /// The Vector row under the selection.
    pub fn selected_vector_row(&self) -> Option<&VecRow> {
        if self.mode != SearchMode::Vector {
            return None;
        }
        self.vector_rows().get(self.selected)
    }

    /// Put `outcome` (for the run key `key`) on screen in Vector mode.
    pub fn show_vector(&mut self, key: String, outcome: VectorOutcome) {
        self.vector.shown = Some(outcome);
        self.vector.shown_for = Some(key);
        if self.mode == SearchMode::Vector {
            self.clamp_selection();
        }
    }

    /// The line Vector shows instead of rows, or `None` when there are
    /// rows to draw: indexing, too short, the model loading, the embed
    /// or the store's error (whole: a dimension mismatch names both),
    /// nothing indexed, nothing passing the filter.
    pub fn vector_message(&self) -> Option<String> {
        if let Some(job) = &self.indexing {
            return Some(format!("{}...", job.status()));
        }
        if self.parsed.text.trim().chars().count() < rag::MIN_CHARS {
            return Some(
                "type 3+ characters to search every indexed root and note by meaning".into(),
            );
        }
        if !self.vector_rows().is_empty() {
            return None;
        }
        let loading = self.deps.embed.is_loading();
        if self.vector.rx.is_some() && loading {
            return Some(kludge_agents::embeddings::LOADING_STATUS.into());
        }
        match &self.vector.shown {
            Some(VectorOutcome::Error(e)) => Some(e.clone()),
            Some(VectorOutcome::Empty) => Some(vector::NOTHING_INDEXED.into()),
            Some(VectorOutcome::Found(_)) if self.effective.is_empty() => {
                Some("nothing near that".into())
            }
            Some(VectorOutcome::Found(_)) => Some("no code or notes pass this filter".into()),
            None if loading => Some(kludge_agents::embeddings::LOADING_STATUS.into()),
            None => Some("embedding...".into()),
        }
    }

    /// Make a fresh query fire at once instead of after a debounce.
    fn fire_now(&mut self, now: Instant) {
        self.last_edit = Some(now.checked_sub(Duration::from_secs(5)).unwrap_or(now));
    }

    /// Search `root` instead, in every mode: restart the walk, drop the
    /// old results and re-run the query. Both roots go on the session's
    /// recent list.
    pub fn set_root(&mut self, root: PathBuf) {
        let now = Instant::now();
        let old = std::mem::replace(&mut self.root, root.clone());
        self.session.remember(&old);
        self.session.remember(&root);
        let used_rg = self.text.used_rg;
        self.files = FilesState {
            walk_rx: Some(files::spawn_walk(
                root,
                files::MAX_PATHS,
                self.exclude_patterns(),
            )),
            ..FilesState::default()
        };
        self.text = TextState {
            used_rg,
            ..TextState::default()
        };
        self.rag = RagState::default();
        self.rag_rows = false;
        self.ask = AskState::default();
        self.generation += 1;
        self.selected = 0;
        self.preview_scroll = 0;
        self.notice = None;
        self.rank_files(now);
        self.fire_now(now);
        self.fire_due(now);
    }

    /// Replace the session's filter form and re-run the query.
    pub fn set_filter(&mut self, spec: FilterSpec) {
        let now = Instant::now();
        self.session.filter = spec;
        self.reparse();
        self.generation += 1;
        self.selected = 0;
        self.preview_scroll = 0;
        self.text.fired_for = None;
        self.rank_files(now);
        if !self.query.is_empty() {
            self.fire_now(now);
        }
        self.fire_due(now);
    }

    /// `i` means "index this root" — the results say there is no index.
    pub fn offers_index(&self) -> bool {
        match self.mode {
            SearchMode::Rag => matches!(self.rag.shown, Some(RagOutcome::NoIndex(_))),
            SearchMode::Vector => matches!(self.vector.shown, Some(VectorOutcome::Empty)),
            SearchMode::Ask => self.ask.no_index,
            _ => false,
        }
    }

    /// Start indexing the root (no-op while a run is going).
    pub fn start_index(&mut self) {
        if self.indexing.is_none() {
            self.notice = None;
            self.indexing = Some(IndexJob::spawn(&self.deps.index_queue, self.root.clone()));
        }
    }

    fn poll_index(&mut self, now: Instant) -> bool {
        let Some(job) = self.indexing.as_mut() else {
            return false;
        };
        let mut changed = false;
        let Some(res) = job.poll(&mut changed) else {
            return changed;
        };
        let done_root = job.root.clone();
        self.indexing = None;
        match res {
            Ok(st) => {
                self.notice = Some(format!(
                    "indexed {} file(s), {} chunk(s) added",
                    st.files_indexed, st.chunks_added
                ));
                if done_root == self.root {
                    // Re-run: the cached "no index" answers are stale.
                    self.rag = RagState::default();
                    self.vector = VectorState::default();
                    self.rag_rows = false;
                    self.fire_now(now);
                    if self.ask.no_index
                        && let Some(q) = self.ask.last_asked.clone()
                    {
                        self.ask = AskState::default();
                        self.submit_question(&q);
                    }
                }
            }
            Err(e) => {
                let first = e.lines().next().unwrap_or(&e).to_string();
                self.notice = Some(format!("index failed: {first}"));
            }
        }
        true
    }

    /// The backend label for the footer.
    pub fn backend(&self) -> String {
        match self.mode {
            SearchMode::Files => "nucleo".into(),
            SearchMode::Text => match self.text.used_rg {
                Some(true) => "rg".into(),
                Some(false) => "in-proc".into(),
                None => "grep".into(),
            },
            SearchMode::Rag => "index".into(),
            SearchMode::Vector => "vectors".into(),
            SearchMode::Ask => self
                .ask
                .agent
                .clone()
                .or_else(|| self.ask_agent.clone())
                .unwrap_or_else(|| "no agent".into()),
        }
    }

    /// Rows in the results list for the current mode.
    pub fn result_count(&self) -> usize {
        match self.mode {
            SearchMode::Files => self.files.ranked.len(),
            SearchMode::Text => self.text.hits.len(),
            SearchMode::Rag => self.rag_packed().map_or(0, |p| p.sections.len()),
            SearchMode::Vector => self.vector_rows().len(),
            SearchMode::Ask => self.ask.sources.len(),
        }
    }

    /// The neighbourhood's code hits on screen (empty for degraded
    /// states): what the chunk sections were packed from.
    #[cfg(test)]
    pub fn rag_hits(&self) -> &[kludge_agents::index::Hit] {
        match &self.rag.shown {
            Some(RagOutcome::Found(n)) => &n.hits,
            _ => &[],
        }
    }

    /// The line RAG shows instead of rows, or `None` when there are rows
    /// to draw. Says *why* it is empty: indexing, no embedder
    /// (`embeddings unavailable: ...`), the model loading, no index for
    /// the root (`i` indexes it), nothing passing the filters, or nothing
    /// fitting the budget.
    pub fn rag_message(&self) -> Option<String> {
        if let Some(job) = &self.indexing {
            return Some(format!("{}...", job.status()));
        }
        let short = self.parsed.text.trim().chars().count() < rag::MIN_CHARS;
        // Rows on screen win over what the embedder says now.
        if !short && matches!(self.rag.shown, Some(RagOutcome::Found(_))) && self.result_count() > 0
        {
            return None;
        }
        if let Some(why) = rag::unavailable(&self.deps.index) {
            return Some(why);
        }
        if short {
            return Some("type 3+ characters for what the chat would send".into());
        }
        let loading = self.deps.embed.is_loading();
        if self.rag.rx.is_some() && loading {
            return Some(kludge_agents::embeddings::LOADING_STATUS.into());
        }
        match &self.rag.shown {
            Some(RagOutcome::NoIndex(msg) | RagOutcome::Error(msg)) => Some(msg.clone()),
            Some(RagOutcome::Found(n)) if n.hits.is_empty() && n.notes.is_empty() => {
                Some(if self.effective.is_empty() {
                    format!("no matches under {}", self.root.display())
                } else {
                    format!("no matches under {} for this filter", self.root.display())
                })
            }
            Some(RagOutcome::Found(_)) if self.result_count() == 0 => Some(format!(
                "nothing fits in {} tokens (= raises the budget)",
                self.rag_budget
            )),
            Some(RagOutcome::Found(_)) => None,
            None if loading => Some(kludge_agents::embeddings::LOADING_STATUS.into()),
            None => Some("embedding...".into()),
        }
    }

    /// What Enter would open.
    pub fn selection(&self) -> Option<OpenTarget> {
        let i = self.selected;
        match self.mode {
            SearchMode::Files => {
                let r = self.files.ranked.get(i)?;
                Some(OpenTarget {
                    path: self.root.join(self.files.visible().get(r.idx)?),
                    line: None,
                    col: None,
                })
            }
            SearchMode::Text => {
                let h = self.text.hits.get(i)?;
                Some(OpenTarget {
                    path: h.path.clone(),
                    line: Some(h.line),
                    col: Some(h.col),
                })
            }
            SearchMode::Rag | SearchMode::Ask => rag::target(self.selected_section()?),
            SearchMode::Vector => vector::target(self.selected_vector_row()?),
        }
    }

    /// `Enter` on a RAG section / an Ask source: a chunk or the
    /// definitions at the line, a hub's manifest (else its first entry
    /// point); a note leaves [`NOTES_IN_NOTES`] in the footer.
    fn open_section(&mut self) -> SearchKeyOutcome {
        let Some(s) = self.selected_section() else {
            return SearchKeyOutcome::Consumed;
        };
        let target = match s.kind {
            SectionKind::Decision | SectionKind::Note => {
                self.hint = Some(NOTES_IN_NOTES.into());
                return SearchKeyOutcome::Consumed;
            }
            SectionKind::HubLayout => rag::hub_manifest(s).or_else(|| rag::target(s)),
            SectionKind::Signature | SectionKind::Chunk => rag::target(s),
        };
        target.map_or(SearchKeyOutcome::Consumed, SearchKeyOutcome::Open)
    }

    /// A key while RAG's rows have the keys. `None`: not a rows key, the
    /// modal's usual handling goes on.
    fn rag_rows_key(&mut self, key: &KeyEvent) -> Option<SearchKeyOutcome> {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        match key.code {
            KeyCode::Esc => self.rag_rows = false,
            KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Char('=') => self.step_budget(true),
            KeyCode::Char('-') => self.step_budget(false),
            KeyCode::Char('w') => match self.selected_section().and_then(rag::why_command) {
                Some(cmd) => return Some(SearchKeyOutcome::RunChat(cmd)),
                None => self.hint = Some("w: on a chunk or the definitions".into()),
            },
            KeyCode::Char('d') => match rag::design_command(self.query_text()) {
                Some(cmd) => return Some(SearchKeyOutcome::RunChat(cmd)),
                None => self.hint = Some("d: type a question first".into()),
            },
            // Back to the query, then the usual Backspace.
            KeyCode::Backspace => {
                self.rag_rows = false;
                return None;
            }
            KeyCode::Char('i') if self.offers_index() => return None,
            // The rows are not the query: other characters do nothing.
            KeyCode::Char(_) => {}
            _ => return None,
        }
        Some(SearchKeyOutcome::Consumed)
    }

    /// True while any worker has something in flight.
    pub fn in_flight(&self) -> bool {
        self.files.walk_rx.is_some()
            || self.text.rx.is_some()
            || self.rag.rx.is_some()
            || self.vector.rx.is_some()
            || self.ask.spinning()
            || self.indexing.is_some()
            || !self.preview_pending.is_empty()
    }

    /// Drain every worker channel, fire debounced searches that are due,
    /// and request the selection's preview. Returns whether anything
    /// changed or is still in flight, so the shell keeps drawing.
    pub fn poll(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = self.poll_walk(now);
        changed |= self.poll_text();
        changed |= self.poll_rag();
        changed |= self.poll_vector();
        changed |= self.ask.poll();
        changed |= self.poll_previews();
        changed |= self.poll_index(now);
        changed |= self.fire_due(now);
        self.ensure_preview();
        changed || self.in_flight()
    }

    fn poll_walk(&mut self, now: Instant) -> bool {
        let Some(rx) = self.files.walk_rx.as_ref() else {
            return false;
        };
        let mut got = false;
        let mut done = false;
        loop {
            match rx.try_recv() {
                Ok(WalkMsg::Batch(b)) => {
                    self.files.paths.extend(b);
                    got = true;
                }
                Ok(WalkMsg::Done { elapsed, capped }) => {
                    self.files.walk_elapsed = Some(elapsed);
                    self.files.capped = capped;
                    done = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.files.walk_rx = None;
        }
        if got || done {
            // Re-rank as the list grows, but not on every batch of a big
            // walk — each re-rank scores the whole list.
            let stale = self
                .files
                .last_rank_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250));
            if done || self.files.paths.len() < 20_000 || self.query.is_empty() || stale {
                self.rank_files(now);
            }
        }
        got || done
    }

    fn rank_files(&mut self, now: Instant) {
        let t = Instant::now();
        let sig = self.effective.signature();
        let key = self.run_key();
        let f = &mut self.files;
        if f.view_key != (sig.clone(), f.paths.len()) {
            f.view = (!self.filter.is_empty()).then(|| {
                f.paths
                    .iter()
                    .filter(|p| self.filter.matches(p))
                    .cloned()
                    .collect()
            });
            f.view_key = (sig, f.paths.len());
            // Same length, different list: the per-query cache is void.
            f.ranker.reset();
        }
        let visible = f.view.as_deref().unwrap_or(&f.paths);
        f.ranked = f.ranker.rank(visible, &self.parsed.text, files::TOP_N);
        f.ranked_query = key;
        f.ranked_len = f.paths.len();
        f.last_rank_at = Some(now);
        f.last_rank = t.elapsed();
        if self.mode == SearchMode::Files {
            self.clamp_selection();
        }
    }

    fn poll_text(&mut self) -> bool {
        let Some(rx) = self.text.rx.as_ref() else {
            return false;
        };
        let mut changed = false;
        let mut done = false;
        let cur = self.text.generation;
        loop {
            match rx.try_recv() {
                Ok((g, _)) if !is_current(g, cur) => {}
                Ok((_, GrepMsg::Backend(rg))) => self.text.used_rg = Some(rg),
                Ok((_, GrepMsg::Hit(h))) => {
                    if self.text.first_hit.is_none() {
                        self.text.first_hit = self.text.started.map(|s| s.elapsed());
                    }
                    self.text.hits.push(h);
                    changed = true;
                }
                Ok((_, GrepMsg::Done)) => {
                    done = true;
                    break;
                }
                Ok((_, GrepMsg::Error(e))) => {
                    self.text.error = Some(e);
                    done = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.text.rx = None;
            self.text.elapsed = self.text.started.map(|s| s.elapsed());
        }
        changed || done
    }

    fn poll_rag(&mut self) -> bool {
        let Some(rx) = self.rag.rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok((g, q, outcome)) => {
                self.rag.rx = None;
                self.rag.elapsed = self.rag.started.map(|s| s.elapsed());
                // Always worth caching; only shown if still the query.
                self.rag.cache.insert(q.clone(), outcome.clone());
                if is_current(g, self.generation) || q == self.run_key() {
                    self.show_rag(q, outcome);
                }
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rag.rx = None;
                true
            }
        }
    }

    fn poll_vector(&mut self) -> bool {
        let Some(rx) = self.vector.rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok((g, q, outcome)) => {
                self.vector.rx = None;
                self.vector.elapsed = self.vector.started.map(|s| s.elapsed());
                self.vector.cache.insert(q.clone(), outcome.clone());
                if is_current(g, self.generation) || q == self.run_key() {
                    self.show_vector(q, outcome);
                }
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.vector.rx = None;
                true
            }
        }
    }

    fn poll_previews(&mut self) -> bool {
        let mut changed = false;
        while let Ok((k, p)) = self.preview_rx.try_recv() {
            self.preview_pending.remove(&k);
            self.previews.insert(k, p);
            changed = true;
        }
        changed
    }

    /// Fire the debounced Text / RAG search for the current mode if
    /// it's due. Returns whether it started or swapped in a result.
    fn fire_due(&mut self, now: Instant) -> bool {
        match self.mode {
            SearchMode::Text => {
                let key = self.run_key();
                let q = self.parsed.text.clone();
                if q.trim().is_empty() || self.text.fired_for.as_deref() == Some(key.as_str()) {
                    return false;
                }
                let Some(last) = self.last_edit else {
                    return false;
                };
                if !rag::due(now, last, TEXT_DEBOUNCE) {
                    return false;
                }
                // Each new query drops the previous receiver (its worker
                // stops on the next send).
                self.text = TextState {
                    rx: Some(grep::spawn_filtered(
                        q,
                        self.root.clone(),
                        self.generation,
                        self.force_inproc,
                        grep::TextFilters {
                            spec: self.effective.clone(),
                            exclude: self.exclude_patterns(),
                        },
                    )),
                    generation: self.generation,
                    fired_for: Some(key),
                    used_rg: self.text.used_rg,
                    started: Some(now),
                    ..TextState::default()
                };
                self.selected = 0;
                true
            }
            SearchMode::Rag => {
                let key = self.run_key();
                let q = self.parsed.text.clone();
                if !rag::should_fire(&q, self.last_edit, now, self.rag.fired_for.as_deref(), &key) {
                    return false;
                }
                self.rag.fired_for = Some(key.clone());
                if let Some(hit) = self.rag.cache.get(&key).cloned() {
                    self.selected = 0;
                    self.show_rag(key, hit);
                    return true;
                }
                self.rag.rx = Some(rag::spawn_query(
                    self.deps.index.clone(),
                    self.root.clone(),
                    q,
                    key,
                    self.rag_filters(),
                    self.generation,
                ));
                self.rag.started = Some(now);
                self.rag.elapsed = None;
                true
            }
            SearchMode::Vector => {
                let key = self.run_key();
                let q = self.parsed.text.clone();
                if !rag::should_fire(
                    &q,
                    self.last_edit,
                    now,
                    self.vector.fired_for.as_deref(),
                    &key,
                ) {
                    return false;
                }
                self.vector.fired_for = Some(key.clone());
                if let Some(hit) = self.vector.cache.get(&key).cloned() {
                    self.selected = 0;
                    self.show_vector(key, hit);
                    return true;
                }
                // A lazy model starts loading now (never blocks); the
                // worker's embed waits for it.
                if !self.deps.embed.is_resident() {
                    self.deps.embed.begin_load();
                }
                self.vector.rx = Some(vector::spawn_query(
                    self.deps.index.clone(),
                    q,
                    key,
                    self.effective.clone(),
                    self.generation,
                ));
                self.vector.started = Some(now);
                self.vector.elapsed = None;
                true
            }
            SearchMode::Files | SearchMode::Ask => false,
        }
    }

    fn ensure_preview(&mut self) {
        if self.mode == SearchMode::Ask {
            return; // Ask previews the answer + the source's own snippet.
        }
        let Some(t) = self.selection() else { return };
        let key = preview_key(&t);
        if self.previews.contains_key(&key) || self.preview_pending.contains(&key) {
            return;
        }
        self.preview_pending.insert(key.clone());
        let tx = self.preview_tx.clone();
        spawn_named("kludge-search-preview", move || {
            let p = load_preview(&key.path, key.start);
            let _ = tx.send((key, p));
        });
    }

    /// The cached preview for the current selection, if loaded.
    pub fn current_preview(&self) -> Option<(&Preview, Option<u32>)> {
        let t = self.selection()?;
        self.previews.get(&preview_key(&t)).map(|p| (p, t.line))
    }

    fn clamp_selection(&mut self) {
        let n = self.result_count();
        if self.selected >= n {
            self.selected = n.saturating_sub(1);
        }
    }

    fn on_edit(&mut self, now: Instant) {
        self.replace = None;
        self.generation += 1;
        self.last_edit = Some(now);
        self.selected = 0;
        self.preview_scroll = 0;
        self.reparse();
        if self.mode == SearchMode::Files {
            self.rank_files(now);
        }
        if self.parsed.text.trim().is_empty() {
            // Nothing to grep: drop the old hits (and any search in flight).
            let used_rg = self.text.used_rg;
            self.text = TextState {
                used_rg,
                ..TextState::default()
            };
        }
    }

    fn set_mode(&mut self, mode: SearchMode, now: Instant) {
        self.replace = None;
        self.mode = mode;
        self.selected = 0;
        self.preview_scroll = 0;
        if self.last_edit.is_none() && !self.query.is_empty() {
            self.last_edit = Some(now);
        }
        if mode == SearchMode::Files
            && (self.files.ranked_query != self.run_key()
                || self.files.ranked_len != self.files.paths.len())
        {
            self.rank_files(now);
        }
        self.rag_rows = false;
        // The RAG cache answers a mode switch instantly.
        let key = self.run_key();
        if mode == SearchMode::Rag
            && let Some(o) = self.rag.cache.get(&key).cloned()
        {
            self.show_rag(key.clone(), o);
        }
        if mode == SearchMode::Vector
            && let Some(o) = self.vector.cache.get(&key).cloned()
        {
            self.show_vector(key, o);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let n = self.result_count();
        if n == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, n as isize - 1);
        if next as usize != self.selected {
            self.selected = next as usize;
            self.preview_scroll = 0;
        }
    }

    /// The whole key state machine. Pure apart from spawning workers, so
    /// it's tested without a terminal.
    pub fn handle_key(&mut self, key: KeyEvent) -> SearchKeyOutcome {
        let now = Instant::now();
        // F1 is help in every state of the modal (a form, the replace
        // line, RAG's rows): the `?` modal opens over this one on the
        // mode's section. `?` itself is query text here.
        if key.code == KeyCode::F(1) {
            return SearchKeyOutcome::Help(help_title(self.mode));
        }
        if self.overlay.is_some() {
            self.overlay_key(&key);
            return SearchKeyOutcome::Consumed;
        }
        if self.replace.is_some() {
            return self.replace_key(&key);
        }
        self.hint = None;
        if self.mode == SearchMode::Rag
            && self.rag_rows
            && let Some(out) = self.rag_rows_key(&key)
        {
            return out;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        // RAG: an arrow from the query hands the rows the keys (it lands
        // on the selection; the next one moves).
        if self.mode == SearchMode::Rag
            && !self.rag_rows
            && !shift
            && matches!(
                key.code,
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
            )
        {
            if self.result_count() > 0 {
                self.rag_rows = true;
            }
            return SearchKeyOutcome::Consumed;
        }
        match key.code {
            KeyCode::Esc => return SearchKeyOutcome::Close,
            KeyCode::F(6) => {
                self.overlay = Some(Overlay::Root(RootForm::new(
                    &self.root,
                    self.session.recent_roots.clone(),
                )));
            }
            KeyCode::F(7) => {
                self.overlay = Some(Overlay::Filter(filter_form(&self.session.filter)))
            }
            // The results say "no index for <root> (press i ...)": `i`
            // indexes it instead of being typed.
            KeyCode::Char('i')
                if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
                    && self.offers_index() =>
            {
                self.start_index();
            }
            KeyCode::Tab => self.set_mode(cycle_mode(self.mode, false), now),
            KeyCode::BackTab => self.set_mode(cycle_mode(self.mode, true), now),
            KeyCode::Up if shift => self.preview_scroll = self.preview_scroll.saturating_sub(3),
            KeyCode::Down if shift => self.preview_scroll = self.preview_scroll.saturating_add(3),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::Enter => {
                if self.mode == SearchMode::Ask
                    && should_submit(&self.query, self.ask.last_asked.as_deref())
                {
                    self.submit_ask();
                    return SearchKeyOutcome::Consumed;
                }
                if matches!(self.mode, SearchMode::Rag | SearchMode::Ask) {
                    return self.open_section();
                }
                if let Some(VecRow {
                    kind: VecKind::Note { id, .. },
                    ..
                }) = self.selected_vector_row()
                {
                    return SearchKeyOutcome::OpenNote(id.clone());
                }
                return match self.selection() {
                    Some(t) => SearchKeyOutcome::Open(t),
                    None => SearchKeyOutcome::Consumed,
                };
            }
            // F2 on a finished Ask (or RAG's pack) hands it to chat.
            // Anywhere else it is swallowed, so the user's own F2 mapping
            // doesn't fire under the modal.
            KeyCode::F(2) => {
                if self.mode == SearchMode::Ask
                    && let Some(c) = ask::chat_context(&self.ask)
                {
                    return SearchKeyOutcome::SendToChat(c);
                }
                if self.mode == SearchMode::Rag
                    && let Some(c) = self.rag_packed().and_then(rag::chat_context)
                {
                    return SearchKeyOutcome::SendToChat(c);
                }
                // Text mode: replace across the hits.
                if self.mode == SearchMode::Text {
                    self.open_replace();
                }
            }
            KeyCode::Backspace => {
                if self.query.pop().is_some() {
                    self.on_edit(now);
                }
            }
            // No Ctrl / Alt bindings (zellij / AeroSpace): a modified
            // character is swallowed rather than typed or passed on.
            KeyCode::Char(_)
                if key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {}
            KeyCode::Char(c) => {
                self.query.push(c);
                self.on_edit(now);
            }
            _ => {}
        }
        SearchKeyOutcome::Consumed
    }

    /// `F2` in Text mode: open the replace line over the current hits.
    pub fn open_replace(&mut self) {
        if self.text.hits.is_empty() || self.text.rx.is_some() {
            self.notice = Some("replace: wait for the search to finish with hits".into());
            return;
        }
        let pattern = grep::text_pattern(self.query_text());
        let re = kludge_buffer::edits::search_regex(&pattern.pattern, pattern.literal).ok();
        self.replace = Some(ReplaceState {
            text: String::new(),
            reviewing: false,
            excluded: HashSet::new(),
            re,
            pattern,
        });
    }

    /// The replace the preview would apply: included hits, grouped by
    /// file, as 0-based rows.
    pub fn replace_spec(&self) -> Option<kludge_tab_api::ReplaceSpec> {
        let r = self.replace.as_ref()?;
        let mut files: Vec<kludge_tab_api::ReplaceFile> = Vec::new();
        for (i, h) in self.text.hits.iter().enumerate() {
            if r.excluded.contains(&i) {
                continue;
            }
            let row = (h.line as usize).saturating_sub(1);
            match files.iter_mut().find(|f| f.path == h.path) {
                Some(f) => {
                    if !f.rows.contains(&row) {
                        f.rows.push(row);
                    }
                }
                None => files.push(kludge_tab_api::ReplaceFile {
                    path: h.path.clone(),
                    rows: vec![row],
                }),
            }
        }
        Some(kludge_tab_api::ReplaceSpec {
            pattern: r.pattern.pattern.clone(),
            literal: r.pattern.literal,
            replacement: r.text.clone(),
            files,
        })
    }

    fn replace_key(&mut self, key: &KeyEvent) -> SearchKeyOutcome {
        let reviewing = self.replace.as_ref().is_some_and(|r| r.reviewing);
        match key.code {
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::Esc if reviewing => {
                if let Some(r) = self.replace.as_mut() {
                    r.reviewing = false;
                }
            }
            KeyCode::Esc => self.replace = None,
            KeyCode::Enter if reviewing => {
                if let Some(spec) = self.replace_spec() {
                    if spec.files.is_empty() {
                        self.notice = Some("replace: every hit is excluded".into());
                        return SearchKeyOutcome::Consumed;
                    }
                    return SearchKeyOutcome::Replace(spec);
                }
            }
            KeyCode::Enter => {
                if let Some(r) = self.replace.as_mut() {
                    r.reviewing = true;
                }
            }
            KeyCode::Char('t') if reviewing => {
                let i = self.selected;
                if let Some(r) = self.replace.as_mut()
                    && i < self.text.hits.len()
                    && !r.excluded.remove(&i)
                {
                    r.excluded.insert(i);
                }
            }
            KeyCode::Backspace if !reviewing => {
                if let Some(r) = self.replace.as_mut() {
                    r.text.pop();
                }
            }
            KeyCode::Char(_)
                if key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {}
            KeyCode::Char(c) if !reviewing => {
                if let Some(r) = self.replace.as_mut() {
                    r.text.push(c);
                }
            }
            _ => {}
        }
        SearchKeyOutcome::Consumed
    }

    /// A terminal paste: its first line extends the query (or the open
    /// root / filter form's field).
    pub fn paste(&mut self, text: &str) {
        if let Some(r) = self.replace.as_mut()
            && !r.reviewing
        {
            r.text.push_str(&kludge_tab_api::paste_line(text));
            return;
        }
        match self.overlay.as_mut() {
            Some(Overlay::Root(f)) => f.paste(text),
            Some(Overlay::Filter(f)) => f.paste(text),
            None => {
                let line = kludge_tab_api::paste_line(text);
                if !line.is_empty() {
                    self.query.push_str(&line);
                    self.on_edit(Instant::now());
                }
            }
        }
    }

    /// True when `F2` would send the Ask to chat — drives the footer hint.
    pub fn can_send_to_chat(&self) -> bool {
        match self.mode {
            SearchMode::Ask => ask::can_send_to_chat(&self.ask),
            SearchMode::Rag => self.rag_packed().is_some_and(|p| !p.sections.is_empty()),
            _ => false,
        }
    }

    fn submit_ask(&mut self) {
        let q = self.query.trim().to_string();
        self.submit_question(&q);
    }

    /// Ask `q` (the full query, tokens included).
    fn submit_question(&mut self, q: &str) {
        let parsed = parse_query(q);
        let filters = RagFilters {
            spec: self.session.filter.overlay(&parsed.tokens),
            exclude: self.exclude_patterns(),
        };
        let job = ask::spawn_ask(
            self.deps.clone(),
            self.root.clone(),
            parsed.text,
            filters,
            self.rag_budget,
        );
        self.ask.begin(q, job);
        self.selected = 0;
        self.preview_scroll = 0;
    }

    /// A key while a form is open over the modal.
    fn overlay_key(&mut self, key: &KeyEvent) {
        match self.overlay.as_mut() {
            Some(Overlay::Root(f)) => {
                let home = root::home_dir();
                match f.handle_key(key, &self.root, home.as_deref()) {
                    RootOutcome::Continue => {
                        if let Some(e) = &f.error {
                            f.form.title = format!("search root | {e}");
                        }
                    }
                    RootOutcome::Cancel => self.overlay = None,
                    RootOutcome::Set(p) => {
                        self.overlay = None;
                        self.set_root(p);
                    }
                }
            }
            Some(Overlay::Filter(f)) => match f.handle_key(key) {
                FormOutcome::Continue => {}
                FormOutcome::Cancel => self.overlay = None,
                FormOutcome::Submit => {
                    let spec =
                        FilterSpec::from_form(f.value(0), f.value(1), f.value(2), f.value(3));
                    self.overlay = None;
                    self.set_filter(spec);
                }
            },
            None => {}
        }
    }
}

/// The `F7` form, prefilled from the session's filter.
fn filter_form(spec: &FilterSpec) -> Form {
    let [t, i, x, p] = spec.form_values();
    Form::new("search filters (space-separated)", "apply")
        .field("types", &t)
        .field("include globs", &i)
        .field("exclude globs", &x)
        .field("in path", &p)
}

/// Which window of a file previews `t`: the head for a file, a window
/// around the line for a hit. Starts are quantized so neighbouring hits
/// in one file share a cached window.
pub fn preview_key(t: &OpenTarget) -> PreviewKey {
    let start = match t.line {
        Some(l) => {
            let l0 = (l as usize).saturating_sub(1);
            ((l0 / 100) * 100).saturating_sub(100)
        }
        None => 0,
    };
    PreviewKey {
        path: t.path.clone(),
        start,
    }
}

/// Read and highlight one preview window. Runs on a worker thread.
fn load_preview(path: &Path, start: usize) -> Preview {
    let note = |n: String| Preview {
        start,
        lines: Vec::new(),
        note: Some(n),
    };
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return note(format!("unreadable: {e}")),
    };
    if meta.len() > PREVIEW_MAX_BYTES {
        return note(format!("{} bytes | too large to preview", meta.len()));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return note(format!("unreadable: {e}")),
    };
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return note(format!("binary file | {} bytes", bytes.len()));
    }
    let text = String::from_utf8_lossy(&bytes);
    let first = text.lines().next().unwrap_or("");
    let syntax = kludge_buffer::syntax::syntax_for(path, first);
    // Highlighting is stateful, so start from the top when that's cheap;
    // deep windows start mid-file and accept a possibly-wrong first line.
    let end = start + PREVIEW_WINDOW;
    let (from, body): (usize, String) = if start <= 4_000 {
        (0, text.lines().take(end).collect::<Vec<_>>().join("\n"))
    } else {
        (
            start,
            text.lines()
                .skip(start)
                .take(PREVIEW_WINDOW)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    let lines = kludge_buffer::syntax::highlight_text(&body, syntax);
    Preview {
        start,
        lines: lines.into_iter().skip(start - from).collect(),
        note: None,
    }
}

/// Start a named search worker. Every search backend runs on its own
/// short-lived std thread; the name is what makes a thread dump of the
/// server readable.
pub(crate) fn spawn_named<F>(name: &str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("kludge: could not start {name}: {e}");
    }
}

/// A fresh, empty temp directory for a test.
#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "kludge-search-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::test_services;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn modal(root: PathBuf, mode: SearchMode) -> SearchModal {
        let s = test_services();
        SearchModal::new(
            crate::app::search_deps(&s, kludge_tab_api::SessionCtx::from_process_env()),
            root,
            mode,
            None,
        )
    }

    fn bench_root() -> PathBuf {
        std::env::var("KLUDGE_BENCH_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
    }

    fn pct(sorted: &[Duration], p: f64) -> Duration {
        let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
        sorted[i.min(sorted.len() - 1)]
    }

    /// The modal drawn at 120x40, as text rows.
    fn drawn(m: &SearchModal) -> Vec<String> {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        term.draw(|f| render::render(m, f)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    /// Files and Text over an empty query draw one line of what to type
    /// (tokens, F6, F7), cut to the pane; a typed query - a filter token
    /// included - takes it away; the other modes never draw it.
    #[test]
    fn the_empty_query_line_shows_only_over_an_empty_query() {
        let dir = test_dir("empty-hint");
        std::fs::write(dir.join("a.rs"), "fn a() {}\n").unwrap();
        for mode in [SearchMode::Files, SearchMode::Text] {
            let mut m = modal(dir.clone(), mode);
            assert_eq!(render::empty_query_hint(&m), Some(EMPTY_QUERY_HINT));
            // Files: wait out the walk (a hang-catcher deadline only), so
            // the list is on screen under the block.
            let deadline = Instant::now() + Duration::from_secs(60);
            while m.files.walk_rx.is_some() && Instant::now() < deadline {
                m.poll();
                std::thread::sleep(Duration::from_millis(2));
            }
            let rows = drawn(&m);
            let top = rows
                .iter()
                .position(|r| r.contains(" type to search  (F1 help)"))
                .unwrap_or_else(|| panic!("{mode:?}: {rows:#?}"));
            // Three lines, one under the other, each whole in the
            // results pane (45% of the panel).
            assert!(rows[top + 1].contains(" narrow: in:src/  t:py  g:*.rs  !g:*_test.py"));
            assert!(rows[top + 2].contains(" F6 another folder  F7 filter form"));
            if mode == SearchMode::Files {
                // The walk's list starts below the block.
                assert!(rows[top + 3].contains("a.rs"), "{rows:#?}");
            }
            for q in ["x", "t:rs"] {
                m.query = q.into();
                assert_eq!(render::empty_query_hint(&m), None, "{mode:?} {q}");
                assert!(
                    !drawn(&m).iter().any(|r| r.contains("type to search")),
                    "{mode:?} {q}"
                );
            }
            m.query = "  ".into();
            assert!(
                render::empty_query_hint(&m).is_some(),
                "spaces are not a query"
            );
        }
        for mode in [SearchMode::Vector, SearchMode::Rag, SearchMode::Ask] {
            let m = modal(dir.clone(), mode);
            assert_eq!(render::empty_query_hint(&m), None, "{mode:?}");
            assert!(!drawn(&m).iter().any(|r| r.contains("type to search  (F1")));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each mode's footer ends with its keys from its table.
    #[test]
    fn every_mode_footer_shows_its_keys() {
        let dir = test_dir("footer-keys");
        for (mode, want) in [
            (
                SearchMode::Files,
                "F6 folder | F7 filter | F1 help | Tab mode",
            ),
            (
                SearchMode::Text,
                "F6 folder | F7 filter | F1 help | F2 replace",
            ),
            (
                SearchMode::Ask,
                "Enter ask | F6 folder | F1 help | Tab mode",
            ),
            (SearchMode::Vector, "Tab mode | Up / Down select | F1 help"),
            (SearchMode::Rag, "Down / Up rows | F2 to chat | F1 help"),
        ] {
            let m = modal(dir.clone(), mode);
            let rows = drawn(&m);
            // The footer is the panel's last inner row.
            let footer = rows.iter().rev().find(|r| r.contains(" | ")).unwrap();
            assert!(footer.contains(want), "{mode:?}: {footer:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `F1` asks for help on the mode's section in every state, a form
    /// open included; nothing is typed.
    #[test]
    fn f1_asks_for_the_modes_help_section() {
        let dir = test_dir("f1");
        let mut m = modal(dir.clone(), SearchMode::Text);
        assert_eq!(
            m.handle_key(key(KeyCode::F(1))),
            SearchKeyOutcome::Help("Workspace search - Text")
        );
        m.handle_key(key(KeyCode::F(6)));
        assert!(m.overlay.is_some());
        assert_eq!(
            m.handle_key(key(KeyCode::F(1))),
            SearchKeyOutcome::Help("Workspace search - Text")
        );
        assert!(m.overlay.is_some(), "the form stays");
        assert!(m.query.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Not a gate: Files per-keystroke latency (query change → ranked
    /// list, through `handle_key`) and the walk time, on
    /// `KLUDGE_BENCH_ROOT` (default: this repo). Run with `--release`.
    #[test]
    #[ignore]
    fn measure_files_keystroke_latency() {
        let root = bench_root();
        let mut m = modal(root.clone(), SearchMode::Files);
        let t0 = Instant::now();
        while m.files.walk_rx.is_some() {
            m.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        let wall = t0.elapsed();
        let queries = [
            "app",
            "main.rs",
            "kcapp",
            "readme",
            "config",
            "index",
            "cargo.toml",
            "srclibmod",
            "test_util",
            "package.json",
            "handler",
            "src/components",
            "utils.py",
            "Dockerfile",
        ];
        let mut typing = Vec::new();
        let mut erasing = Vec::new();
        for q in queries {
            for c in q.chars() {
                let t = Instant::now();
                m.handle_key(key(KeyCode::Char(c)));
                typing.push(t.elapsed());
            }
            for _ in q.chars() {
                let t = Instant::now();
                m.handle_key(key(KeyCode::Backspace));
                erasing.push(t.elapsed());
            }
        }
        let mut all: Vec<Duration> = typing.iter().chain(&erasing).copied().collect();
        for v in [&mut typing, &mut erasing, &mut all] {
            v.sort();
        }
        eprintln!(
            "files root={} paths={} capped={} walk={:?} (wall {:?})",
            root.display(),
            m.files.paths.len(),
            m.files.capped,
            m.files.walk_elapsed.unwrap_or_default(),
            wall,
        );
        for (name, v) in [("typing", &typing), ("backspace", &erasing), ("all", &all)] {
            eprintln!(
                "files   {name}: n={} p50={:?} p95={:?} max={:?}",
                v.len(),
                pct(v, 0.50),
                pct(v, 0.95),
                v.last().unwrap()
            );
        }
    }

    /// Not a gate: Text first-result latency for `KLUDGE_BENCH_WORD`
    /// (default `fn`) with `rg` and with the in-process fallback.
    #[test]
    #[ignore]
    fn measure_text_first_result() {
        let root = bench_root();
        let word = std::env::var("KLUDGE_BENCH_WORD").unwrap_or_else(|_| "fn".into());
        for inproc in [false, true] {
            let mut firsts = Vec::new();
            let mut totals = Vec::new();
            let mut hits = 0;
            let mut rg = false;
            for run in 0..5 {
                let t = Instant::now();
                let rx = grep::spawn_search(word.clone(), root.clone(), run, inproc);
                let mut first = None;
                hits = 0;
                while let Ok((_, msg)) = rx.recv_timeout(Duration::from_secs(120)) {
                    match msg {
                        GrepMsg::Backend(b) => rg = b,
                        GrepMsg::Hit(_) => {
                            hits += 1;
                            first.get_or_insert(t.elapsed());
                        }
                        GrepMsg::Done | GrepMsg::Error(_) => break,
                    }
                }
                firsts.push(first.unwrap_or_default());
                totals.push(t.elapsed());
            }
            firsts.sort();
            totals.sort();
            eprintln!(
                "text root={} word={word:?} backend={} hits={hits} first_result median={:?} (min {:?} max {:?}) to_done median={:?}",
                root.display(),
                if rg { "rg" } else { "in-proc" },
                pct(&firsts, 0.5),
                firsts[0],
                firsts.last().unwrap(),
                pct(&totals, 0.5),
            );
        }
    }

    /// Not a gate: RAG query → neighbourhood (and one pack) with whatever embedder the
    /// `config` document in the store at `KLUDGE_DB_PATH` configures,
    /// over that store's index, averaged over 5 queries after one warm-up.
    #[test]
    #[ignore]
    fn measure_rag_query_time() {
        let root = bench_root();
        let rt = crate::runtime::Runtime::spawn();
        let db_path = std::env::var("KLUDGE_DB_PATH").expect("KLUDGE_DB_PATH");
        let db = std::sync::Arc::new(kludge_storage::SqliteStore::open(db_path).unwrap());
        let cfg = crate::config_hub::load_snapshot(
            &kludge_storage::ConfigStore::new(db.clone()),
            &crate::config_hub::Overrides::from_env(),
        )
        .config;
        let embed = std::sync::Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            cfg.router.embeddings.clone(),
        ));
        let index = std::sync::Arc::new(kludge_agents::index::Index::new(
            db.clone(),
            db,
            kludge_agents::embeddings::KgEmbedder::shared(embed, rt.handle().clone()),
            cfg.coder.index.clone(),
        ));
        eprintln!(
            "rag backend={:?} chunks={}",
            cfg.router.embeddings.backend,
            index.chunk_count()
        );
        if index.chunk_count() == 0 {
            let t = Instant::now();
            let stats = index.index_repo(&root).expect("index_repo");
            eprintln!(
                "indexed {} files / {} chunks in {:?}",
                stats.files_indexed,
                stats.chunks_added,
                t.elapsed()
            );
        }
        let _ = rag::run_query(
            &index,
            &root,
            "warm up the embedder",
            &RagFilters::default(),
            rag::TOP_K,
        );
        let qs = [
            "where is the leader key resolved",
            "open a file in the editor at a line",
            "render the which-key sheet",
            "spawn an agent session",
            "parse ripgrep output",
        ];
        let mut total = Duration::ZERO;
        let mut packs = Duration::ZERO;
        for q in qs {
            let t = Instant::now();
            let rx = rag::spawn_query(
                index.clone(),
                root.clone(),
                q.into(),
                q.into(),
                RagFilters::default(),
                1,
            );
            let (_, _, out) = rx.recv().unwrap();
            let dt = t.elapsed();
            total += dt;
            let n = match &out {
                RagOutcome::Found(n) => {
                    // The UI-side cost per `=` / `-`: one pack.
                    let t = Instant::now();
                    let p = n.pack(cfg.search_rag_budget());
                    let pt = t.elapsed();
                    packs += pt;
                    format!(
                        "{} hits, {} sections, pack {pt:?}, top {:?}",
                        n.hits.len(),
                        p.sections.len(),
                        n.hits.first().map(|h| &h.path)
                    )
                }
                RagOutcome::NoIndex(m) | RagOutcome::Error(m) => m.clone(),
            };
            eprintln!("  {q:?}: {dt:?} | {n}");
        }
        eprintln!(
            "rag mean={:?} pack mean={:?}",
            total / qs.len() as u32,
            packs / qs.len() as u32
        );
    }

    #[test]
    fn modes_cycle_both_ways() {
        use SearchMode::*;
        assert_eq!(cycle_mode(Files, false), Text);
        assert_eq!(cycle_mode(Text, false), Vector);
        assert_eq!(cycle_mode(Vector, false), Rag);
        assert_eq!(cycle_mode(Ask, false), Files);
        assert_eq!(cycle_mode(Files, true), Ask);
        assert_eq!(cycle_mode(Rag, true), Vector);
        assert_eq!(cycle_mode(Vector, true), Text);
    }

    /// Plan test 4: after the query changes, results tagged with the
    /// older generation are dropped.
    #[test]
    fn stale_generation_results_are_dropped() {
        assert!(is_current(3, 3));
        assert!(!is_current(2, 3));

        let dir = test_dir("gen");
        let mut m = modal(dir.clone(), SearchMode::Text);
        for c in "ab".chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
        let old = m.generation;
        m.handle_key(key(KeyCode::Char('c')));
        assert!(m.generation > old);
        // Stand in for the worker: one stale hit, one current.
        let (tx, rx) = mpsc::channel();
        m.text = TextState {
            rx: Some(rx),
            generation: m.generation,
            fired_for: Some(m.query.clone()),
            ..TextState::default()
        };
        let hit = |p: &str| GrepHit {
            path: p.into(),
            line: 1,
            col: 1,
            preview: String::new(),
        };
        tx.send((old, GrepMsg::Hit(hit("stale")))).unwrap();
        tx.send((m.generation, GrepMsg::Hit(hit("fresh")))).unwrap();
        tx.send((old, GrepMsg::Done)).unwrap();
        m.poll();
        assert_eq!(m.text.hits.len(), 1);
        assert_eq!(m.text.hits[0].path, PathBuf::from("fresh"));
        // The stale Done didn't end the current search either.
        assert!(m.text.rx.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tab_cycles_the_mode_and_keeps_the_query() {
        let dir = test_dir("tab");
        let mut m = modal(dir.clone(), SearchMode::Files);
        for c in "abc".chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(m.handle_key(key(KeyCode::Tab)), SearchKeyOutcome::Consumed);
        assert_eq!(m.mode, SearchMode::Text);
        assert_eq!(m.query, "abc");
        m.handle_key(key(KeyCode::BackTab));
        assert_eq!(m.mode, SearchMode::Files);
        assert_eq!(m.handle_key(key(KeyCode::Esc)), SearchKeyOutcome::Close);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_mode_opens_the_ranked_path() {
        let dir = test_dir("open");
        std::fs::write(dir.join("hello.txt"), "hi\n").unwrap();
        let mut m = modal(dir.clone(), SearchMode::Files);
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.files.walk_rx.is_some() && Instant::now() < deadline {
            m.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        for c in "hel".chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
        match m.handle_key(key(KeyCode::Enter)) {
            SearchKeyOutcome::Open(t) => {
                assert_eq!(t.path, dir.join("hello.txt"));
                assert_eq!(t.line, None);
            }
            other => panic!("expected Open, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_mode_replace_previews_excludes_and_builds_the_spec() {
        let dir = test_dir("replace");
        std::fs::write(dir.join("a.txt"), "foo(1)\nx\nfoo(2)\n").unwrap();
        std::fs::write(dir.join("b.txt"), "foo(3)\n").unwrap();
        let s = test_services();
        let mut m = SearchModal::new(
            crate::app::search_deps(&s, kludge_tab_api::SessionCtx::from_process_env()),
            dir.clone(),
            SearchMode::Text,
            Some("foo(".into()),
        );
        m.force_inproc = true;
        let deadline = Instant::now() + Duration::from_secs(5);
        while (m.text.rx.is_some() || m.text.hits.len() < 3) && Instant::now() < deadline {
            m.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(m.text.hits.len(), 3);
        m.text
            .hits
            .sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        assert_eq!(m.handle_key(key(KeyCode::F(2))), SearchKeyOutcome::Consumed);
        assert!(
            m.replace.is_some(),
            "F2 opens the replace line in Text mode"
        );
        for c in "bar(".chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
        let r = m.replace.as_ref().unwrap();
        assert_eq!(
            r.preview("foo(1)").as_deref(),
            Some("bar(1)"),
            "literal query, old -> new"
        );
        // Typing: Space is text. Enter switches to reviewing.
        m.handle_key(key(KeyCode::Enter));
        assert!(m.replace.as_ref().unwrap().reviewing);
        m.handle_key(key(KeyCode::Down));
        m.handle_key(key(KeyCode::Char('t')));
        assert!(
            m.replace.as_ref().unwrap().excluded.contains(&1),
            "t excludes the hit"
        );
        let SearchKeyOutcome::Replace(spec) = m.handle_key(key(KeyCode::Enter)) else {
            panic!("Enter applies");
        };
        assert_eq!(spec.pattern, "foo(");
        assert!(spec.literal);
        assert_eq!(spec.replacement, "bar(");
        let rows: Vec<(String, Vec<usize>)> = spec
            .files
            .iter()
            .map(|f| {
                (
                    f.path.file_name().unwrap().to_string_lossy().into_owned(),
                    f.rows.clone(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("a.txt".to_string(), vec![0]),
                ("b.txt".to_string(), vec![0])
            ]
        );
        // Esc backs out of reviewing, then closes the replace line.
        let mut m2 = m;
        m2.handle_key(key(KeyCode::Esc));
        assert!(!m2.replace.as_ref().unwrap().reviewing);
        m2.handle_key(key(KeyCode::Esc));
        assert!(m2.replace.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_prefilled_text_query_fires_without_waiting_and_finds_hits() {
        let dir = test_dir("prefill");
        std::fs::write(dir.join("a.txt"), "one\nneedle here\n").unwrap();
        let s = test_services();
        let mut m = SearchModal::new(
            crate::app::search_deps(&s, kludge_tab_api::SessionCtx::from_process_env()),
            dir.clone(),
            SearchMode::Text,
            Some("needle".into()),
        );
        assert!(m.text.rx.is_some(), "fired at open");
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.text.rx.is_some() && Instant::now() < deadline {
            m.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(m.text.hits.len(), 1);
        assert_eq!(
            m.selection(),
            Some(OpenTarget {
                path: dir.join("a.txt"),
                line: Some(2),
                col: Some(1)
            })
        );
        // Idle once everything is in: poll reports nothing to draw.
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.in_flight() && Instant::now() < deadline {
            m.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!m.poll(), "an idle modal must not ask for redraws");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A RAG modal over `dir` showing [`rag::sample_neighbourhood`] for
    /// the query `retry client`.
    fn rag_modal(dir: &Path) -> SearchModal {
        let mut m = modal(dir.to_path_buf(), SearchMode::Rag);
        typed(&mut m, "retry client");
        let n = rag::sample_neighbourhood(dir);
        m.show_rag(m.run_key(), RagOutcome::Found(Box::new(n)));
        m
    }

    fn kinds(m: &SearchModal) -> Vec<SectionKind> {
        m.rag_packed()
            .unwrap()
            .sections
            .iter()
            .map(|s| s.kind)
            .collect()
    }

    #[test]
    fn rag_rows_are_the_packed_sections_and_the_budget_repacks() {
        let dir = test_dir("rag-rows");
        let mut m = rag_modal(&dir);
        assert_eq!(m.rag_budget, m.deps.config.search_rag_budget());
        assert_eq!(
            kinds(&m),
            [
                SectionKind::Decision,
                SectionKind::Chunk,
                SectionKind::Chunk
            ]
        );
        assert_eq!(m.result_count(), 3);
        assert_eq!(m.rag_message(), None);
        let rows = rag::rows(m.rag_packed().unwrap(), rag::BODY_LINES);
        assert_eq!(
            rows[0].text,
            "[decision] Decision: retries are capped at 3 (linked)"
        );
        assert!(rows[1].text.starts_with("  Retry a failed GET"));
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            rows.iter()
                .any(|r| r.text == format!("[chunk] {name}/src/client.py:40-51 method Client.get")),
            "{rows:?}"
        );
        // Typed while the query has the keys: `j`, `=`, `w` are text.
        typed(&mut m, " j=w");
        assert_eq!(m.query, "retry client j=w");
        set_query(&mut m, "retry client");
        m.show_rag(
            m.run_key(),
            RagOutcome::Found(Box::new(rag::sample_neighbourhood(&dir))),
        );
        // `Down` hands the rows the keys; `j` / `k` move by section.
        m.handle_key(key(KeyCode::Down));
        assert!(m.rag_rows);
        assert_eq!(m.selected, 0);
        m.handle_key(key(KeyCode::Char('j')));
        m.handle_key(key(KeyCode::Char('j')));
        m.handle_key(key(KeyCode::Char('j')));
        assert_eq!(m.selected, 2);
        m.handle_key(key(KeyCode::Char('k')));
        assert_eq!(m.selected, 1);
        assert_eq!(m.query, "retry client", "rows keys are not typed");

        // `-` / `=` re-pack at once and the footer follows.
        let full = m.rag_packed().unwrap().clone();
        let footer = |m: &SearchModal| rag::footer(m.rag_packed().unwrap(), m.rag_budget);
        m.rag_budget = 600;
        m.repack();
        let at_600 = footer(&m);
        m.handle_key(key(KeyCode::Char('-')));
        assert_eq!(m.rag_budget, rag::BUDGET_FLOOR);
        m.handle_key(key(KeyCode::Char('=')));
        assert_eq!(m.rag_budget, 1000);
        assert!(footer(&m).contains("of 1000"), "{}", footer(&m));
        assert_ne!(footer(&m), at_600);
        // A budget under the chunks: only the note fits, the rest is
        // left out and the footer says so.
        let note = full.sections[0].tokens;
        m.rag_budget = note;
        m.repack();
        assert_eq!(kinds(&m), [SectionKind::Decision]);
        assert!(
            footer(&m).ends_with(&format!("of {note}, 2 left out")),
            "{}",
            footer(&m)
        );
        assert_eq!(m.selected, 0, "the selection is clamped");
        // `Esc` gives the query the keys back; the next `Esc` closes.
        assert_eq!(m.handle_key(key(KeyCode::Esc)), SearchKeyOutcome::Consumed);
        assert!(!m.rag_rows);
        assert_eq!(m.handle_key(key(KeyCode::Esc)), SearchKeyOutcome::Close);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rag_enter_why_design_and_f2() {
        let dir = test_dir("rag-keys");
        let mut m = rag_modal(&dir);
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        // Enter on the note: stays, says where notes open.
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Consumed
        );
        assert_eq!(m.hint.as_deref(), Some(NOTES_IN_NOTES));
        m.handle_key(key(KeyCode::Down));
        // `w` on the note: nothing to ask why about.
        assert_eq!(
            m.handle_key(key(KeyCode::Char('w'))),
            SearchKeyOutcome::Consumed
        );
        assert!(m.hint.is_some());
        m.handle_key(key(KeyCode::Char('j')));
        assert_eq!(m.selected_section().unwrap().kind, SectionKind::Chunk);
        // Enter on the chunk: the file at the chunk's first line.
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Open(OpenTarget {
                path: dir.join("src/client.py"),
                line: Some(40),
                col: None,
            })
        );
        // `w`: the editor's `<leader> t w` string for that symbol.
        assert_eq!(
            m.handle_key(key(KeyCode::Char('w'))),
            SearchKeyOutcome::RunChat(format!("!why {name}:src/client.py#Client.get"))
        );
        // `d`: the question (filter tokens out) to `!design`.
        assert_eq!(
            m.handle_key(key(KeyCode::Char('d'))),
            SearchKeyOutcome::RunChat("!design retry client".into())
        );
        // F2: the pack as context, labelled with its summary.
        let p = m.rag_packed().unwrap().clone();
        assert!(m.can_send_to_chat());
        assert_eq!(
            m.handle_key(key(KeyCode::F(2))),
            SearchKeyOutcome::SendToChat(AskContext {
                label: format!("RAG ({})", p.summary()),
                body: p.text(),
            })
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ask_enter_submits_once_then_opens_a_source() {
        let dir = test_dir("ask");
        let mut m = modal(dir.clone(), SearchMode::Ask);
        // Empty query: nothing to ask, nothing to open.
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Consumed
        );
        assert!(m.ask.last_asked.is_none());
        for c in "why".chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Consumed
        );
        assert_eq!(m.ask.last_asked.as_deref(), Some("why"));
        // Same question again with a source selected opens it.
        m.ask.sources = vec![
            Section {
                kind: SectionKind::Chunk,
                header: "--- d/x.rs:7-9 ---".into(),
                body: String::new(),
                tokens: 5,
                anchor: Some(kludge_kg::Anchor {
                    repo_root: dir.display().to_string(),
                    path: "x.rs".into(),
                    line: 7,
                    symbol: String::new(),
                }),
            },
            Section {
                kind: SectionKind::Decision,
                header: "--- note: Decision: x (decision) ---".into(),
                body: "y".into(),
                tokens: 5,
                anchor: None,
            },
        ];
        match m.handle_key(key(KeyCode::Enter)) {
            SearchKeyOutcome::Open(t) => {
                assert_eq!(t.path, dir.join("x.rs"));
                assert_eq!(t.line, Some(7));
            }
            other => panic!("expected Open, got {other:?}"),
        }
        // A note source stays (it opens in Notes) and says so.
        m.selected = 1;
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Consumed
        );
        assert_eq!(m.hint.as_deref(), Some(NOTES_IN_NOTES));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_windows_are_quantized_around_the_hit() {
        let t = |line| OpenTarget {
            path: "f".into(),
            line,
            col: None,
        };
        assert_eq!(preview_key(&t(None)).start, 0);
        assert_eq!(preview_key(&t(Some(1))).start, 0);
        assert_eq!(preview_key(&t(Some(150))).start, 0);
        assert_eq!(preview_key(&t(Some(250))).start, 100);
        assert_eq!(preview_key(&t(Some(299))).start, 100);
        // The hit always sits 100..200 lines into its window.
        for l in [250u32, 1234, 99_999] {
            let s = preview_key(&t(Some(l))).start;
            let off = l as usize - 1 - s;
            assert!((100..200).contains(&off) || s == 0, "line {l} start {s}");
        }
    }

    #[test]
    fn a_preview_is_highlighted_from_the_right_line() {
        let dir = test_dir("preview");
        let body: String = (1..=600).map(|i| format!("let x{i} = {i};\n")).collect();
        std::fs::write(dir.join("a.rs"), &body).unwrap();
        let p = load_preview(&dir.join("a.rs"), 200);
        assert!(p.note.is_none());
        let first: String = p.lines[0].iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(first, "let x201 = 201;");
        std::fs::write(dir.join("b.bin"), [0u8, 1, 2]).unwrap();
        assert!(
            load_preview(&dir.join("b.bin"), 0)
                .note
                .unwrap()
                .contains("binary")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- semantic root fix, empty states, `i`, roots, filters ----

    use kludge_agents::embeddings::EmbeddingClient;
    use std::sync::Arc;

    fn fake_embed() -> Arc<EmbeddingClient> {
        Arc::new(EmbeddingClient::with_fake_model(
            Duration::ZERO,
            Duration::ZERO,
        ))
    }

    fn modal_over(s: &Arc<crate::app::Services>, root: PathBuf, mode: SearchMode) -> SearchModal {
        SearchModal::new(
            crate::app::search_deps(s, kludge_tab_api::SessionCtx::from_process_env()),
            root,
            mode,
            None,
        )
    }

    fn typed(m: &mut SearchModal, text: &str) {
        for c in text.chars() {
            m.handle_key(key(KeyCode::Char(c)));
        }
    }

    /// Poll until `done` holds (or 20 s pass).
    fn settle(m: &mut SearchModal, done: impl Fn(&SearchModal) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(m) && Instant::now() < deadline {
            m.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(done(m), "timed out");
    }

    fn walked(m: &mut SearchModal) -> Vec<String> {
        settle(m, |m| m.files.walk_rx.is_none());
        let mut v = m.files.paths.clone();
        v.sort();
        v
    }

    fn write_tree(root: &Path, files: &[(&str, &str)]) {
        for (p, body) in files {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        }
    }

    fn rag_paths(m: &SearchModal) -> Vec<String> {
        let mut v: Vec<String> = m.rag_hits().iter().map(|h| h.path.clone()).collect();
        v.sort();
        v
    }

    /// The reported bug: the modal's root (a symlink, a `/var` vs
    /// `/private/var` spelling, a subfolder) never equalled the stored
    /// `repo_root`, so every hit was filtered away.
    #[test]
    fn semantic_finds_hits_through_a_symlinked_or_subfolder_root() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let real = test_dir("sem-real");
        write_tree(
            &real,
            &[("src/a.rs", "fn alpha() {}\n"), ("docs/b.md", "beta\n")],
        );
        s.index.index_repo(&real).unwrap();
        let link = real.with_file_name(format!(
            "{}-link",
            real.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        for (root, want) in [
            (link.clone(), vec!["docs/b.md", "src/a.rs"]),
            (
                PathBuf::from(format!("{}/", real.display())),
                vec!["docs/b.md", "src/a.rs"],
            ),
            (link.join("src"), vec!["src/a.rs"]),
        ] {
            let mut m = modal_over(&s, root.clone(), SearchMode::Rag);
            typed(&mut m, "alpha");
            settle(&mut m, |m| m.rag.shown.is_some());
            assert_eq!(rag_paths(&m), want, "root {root:?}: {:?}", m.rag_message());
        }
        let _ = std::fs::remove_file(link);
        let _ = std::fs::remove_dir_all(real);
    }

    #[test]
    fn semantic_says_why_it_is_empty() {
        // No index for this root: says so, and how to fix it.
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let dir = test_dir("sem-empty");
        write_tree(&dir, &[("a.rs", "fn a() {}\n")]);
        let mut m = modal_over(&s, dir.clone(), SearchMode::Rag);
        assert_eq!(
            m.rag_message().as_deref(),
            Some("type 3+ characters for what the chat would send")
        );
        typed(&mut m, "where");
        settle(&mut m, |m| m.rag.shown.is_some());
        let want = format!("no index for {} (press i to index it)", dir.display());
        assert_eq!(m.rag_message(), Some(want));
        assert!(m.offers_index());

        // The model loading: a query in flight while it loads.
        let slow = Arc::new(EmbeddingClient::with_fake_model(
            Duration::from_secs(3),
            Duration::ZERO,
        ));
        let s2 =
            crate::app::test_support::test_services_with_embed(Default::default(), slow.clone());
        let mut m2 = modal_over(&s2, dir.clone(), SearchMode::Rag);
        typed(&mut m2, "where");
        slow.begin_load();
        let (_tx, rx) = mpsc::channel();
        m2.rag.rx = Some(rx);
        assert_eq!(
            m2.rag_message().as_deref(),
            Some("embeddings: loading model...")
        );

        // No embedder at all: the reason, missing model files naming
        // `kludge fetch-models`.
        let cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Disabled,
            ..Default::default()
        };
        let s3 = crate::app::test_support::test_services_with_embed(
            Default::default(),
            Arc::new(EmbeddingClient::new(cfg)),
        );
        let m3 = modal_over(&s3, dir.clone(), SearchMode::Rag);
        assert_eq!(
            m3.rag_message().as_deref(),
            Some("embeddings unavailable: embeddings disabled by config")
        );
        #[cfg(feature = "bundled-embeddings")]
        {
            let mut cfg = kludge_config::EmbeddingsConfig {
                backend: kludge_config::EmbeddingBackend::Bundled,
                model: "no-such-model".into(),
                ..Default::default()
            };
            cfg.bundled.model_dir = dir.join("models").display().to_string();
            let s4 = crate::app::test_support::test_services_with_embed(
                Default::default(),
                Arc::new(EmbeddingClient::new(cfg)),
            );
            let msg = modal_over(&s4, dir.clone(), SearchMode::Rag)
                .rag_message()
                .unwrap();
            assert!(msg.starts_with("embeddings unavailable: "), "{msg}");
            assert!(msg.contains("kludge fetch-models"), "{msg}");
        }

        // Indexed, but nothing passes the filter.
        s.index.index_repo(&dir).unwrap();
        let mut m5 = modal_over(&s, dir.clone(), SearchMode::Rag);
        typed(&mut m5, "where t:py");
        settle(&mut m5, |m| m.rag.shown.is_some());
        assert_eq!(
            m5.rag_message(),
            Some(format!(
                "no matches under {} for this filter",
                dir.display()
            ))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn i_indexes_the_root_then_reruns_the_query() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let dir = test_dir("sem-i");
        write_tree(
            &dir,
            &[
                ("src/a.rs", "fn alpha() {}\n"),
                ("src/b.rs", "fn beta() {}\n"),
            ],
        );
        let mut m = modal_over(&s, dir.clone(), SearchMode::Rag);
        typed(&mut m, "alpha");
        settle(&mut m, |m| m.offers_index());
        m.handle_key(key(KeyCode::Char('i')));
        assert_eq!(m.query, "alpha", "`i` indexed instead of typing");
        assert!(m.indexing.is_some());
        let mut saw_progress = false;
        settle(&mut m, |m| {
            m.indexing.is_none() && matches!(m.rag.shown, Some(RagOutcome::Found(_)))
        });
        // The footer line, as a job reports it.
        let mut job = IndexJob::spawn(&s.index_queue, dir.clone());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let mut changed = false;
            if job.poll(&mut changed).is_some() {
                break;
            }
            saw_progress |= job.progress.total == 2;
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(saw_progress || job.progress.total == 2);
        assert_eq!(job.status(), "indexing 2/2 files");
        assert_eq!(rag_paths(&m), vec!["src/a.rs", "src/b.rs"]);
        assert!(
            m.notice
                .as_deref()
                .unwrap_or("")
                .starts_with("indexed 2 file(s)"),
            "{:?}",
            m.notice
        );
        // Once there are hits, `i` is a character again.
        m.handle_key(key(KeyCode::Char('i')));
        assert_eq!(m.query, "alphai");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The modal closed (or its session ended) while `i` runs: the job's
    /// receiver is dropped, the run goes on and the root ends whole -
    /// its marker gone, the meta and the stored chunks in step, the root
    /// indexed and current.
    #[test]
    fn a_dropped_index_job_still_ends_the_root_consistent() {
        use std::sync::atomic::{AtomicBool, Ordering};

        /// `HashEmbedder` held at its first embed until the gate opens.
        struct Gate {
            open: AtomicBool,
            entered: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
        }
        impl kludge_kg::Embedder for Gate {
            fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
                if let Some(tx) = self
                    .entered
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = tx.send(());
                }
                let deadline = Instant::now() + Duration::from_secs(60);
                while !self.open.load(Ordering::SeqCst) {
                    assert!(Instant::now() < deadline, "the gate never opened");
                    std::thread::sleep(Duration::from_millis(2));
                }
                kludge_kg::HashEmbedder.embed(text)
            }
            fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
                self.embed(text)
            }
            fn is_resident(&self) -> bool {
                true
            }
            fn unavailable_reason(&self) -> Option<String> {
                None
            }
        }

        let dir = kludge_agents::index::canonical_root(&test_dir("job-drop"));
        write_tree(
            &dir,
            &[
                ("src/a.rs", "fn alpha() {}\n"),
                ("src/b.rs", "fn beta() {}\n"),
                ("src/c.rs", "fn gamma() {}\n"),
            ],
        );
        let store = Arc::new(
            kludge_storage::SqliteStore::open(test_dir("job-drop-store").join("kludge.db"))
                .unwrap(),
        );
        let (tx, entered) = std::sync::mpsc::channel();
        let gate = Arc::new(Gate {
            open: AtomicBool::new(false),
            entered: std::sync::Mutex::new(Some(tx)),
        });
        let index = Arc::new(kludge_agents::index::Index::new(
            store.clone(),
            store.clone(),
            gate.clone(),
            Default::default(),
        ));
        let job = IndexJob::spawn(&crate::index_queue::IndexQueue::for_index(index.clone(), None), dir.clone());
        entered
            .recv_timeout(Duration::from_secs(60))
            .expect("the run reached the embedder");
        assert!(index.audit_root(&dir).unwrap().marked, "in flight");
        drop(job);
        gate.open.store(true, Ordering::SeqCst);
        // The marker goes when the run is whole (a hang-catcher only).
        let deadline = Instant::now() + Duration::from_secs(60);
        while index.audit_root(&dir).unwrap().marked {
            assert!(Instant::now() < deadline, "the run never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let audit = index.audit_root(&dir).unwrap();
        assert!(audit.is_consistent(), "{audit:?}");
        assert_eq!(audit.stored_chunks, 3, "{audit:?}");
        assert_eq!(index.indexed_roots(), vec![dir.clone()]);
        assert!(index.stale_roots().is_empty());
        assert_eq!(index.search("alpha", 3).unwrap()[0].path, "src/a.rs");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ask_offers_i_without_an_index_and_answers_after_it() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let dir = test_dir("ask-i");
        write_tree(&dir, &[("src/a.rs", "fn alpha() {}\n")]);
        let mut m = modal_over(&s, dir.clone(), SearchMode::Ask);
        typed(&mut m, "what is alpha");
        m.handle_key(key(KeyCode::Enter));
        settle(&mut m, |m| !m.ask.spinning());
        assert!(m.ask.no_index, "{:?}", m.ask.message);
        assert!(
            m.ask
                .message
                .as_deref()
                .unwrap()
                .ends_with("(press i to index it)")
        );
        m.handle_key(key(KeyCode::Char('i')));
        assert_eq!(m.query, "what is alpha");
        settle(&mut m, |m| {
            m.indexing.is_none() && !m.ask.spinning() && !m.ask.sources.is_empty()
        });
        let chunk = m
            .ask
            .sources
            .iter()
            .find(|s| s.kind == SectionKind::Chunk)
            .expect("a chunk source");
        assert_eq!(chunk.anchor.as_ref().unwrap().path, "src/a.rs");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn f6_changes_the_root_for_every_mode() {
        let dir = test_dir("f6");
        write_tree(
            &dir,
            &[
                ("a/x.txt", "needle\n"),
                ("b/y.txt", "needle\n"),
                ("top.txt", "t\n"),
            ],
        );
        let a = dir.join("a");
        let mut m = modal(a.clone(), SearchMode::Files);
        assert_eq!(walked(&mut m), vec!["x.txt"]);
        m.handle_key(key(KeyCode::F(6)));
        assert!(matches!(m.overlay, Some(Overlay::Root(_))));
        typed(&mut m, "../b");
        m.handle_key(key(KeyCode::Enter));
        assert!(m.overlay.is_none());
        assert_eq!(m.root, dir.join("b"));
        assert_eq!(walked(&mut m), vec!["y.txt"]);
        // Text follows the root too.
        m.handle_key(key(KeyCode::Tab));
        typed(&mut m, "needle");
        m.force_inproc = true;
        m.text.fired_for = None;
        m.fire_now(Instant::now());
        settle(&mut m, |m| {
            m.text.fired_for.is_some() && m.text.rx.is_none()
        });
        assert_eq!(m.text.hits.len(), 1);
        assert_eq!(m.text.hits[0].path, dir.join("b/y.txt"));
        // `..` goes up; a bad path keeps the form open and says why.
        m.handle_key(key(KeyCode::F(6)));
        typed(&mut m, "nope");
        m.handle_key(key(KeyCode::Enter));
        match &m.overlay {
            Some(Overlay::Root(f)) => {
                assert!(f.form.title.contains("not a folder"), "{}", f.form.title)
            }
            _ => panic!("form closed on a bad path"),
        }
        for _ in 0..4 {
            m.handle_key(key(KeyCode::Backspace));
        }
        typed(&mut m, "..");
        m.handle_key(key(KeyCode::Enter));
        assert_eq!(m.root, dir);
        // Recent: most recent first; Up walks back through them.
        assert_eq!(
            m.session.recent_roots,
            vec![dir.clone(), dir.join("b"), a.clone()]
        );
        m.handle_key(key(KeyCode::F(6)));
        m.handle_key(key(KeyCode::Up));
        m.handle_key(key(KeyCode::Up));
        m.handle_key(key(KeyCode::Up));
        m.handle_key(key(KeyCode::Enter));
        assert_eq!(m.root, a);
        // Esc cancels without a change.
        m.handle_key(key(KeyCode::F(6)));
        typed(&mut m, "..");
        m.handle_key(key(KeyCode::Esc));
        assert!(m.overlay.is_none());
        assert_eq!(m.root, a);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two services, `.py` and `.rs` in each, plus a test file.
    fn monorepo() -> PathBuf {
        let dir = test_dir("mono");
        write_tree(
            &dir,
            &[
                ("services/a/app.py", "def charge():\n    pass\n"),
                ("services/a/app_test.py", "def charge_test():\n    pass\n"),
                ("services/a/lib.rs", "fn charge() {} // def\n"),
                ("services/b/main.py", "def refund():\n    pass\n"),
                ("services/b/lib.rs", "fn refund() {} // def\n"),
            ],
        );
        dir
    }

    fn files_shown(m: &SearchModal) -> Vec<String> {
        let mut v: Vec<String> = m
            .files
            .ranked
            .iter()
            .map(|r| m.files.visible()[r.idx].clone())
            .collect();
        v.sort();
        v
    }

    fn text_shown(m: &mut SearchModal, rg: bool) -> Vec<String> {
        m.force_inproc = !rg;
        m.text.fired_for = None;
        m.fire_now(Instant::now());
        settle(m, |m| m.text.fired_for.is_some() && m.text.rx.is_none());
        let mut v: Vec<String> = m
            .text
            .hits
            .iter()
            .map(|h| h.path.strip_prefix(&m.root).unwrap().display().to_string())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn set_query(m: &mut SearchModal, q: &str) {
        while !m.query.is_empty() {
            m.handle_key(key(KeyCode::Backspace));
        }
        typed(m, q);
    }

    #[test]
    fn filter_tokens_narrow_files_and_text() {
        let dir = monorepo();
        let mut m = modal(dir.clone(), SearchMode::Files);
        walked(&mut m);
        set_query(&mut m, "t:py");
        assert_eq!(
            files_shown(&m),
            vec![
                "services/a/app.py",
                "services/a/app_test.py",
                "services/b/main.py"
            ]
        );
        assert_eq!(m.chips(), vec!["t:py"]);
        set_query(&mut m, "t:py g:services/a/** !g:*_test.py");
        assert_eq!(files_shown(&m), vec!["services/a/app.py"]);
        set_query(&mut m, "in:services/b lib");
        assert_eq!(files_shown(&m), vec!["services/b/lib.rs"]);
        set_query(&mut m, "t:nosuch");
        assert!(files_shown(&m).is_empty());
        assert_eq!(m.chips(), vec!["t:nosuch?"]);

        m.handle_key(key(KeyCode::Tab));
        assert_eq!(m.mode, SearchMode::Text);
        let backends: &[bool] = if grep::rg_available() {
            &[false, true]
        } else {
            &[false]
        };
        for &rg in backends {
            set_query(&mut m, "def t:py");
            assert_eq!(
                text_shown(&mut m, rg),
                vec![
                    "services/a/app.py",
                    "services/a/app_test.py",
                    "services/b/main.py"
                ],
                "rg={rg}"
            );
            set_query(&mut m, "def g:services/a/**");
            assert_eq!(
                text_shown(&mut m, rg),
                vec![
                    "services/a/app.py",
                    "services/a/app_test.py",
                    "services/a/lib.rs"
                ],
                "rg={rg}"
            );
            set_query(&mut m, "def !g:*_test.py t:py");
            assert_eq!(
                text_shown(&mut m, rg),
                vec!["services/a/app.py", "services/b/main.py"],
                "rg={rg}"
            );
            set_query(&mut m, "def in:services/b/");
            assert_eq!(
                text_shown(&mut m, rg),
                vec!["services/b/lib.rs", "services/b/main.py"],
                "rg={rg}"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_f7_form_persists_across_modes_and_tokens_override_it() {
        let dir = monorepo();
        let mut m = modal(dir.clone(), SearchMode::Files);
        walked(&mut m);
        m.handle_key(key(KeyCode::F(7)));
        assert!(matches!(m.overlay, Some(Overlay::Filter(_))));
        typed(&mut m, "py"); // types
        m.handle_key(key(KeyCode::Tab));
        m.handle_key(key(KeyCode::Tab));
        typed(&mut m, "*_test.py"); // exclude globs
        m.handle_key(key(KeyCode::Enter));
        assert!(m.overlay.is_none());
        assert_eq!(m.session.filter.types, vec!["py"]);
        assert_eq!(m.session.filter.exclude, vec!["*_test.py"]);
        assert_eq!(
            files_shown(&m),
            vec!["services/a/app.py", "services/b/main.py"]
        );
        // Every mode keeps it.
        m.handle_key(key(KeyCode::Tab));
        assert_eq!(m.chips(), vec!["t:py", "!g:*_test.py"]);
        set_query(&mut m, "def");
        assert_eq!(
            text_shown(&mut m, false),
            vec!["services/a/app.py", "services/b/main.py"]
        );
        m.handle_key(key(KeyCode::BackTab));
        assert_eq!(files_shown(&m).len(), 0, "`def` matches no path");
        set_query(&mut m, "");
        assert_eq!(
            files_shown(&m),
            vec!["services/a/app.py", "services/b/main.py"]
        );
        // A token overrides that field only.
        set_query(&mut m, "t:rs");
        assert_eq!(
            files_shown(&m),
            vec!["services/a/lib.rs", "services/b/lib.rs"]
        );
        assert_eq!(m.chips(), vec!["t:rs", "!g:*_test.py"]);
        // The form reopens with what it holds; Esc leaves it be.
        m.handle_key(key(KeyCode::F(7)));
        match &m.overlay {
            Some(Overlay::Filter(f)) => assert_eq!(f.value(0), "py"),
            _ => panic!("no filter form"),
        }
        m.handle_key(key(KeyCode::Esc));
        assert_eq!(m.session.filter.types, vec!["py"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn semantic_hits_outside_the_filter_are_dropped() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let dir = monorepo();
        s.index.index_repo(&dir).unwrap();
        let mut m = modal_over(&s, dir.clone(), SearchMode::Rag);
        typed(&mut m, "charge t:py !g:*_test.py");
        settle(&mut m, |m| m.rag.shown.is_some());
        assert_eq!(
            rag_paths(&m),
            vec!["services/a/app.py", "services/b/main.py"]
        );
        set_query(&mut m, "charge g:services/b/**");
        settle(&mut m, |m| {
            m.rag.shown_for.as_deref() == Some(m.run_key().as_str())
        });
        assert_eq!(
            rag_paths(&m),
            vec!["services/b/lib.rs", "services/b/main.py"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn excluded_paths_stay_out_of_files_and_text() {
        let mut cfg = kludge_config::Config::default();
        cfg.search.exclude = vec!["target/".into(), "*.lock".into()];
        let s = crate::app::test_support::test_services_with(cfg);
        let dir = test_dir("excl");
        write_tree(
            &dir,
            &[
                ("src/a.rs", "needle\n"),
                ("target/debug/b.rs", "needle\n"),
                ("Cargo.lock", "needle\n"),
                ("vendor/c.rs", "needle\n"),
                (".kludge/search-ignore", "vendor/\n"),
            ],
        );
        let mut m = modal_over(&s, dir.clone(), SearchMode::Files);
        assert_eq!(walked(&mut m), vec![".kludge/search-ignore", "src/a.rs"]);
        m.handle_key(key(KeyCode::Tab));
        typed(&mut m, "needle");
        let backends: &[bool] = if grep::rg_available() {
            &[false, true]
        } else {
            &[false]
        };
        for &rg in backends {
            assert_eq!(text_shown(&mut m, rg), vec!["src/a.rs"], "rg={rg}");
        }
        // The shared index follows `[search] exclude` too.
        assert_eq!(s.index.search_exclude(), vec!["target/", "*.lock"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- Vector mode ----

    /// A note row in `notes/items` embedded from `text` with the
    /// services' (fake) model.
    fn put_note_embedded(s: &crate::app::Services, id: &str, title: &str, text: &str) {
        let emb = s.rt.block_on(s.embed.embed(text)).unwrap();
        s.vec
            .upsert(
                kludge_storage::NOTES_TABLE,
                &[kludge_storage::VectorRow {
                    id: id.into(),
                    embedding: emb,
                    payload: serde_json::json!({
                        "title": title,
                        "body_md": format!("{title} body"),
                        "tags": [],
                        "created_at": 1,
                        "updated_at": 1,
                    }),
                }],
            )
            .unwrap();
    }

    /// Vector over two indexed roots and two notes: the chunks of both
    /// roots (the modal's root is only one of them) and both notes, by
    /// cosine, highest first - the note embedded from the query itself
    /// leads at 1.00. `Enter` on a note row shows it in Notes; on a code
    /// row it opens the file at the chunk's line.
    #[test]
    fn vector_ranks_both_roots_and_the_notes_by_similarity() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let a = test_dir("vec-a");
        write_tree(&a, &[("auth.py", "def login(token):\n    return token\n")]);
        let b = test_dir("vec-b");
        write_tree(&b, &[("pay.py", "def charge(card):\n    return card\n")]);
        s.index.index_repo(&a).unwrap();
        s.index.index_repo(&b).unwrap();
        let q = "login token";
        put_note_embedded(&s, "n1", "Exact", q);
        put_note_embedded(&s, "n2", "Other", "charge the card please");
        let mut m = modal_over(&s, a.clone(), SearchMode::Vector);
        assert_eq!(m.backend(), "vectors");
        typed(&mut m, q);
        settle(&mut m, |m| m.vector.shown.is_some());
        assert_eq!(m.vector_message(), None);
        let rows = m.vector_rows().to_vec();
        assert!(
            rows.windows(2).all(|w| w[0].score >= w[1].score),
            "{rows:?}"
        );
        assert_eq!(vector::row_text(&rows[0]), "1.00  note  Exact");
        let roots: HashSet<String> = rows
            .iter()
            .filter_map(|r| match &r.kind {
                VecKind::Code { repo_root, .. } => Some(repo_root.clone()),
                VecKind::Note { .. } => None,
            })
            .collect();
        let want: HashSet<String> = [&a, &b]
            .iter()
            .map(|r| {
                kludge_agents::index::canonical_root(r)
                    .display()
                    .to_string()
            })
            .collect();
        assert_eq!(roots, want);
        let notes = rows
            .iter()
            .filter(|r| matches!(r.kind, VecKind::Note { .. }))
            .count();
        assert_eq!(notes, 2);
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::OpenNote("n1".into())
        );
        let i = rows
            .iter()
            .position(|r| matches!(r.kind, VecKind::Code { .. }))
            .unwrap();
        m.selected = i;
        let VecKind::Code {
            repo_root,
            path,
            start,
            ..
        } = &rows[i].kind
        else {
            unreachable!()
        };
        assert_eq!(
            m.handle_key(key(KeyCode::Enter)),
            SearchKeyOutcome::Open(OpenTarget {
                path: PathBuf::from(repo_root).join(path),
                line: Some(*start),
                col: None,
            })
        );
        let _ = std::fs::remove_dir_all(a);
        let _ = std::fs::remove_dir_all(b);
    }

    /// Vector says why it is empty: nothing indexed (`i` indexes the
    /// root), no embedder, a table at another dimension (both named).
    #[test]
    fn vector_says_why_it_is_empty() {
        let s =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        let dir = test_dir("vec-empty");
        write_tree(&dir, &[("a.py", "def a():\n    return 1\n")]);
        let mut m = modal_over(&s, dir.clone(), SearchMode::Vector);
        assert_eq!(
            m.vector_message().as_deref(),
            Some("type 3+ characters to search every indexed root and note by meaning")
        );
        typed(&mut m, "where");
        settle(&mut m, |m| m.vector.shown.is_some());
        assert_eq!(m.vector_message().as_deref(), Some(vector::NOTHING_INDEXED));
        assert!(m.offers_index());
        m.handle_key(key(KeyCode::Char('i')));
        settle(&mut m, |m| m.indexing.is_none() && m.vector.shown.is_some());
        assert!(!m.vector_rows().is_empty(), "{:?}", m.vector_message());

        // No embedder.
        let cfg = kludge_config::EmbeddingsConfig {
            backend: kludge_config::EmbeddingBackend::Disabled,
            ..Default::default()
        };
        let s2 = crate::app::test_support::test_services_with_embed(
            Default::default(),
            Arc::new(EmbeddingClient::new(cfg)),
        );
        let mut m2 = modal_over(&s2, dir.clone(), SearchMode::Vector);
        typed(&mut m2, "where");
        settle(&mut m2, |m| m.vector.shown.is_some());
        assert_eq!(
            m2.vector_message().as_deref(),
            Some("embeddings unavailable: embeddings disabled by config")
        );

        // Notes embedded at another dimension: the store's error, whole.
        let s3 =
            crate::app::test_support::test_services_with_embed(Default::default(), fake_embed());
        s3.vec
            .upsert(
                kludge_storage::NOTES_TABLE,
                &[kludge_storage::VectorRow {
                    id: "old".into(),
                    embedding: vec![0.5; 3],
                    payload: serde_json::json!({"title": "Old"}),
                }],
            )
            .unwrap();
        let mut m3 = modal_over(&s3, dir.clone(), SearchMode::Vector);
        typed(&mut m3, "where");
        settle(&mut m3, |m| m.vector.shown.is_some());
        let msg = m3.vector_message().unwrap();
        assert!(
            msg.starts_with("vector search failed: ")
                && msg.contains("`notes/items` holds 3-dim embeddings, the query has 16"),
            "{msg}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
