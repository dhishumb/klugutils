//! The code index's background work on the server (K2,
//! `docs/plans/kg-slice-2.md` sections 0 and 3): the **upgrade pass**
//! (a store cut by an older build - `INDEX_VERSION` moved - is re-run
//! root by root, so a release never asks for `!index --reset`) and the
//! **git watch** (a root whose checked-out branch moved is re-indexed).
//!
//! The `UpdateCheck` shape: one `Arc<IndexUpgrade>` on `Services`, and
//! every session's `poll_async` calls [`IndexUpgrade::maybe_start`] -
//! one lock when nothing is due. It checks `Index::stale_roots` once a
//! minute ([`RETRY`]), stats each indexed root's
//! `Index::watch_targets` every [`WATCH_EVERY`] (a change queues the
//! root after [`DEBOUNCE`]), and runs the queue on one worker thread,
//! `kludge-index-upgrade` - never the session thread, a runtime thread
//! or the chat lock (each root's run holds that root's lock, so a
//! `kludge kg index` or `!index` at the same time waits). Since 8.3 the
//! worker hands each root to the server's index queue
//! (`index_queue.rs`) and waits, so its runs go one at a time with every
//! other; and once per start [`IndexUpgrade::check_heads`] queues the
//! roots whose HEAD moved while the server was stopped. The status row
//! shows [`IndexUpgrade::notice`] in the update notice's slot (the
//! update notice wins); `kludge server status` prints it too.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use kludge_agents::index::Index;

use crate::index_queue::{IndexQueue, Request, Source};

/// How often the stale check runs (and a failed upgrade retries).
pub const RETRY: Duration = Duration::from_secs(60);
/// How long the "upgraded" line stays on the status row.
pub const DONE_SHOWN: Duration = Duration::from_secs(30);
/// How often the git watch stats its targets.
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
/// How long a branch change settles before its root is queued.
pub const DEBOUNCE: Duration = Duration::from_secs(5);

/// What runs after every root's run on the worker (B2: the hub notes).
pub type RunHook = Arc<dyn Fn(&Index) + Send + Sync>;

/// Why a root is queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// Its stored index predates this build.
    Upgrade,
    /// A configured root never indexed.
    NewRoot,
    /// Its checked-out branch moved.
    Branch,
    /// Its last run was cut short (a server stop or crash mid-run, a
    /// failed run): `Index::interrupted_roots`.
    Resume,
    /// Its chunks were embedded by another model: the index was reset
    /// (`Index::reset_for_reembed`) and every root runs again
    /// (`IndexUpgrade::queue_reembed`, from the server's `reembed.rs`).
    Reembed,
}

#[derive(Clone, Debug)]
struct Job {
    root: PathBuf,
    why: Why,
}

/// The upgrade (or new-roots) batch being worked through.
#[derive(Clone, Debug)]
struct Batch {
    why: Why,
    total: usize,
    done: usize,
    started: Instant,
    error: Option<String>,
}

#[derive(Clone, Debug, Default)]
enum Phase {
    #[default]
    Idle,
    /// A root's run is in flight.
    Running { why: Why, name: String },
    /// A batch ended at `at` (the "upgraded" line, for [`DONE_SHOWN`]).
    Done {
        why: Why,
        roots: usize,
        took: Duration,
        at: Instant,
    },
    /// The embedder is not there, or the last batch failed.
    Waiting { reason: String },
}

#[derive(Default)]
struct State {
    phase: Phase,
    batch: Option<Batch>,
    running: bool,
    last_check: Option<Instant>,
    queue: VecDeque<Job>,
    /// The model a re-embed batch is for (the status line, and what a
    /// search over the chunks says meanwhile).
    reembed_model: Option<String>,
    /// Workers started (tests).
    started: u64,
    /// Every notice text, in order (tests).
    #[cfg(test)]
    history: Vec<String>,
}

#[derive(Default)]
struct Watch {
    last_poll: Option<Instant>,
    /// Per root: its targets and their mtimes at the last poll.
    stamps: HashMap<PathBuf, Vec<(PathBuf, Option<SystemTime>)>>,
    /// Roots whose targets changed, and when that was seen.
    pending: HashMap<PathBuf, Instant>,
    /// The start's HEAD check ran (`check_heads`: moves made while the
    /// server was stopped).
    heads_checked: bool,
}

/// The server's index upgrade pass and git watch (`Services::index_upgrade`).
pub struct IndexUpgrade {
    state: Mutex<State>,
    watch: Mutex<Watch>,
    hook: RunHook,
    /// The server's index queue: every run goes through it (one at a
    /// time with the Editor's, `!index`'s, the watchers'). Unset (tests
    /// that drive the pass alone): the worker runs the index itself.
    queue: OnceLock<Arc<IndexQueue>>,
    /// Never starts. Every `Services` a test builds is off, so no test
    /// session re-indexes behind the test's back; [`IndexUpgrade::live`]
    /// is the one that runs.
    off: bool,
}

/// `index: ...` version text: this build's `major.minor`.
fn version() -> String {
    let v = env!("CARGO_PKG_VERSION");
    let mut it = v.split('.');
    match (it.next(), it.next()) {
        (Some(a), Some(b)) => format!("{a}.{b}"),
        _ => v.to_string(),
    }
}

/// `2m 10s`, `45s`, `1h 2m`.
pub fn took_text(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn root_name(root: &std::path::Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl IndexUpgrade {
    /// An upgrade pass whose worker calls `on_run_done` after every root
    /// it indexes (off under `cfg(test)`; see [`IndexUpgrade::live`]).
    pub fn new(on_run_done: RunHook) -> Self {
        Self {
            state: Mutex::new(State::default()),
            watch: Mutex::new(Watch::default()),
            hook: on_run_done,
            queue: OnceLock::new(),
            off: cfg!(test),
        }
    }

    /// One that runs, for the tests that drive it.
    #[cfg(test)]
    pub fn live(on_run_done: RunHook) -> Self {
        Self {
            off: false,
            ..Self::new(on_run_done)
        }
    }

    /// Run every root through `queue` (the server's one index queue).
    pub fn set_queue(&self, queue: Arc<IndexQueue>) {
        let _ = self.queue.set(queue);
    }

    /// The hook every index run calls (the `KgIndex` handler and
    /// `!index` call it too, so whatever follows a run follows them all).
    pub fn hook(&self) -> RunHook {
        self.hook.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Set the phase (under the lock); tests keep each line shown.
    fn set_phase(&self, st: &mut State, phase: Phase) {
        st.phase = phase;
        #[cfg(test)]
        if let Some(n) = notice_of(st, Instant::now())
            && st.history.last() != Some(&n)
        {
            st.history.push(n);
        }
    }

    /// Start the worker when something is due (`now`: the injected
    /// clock): the git watch's poll and debounce (when `watch_git`), the
    /// stale check once a [`RETRY`]. Cheap when nothing is: a lock or
    /// two. Returns whether a worker started.
    pub fn maybe_start(
        self: &Arc<Self>,
        now: Instant,
        index: &Arc<Index>,
        watch_git: bool,
    ) -> bool {
        if self.off {
            return false;
        }
        if watch_git {
            self.poll_watch(now, index);
            self.start_head_check(index);
        }
        let due = {
            let mut st = self.lock();
            let due = !st.running && st.last_check.is_none_or(|t| now.duration_since(t) >= RETRY);
            if due {
                st.last_check = Some(now);
            }
            due
        };
        if due {
            self.check_stale(index);
        }
        let mut st = self.lock();
        if st.running || st.queue.is_empty() {
            return false;
        }
        st.running = true;
        st.started += 1;
        drop(st);
        let me = self.clone();
        let ix = index.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-index-upgrade".into())
            .spawn(move || {
                kludge_tab_api::qos::background_work();
                me.run(&ix)
            });
        if spawned.is_err() {
            self.lock().running = false;
            return false;
        }
        true
    }

    /// The stale check: queue the roots `stale_roots` names (a run cut
    /// short among them: the first check after a start finds every one),
    /// or wait (the embedder is not there). Store reads off the state
    /// lock.
    fn check_stale(&self, index: &Index) {
        let stale = index.stale_roots();
        let reason = if stale.is_empty() {
            None
        } else {
            index.embedder().unavailable_reason()
        };
        let interrupted = if stale.is_empty() {
            Vec::new()
        } else {
            index.interrupted_roots()
        };
        let upgrade = !stale.is_empty() && {
            let indexed = index.indexed_roots();
            index.needs_rebuild()
                || stale
                    .iter()
                    .any(|r| indexed.contains(r) && !interrupted.contains(r))
        };
        let resume = !upgrade && !stale.is_empty() && stale.iter().all(|r| interrupted.contains(r));
        let mut st = self.lock();
        if stale.is_empty() {
            if matches!(st.phase, Phase::Waiting { .. }) {
                self.set_phase(&mut st, Phase::Idle);
            }
            return;
        }
        if let Some(reason) = reason {
            self.set_phase(&mut st, Phase::Waiting { reason });
            return;
        }
        let why = if upgrade {
            Why::Upgrade
        } else if resume {
            Why::Resume
        } else {
            Why::NewRoot
        };
        let mut added = 0;
        for root in stale {
            if !st.queue.iter().any(|j| j.root == root) {
                st.queue.push_back(Job { root, why });
                added += 1;
            }
        }
        if added > 0 {
            match st.batch.as_mut() {
                // A batch already running (a re-embed) counts them in.
                Some(b) => b.total += added,
                None => {
                    st.batch = Some(Batch {
                        why,
                        total: added,
                        done: 0,
                        started: Instant::now(),
                        error: None,
                    });
                }
            }
        }
    }

    /// Queue `roots` to run again after a re-embed reset for `model` (the
    /// worker starts on the next `maybe_start`). While the batch runs a
    /// search over the chunks answers `re-embedding for <model>: n/m`. A
    /// root already queued (the stale check saw it first, after a
    /// restart mid-rebuild) counts in and runs as the re-embed's.
    pub fn queue_reembed(&self, index: &Index, roots: Vec<PathBuf>, model: &str) {
        let mut st = self.lock();
        let mut added = 0;
        for root in roots {
            match st.queue.iter_mut().find(|j| j.root == root) {
                Some(j) => j.why = Why::Reembed,
                None => st.queue.push_back(Job {
                    root,
                    why: Why::Reembed,
                }),
            }
            added += 1;
        }
        st.reembed_model = Some(model.to_string());
        st.batch = Some(Batch {
            why: Why::Reembed,
            total: added,
            done: 0,
            started: Instant::now(),
            error: None,
        });
        drop(st);
        if added == 0 {
            index.set_vectors_busy(None);
        } else {
            index.set_vectors_busy(Some(format!("re-embedding for {model}: 0/{added}")));
        }
    }

    /// Once per start, on a `kludge-index-heads` worker (git runs there,
    /// never on a session's thread): [`IndexUpgrade::check_heads`].
    fn start_head_check(self: &Arc<Self>, index: &Arc<Index>) {
        {
            let mut w = self.watch.lock().unwrap_or_else(|e| e.into_inner());
            if w.heads_checked {
                return;
            }
            w.heads_checked = true;
        }
        let me = self.clone();
        let ix = index.clone();
        let _ = std::thread::Builder::new()
            .name("kludge-index-heads".into())
            .spawn(move || {
                kludge_tab_api::qos::background_work();
                me.check_heads(&ix);
            });
    }

    /// The moves the git watch cannot see: a pull, checkout or rebase
    /// made while the server was stopped. Each indexed git root's HEAD
    /// (`index_queue::git_head`) against the one its last run recorded
    /// (`Index::indexed_head`): moved -> queued (`Branch`, the normal run:
    /// the changed files only); no record (a root indexed before 8.3) ->
    /// the current HEAD recorded, nothing queued; not a git root ->
    /// skipped. Blocking (git): a worker only. Returns the roots queued.
    pub fn check_heads(&self, index: &Index) -> Vec<PathBuf> {
        let mut moved = Vec::new();
        for root in index.indexed_roots() {
            let Some(head) = crate::index_queue::git_head(&root) else {
                continue;
            };
            match index.indexed_head(&root) {
                None => {
                    let _ = index.set_indexed_head(&root, &head);
                }
                Some(was) if was == head => {}
                Some(_) => moved.push(root),
            }
        }
        let mut st = self.lock();
        let mut queued = Vec::new();
        for root in moved {
            if !st.queue.iter().any(|j| j.root == root) {
                st.queue.push_back(Job {
                    root: root.clone(),
                    why: Why::Branch,
                });
                queued.push(root);
            }
        }
        queued
    }

    /// The git watch: every [`WATCH_EVERY`] stat each indexed root's
    /// targets; a root whose stamps moved is queued [`DEBOUNCE`] after
    /// the change was seen. The first poll only records.
    fn poll_watch(&self, now: Instant, index: &Index) {
        let mut ready = Vec::new();
        {
            let mut w = self.watch.lock().unwrap_or_else(|e| e.into_inner());
            if w.last_poll
                .is_none_or(|t| now.duration_since(t) >= WATCH_EVERY)
            {
                w.last_poll = Some(now);
                for root in index.indexed_roots() {
                    let stamps: Vec<(PathBuf, Option<SystemTime>)> = index
                        .watch_targets(&root)
                        .into_iter()
                        .map(|t| {
                            let m = mtime(&t);
                            (t, m)
                        })
                        .collect();
                    let moved = w
                        .stamps
                        .insert(root.clone(), stamps.clone())
                        .is_some_and(|old| old != stamps);
                    if moved {
                        w.pending.entry(root).or_insert(now);
                    }
                }
            }
            if !w.pending.is_empty() {
                w.pending.retain(|root, seen| {
                    if now.duration_since(*seen) >= DEBOUNCE {
                        ready.push(root.clone());
                        false
                    } else {
                        true
                    }
                });
            }
        }
        if ready.is_empty() {
            return;
        }
        let mut st = self.lock();
        for root in ready {
            if !st.queue.iter().any(|j| j.root == root) {
                st.queue.push_back(Job {
                    root,
                    why: Why::Branch,
                });
            }
        }
    }

    /// The worker: each queued root's run, the hook after it, until the
    /// queue is empty; then the batch's line.
    fn run(&self, index: &Arc<Index>) {
        loop {
            let job = {
                let mut st = self.lock();
                match st.queue.pop_front() {
                    Some(j) => {
                        let name = root_name(&j.root);
                        if let (Some(model), Some(b)) = (&st.reembed_model, &st.batch) {
                            index.set_vectors_busy(Some(format!(
                                "re-embedding for {model}: {}/{}",
                                b.done, b.total
                            )));
                        }
                        self.set_phase(&mut st, Phase::Running { why: j.why, name });
                        j
                    }
                    None => {
                        st.running = false;
                        st.last_check = Some(Instant::now());
                        if st.reembed_model.take().is_some() {
                            index.set_vectors_busy(None);
                        }
                        let end = match st.batch.take() {
                            Some(Batch {
                                error: Some(reason),
                                ..
                            }) => Phase::Waiting { reason },
                            Some(b) => Phase::Done {
                                why: b.why,
                                roots: b.done,
                                took: b.started.elapsed(),
                                at: Instant::now(),
                            },
                            None => Phase::Idle,
                        };
                        self.set_phase(&mut st, end);
                        return;
                    }
                }
            };
            let res = match self.queue.get() {
                // One run at a time with every other index request; a git
                // move is a change (queued again behind a run in flight).
                Some(q) => {
                    let req = Request::new(job.root.clone(), Source::Upgrade);
                    q.run_blocking(if job.why == Why::Branch { req.changed() } else { req })
                }
                None => {
                    let head = crate::index_queue::git_head(&job.root);
                    let res = index.index_repo(&job.root);
                    if res.is_ok()
                        && let Some(h) = head
                    {
                        let _ = index.set_indexed_head(&job.root, &h);
                    }
                    res
                }
            };
            match &res {
                Ok(s) => eprintln!(
                    "kludge server: index {}: {} ({} file(s) cut, {} ms){}",
                    match job.why {
                        Why::Upgrade => "upgrade",
                        Why::NewRoot => "new root",
                        Why::Branch => "branch changed",
                        Why::Reembed => "re-embed",
                        Why::Resume => "interrupted run",
                    },
                    job.root.display(),
                    s.files_indexed,
                    s.elapsed_ms,
                    s.kept_out_note()
                ),
                Err(e) => eprintln!("kludge server: index {} failed: {e}", job.root.display()),
            }
            (self.hook)(index);
            let mut st = self.lock();
            if job.why != Why::Branch
                && let Some(b) = st.batch.as_mut()
            {
                b.done += 1;
                if let Err(e) = res
                    && b.error.is_none()
                {
                    b.error = Some(format!("{}: {e}", root_name(&job.root)));
                }
            }
        }
    }

    /// The status-row line, if any (`now`: the clock the "upgraded" line
    /// expires by).
    pub fn notice(&self, now: Instant) -> Option<String> {
        // A run the queue shows itself (an Editor open, `!index`...) wins;
        // the pass's own line counts what waits behind its run.
        let (own, tail) = match self.queue.get() {
            Some(q) => (q.notice(), q.queued_tail()),
            None => (None, String::new()),
        };
        if own.is_some() {
            return own;
        }
        let st = self.lock();
        let n = notice_of(&st, now)?;
        Some(if matches!(st.phase, Phase::Running { .. }) {
            format!("{n}{tail}")
        } else {
            n
        })
    }

    /// Show the waiting line (tests: the status row's slot).
    #[cfg(test)]
    pub fn set_waiting(&self, reason: String) {
        let mut st = self.lock();
        self.set_phase(&mut st, Phase::Waiting { reason });
    }

    /// A worker is running (tests).
    #[cfg(test)]
    pub fn running(&self) -> bool {
        self.lock().running
    }

    /// Workers started (tests).
    #[cfg(test)]
    pub fn started(&self) -> u64 {
        self.lock().started
    }

    /// The roots queued, in order (tests).
    #[cfg(test)]
    pub fn queued_roots(&self) -> Vec<(PathBuf, &'static str)> {
        self.lock()
            .queue
            .iter()
            .map(|j| {
                (
                    j.root.clone(),
                    match j.why {
                        Why::Branch => "branch",
                        _ => "other",
                    },
                )
            })
            .collect()
    }

    /// Every notice shown so far, in order (tests).
    #[cfg(test)]
    pub fn history(&self) -> Vec<String> {
        self.lock().history.clone()
    }

    /// Whether a re-embed batch is queued or running.
    pub fn reembedding(&self) -> bool {
        self.lock().reembed_model.is_some()
    }

    /// The phase as one word, for `kludge server status --json`:
    /// `upgrading` / `indexing` / `reindexing` / `reembedding` while a
    /// root runs, `done` while the done line shows, `waiting`; `None`
    /// when idle.
    pub fn phase_word(&self, now: Instant) -> Option<&'static str> {
        if self.queue.get().is_some_and(|q| q.notice().is_some()) {
            return Some("indexing");
        }
        let st = self.lock();
        match &st.phase {
            Phase::Idle => None,
            // A resumed run reads as an upgrade: the JSON's word list is a
            // contract (Pluck), the detail line says which.
            Phase::Running { why, .. } => Some(match why {
                Why::Upgrade | Why::Resume => "upgrading",
                Why::NewRoot => "indexing",
                Why::Branch => "reindexing",
                Why::Reembed => "reembedding",
            }),
            Phase::Done { at, .. } => {
                (now.saturating_duration_since(*at) < DONE_SHOWN).then_some("done")
            }
            Phase::Waiting { .. } => Some("waiting"),
        }
    }

    /// The batch's `(done, total)` roots, while one runs.
    pub fn batch_progress(&self) -> Option<(usize, usize)> {
        self.lock().batch.as_ref().map(|b| (b.done, b.total))
    }

    /// Whether the worker is running.
    pub fn is_running(&self) -> bool {
        self.lock().running
    }
}

fn notice_of(st: &State, now: Instant) -> Option<String> {
    let ver = version();
    match &st.phase {
        Phase::Idle => None,
        Phase::Running { why, name } => {
            let (i, n) = st
                .batch
                .as_ref()
                .map(|b| (b.done + 1, b.total))
                .unwrap_or((1, 1));
            Some(match why {
                Why::Upgrade => format!(
                    "index: upgrading to {ver} - {i} of {n} repo{} ({name})",
                    plural(n)
                ),
                Why::NewRoot => format!("index: indexing new roots - {i} of {n} ({name})"),
                Why::Branch => format!("index: re-indexing {name} (branch changed)"),
                Why::Reembed => format!("index: re-embedding ({i}/{n}) ({name})"),
                Why::Resume => {
                    format!("index: finishing an interrupted run - {i} of {n} ({name})")
                }
            })
        }
        Phase::Done {
            why,
            roots,
            took,
            at,
        } => (now.saturating_duration_since(*at) < DONE_SHOWN).then(|| match why {
            Why::NewRoot => format!(
                "index: indexed {roots} new root{} ({})",
                plural(*roots),
                took_text(*took)
            ),
            Why::Reembed => format!(
                "index: re-embedded {roots} repo{} ({})",
                plural(*roots),
                took_text(*took)
            ),
            Why::Resume => format!(
                "index: finished {roots} interrupted run{} ({})",
                plural(*roots),
                took_text(*took)
            ),
            _ => format!(
                "index upgraded to {ver} ({roots} repo{}, {})",
                plural(*roots),
                took_text(*took)
            ),
        }),
        Phase::Waiting { reason } => Some(format!("index: upgrade waiting - {reason}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// `HashEmbedder`, held at its first embed until the test opens the
    /// gate (so the test sees the run in flight), or unavailable.
    struct Gated {
        open: Arc<AtomicBool>,
        unavailable: Option<String>,
    }

    impl kludge_kg::Embedder for Gated {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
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
            self.unavailable.clone()
        }
    }

    fn dir(tag: &str) -> PathBuf {
        kludge_agents::index::canonical_root(&crate::search::test_dir(tag))
    }

    fn repo(tag: &str, file: &str) -> PathBuf {
        let d = dir(tag);
        std::fs::write(d.join(file), "def fn_one():\n    return 1\n").unwrap();
        d
    }

    fn index_over(
        store: &Arc<kludge_storage::SqliteStore>,
        roots: Vec<String>,
        embedder: Gated,
    ) -> Arc<Index> {
        let cfg = kludge_config::CoderIndexConfig {
            roots,
            ..Default::default()
        };
        Arc::new(Index::new(
            store.clone(),
            store.clone(),
            Arc::new(embedder),
            cfg,
        ))
    }

    fn settle(u: &IndexUpgrade) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while u.running() {
            assert!(Instant::now() < deadline, "the upgrade never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn counting_hook() -> (RunHook, Arc<AtomicU64>) {
        let n = Arc::new(AtomicU64::new(0));
        let c = n.clone();
        (
            Arc::new(move |_: &Index| {
                c.fetch_add(1, Ordering::SeqCst);
            }),
            n,
        )
    }

    /// Plan section 0: a store at version "5" with two indexed roots and
    /// one configured root - one claim, the worker runs every root to
    /// "6", the notices in order, no second claim while it runs, the
    /// hook after each root.
    #[test]
    fn a_version_5_store_upgrades_once_in_the_background() {
        let a = repo("up-a", "a.py");
        let b = repo("up-b", "b.py");
        let c = repo("up-c", "c.py");
        let store =
            Arc::new(kludge_storage::SqliteStore::open(dir("up-store").join("kludge.db")).unwrap());
        let open = Arc::new(AtomicBool::new(true));
        let ix = index_over(
            &store,
            vec![c.display().to_string()],
            Gated {
                open: open.clone(),
                unavailable: None,
            },
        );
        ix.index_all(&[a.clone(), b.clone()], &|_, _| {});
        // What a 5.0.x build left: every version "5".
        for r in [&a, &b] {
            kludge_storage::KvStore::put(
                store.as_ref(),
                "kg/meta",
                format!("index_version:{}", r.display()).as_bytes(),
                b"5",
            )
            .unwrap();
        }
        kludge_storage::KvStore::put(store.as_ref(), "kg/meta", b"index_version", b"5").unwrap();
        assert!(ix.needs_rebuild());
        // Edit a file so its run embeds (and waits at the gate).
        std::fs::write(a.join("a.py"), "def fn_two():\n    return 2\n").unwrap();
        let t = std::fs::metadata(a.join("a.py"))
            .unwrap()
            .modified()
            .unwrap()
            + Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(a.join("a.py"))
            .unwrap()
            .set_modified(t)
            .unwrap();
        open.store(false, Ordering::SeqCst);

        let (hook, runs) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        let t0 = Instant::now();
        assert!(u.maybe_start(t0, &ix, false), "claims");
        assert!(u.running());
        // In flight: the first root's line; no second claim.
        let deadline = Instant::now() + Duration::from_secs(60);
        while u.notice(Instant::now()).is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let first = u.notice(Instant::now()).unwrap();
        assert!(
            first.starts_with(&format!(
                "index: upgrading to {} - 1 of 3 repos (",
                version()
            )),
            "{first}"
        );
        assert!(
            !u.maybe_start(t0 + RETRY * 2, &ix, false),
            "no second claim while it runs"
        );
        open.store(true, Ordering::SeqCst);
        settle(&u);
        assert_eq!(u.started(), 1);
        assert_eq!(runs.load(Ordering::SeqCst), 3, "the hook after each root");
        assert!(!ix.needs_rebuild());
        assert!(ix.stale_roots().is_empty());
        for r in [&a, &b, &c] {
            assert_eq!(
                kludge_storage::KvStore::get(
                    store.as_ref(),
                    "kg/meta",
                    format!("index_version:{}", r.display()).as_bytes()
                )
                .unwrap()
                .as_deref(),
                Some(kludge_kg::INDEX_VERSION.as_bytes()),
                "{r:?}"
            );
            assert!(ix.hub(r).is_some(), "{r:?} has its hub");
        }
        let h = u.history();
        assert_eq!(h.len(), 4, "{h:?}");
        assert!(h[0].contains(" - 1 of 3 repos ("), "{h:?}");
        assert!(h[1].contains(" - 2 of 3 repos ("), "{h:?}");
        assert!(h[2].contains(" - 3 of 3 repos ("), "{h:?}");
        assert!(
            h[3].starts_with(&format!("index upgraded to {} (3 repos, ", version())),
            "{h:?}"
        );
        // The line stays 30 s, then goes; nothing more to do.
        assert!(u.notice(Instant::now()).is_some());
        assert_eq!(
            u.notice(Instant::now() + DONE_SHOWN + Duration::from_secs(1)),
            None
        );
        assert!(!u.maybe_start(Instant::now() + RETRY * 3, &ix, false));
        assert_eq!(u.started(), 1);
        let _ = [a, b, c].map(std::fs::remove_dir_all);
    }

    /// No embedder: the waiting line, no run; a minute later it tries
    /// again. An empty store claims nothing.
    #[test]
    fn an_unavailable_embedder_waits_and_an_empty_store_claims_nothing() {
        let c = repo("wait-c", "c.py");
        let store = Arc::new(
            kludge_storage::SqliteStore::open(dir("wait-store").join("kludge.db")).unwrap(),
        );
        let ix = index_over(
            &store,
            vec![c.display().to_string()],
            Gated {
                open: Arc::new(AtomicBool::new(true)),
                unavailable: Some("no model: run kludge fetch-models".into()),
            },
        );
        let (hook, runs) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        let t0 = Instant::now();
        assert!(!u.maybe_start(t0, &ix, false));
        assert_eq!(
            u.notice(t0).as_deref(),
            Some("index: upgrade waiting - no model: run kludge fetch-models")
        );
        assert_eq!(u.started(), 0);
        // Within the minute: not even a check.
        assert!(!u.maybe_start(t0 + Duration::from_secs(10), &ix, false));
        assert!(
            !u.maybe_start(t0 + RETRY, &ix, false),
            "checked again, still waiting"
        );
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        let empty_store = Arc::new(
            kludge_storage::SqliteStore::open(dir("empty-store").join("kludge.db")).unwrap(),
        );
        let empty = index_over(
            &empty_store,
            Vec::new(),
            Gated {
                open: Arc::new(AtomicBool::new(true)),
                unavailable: None,
            },
        );
        let (hook, _) = counting_hook();
        let e = Arc::new(IndexUpgrade::live(hook));
        assert!(!e.maybe_start(t0, &empty, true));
        assert_eq!(e.notice(t0), None);
        assert_eq!(e.started(), 0);
        // Off (every test `Services`): never.
        let (hook, _) = counting_hook();
        let off = Arc::new(IndexUpgrade::new(hook));
        assert!(!off.maybe_start(t0, &ix, true));
        let _ = std::fs::remove_dir_all(c);
    }

    /// Plan section 3: an indexed root's `HEAD` rewritten -> queued once
    /// after the debounce, the run happens (the hook runs), a second
    /// poll queues nothing.
    #[test]
    fn a_branch_change_re_indexes_the_root_once() {
        let r = repo("watch-r", "a.py");
        std::fs::create_dir_all(r.join(".git/refs/heads")).unwrap();
        std::fs::write(r.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(r.join(".git/refs/heads/main"), "aaa\n").unwrap();
        let store = Arc::new(
            kludge_storage::SqliteStore::open(dir("watch-store").join("kludge.db")).unwrap(),
        );
        let ix = index_over(
            &store,
            Vec::new(),
            Gated {
                open: Arc::new(AtomicBool::new(true)),
                unavailable: None,
            },
        );
        ix.index_repo(&r).unwrap();
        let (hook, runs) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        let t0 = Instant::now();
        // The first poll records; the index is current: nothing runs.
        assert!(!u.maybe_start(t0, &ix, true));
        // Within the poll interval nothing is looked at.
        std::fs::write(r.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
        std::fs::write(r.join(".git/refs/heads/feature"), "bbb\n").unwrap();
        assert!(!u.maybe_start(t0 + Duration::from_secs(5), &ix, true));
        // The next poll sees it; the debounce holds it.
        let t1 = t0 + WATCH_EVERY;
        assert!(!u.maybe_start(t1, &ix, true));
        assert!(!u.maybe_start(t1 + Duration::from_secs(2), &ix, true));
        // Settled: queued and run, once.
        assert!(u.maybe_start(t1 + DEBOUNCE, &ix, true));
        settle(&u);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(
            u.history()
                .iter()
                .any(|h| h.starts_with("index: re-indexing ") && h.ends_with(" (branch changed)")),
            "{:?}",
            u.history()
        );
        assert_eq!(
            u.notice(Instant::now()),
            None,
            "a branch run leaves no line"
        );
        // A second poll: nothing moved, nothing queued.
        assert!(!u.maybe_start(t1 + WATCH_EVERY + DEBOUNCE, &ix, true));
        assert!(!u.maybe_start(t1 + WATCH_EVERY * 2 + DEBOUNCE, &ix, true));
        assert_eq!(u.started(), 1);
        // Turned off: a change is never looked at.
        std::fs::write(r.join(".git/refs/heads/feature"), "ccc\n").unwrap();
        let t = std::fs::metadata(r.join(".git/refs/heads/feature"))
            .unwrap()
            .modified()
            .unwrap()
            + Duration::from_secs(3);
        std::fs::File::options()
            .write(true)
            .open(r.join(".git/refs/heads/feature"))
            .unwrap()
            .set_modified(t)
            .unwrap();
        let t2 = t1 + WATCH_EVERY * 3;
        assert!(!u.maybe_start(t2, &ix, false));
        assert!(!u.maybe_start(t2 + DEBOUNCE, &ix, false));
        assert_eq!(u.started(), 1);
        let _ = std::fs::remove_dir_all(r);
    }

    /// `HashEmbedder` that panics on its `at`-th embed: a run dies
    /// mid-root with nothing after it written, as a stopped server's does.
    struct Killed {
        calls: AtomicU64,
        at: u64,
    }

    impl kludge_kg::Embedder for Killed {
        fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
            if self.calls.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
                panic!("killed mid-run (test)");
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

    /// A server stopped mid-run, twice: an indexed root's re-run and a
    /// never-indexed root's first run, each killed at its second file.
    /// The next start's first check queues both (no config names the
    /// new one), says so on the status row, and both end whole.
    #[test]
    fn a_run_cut_short_is_finished_by_the_next_starts_first_check() {
        let a = repo("cut-a", "a.py");
        std::fs::write(a.join("a2.py"), "def fn_a2():\n    return 2\n").unwrap();
        let b = repo("cut-b", "b.py");
        std::fs::write(b.join("b2.py"), "def fn_b2():\n    return 2\n").unwrap();
        let store = Arc::new(
            kludge_storage::SqliteStore::open(dir("cut-store").join("kludge.db")).unwrap(),
        );
        let open = || Gated {
            open: Arc::new(AtomicBool::new(true)),
            unavailable: None,
        };
        index_over(&store, Vec::new(), open())
            .index_repo(&a)
            .unwrap();
        // `a` changes; both runs are killed at their second embed.
        for f in ["a.py", "a2.py"] {
            std::fs::write(
                a.join(f),
                format!("def changed_{}():\n    return 3\n", &f[..2]),
            )
            .unwrap();
            let t =
                std::fs::metadata(a.join(f)).unwrap().modified().unwrap() + Duration::from_secs(2);
            std::fs::File::options()
                .write(true)
                .open(a.join(f))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        for root in [&a, &b] {
            let killed = Arc::new(Index::new(
                store.clone(),
                store.clone(),
                Arc::new(Killed {
                    calls: AtomicU64::new(0),
                    at: 2,
                }),
                Default::default(),
            ));
            let res =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| killed.index_repo(root)));
            assert!(res.is_err());
        }

        // The next start: a new index over the store, a live pass.
        let ix = index_over(&store, Vec::new(), open());
        let mut cut = ix.interrupted_roots();
        cut.sort();
        let mut want = vec![a.clone(), b.clone()];
        want.sort();
        assert_eq!(cut, want);
        assert!(!ix.audit_root(&a).unwrap().is_consistent());
        let (hook, runs) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        // Through the server's queue, as the server runs it (8.3).
        u.set_queue(crate::index_queue::IndexQueue::for_index(ix.clone(), None));
        let t0 = Instant::now();
        assert!(u.maybe_start(t0, &ix, false), "the first check claims them");
        settle(&u);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        for r in [&a, &b] {
            let audit = ix.audit_root(r).unwrap();
            assert!(audit.is_consistent(), "{r:?}: {audit:?}");
            assert!(ix.indexed_roots().contains(r), "{r:?}");
        }
        assert!(ix.interrupted_roots().is_empty());
        assert!(ix.stale_roots().is_empty());
        assert_eq!(ix.symbol(None, "changed_a2").len(), 1);
        assert_eq!(ix.symbol(None, "fn_b2").len(), 1);
        let h = u.history();
        assert!(
            h[0].starts_with("index: finishing an interrupted run - 1 of 2 ("),
            "{h:?}"
        );
        assert!(
            h.last()
                .unwrap()
                .starts_with("index: finished 2 interrupted runs ("),
            "{h:?}"
        );
        assert!(!u.maybe_start(t0 + RETRY * 2, &ix, false), "nothing left");
        assert_eq!(u.started(), 1);
        let _ = [a, b].map(std::fs::remove_dir_all);
    }

    /// `git <args>` in `dir`, no user config or hooks; `None` without git.
    fn git(dir: &std::path::Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// A git repo with one commit, or `None` without git.
    fn git_repo(tag: &str) -> Option<PathBuf> {
        let d = repo(tag, "a.py");
        git(&d, &["init", "-q"])?;
        git(&d, &["add", "-A"])?;
        git(&d, &["commit", "-q", "-m", "a"])?;
        Some(d)
    }

    fn head(d: &std::path::Path) -> String {
        git(d, &["rev-parse", "HEAD"]).unwrap()
    }

    fn open_gate() -> Gated {
        Gated {
            open: Arc::new(AtomicBool::new(true)),
            unavailable: None,
        }
    }

    /// A pull made while no server ran: the root indexed at commit A (the
    /// queue's run records A), commit B made, then a new `Index` over the
    /// store (the next start): its first check queues the root once, as a
    /// branch move, and the run records B.
    #[test]
    fn a_head_moved_while_stopped_is_queued_once_by_the_first_check() {
        let Some(r) = git_repo("head-moved") else {
            eprintln!("skipped: no git");
            return;
        };
        let store =
            Arc::new(kludge_storage::SqliteStore::open(dir("head-store").join("kludge.db")).unwrap());
        let ix = index_over(&store, Vec::new(), open_gate());
        crate::index_queue::IndexQueue::for_index(ix.clone(), None)
            .run_blocking(Request::new(r.clone(), Source::Open))
            .unwrap();
        let a = head(&r);
        assert_eq!(ix.indexed_head(&r).as_deref(), Some(a.as_str()), "the run records A");
        std::fs::write(r.join("b.py"), "def fn_b():\n    return 2\n").unwrap();
        git(&r, &["add", "-A"]).unwrap();
        git(&r, &["commit", "-q", "-m", "b"]).unwrap();
        let b = head(&r);

        let ix = index_over(&store, Vec::new(), open_gate());
        let (hook, runs) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        u.set_queue(crate::index_queue::IndexQueue::for_index(ix.clone(), None));
        assert_eq!(u.check_heads(&ix), vec![r.clone()]);
        assert_eq!(u.check_heads(&ix), Vec::<PathBuf>::new(), "queued once");
        assert_eq!(u.queued_roots(), vec![(r.clone(), "branch")]);
        // The run: the changed files only, then B recorded.
        assert!(u.maybe_start(Instant::now(), &ix, false));
        settle(&u);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(ix.indexed_head(&r).as_deref(), Some(b.as_str()));
        assert_eq!(ix.symbol(None, "fn_b").len(), 1);
        assert!(u.check_heads(&ix).is_empty(), "current now");
        let _ = std::fs::remove_dir_all(r);
    }

    /// An unchanged HEAD queues nothing; a root with no record (indexed
    /// before 8.3) is recorded, not queued; a root that is no git repo is
    /// skipped.
    #[test]
    fn an_unchanged_or_unrecorded_head_queues_nothing_and_a_plain_root_is_skipped() {
        let Some(r) = git_repo("head-same") else {
            eprintln!("skipped: no git");
            return;
        };
        let plain = repo("head-plain", "p.py");
        let store = Arc::new(
            kludge_storage::SqliteStore::open(dir("head-same-store").join("kludge.db")).unwrap(),
        );
        let ix = index_over(&store, Vec::new(), open_gate());
        // Indexed as an older build did: no record.
        ix.index_repo(&r).unwrap();
        ix.index_repo(&plain).unwrap();
        assert_eq!(ix.indexed_head(&r), None);
        let (hook, _) = counting_hook();
        let u = Arc::new(IndexUpgrade::live(hook));
        assert!(u.check_heads(&ix).is_empty(), "no record: recorded, not queued");
        assert_eq!(ix.indexed_head(&r), Some(head(&r)));
        assert_eq!(ix.indexed_head(&plain), None, "not a git root: skipped");
        assert!(u.check_heads(&ix).is_empty(), "unchanged");
        assert!(u.queued_roots().is_empty());
        let _ = [r, plain].map(std::fs::remove_dir_all);
    }

    /// The HEAD is read from git's files, agreeing with `git rev-parse
    /// HEAD`: a loose ref, a packed one, a detached HEAD and a linked
    /// worktree (its `.git` file); no `.git`: none.
    #[test]
    fn git_head_reads_the_files_git_keeps() {
        use crate::index_queue::git_head;
        let Some(r) = git_repo("head-files") else {
            eprintln!("skipped: no git");
            return;
        };
        assert_eq!(git_head(&r), Some(head(&r)), "loose ref");
        git(&r, &["pack-refs", "--all"]).unwrap();
        assert!(!r.join(".git/refs/heads").read_dir().unwrap().any(|_| true));
        assert_eq!(git_head(&r), Some(head(&r)), "packed ref");
        let first = head(&r);
        std::fs::write(r.join("b.py"), "def fn_b():\n    return 2\n").unwrap();
        git(&r, &["add", "-A"]).unwrap();
        git(&r, &["commit", "-q", "-m", "b"]).unwrap();
        assert_eq!(git_head(&r), Some(head(&r)), "moved");
        git(&r, &["checkout", "-q", &first]).unwrap();
        assert_eq!(git_head(&r), Some(first.clone()), "detached");
        let wt = dir("head-files-wt").join("wt");
        git(&r, &["worktree", "add", "-q", "--detach", &wt.display().to_string(), "HEAD"])
            .unwrap();
        assert!(wt.join(".git").is_file());
        assert_eq!(git_head(&wt), Some(head(&wt)), "worktree");
        assert_eq!(git_head(&dir("head-files-none")), None, "not a repo");
        let _ = std::fs::remove_dir_all(r);
    }

    #[test]
    fn durations_read_short() {
        assert_eq!(took_text(Duration::from_secs(45)), "45s");
        assert_eq!(took_text(Duration::from_secs(130)), "2m 10s");
        assert_eq!(took_text(Duration::from_secs(3720)), "1h 2m");
    }
}
