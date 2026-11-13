//! The server's one index queue and the save watchers (8.3).
//!
//! **One run at a time.** Every request for an index run - an Editor
//! opening a project (`TabAction::IndexProject`), `!index`, the search
//! modal's `i`, `kludge kg index` through the server, the upgrade pass and
//! the git watch (`index_upgrade.rs`), a save watcher's batch - goes into
//! one [`IndexQueue`] (`Services::index_queue`), drained by one
//! `kludge-index` worker at `UTILITY` (started when there is work, gone
//! when the queue is empty). Moving through five repos used to start five
//! runs at once against one embedder.
//!
//! **Order.** An Editor open goes to the front (the repo just opened is
//! indexed before the backlog; the newest open first); the rest are first
//! in, first out. A root already queued is not queued twice (the request
//! merges into it; an Editor open moves it to the front). A root running
//! when its request comes again is queued once more only when the request
//! carries changes (a watcher batch, a git move): anything else waits on
//! the run in flight and gets its result.
//!
//! **Watchers only where a session works.** [`RootWatchers`]
//! (`Services::watchers`) keeps one `notify` watcher per root that some
//! session's Editor has as its project *and* that was asked to be indexed
//! (`mark_indexable`, from `IndexProject`). Each session holds its root
//! through a [`RootHold`] (`App::watch_hold`, set every loop from the
//! Editor's `search_root`, released on drop - a session's end); the count
//! of holders per root lives here, the per-session knowledge on the
//! session. A repo open nowhere is not watched: its changes reach the
//! index through the git watch or the next open.
//!
//! **A batch is its changed paths.** A watcher's events (settled for
//! [`QUIET`], at most [`MAX_BATCH`]) are
//! filtered by the walk's own rules (`.git/`, `[coder.index] exclude`,
//! secret files, `[search] exclude` + `.kludge/search-ignore`, the repo's
//! `.gitignore` files when `respect_gitignore`) and queued as `(root,
//! paths)`; a batch nothing survives queues nothing (a `target/` rebuild
//! no longer walks the repo). kludge-kg has no index-these-paths entry
//! point yet, so the run itself is the root's pass, which re-cuts only
//! the files whose mtime moved; the paths ride in [`RunSpec::paths`] for
//! when it has one.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use kludge_agents::index::{Index, IndexProgress, IndexStats, canonical_root};

use crate::index_upgrade::RunHook;

/// How long a watcher's events settle before the batch is queued.
pub const QUIET: Duration = Duration::from_millis(250);
/// The longest a batch collects: a file written without pause (a log, a
/// build) must not keep the saves beside it from ever being queued.
pub const MAX_BATCH: Duration = Duration::from_secs(2);

/// Who asked for a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// An Editor opened a project: the front of the queue.
    Open,
    /// A save watcher's batch.
    Watch,
    /// The upgrade pass or the git watch (`index_upgrade.rs`): its own
    /// status line says what runs.
    Upgrade,
    /// `!index`.
    Manual,
    /// The search modal's `i`.
    Search,
    /// `kludge kg index` through the server.
    Cli,
}

/// Told every file of the run (the search modal's footer).
pub type ProgressFn = Arc<dyn Fn(IndexProgress) + Send + Sync>;
/// Where a run's result goes.
pub type Done = mpsc::Sender<Result<IndexStats, String>>;

/// One request for a run of `root`.
pub struct Request {
    pub root: PathBuf,
    pub source: Source,
    /// The root-relative paths a batch changed; empty = the whole root.
    pub paths: Vec<PathBuf>,
    /// It carries changes made after any run in flight began (a watcher
    /// batch, a git move): queued again behind a running run of its root.
    pub changed: bool,
    /// The batch touched a manifest: the index hook (the repo hub notes)
    /// runs after the run.
    pub manifest: bool,
    pub progress: Option<ProgressFn>,
    pub done: Option<Done>,
}

impl Request {
    /// A whole-root run of `root` for `source`.
    pub fn new(root: PathBuf, source: Source) -> Self {
        Self {
            root,
            source,
            paths: Vec::new(),
            changed: false,
            manifest: false,
            progress: None,
            done: None,
        }
    }

    /// A run for changes made now (a git move): queued again behind a run
    /// in flight.
    pub fn changed(mut self) -> Self {
        self.changed = true;
        self
    }

    /// A watcher batch: these changed paths (root-relative).
    pub fn with_paths(mut self, paths: Vec<PathBuf>, manifest: bool) -> Self {
        self.paths = paths;
        self.manifest = manifest;
        self.changed = true;
        self
    }

    /// Report each file to `f`.
    pub fn with_progress(mut self, f: ProgressFn) -> Self {
        self.progress = Some(f);
        self
    }

    /// Send the result to `tx`.
    pub fn with_done(mut self, tx: Done) -> Self {
        self.done = Some(tx);
        self
    }
}

/// What a run is handed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSpec {
    pub root: PathBuf,
    pub source: Source,
    /// The changed paths, sorted; `None` = the whole root.
    pub paths: Option<Vec<PathBuf>>,
    pub manifest: bool,
}

/// What runs a job (the index in production, a fake in tests).
pub type Runner =
    Arc<dyn Fn(&RunSpec, &dyn Fn(IndexProgress)) -> Result<IndexStats, String> + Send + Sync>;

/// Where a request went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    /// At the back.
    Queued,
    /// At the front (an Editor open).
    Front,
    /// Into the job already queued for its root.
    Merged,
    /// Onto the run of its root in flight (its result is this one's).
    Attached,
}

struct Job {
    root: PathBuf,
    source: Source,
    opened: bool,
    /// `None` = the whole root.
    paths: Option<BTreeSet<PathBuf>>,
    manifest: bool,
    progress: Vec<ProgressFn>,
    done: Vec<Done>,
}

impl Job {
    fn from(req: Request) -> Self {
        Self {
            opened: req.source == Source::Open,
            paths: (!req.paths.is_empty()).then(|| req.paths.into_iter().collect()),
            root: req.root,
            source: req.source,
            manifest: req.manifest,
            progress: req.progress.into_iter().collect(),
            done: req.done.into_iter().collect(),
        }
    }

    fn merge(&mut self, req: Request) {
        if req.source == Source::Open {
            self.opened = true;
            self.source = Source::Open;
        }
        self.paths = match (self.paths.take(), req.paths.is_empty()) {
            (Some(mut mine), false) => {
                mine.extend(req.paths);
                Some(mine)
            }
            _ => None,
        };
        self.manifest |= req.manifest;
        self.progress.extend(req.progress);
        self.done.extend(req.done);
    }

    fn spec(&self) -> RunSpec {
        RunSpec {
            root: self.root.clone(),
            source: self.source,
            paths: self.paths.as_ref().map(|p| p.iter().cloned().collect()),
            manifest: self.manifest,
        }
    }
}

struct Running {
    root: PathBuf,
    source: Source,
    whole: bool,
    progress: Vec<ProgressFn>,
    done: Vec<Done>,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Job>,
    running: Option<Running>,
    /// A worker thread is draining the queue.
    worker: bool,
    /// Runs finished (tests, the probe).
    runs: u64,
}

/// Put `req` in the queue by the rules in the module doc. Pure.
fn place(st: &mut State, req: Request) -> Placed {
    if let Some(r) = st.running.as_mut()
        && r.root == req.root
        && r.whole
        && !req.changed
    {
        r.progress.extend(req.progress);
        r.done.extend(req.done);
        return Placed::Attached;
    }
    if let Some(i) = st.queue.iter().position(|j| j.root == req.root) {
        let front = req.source == Source::Open;
        st.queue[i].merge(req);
        if front
            && i > 0
            && let Some(j) = st.queue.remove(i)
        {
            st.queue.push_front(j);
        }
        return Placed::Merged;
    }
    let job = Job::from(req);
    if job.opened {
        st.queue.push_front(job);
        Placed::Front
    } else {
        st.queue.push_back(job);
        Placed::Queued
    }
}

/// The server's index queue (`Services::index_queue`).
pub struct IndexQueue {
    state: Mutex<State>,
    runner: Runner,
}

impl IndexQueue {
    /// A queue whose jobs `runner` runs.
    pub fn new(runner: Runner) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            runner,
        })
    }

    /// A queue over `index` (see [`index_runner`]).
    pub fn for_index(index: Arc<Index>, hook: Option<RunHook>) -> Arc<Self> {
        Self::new(index_runner(index, hook))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queue `req` (its root canonical first) and start the worker when
    /// none runs. Never blocks on a run: a lock and maybe a thread spawn.
    pub fn push(self: &Arc<Self>, mut req: Request) -> Placed {
        req.root = canonical_root(&req.root);
        let mut st = self.lock();
        let placed = place(&mut st, req);
        if !st.worker && !st.queue.is_empty() {
            st.worker = true;
            drop(st);
            let me = self.clone();
            let spawned = std::thread::Builder::new()
                .name("kludge-index".into())
                .spawn(move || {
                    kludge_tab_api::qos::background_work();
                    me.work();
                });
            if spawned.is_err() {
                self.lock().worker = false;
            }
        }
        placed
    }

    /// Queue `req` and wait for its result (a worker thread only: the
    /// upgrade pass, `!index`, the server's `KgIndex`).
    pub fn run_blocking(self: &Arc<Self>, req: Request) -> Result<IndexStats, String> {
        let (tx, rx) = mpsc::channel();
        self.push(req.with_done(tx));
        rx.recv()
            .unwrap_or_else(|_| Err("the index queue dropped the run".into()))
    }

    fn work(self: Arc<Self>) {
        loop {
            let spec = {
                let mut st = self.lock();
                let Some(job) = st.queue.pop_front() else {
                    st.worker = false;
                    return;
                };
                let spec = job.spec();
                st.running = Some(Running {
                    root: job.root,
                    source: job.source,
                    whole: job.paths.is_none(),
                    progress: job.progress,
                    done: job.done,
                });
                spec
            };
            let me = self.clone();
            let progress = move |p: IndexProgress| {
                let fns = me
                    .lock()
                    .running
                    .as_ref()
                    .map(|r| r.progress.clone())
                    .unwrap_or_default();
                for f in fns {
                    f(p);
                }
            };
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.runner)(&spec, &progress)
            }))
            .unwrap_or_else(|_| Err("the index run panicked".into()));
            let done = {
                let mut st = self.lock();
                st.runs += 1;
                st.running.take().map(|r| r.done).unwrap_or_default()
            };
            for d in done {
                let _ = d.send(res.clone());
            }
        }
    }

    /// Jobs waiting (not the one running).
    pub fn queued(&self) -> usize {
        self.lock().queue.len()
    }

    /// Whether a run is in flight or waiting.
    #[cfg(test)]
    pub fn busy(&self) -> bool {
        let st = self.lock();
        st.running.is_some() || !st.queue.is_empty()
    }

    /// ` (N queued)` while jobs wait, else empty: the upgrade pass's line
    /// ends with it.
    pub fn queued_tail(&self) -> String {
        match self.queued() {
            0 => String::new(),
            n => format!(" ({n} queued)"),
        }
    }

    /// The status row's line for a run this queue shows itself (an Editor
    /// open, `!index`, the modal's `i`, the CLI; a watcher batch only while
    /// others wait): `index: api (2 queued)`. The upgrade pass's runs show
    /// its own line ([`IndexQueue::queued_tail`]).
    pub fn notice(&self) -> Option<String> {
        let st = self.lock();
        let r = st.running.as_ref()?;
        let n = st.queue.len();
        if r.source == Source::Upgrade || (r.source == Source::Watch && n == 0) {
            return None;
        }
        let name = r
            .root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| r.root.display().to_string());
        Some(match n {
            0 => format!("index: {name}"),
            n => format!("index: {name} ({n} queued)"),
        })
    }

    /// Runs finished so far.
    #[cfg(test)]
    pub fn runs(&self) -> u64 {
        self.lock().runs
    }

    /// The queued roots in order (tests).
    #[cfg(test)]
    pub fn queued_roots(&self) -> Vec<PathBuf> {
        self.lock().queue.iter().map(|j| j.root.clone()).collect()
    }
}

/// The production runner: the root's pass (`Index::index_repo_with_progress`
/// - kludge-kg has no path-level entry point yet, and the pass re-cuts
/// only what changed), the commit it indexed recorded for a git root
/// (`Index::set_indexed_head`, read before the run so a checkout during it
/// is not taken as indexed), then the hook when a batch touched a manifest.
pub fn index_runner(index: Arc<Index>, hook: Option<RunHook>) -> Runner {
    Arc::new(move |spec: &RunSpec, progress: &dyn Fn(IndexProgress)| {
        let head = git_head(&spec.root);
        let res = index.index_repo_with_progress(&spec.root, progress);
        if res.is_ok() {
            if let Some(h) = head {
                let _ = index.set_indexed_head(&spec.root, &h);
            }
            if spec.manifest
                && let Some(h) = &hook
            {
                h(&index);
            }
        }
        res
    })
}

/// The commit checked out in `root`, read from the files git keeps (no
/// process): `.git/HEAD`, the ref it names, else `packed-refs`; a
/// worktree's or submodule's `.git` file is followed (`gitdir:`, its
/// `commondir` for the shared refs). `None` for a root with no `.git` of
/// its own, an unborn branch or anything unreadable. A few small reads:
/// a worker only. (kludge-kg's `hub::git_head` reads the same; one of the
/// two goes at the merge.)
pub fn git_head(root: &Path) -> Option<String> {
    let dot = root.join(".git");
    let gitdir = if dot.is_dir() {
        dot
    } else {
        let text = std::fs::read_to_string(&dot).ok()?;
        let rel = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
        root.join(rel)
    };
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(c) => gitdir.join(c.trim()),
        Err(_) => gitdir.clone(),
    };
    let head = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(name) = head.strip_prefix("ref:").map(str::trim) else {
        return is_oid(head).then(|| head.to_string());
    };
    for dir in [&gitdir, &common] {
        if let Ok(oid) = std::fs::read_to_string(dir.join(name)) {
            let oid = oid.trim();
            if is_oid(oid) {
                return Some(oid.to_string());
            }
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (oid, r) = l.split_once(' ')?;
        (r.trim() == name && is_oid(oid)).then(|| oid.to_string())
    })
}

/// A full object id (SHA-1 or SHA-256 hex).
fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether a watcher event touched a manifest the hub reads
/// (`kludge_kg::manifests::is_manifest`: `pyproject.toml`, `Cargo.toml`,
/// `package.json`, `go.mod`, `requirements*.txt`).
pub fn touches_manifest(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(kludge_kg::manifests::is_manifest)
    })
}

/// The walk's rules for one watcher batch: which changed paths a run
/// would look at. Reads the ignore files once per batch (a worker).
pub struct PathFilter<'a> {
    /// The root as given and canonical (FSEvents reports `/private/var`
    /// for `/var`).
    roots: Vec<PathBuf>,
    index: &'a Index,
    excludes: kludge_kg::walk::Excludes,
    gitignore: bool,
    /// `.gitignore` per directory (root-relative), read on first use.
    ignores: HashMap<PathBuf, Option<Gitignore>>,
}

impl<'a> PathFilter<'a> {
    /// The rules for `root` as `index` walks it.
    pub fn load(root: &Path, index: &'a Index) -> Self {
        let canon = canonical_root(root);
        let mut roots = vec![root.to_path_buf()];
        if canon != root {
            roots.push(canon);
        }
        Self {
            excludes: kludge_kg::walk::Excludes::load(root, &index.search_exclude()),
            gitignore: index.respects_gitignore(),
            roots,
            index,
            ignores: HashMap::new(),
        }
    }

    /// `abs` relative to the root when a run would look at it, else `None`.
    pub fn keep(&mut self, abs: &Path) -> Option<PathBuf> {
        let (base, rel) = self.roots.iter().find_map(|r| {
            abs.strip_prefix(r)
                .ok()
                .map(|rel| (r.clone(), rel.to_path_buf()))
        })?;
        if rel.as_os_str().is_empty() || rel.components().any(|c| c.as_os_str() == ".git") {
            return None;
        }
        if self.index.skips_rel(&rel.to_string_lossy()) {
            return None;
        }
        let is_dir = abs.is_dir();
        if self.excludes.is_excluded(&rel, is_dir) {
            return None;
        }
        if self.gitignore && self.git_ignored(&base, &rel, is_dir) {
            return None;
        }
        Some(rel)
    }

    /// The deepest `.gitignore` with a say decides (a whitelist there
    /// wins), up to the root's, which also reads `.git/info/exclude`.
    fn git_ignored(&mut self, base: &Path, rel: &Path, is_dir: bool) -> bool {
        let mut dirs = vec![PathBuf::new()];
        if let Some(parent) = rel.parent() {
            let mut acc = PathBuf::new();
            for c in parent.components() {
                acc.push(c);
                dirs.push(acc.clone());
            }
        }
        for d in dirs.iter().rev() {
            let gi = self.ignores.entry(d.clone()).or_insert_with(|| {
                let dir = base.join(d);
                let mut b = GitignoreBuilder::new(&dir);
                let mut any = false;
                for f in [dir.join(".gitignore"), dir.join(".git/info/exclude")] {
                    if f.is_file() && b.add(&f).is_none() {
                        any = true;
                    }
                }
                any.then(|| b.build().ok()).flatten()
            });
            let Some(gi) = gi else { continue };
            let Ok(sub) = rel.strip_prefix(d) else {
                continue;
            };
            let m = gi.matched_path_or_any_parents(sub, is_dir);
            if m.is_ignore() {
                return true;
            }
            if m.is_whitelist() {
                return false;
            }
        }
        false
    }
}

/// The request a watcher batch makes: its paths a run would look at,
/// sorted and deduped; `None` when none survives (nothing is queued).
pub fn batch_request(root: &Path, events: &[PathBuf], index: &Index) -> Option<Request> {
    let mut filter = PathFilter::load(root, index);
    let kept: BTreeSet<PathBuf> = events.iter().filter_map(|p| filter.keep(p)).collect();
    if kept.is_empty() {
        return None;
    }
    let manifest = touches_manifest(&kept.iter().cloned().collect::<Vec<_>>());
    Some(
        Request::new(root.to_path_buf(), Source::Watch)
            .with_paths(kept.into_iter().collect(), manifest),
    )
}

/// What a running watcher is kept by: dropping it stops the watcher.
pub type WatchHandle = Box<dyn Send>;
/// Starts the watcher of one root (`None`: it could not start).
pub type Starter = Arc<dyn Fn(&Path) -> Option<WatchHandle> + Send + Sync>;

#[derive(Default)]
struct WatchState {
    /// Per session (a [`RootHold`] id): the root its Editor works in.
    holders: HashMap<u64, PathBuf>,
    /// Roots asked to be indexed (`IndexProject`): only these are watched.
    indexable: HashSet<PathBuf>,
    live: HashMap<PathBuf, WatchHandle>,
}

/// The save watchers: one per root some session holds and that was asked
/// to be indexed (`Services::watchers`).
pub struct RootWatchers {
    state: Mutex<WatchState>,
    start: Starter,
    next_id: AtomicU64,
}

impl RootWatchers {
    /// Watchers started by `start`.
    pub fn new(start: Starter) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WatchState::default()),
            start,
            next_id: AtomicU64::new(1),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A session's hold, holding nothing yet.
    pub fn hold(self: &Arc<Self>) -> RootHold {
        RootHold {
            watchers: self.clone(),
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            raw: None,
        }
    }

    /// `root` was asked to be indexed: watch it while a session holds it.
    pub fn mark_indexable(&self, root: &Path) {
        let root = canonical_root(root);
        let mut st = self.lock();
        if st.indexable.insert(root.clone()) {
            self.sync(&mut st, &root);
        }
    }

    fn set(&self, id: u64, root: Option<PathBuf>) {
        let mut st = self.lock();
        let old = match root {
            Some(r) => st.holders.insert(id, r.clone()),
            None => st.holders.remove(&id),
        };
        let new = st.holders.get(&id).cloned();
        for r in [old, new].into_iter().flatten() {
            self.sync(&mut st, &r);
        }
    }

    /// Start or stop `root`'s watcher to match its holders. Under the
    /// lock: a start spawns a thread, a stop sends on a channel.
    fn sync(&self, st: &mut WatchState, root: &Path) {
        let want = st.indexable.contains(root) && st.holders.values().any(|r| r == root);
        if want && !st.live.contains_key(root) {
            if let Some(h) = (self.start)(root) {
                st.live.insert(root.to_path_buf(), h);
            }
        } else if !want {
            st.live.remove(root);
        }
    }

    /// The roots watched now, sorted.
    #[cfg(test)]
    pub fn watched(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.lock().live.keys().cloned().collect();
        v.sort();
        v
    }
}

/// One session's hold on the root its Editor works in. Set every loop;
/// dropping it (the session ends) lets the root go.
pub struct RootHold {
    watchers: Arc<RootWatchers>,
    id: u64,
    /// The root as last set (compared before any canonicalising).
    raw: Option<PathBuf>,
}

impl RootHold {
    /// This session's Editor now works in `root` (`None`: no project).
    /// Cheap when it did not move: a compare.
    pub fn set(&mut self, root: Option<PathBuf>) {
        if self.raw == root {
            return;
        }
        let canon = root.as_deref().map(canonical_root);
        self.raw = root;
        self.watchers.set(self.id, canon);
    }
}

impl Drop for RootHold {
    fn drop(&mut self) {
        self.watchers.set(self.id, None);
    }
}

enum WatchMsg {
    Paths(Vec<PathBuf>),
    Stop,
}

/// Sends `Stop` to its watcher's thread when dropped.
struct StopOnDrop(mpsc::Sender<WatchMsg>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(WatchMsg::Stop);
    }
}

/// The production [`Starter`]: a `kludge-watch` thread (at `UTILITY`)
/// owning a recursive `notify` watcher on the root; data-changing events
/// settle for [`QUIET`] (at most [`MAX_BATCH`]), then [`batch_request`]
/// queues what a run would look at.
pub fn notify_starter(index: Arc<Index>, queue: Arc<IndexQueue>) -> Starter {
    Arc::new(move |root: &Path| {
        let (tx, rx) = mpsc::channel::<WatchMsg>();
        let events = tx.clone();
        let root = root.to_path_buf();
        let index = index.clone();
        let queue = queue.clone();
        std::thread::Builder::new()
            .name("kludge-watch".into())
            .spawn(move || {
                kludge_tab_api::qos::background_work();
                use notify::{EventKind, RecursiveMode, Watcher};
                let watcher =
                    notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                        if let Ok(ev) = res
                            && matches!(
                                ev.kind,
                                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                            )
                        {
                            let _ = events.send(WatchMsg::Paths(ev.paths));
                        }
                    });
                let mut watcher = match watcher {
                    Ok(w) => w,
                    Err(e) => {
                        eprintln!("kludge server: file watcher for {}: {e}", root.display());
                        return;
                    }
                };
                if let Err(e) = watcher.watch(&root, RecursiveMode::Recursive) {
                    eprintln!("kludge server: file watcher for {}: {e}", root.display());
                    return;
                }
                debounce(&rx, &root, &index, &queue);
                drop(watcher);
            })
            .ok()?;
        Some(Box::new(StopOnDrop(tx)) as WatchHandle)
    })
}

/// Collect events until [`QUIET`] passes with none (or [`MAX_BATCH`]
/// since the first), then queue the batch; until `Stop` (or every sender
/// gone).
fn debounce(rx: &mpsc::Receiver<WatchMsg>, root: &Path, index: &Index, queue: &Arc<IndexQueue>) {
    loop {
        let mut batch = match rx.recv() {
            Ok(WatchMsg::Paths(p)) => p,
            _ => return,
        };
        let cap = std::time::Instant::now() + MAX_BATCH;
        loop {
            let left = cap.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            match rx.recv_timeout(QUIET.min(left)) {
                Ok(WatchMsg::Paths(p)) => batch.extend(p),
                Ok(WatchMsg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        if let Some(req) = batch_request(root, &batch, index) {
            queue.push(req);
        }
    }
}

#[cfg(test)]
#[path = "index_queue_tests.rs"]
mod tests;
