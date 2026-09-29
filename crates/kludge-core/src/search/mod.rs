//! Workspace search modal — one shell overlay, reachable from every
//! tab, that searches the workspace four ways: **Files** (fuzzy path),
//! **Text** (grep), **Semantic** (vector search over the coder index)
//! and **Ask** (a one-shot RAG answer with cited sources).
//!
//! Per session: it lives on `App`, never on `ChatPane` / `Services`,
//! because every result answers "for whom?". Every backend runs on a
//! worker thread and reports over `std::sync::mpsc`; [`SearchModal::poll`]
//! (called from the app loop's tick) drains those channels and
//! [`render::render`] only reads state. Dropping the modal drops every
//! receiver, so workers stop on their next send, and cancels an Ask.

pub mod ask;
pub mod files;
pub mod grep;
pub mod render;
pub mod semantic;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kludge_agents::index::Hit;
use kludge_tab_api::SearchMode;
use ratatui::style::Style;

pub use ask::AskDeps as SearchDeps;
pub use ask::AskContext;
use ask::{AskState, should_submit};
use files::{Ranked, Ranker, WalkMsg};
use grep::{GrepHit, GrepMsg};
use semantic::SemOutcome;

/// Debounce between the last keystroke and a Text search.
pub const TEXT_DEBOUNCE: Duration = Duration::from_millis(150);

/// Lines a preview window holds.
const PREVIEW_WINDOW: usize = 400;
/// Largest file a preview reads.
const PREVIEW_MAX_BYTES: u64 = 4 * 1024 * 1024;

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
    /// the session's next turn (`F2` on a finished answer).
    SendToChat(AskContext),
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
    let order = [Files, Text, Semantic, Ask];
    let i = order.iter().position(|x| *x == m).unwrap_or(0);
    let n = order.len();
    order[if back { (i + n - 1) % n } else { (i + 1) % n }]
}

/// Files mode's state.
#[derive(Default)]
pub struct FilesState {
    /// Root-relative paths, walk order.
    pub paths: Vec<String>,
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

/// Semantic mode's state.
#[derive(Default)]
pub struct SemState {
    /// Every answered query, for the modal's lifetime.
    pub cache: HashMap<String, SemOutcome>,
    pub rx: Option<Receiver<(u64, String, SemOutcome)>>,
    pub fired_for: Option<String>,
    /// What's on screen: the outcome for `shown_for`.
    pub shown: Option<SemOutcome>,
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
    pub sem: SemState,
    pub ask: AskState,
    /// Agent Ask would use, resolved at open for the footer.
    pub ask_agent: Option<String>,
    pub previews: HashMap<PreviewKey, Preview>,
    preview_pending: HashSet<PreviewKey>,
    preview_tx: Sender<(PreviewKey, Preview)>,
    preview_rx: Receiver<(PreviewKey, Preview)>,
    /// Text mode skips `rg` (tests / the fallback measurement).
    pub force_inproc: bool,
}

impl SearchModal {
    /// Open over `root` in `mode`, optionally pre-filled with `query`.
    /// Starts the Files walk at once — it's what makes Files instant.
    pub fn new(deps: SearchDeps, root: PathBuf, mode: SearchMode, query: Option<String>) -> Self {
        let (preview_tx, preview_rx) = mpsc::channel();
        let ask_agent = deps.config.search_ask_agent().map(|a| a.name.clone());
        let files = FilesState {
            walk_rx: Some(files::spawn_walk(root.clone(), files::MAX_PATHS)),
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
            sem: SemState::default(),
            ask: AskState::default(),
            ask_agent,
            previews: HashMap::new(),
            preview_pending: HashSet::new(),
            preview_tx,
            preview_rx,
            force_inproc: false,
        };
        m.fire_due(now);
        m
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
            SearchMode::Semantic => "index".into(),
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
            SearchMode::Semantic => self.sem_hits().len(),
            SearchMode::Ask => self.ask.sources.len(),
        }
    }

    /// Semantic hits on screen (empty for degraded states).
    pub fn sem_hits(&self) -> &[Hit] {
        match &self.sem.shown {
            Some(SemOutcome::Hits(h)) => h,
            _ => &[],
        }
    }

    /// What Enter would open.
    pub fn selection(&self) -> Option<OpenTarget> {
        let i = self.selected;
        match self.mode {
            SearchMode::Files => {
                let r = self.files.ranked.get(i)?;
                Some(OpenTarget {
                    path: self.root.join(&self.files.paths[r.idx]),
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
            SearchMode::Semantic => hit_target(self.sem_hits().get(i)?),
            SearchMode::Ask => hit_target(self.ask.sources.get(i)?),
        }
    }

    /// True while any worker has something in flight.
    pub fn in_flight(&self) -> bool {
        self.files.walk_rx.is_some()
            || self.text.rx.is_some()
            || self.sem.rx.is_some()
            || self.ask.spinning()
            || !self.preview_pending.is_empty()
    }

    /// Drain every worker channel, fire debounced searches that are due,
    /// and request the selection's preview. Returns whether anything
    /// changed or is still in flight, so the shell keeps drawing.
    pub fn poll(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = self.poll_walk(now);
        changed |= self.poll_text();
        changed |= self.poll_sem();
        changed |= self.ask.poll();
        changed |= self.poll_previews();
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
        let f = &mut self.files;
        f.ranked = f.ranker.rank(&f.paths, &self.query, files::TOP_N);
        f.ranked_query = self.query.clone();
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

    fn poll_sem(&mut self) -> bool {
        let Some(rx) = self.sem.rx.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok((g, q, outcome)) => {
                self.sem.rx = None;
                self.sem.elapsed = self.sem.started.map(|s| s.elapsed());
                // Always worth caching; only shown if still the query.
                self.sem.cache.insert(q.clone(), outcome.clone());
                if is_current(g, self.generation) || q == self.query {
                    self.sem.shown = Some(outcome);
                    self.sem.shown_for = Some(q);
                    if self.mode == SearchMode::Semantic {
                        self.clamp_selection();
                    }
                }
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.sem.rx = None;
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

    /// Fire the debounced Text / Semantic search for the current mode if
    /// it's due. Returns whether it started or swapped in a result.
    fn fire_due(&mut self, now: Instant) -> bool {
        match self.mode {
            SearchMode::Text => {
                let q = self.query.clone();
                if q.is_empty() || self.text.fired_for.as_deref() == Some(q.as_str()) {
                    return false;
                }
                let Some(last) = self.last_edit else {
                    return false;
                };
                if !semantic::due(now, last, TEXT_DEBOUNCE) {
                    return false;
                }
                // Each new query drops the previous receiver (its worker
                // stops on the next send).
                self.text = TextState {
                    rx: Some(grep::spawn_search(
                        q.clone(),
                        self.root.clone(),
                        self.generation,
                        self.force_inproc,
                    )),
                    generation: self.generation,
                    fired_for: Some(q),
                    used_rg: self.text.used_rg,
                    started: Some(now),
                    ..TextState::default()
                };
                self.selected = 0;
                true
            }
            SearchMode::Semantic => {
                let q = self.query.clone();
                if !semantic::should_fire(&q, self.last_edit, now, self.sem.fired_for.as_deref()) {
                    return false;
                }
                self.sem.fired_for = Some(q.clone());
                if let Some(hit) = self.sem.cache.get(&q) {
                    self.sem.shown = Some(hit.clone());
                    self.sem.shown_for = Some(q);
                    self.selected = 0;
                    return true;
                }
                self.sem.rx = Some(semantic::spawn_query(
                    self.deps.index.clone(),
                    self.root.clone(),
                    q,
                    self.generation,
                ));
                self.sem.started = Some(now);
                self.sem.elapsed = None;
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
        self.generation += 1;
        self.last_edit = Some(now);
        self.selected = 0;
        self.preview_scroll = 0;
        if self.mode == SearchMode::Files {
            self.rank_files(now);
        }
        if self.query.is_empty() {
            // Nothing to grep: drop the old hits (and any search in flight).
            let used_rg = self.text.used_rg;
            self.text = TextState {
                used_rg,
                ..TextState::default()
            };
        }
    }

    fn set_mode(&mut self, mode: SearchMode, now: Instant) {
        self.mode = mode;
        self.selected = 0;
        self.preview_scroll = 0;
        if self.last_edit.is_none() && !self.query.is_empty() {
            self.last_edit = Some(now);
        }
        if mode == SearchMode::Files
            && (self.files.ranked_query != self.query
                || self.files.ranked_len != self.files.paths.len())
        {
            self.rank_files(now);
        }
        // The Semantic cache answers a mode switch instantly.
        if mode == SearchMode::Semantic
            && let Some(o) = self.sem.cache.get(&self.query)
        {
            self.sem.shown = Some(o.clone());
            self.sem.shown_for = Some(self.query.clone());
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
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => return SearchKeyOutcome::Close,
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
                return match self.selection() {
                    Some(t) => SearchKeyOutcome::Open(t),
                    None => SearchKeyOutcome::Consumed,
                };
            }
            // F2 on a finished Ask hands it to chat. Anywhere else it is
            // swallowed, so the user's own F2 mapping doesn't fire under
            // the modal.
            KeyCode::F(2) => {
                if self.mode == SearchMode::Ask
                    && let Some(c) = ask::chat_context(&self.ask)
                {
                    return SearchKeyOutcome::SendToChat(c);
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

    /// True when `F2` would send the Ask to chat — drives the footer hint.
    pub fn can_send_to_chat(&self) -> bool {
        self.mode == SearchMode::Ask && ask::can_send_to_chat(&self.ask)
    }

    fn submit_ask(&mut self) {
        let q = self.query.trim().to_string();
        let job = ask::spawn_ask(self.deps.clone(), self.root.clone(), q.clone());
        self.ask.begin(&q, job);
        self.selected = 0;
        self.preview_scroll = 0;
    }
}

fn hit_target(h: &Hit) -> Option<OpenTarget> {
    Some(OpenTarget {
        path: semantic::hit_path(h),
        line: Some(h.start_line),
        col: None,
    })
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

    /// Not a gate: Semantic query → results with whatever embedder the
    /// `config` document in the store at `KLUDGE_LANCE_PATH` configures,
    /// over that store's index, averaged over 5 queries after one warm-up.
    #[test]
    #[ignore]
    fn measure_semantic_query_time() {
        let root = bench_root();
        let rt = crate::runtime::Runtime::spawn();
        let lance_path = std::env::var("KLUDGE_LANCE_PATH").expect("KLUDGE_LANCE_PATH");
        let lance = std::sync::Arc::new(
            kludge_storage::LanceStore::open(lance_path.into(), rt.handle().clone()).unwrap(),
        );
        let cfg = crate::config_hub::load_snapshot(
            &kludge_storage::ConfigStore::new(lance.clone()),
            &crate::config_hub::Overrides::from_env(),
        )
        .config;
        let embed = std::sync::Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            cfg.router.embeddings.clone(),
        ));
        let index = std::sync::Arc::new(
            kludge_agents::index::Index::open(
                lance.clone(),
                lance,
                embed,
                rt.handle().clone(),
                cfg.coder.index.clone(),
            )
            .unwrap(),
        );
        eprintln!(
            "semantic backend={:?} chunks={}",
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
        let _ = semantic::run_query(
            &index,
            &root,
            "warm up the embedder",
            semantic::FETCH,
            semantic::SHOW,
        );
        let qs = [
            "where is the leader key resolved",
            "open a file in the editor at a line",
            "render the which-key sheet",
            "spawn an agent session",
            "parse ripgrep output",
        ];
        let mut total = Duration::ZERO;
        for q in qs {
            let t = Instant::now();
            let rx = semantic::spawn_query(index.clone(), root.clone(), q.into(), 1);
            let (_, _, out) = rx.recv().unwrap();
            let dt = t.elapsed();
            total += dt;
            let n = match &out {
                SemOutcome::Hits(h) => {
                    format!("{} hits, top {:?}", h.len(), h.first().map(|h| &h.path))
                }
                SemOutcome::NoIndex(m) | SemOutcome::Error(m) => m.clone(),
            };
            eprintln!("  {q:?}: {dt:?} · {n}");
        }
        eprintln!("semantic mean={:?}", total / qs.len() as u32);
    }

    #[test]
    fn modes_cycle_both_ways() {
        use SearchMode::*;
        assert_eq!(cycle_mode(Files, false), Text);
        assert_eq!(cycle_mode(Ask, false), Files);
        assert_eq!(cycle_mode(Files, true), Ask);
        assert_eq!(cycle_mode(Semantic, true), Text);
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
        m.ask.sources = vec![Hit {
            repo_root: dir.display().to_string(),
            path: "x.rs".into(),
            start_line: 7,
            end_line: 9,
            score: 0.5,
            snippet: String::new(),
        }];
        match m.handle_key(key(KeyCode::Enter)) {
            SearchKeyOutcome::Open(t) => {
                assert_eq!(t.path, dir.join("x.rs"));
                assert_eq!(t.line, Some(7));
            }
            other => panic!("expected Open, got {other:?}"),
        }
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
}
