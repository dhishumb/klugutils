//! A lazily-loaded, idle-unloaded in-process model.
//!
//! The bundled ONNX embedder costs ~240 MB and a thread per core once
//! loaded, and most sessions never need it. So nothing is loaded at
//! construction: the first `embed()` starts a load on a dedicated
//! thread, callers wait on it asynchronously, and a reaper drops the
//! model again after `idle` without use. A caller that must not wait
//! (anything under the chat lock, the help modal) reads [`ModelState`]
//! or calls [`LazyModel::begin_load`] instead.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// A loaded, blocking embedder. `embed` runs on a blocking-pool thread.
pub trait LocalModel: Send + Sync {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String>;
}

/// Builds a [`LocalModel`]. Runs on its own thread; may take seconds.
pub type Loader = Arc<dyn Fn() -> Result<Arc<dyn LocalModel>, String> + Send + Sync>;

/// Where "now" comes from: [`system_clock`] in the product, a clock the
/// test moves otherwise.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// `Instant::now`.
pub fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

/// How long a failed load stays failed: the next explicit use after this
/// tries again (an ORT hiccup must not need a server restart).
pub const RETRY_FAILED_AFTER: Duration = Duration::from_secs(60);

/// Where an in-process model is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// The backend holds no model (HTTP backends) — nothing to load.
    NoModel,
    /// Not in memory; the next embed loads it.
    Unloaded,
    /// A load is in progress.
    Loading,
    /// In memory; embeds run straight away.
    Resident,
    /// The last load failed; embeds return its error until
    /// [`RETRY_FAILED_AFTER`] has passed, then the next use loads again.
    Failed,
}

enum Slot {
    Unloaded,
    Loading,
    Resident(Arc<dyn LocalModel>),
    /// The error, and when it happened.
    Failed(String, Instant),
}

/// A model slot shared by every consumer of one `EmbeddingClient`.
pub struct LazyModel {
    label: String,
    loader: Loader,
    slot: Mutex<Slot>,
    loaded: Notify,
    last_used: Mutex<Instant>,
    /// `Duration::ZERO` keeps the model resident once loaded.
    idle: Duration,
    loads: std::sync::atomic::AtomicU32,
    clock: Clock,
}

impl LazyModel {
    pub fn new(label: impl Into<String>, loader: Loader, idle: Duration) -> Arc<Self> {
        Self::with_clock(label, loader, idle, system_clock())
    }

    /// [`LazyModel::new`] reading time from `clock` (the failed-load
    /// retry's clock; the idle reaper is handed its `now`).
    pub fn with_clock(
        label: impl Into<String>,
        loader: Loader,
        idle: Duration,
        clock: Clock,
    ) -> Arc<Self> {
        Arc::new(Self {
            label: label.into(),
            loader,
            slot: Mutex::new(Slot::Unloaded),
            loaded: Notify::new(),
            last_used: Mutex::new(Instant::now()),
            idle,
            loads: std::sync::atomic::AtomicU32::new(0),
            clock,
        })
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub fn state(&self) -> ModelState {
        match &*self.slot() {
            Slot::Unloaded => ModelState::Unloaded,
            Slot::Loading => ModelState::Loading,
            Slot::Resident(_) => ModelState::Resident,
            Slot::Failed(..) => ModelState::Failed,
        }
    }

    /// The error the last load failed with, while the slot is `Failed`.
    pub fn failure(&self) -> Option<String> {
        match &*self.slot() {
            Slot::Failed(e, _) => Some(e.clone()),
            _ => None,
        }
    }

    /// Time since the last embed call (or since construction).
    pub fn last_used_age(&self) -> Duration {
        self.last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    /// How many loads have completed successfully — tests assert on it.
    pub fn load_count(&self) -> u32 {
        self.loads.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Start a load if nothing is loaded or loading - or the last load
    /// failed more than [`RETRY_FAILED_AFTER`] ago. Never blocks.
    pub fn begin_load(self: &Arc<Self>) -> ModelState {
        let mut slot = self.slot();
        let retry = matches!(&*slot, Slot::Failed(_, at)
            if (self.clock)().saturating_duration_since(*at) >= RETRY_FAILED_AFTER);
        match &*slot {
            Slot::Unloaded => {}
            Slot::Failed(..) if retry => {}
            Slot::Loading => return ModelState::Loading,
            Slot::Resident(_) => return ModelState::Resident,
            Slot::Failed(..) => return ModelState::Failed,
        }
        *slot = Slot::Loading;
        drop(slot);
        self.spawn_load();
        ModelState::Loading
    }

    /// The load runs on its own thread rather than a tokio worker: it is
    /// seconds of file reads and ONNX graph optimisation, and it must
    /// finish (and publish) even if the caller that started it is gone.
    fn spawn_load(self: &Arc<Self>) {
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("kludge-embed-load".into())
            .spawn(move || {
                let started = Instant::now();
                let res = (me.loader)();
                let mut slot = me.slot();
                *slot = match res {
                    Ok(m) => {
                        me.loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        log(&format!(
                            "embeddings: loaded {} ({} ms)",
                            me.label,
                            started.elapsed().as_millis()
                        ));
                        Slot::Resident(m)
                    }
                    Err(e) => {
                        log(&format!("embeddings: loading {} failed: {e}", me.label));
                        Slot::Failed(e, (me.clock)())
                    }
                };
                drop(slot);
                me.touch();
                me.loaded.notify_waiters();
            });
        if let Err(e) = spawned {
            *self.slot() = Slot::Failed(format!("spawn embed loader: {e}"), (self.clock)());
            self.loaded.notify_waiters();
        }
    }

    /// The model if it is in memory right now; never starts a load.
    pub fn resident(&self) -> Option<Arc<dyn LocalModel>> {
        match &*self.slot() {
            Slot::Resident(m) => Some(m.clone()),
            _ => None,
        }
    }

    /// The model, loading it first if needed. Waits asynchronously —
    /// never call this where waiting is not allowed.
    pub async fn acquire(self: &Arc<Self>) -> Result<Arc<dyn LocalModel>, String> {
        loop {
            // Register for the wake-up *before* reading the slot, so a
            // load that finishes in between can't be missed.
            let notified = self.loaded.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.begin_load() {
                ModelState::Resident => {
                    if let Some(m) = self.resident() {
                        return Ok(m);
                    }
                    // Unloaded between the two reads; go round again.
                }
                ModelState::Failed => {
                    if let Slot::Failed(e, _) = &*self.slot() {
                        return Err(e.clone());
                    }
                }
                _ => notified.await,
            }
        }
    }

    /// Embed through the model, loading it if needed.
    pub async fn embed(self: &Arc<Self>, text: &str) -> Result<Vec<f32>, String> {
        let model = self.acquire().await?;
        self.touch();
        let owned = text.to_string();
        let out = tokio::task::spawn_blocking(move || model.embed(&owned))
            .await
            .map_err(|e| format!("embed task: {e}"))?;
        self.touch();
        out
    }

    /// Embed only if the model is already resident. Never loads.
    pub async fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        let Some(model) = self.resident() else {
            return Err(NOT_RESIDENT.into());
        };
        self.touch();
        let owned = text.to_string();
        let out = tokio::task::spawn_blocking(move || model.embed(&owned))
            .await
            .map_err(|e| format!("embed task: {e}"))?;
        self.touch();
        out
    }

    /// Drop the model if it has sat unused for longer than `idle` as of
    /// `now`. Returns true when it unloaded. An embed already running
    /// holds its own reference and finishes normally.
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        if self.idle.is_zero() {
            return false;
        }
        let last = *self.last_used.lock().unwrap_or_else(|e| e.into_inner());
        let idle_for = now.saturating_duration_since(last);
        if idle_for <= self.idle {
            return false;
        }
        let mut slot = self.slot();
        if !matches!(&*slot, Slot::Resident(_)) {
            return false;
        }
        *slot = Slot::Unloaded;
        drop(slot);
        log(&format!(
            "embeddings: unloaded {} (idle {} s)",
            self.label,
            idle_for.as_secs()
        ));
        true
    }
}

/// Error text `embed_if_resident` returns when nothing is loaded.
pub const NOT_RESIDENT: &str = "embedding model not resident";

/// One line to the server log. Under the daemon stderr *is* the log;
/// in standalone mode it is the terminal the TUI owns, so stay quiet.
pub(crate) fn log(msg: &str) {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() {
        eprintln!("{msg}");
    }
}

/// Test double: "loads" after `delay`, then embeds by hashing bytes into
/// a small vector. Deterministic, so cosine ranking is stable.
pub struct FakeModel {
    dims: usize,
}

impl LocalModel for FakeModel {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut v = vec![0f32; self.dims];
        for (i, b) in text.bytes().enumerate() {
            v[(b as usize + i) % self.dims] += 1.0;
        }
        Ok(v)
    }
}

/// Loader for [`FakeModel`], sleeping `delay` to stand in for a real load.
pub fn fake_loader(delay: Duration, dims: usize) -> Loader {
    Arc::new(move || {
        std::thread::sleep(delay);
        Ok(Arc::new(FakeModel { dims: dims.max(1) }) as Arc<dyn LocalModel>)
    })
}

/// What a [`gated_loader`]'s load waits on: it finishes once
/// [`LoadGate::open`] is called, so a test holds a load in flight for
/// as long as it checks things instead of racing a sleep. A gate never
/// opened lets the load finish after 60 s (a hang-catcher).
#[derive(Clone, Default)]
pub struct LoadGate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl LoadGate {
    /// Let the held load finish.
    pub fn open(&self) {
        let (open, cv) = &*self.0;
        *open.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
    }

    fn wait(&self) {
        let (open, cv) = &*self.0;
        let guard = open.lock().unwrap_or_else(|e| e.into_inner());
        let _ = cv.wait_timeout_while(guard, Duration::from_secs(60), |open| !*open);
    }
}

/// Loader for [`FakeModel`] that finishes only once `gate` opens.
pub fn gated_loader(gate: LoadGate, dims: usize) -> Loader {
    Arc::new(move || {
        gate.wait();
        Ok(Arc::new(FakeModel { dims: dims.max(1) }) as Arc<dyn LocalModel>)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn nothing_loads_until_the_first_embed() {
        let m = LazyModel::new(
            "fake",
            fake_loader(Duration::ZERO, 8),
            Duration::from_secs(60),
        );
        assert_eq!(m.state(), ModelState::Unloaded);
        assert!(m.resident().is_none());
        let v = rt().block_on(m.embed("hello")).unwrap();
        assert_eq!(v.len(), 8);
        assert_eq!(m.state(), ModelState::Resident);
        assert_eq!(m.load_count(), 1);
    }

    #[test]
    fn begin_load_returns_loading_without_blocking() {
        // The load is held until the gate opens: had `begin_load` waited
        // for it, it would return only at the gate's 60 s hang-catcher,
        // with the model resident.
        let gate = LoadGate::default();
        let m = LazyModel::new(
            "fake",
            gated_loader(gate.clone(), 8),
            Duration::from_secs(60),
        );
        assert_eq!(m.begin_load(), ModelState::Loading);
        assert_eq!(m.begin_load(), ModelState::Loading);
        assert_eq!(m.state(), ModelState::Loading, "begin_load must not wait");
        gate.open();
        // Concurrent waiters share the one load.
        let r = rt();
        let (a, b) = r.block_on(async { tokio::join!(m.embed("a"), m.embed("b")) });
        assert!(a.is_ok() && b.is_ok());
        assert_eq!(m.load_count(), 1);
    }

    #[test]
    fn embed_if_resident_never_loads() {
        let m = LazyModel::new(
            "fake",
            fake_loader(Duration::ZERO, 4),
            Duration::from_secs(60),
        );
        let e = rt().block_on(m.embed_if_resident("x")).unwrap_err();
        assert_eq!(e, NOT_RESIDENT);
        assert_eq!(m.state(), ModelState::Unloaded);
        assert_eq!(m.load_count(), 0);
    }

    #[test]
    fn unloads_after_the_idle_interval_and_reloads_on_demand() {
        let m = LazyModel::new(
            "fake",
            fake_loader(Duration::ZERO, 4),
            Duration::from_secs(300),
        );
        let r = rt();
        r.block_on(m.embed("x")).unwrap();
        let now = Instant::now();
        assert!(!m.unload_if_idle(now), "fresh use keeps it");
        assert!(!m.unload_if_idle(now + Duration::from_secs(299)));
        assert!(m.unload_if_idle(now + Duration::from_secs(360)));
        assert_eq!(m.state(), ModelState::Unloaded);
        r.block_on(m.embed("y")).unwrap();
        assert_eq!(m.load_count(), 2);
    }

    #[test]
    fn zero_idle_keeps_it_resident() {
        let m = LazyModel::new("fake", fake_loader(Duration::ZERO, 4), Duration::ZERO);
        rt().block_on(m.embed("x")).unwrap();
        assert!(!m.unload_if_idle(Instant::now() + Duration::from_secs(86_400)));
        assert_eq!(m.state(), ModelState::Resident);
    }

    #[test]
    fn a_failed_load_is_reported_not_retried_forever() {
        let loader: Loader = Arc::new(|| Err("no model.onnx".to_string()));
        let m = LazyModel::new("broken", loader, Duration::from_secs(60));
        let e = rt().block_on(m.embed("x")).unwrap_err();
        assert!(e.contains("no model.onnx"));
        assert_eq!(m.state(), ModelState::Failed);
    }

    /// A failed load stays failed for a minute (every use answers the
    /// error at once, no load), then the next explicit use loads again -
    /// here successfully. The clock is the test's.
    #[test]
    fn a_failed_load_retries_on_use_after_a_minute() {
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let tries = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (f, t) = (fail.clone(), tries.clone());
        let loader: Loader = Arc::new(move || {
            t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if f.load(std::sync::atomic::Ordering::SeqCst) {
                Err("ort: session init failed".to_string())
            } else {
                Ok(Arc::new(FakeModel { dims: 4 }) as Arc<dyn LocalModel>)
            }
        });
        let t0 = Instant::now();
        let now = Arc::new(Mutex::new(t0));
        let n = now.clone();
        let clock: Clock = Arc::new(move || *n.lock().unwrap());
        let m = LazyModel::with_clock("flaky", loader, Duration::ZERO, clock);
        let r = rt();
        assert!(r.block_on(m.embed("x")).is_err());
        assert_eq!(m.state(), ModelState::Failed);
        *now.lock().unwrap() = t0 + Duration::from_secs(59);
        assert!(r.block_on(m.embed("x")).unwrap_err().contains("ort"));
        assert_eq!(m.begin_load(), ModelState::Failed);
        assert_eq!(
            tries.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "no retry yet"
        );
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        *now.lock().unwrap() = t0 + RETRY_FAILED_AFTER;
        assert_eq!(r.block_on(m.embed("x")).unwrap().len(), 4);
        assert_eq!(m.state(), ModelState::Resident);
        assert_eq!(tries.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(m.failure(), None);
    }
}
