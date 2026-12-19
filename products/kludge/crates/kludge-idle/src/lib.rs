//! The long-running server's memory rule: nothing is held for more than
//! a day.
//!
//! `kludge server` runs for weeks. Every long-lived in-memory structure
//! in it gets a **size bound** and an **age rule**: an entry unused for
//! [`MAX_IDLE`] (24 hours) is released by a slow sweep ([`SWEEP_EVERY`],
//! hourly; secrets every [`SECRET_SWEEP_EVERY`]) that costs one compare
//! per tick while idle. The age rule is for memory kept for convenience:
//! it never loses the user's content. An in-memory copy of user content
//! is dropped only when it comes back by itself on the next use (from
//! disk or the store); content that cannot (a dirty buffer, an unsaved
//! conversation) is never dropped by age.
//!
//! The pieces:
//!
//! - [`Clock`]: the time every stamp and sweep reads - the system clock,
//!   or a manual one a test moves ([`Clock::advance`]), so "unused for
//!   25 hours" is a line of a test, not a wait.
//! - [`Every`]: a gate that opens once per period (the hourly sweep).
//! - [`IdleMap`]: a map whose entries carry a last-used stamp, bounded by
//!   count (the least recently used goes first) and swept by age.
//! - [`Sweeper`]: one registry for the server's shared structures; each
//!   registers a job and its period, and the server's background tick
//!   calls [`Sweeper::tick`]. Per-session structures sweep on the
//!   session's own loop (`App::sweep_idle` in kludge-core), gated by an
//!   [`Every`] of their own.
//!
//! std only. Nothing here is Kludge-specific; it could move to
//! klugutils' `shared/` for the other products later.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Unused this long means released.
pub const MAX_IDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the age sweep runs.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// How often expired secrets (tokens, credentials) are swept: within
/// minutes of their expiry, not at the next lookup.
pub const SECRET_SWEEP_EVERY: Duration = Duration::from_secs(5 * 60);

/// The time stamps and sweeps read: the system clock, a manual one (the
/// system clock plus an offset a test moves) or a frozen one (one instant
/// plus that offset). Cloning shares the offset, so a structure and its
/// test see one time.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    /// Nanoseconds added to the base; `None`: the system clock.
    offset: Option<Arc<AtomicU64>>,
    /// The base: `None` is `Instant::now()`, `Some` a frozen instant.
    frozen: Option<Instant>,
}

impl Clock {
    /// The system clock.
    pub fn system() -> Self {
        Self::default()
    }

    /// A clock a test moves with [`Clock::advance`].
    pub fn manual() -> Self {
        Self {
            offset: Some(Arc::new(AtomicU64::new(0))),
            frozen: None,
        }
    }

    /// A clock that stands still until [`Clock::advance`] moves it: every
    /// stamp between two moves is the same instant.
    pub fn frozen() -> Self {
        Self {
            offset: Some(Arc::new(AtomicU64::new(0))),
            frozen: Some(Instant::now()),
        }
    }

    /// Now.
    pub fn now(&self) -> Instant {
        let now = self.frozen.unwrap_or_else(Instant::now);
        match &self.offset {
            None => now,
            Some(o) => now + Duration::from_nanos(o.load(Ordering::Relaxed)),
        }
    }

    /// Move a manual clock forward by `by` (a system clock: nothing).
    pub fn advance(&self, by: Duration) {
        if let Some(o) = &self.offset {
            o.fetch_add(by.as_nanos() as u64, Ordering::Relaxed);
        }
    }
}

/// A gate that opens once per `every`: the first call arms it, a call
/// `every` later opens it (and re-arms). A closed gate is one compare.
#[derive(Clone, Debug)]
pub struct Every {
    every: Duration,
    next: Option<Instant>,
}

impl Every {
    /// A gate opening every `every`.
    pub fn new(every: Duration) -> Self {
        Self { every, next: None }
    }

    /// Whether the period has passed at `now` (and if so, start the next).
    pub fn due(&mut self, now: Instant) -> bool {
        match self.next {
            None => {
                self.next = Some(now + self.every);
                false
            }
            Some(t) if now >= t => {
                self.next = Some(now + self.every);
                true
            }
            Some(_) => false,
        }
    }
}

struct Slot<V> {
    value: V,
    used: Instant,
    /// The map's use counter at the last use: orders uses that share an
    /// `Instant` (a manual clock, a coarse system one).
    seq: u64,
}

/// A map whose entries carry a last-used stamp: at most `cap` entries
/// (inserting past it drops the least recently used), and
/// [`IdleMap::sweep`] drops every entry unused for [`MAX_IDLE`]. `get` /
/// `get_mut` / `insert` count as a use; `peek` does not.
pub struct IdleMap<K, V> {
    map: HashMap<K, Slot<V>>,
    cap: usize,
    clock: Clock,
    uses: u64,
}

impl<K: Eq + Hash + Clone, V> IdleMap<K, V> {
    /// An empty map of at most `cap` entries on the system clock.
    pub fn new(cap: usize) -> Self {
        Self::with_clock(cap, Clock::system())
    }

    /// An empty map of at most `cap` entries on `clock`.
    pub fn with_clock(cap: usize, clock: Clock) -> Self {
        Self {
            map: HashMap::new(),
            cap: cap.max(1),
            clock,
            uses: 0,
        }
    }

    fn stamp(&mut self) -> (Instant, u64) {
        self.uses += 1;
        (self.clock.now(), self.uses)
    }

    /// The entry for `k`, stamped as used now.
    pub fn get<Q>(&mut self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (now, seq) = self.stamp();
        self.map.get_mut(k).map(|s| {
            s.used = now;
            s.seq = seq;
            &s.value
        })
    }

    /// The entry for `k`, mutably, stamped as used now.
    pub fn get_mut<Q>(&mut self, k: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let (now, seq) = self.stamp();
        self.map.get_mut(k).map(|s| {
            s.used = now;
            s.seq = seq;
            &mut s.value
        })
    }

    /// The entry for `k`, not counted as a use.
    pub fn peek<Q>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(k).map(|s| &s.value)
    }

    /// Whether `k` is held (not a use).
    pub fn contains_key<Q>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.contains_key(k)
    }

    /// Keep `v` under `k`, stamped now; past the cap the least recently
    /// used other entry goes. Returns the value `k` held before.
    pub fn insert(&mut self, k: K, v: V) -> Option<V> {
        let (now, seq) = self.stamp();
        let old = self.map.insert(
            k.clone(),
            Slot {
                value: v,
                used: now,
                seq,
            },
        );
        while self.map.len() > self.cap {
            let oldest = self
                .map
                .iter()
                .filter(|(key, _)| **key != k)
                .min_by_key(|(_, s)| (s.used, s.seq))
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.map.remove(&key);
                }
                None => break,
            }
        }
        old.map(|s| s.value)
    }

    /// Drop `k`.
    pub fn remove<Q>(&mut self, k: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.remove(k).map(|s| s.value)
    }

    /// Keep only the entries `f` accepts.
    pub fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        self.map.retain(|k, s| f(k, &mut s.value));
    }

    /// Drop every entry unused for [`MAX_IDLE`]. Returns how many went.
    pub fn sweep(&mut self) -> usize {
        self.sweep_idle_for(MAX_IDLE)
    }

    /// Drop every entry unused for `age`. Returns how many went.
    pub fn sweep_idle_for(&mut self, age: Duration) -> usize {
        let now = self.clock.now();
        let before = self.map.len();
        self.map
            .retain(|_, s| now.saturating_duration_since(s.used) < age);
        before - self.map.len()
    }

    /// Drop everything.
    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// Entries held.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Nothing held.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The most entries held.
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// The clock the stamps read.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

/// What one job of a [`Sweeper`] does on its turn: the entries it
/// released, or `None` when what it sweeps is gone (the job is dropped).
pub type SweepJob = Box<dyn FnMut(Instant) -> Option<usize> + Send>;

struct Job {
    name: &'static str,
    gate: Every,
    run: SweepJob,
}

/// One registry for the server's shared structures: each registers a
/// job with its period; [`Sweeper::tick`] (the server's background tick)
/// runs the ones due. A job holds a `Weak` to its structure and answers
/// `None` once that is gone.
pub struct Sweeper {
    clock: Clock,
    jobs: Mutex<Vec<Job>>,
}

/// One job's turn: its name and the entries it released.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swept {
    pub name: &'static str,
    pub released: usize,
}

impl Default for Sweeper {
    fn default() -> Self {
        Self::new(Clock::system())
    }
}

impl Sweeper {
    /// An empty registry on `clock`.
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            jobs: Mutex::new(Vec::new()),
        }
    }

    /// Run `job` every `every` (first `every` from now).
    pub fn register(
        &self,
        name: &'static str,
        every: Duration,
        job: impl FnMut(Instant) -> Option<usize> + Send + 'static,
    ) {
        let mut gate = Every::new(every);
        gate.due(self.clock.now());
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Job {
                name,
                gate,
                run: Box::new(job),
            });
    }

    /// Run every job that is due now. Returns what each one that ran
    /// released.
    pub fn tick(&self) -> Vec<Swept> {
        let now = self.clock.now();
        self.run(|j| j.gate.due(now), now)
    }

    /// Run every job now, due or not (`kludge server status`, tests).
    pub fn run_all(&self) -> Vec<Swept> {
        let now = self.clock.now();
        self.run(|_| true, now)
    }

    fn run(&self, mut want: impl FnMut(&mut Job) -> bool, now: Instant) -> Vec<Swept> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        jobs.retain_mut(|j| {
            if !want(j) {
                return true;
            }
            match (j.run)(now) {
                Some(released) => {
                    out.push(Swept {
                        name: j.name,
                        released,
                    });
                    true
                }
                None => false,
            }
        });
        out
    }

    /// The registered jobs' names, in order.
    pub fn names(&self) -> Vec<&'static str> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|j| j.name)
            .collect()
    }

    /// The clock the gates read.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn a_manual_clock_moves_and_its_clones_see_it() {
        let c = Clock::manual();
        let c2 = c.clone();
        let t0 = c.now();
        c.advance(25 * HOUR);
        assert!(c2.now() >= t0 + 25 * HOUR);
        let sys = Clock::system();
        let s0 = sys.now();
        sys.advance(25 * HOUR);
        assert!(sys.now() < s0 + HOUR, "the system clock is never moved");
    }

    #[test]
    fn every_opens_once_per_period() {
        let t0 = Instant::now();
        let mut e = Every::new(HOUR);
        assert!(!e.due(t0), "the first call arms");
        assert!(!e.due(t0 + HOUR / 2));
        assert!(e.due(t0 + HOUR));
        assert!(!e.due(t0 + HOUR + HOUR / 2));
        assert!(e.due(t0 + 2 * HOUR));
    }

    /// The age rule: unused for over 24 hours is gone after the sweep, a
    /// used one stays.
    #[test]
    fn the_sweep_drops_what_was_unused_for_a_day() {
        let clock = Clock::manual();
        let mut m: IdleMap<&str, u32> = IdleMap::with_clock(16, clock.clone());
        m.insert("old", 1);
        m.insert("used", 2);
        m.insert("peeked", 3);
        clock.advance(23 * HOUR);
        assert_eq!(m.get(&"used"), Some(&2));
        assert_eq!(m.peek(&"peeked"), Some(&3), "a peek is not a use");
        assert_eq!(m.sweep(), 0, "nothing is a day old yet");
        clock.advance(2 * HOUR);
        assert_eq!(m.sweep(), 2);
        assert!(m.contains_key(&"used"));
        assert!(!m.contains_key(&"old") && !m.contains_key(&"peeked"));
    }

    /// The size bound: past the cap the least recently used goes, never
    /// the one just inserted.
    #[test]
    fn the_cap_holds_after_many_inserts_and_drops_the_least_recently_used() {
        let clock = Clock::manual();
        let mut m: IdleMap<u32, u32> = IdleMap::with_clock(8, clock.clone());
        for i in 0..8 {
            m.insert(i, i);
            clock.advance(Duration::from_secs(1));
        }
        assert_eq!(m.get(&0), Some(&0), "0 is now the most recent");
        clock.advance(Duration::from_secs(1));
        m.insert(100, 100);
        assert_eq!(m.len(), 8);
        assert!(m.contains_key(&0) && m.contains_key(&100));
        assert!(!m.contains_key(&1), "1 was the least recently used");
        for i in 200..1200 {
            m.insert(i, i);
        }
        assert_eq!(m.len(), 8);
        assert!(m.contains_key(&1199));
    }

    /// Uses on one `Instant` (a clock that did not move) still evict in
    /// use order, and a `String` key is looked up by `&str`.
    #[test]
    fn uses_at_one_instant_still_evict_the_least_recent() {
        let clock = Clock::frozen();
        assert_eq!(clock.now(), clock.now(), "a frozen clock stands still");
        let mut m: IdleMap<String, u32> = IdleMap::with_clock(3, clock);
        for i in 0..3 {
            m.insert(format!("k{i}"), i);
        }
        assert_eq!(m.get("k0"), Some(&0));
        m.insert("k3".into(), 3);
        assert!(m.contains_key("k0") && m.contains_key("k3"));
        assert!(!m.contains_key("k1"), "k1 was the least recently used");
        // k4 evicts k2 (k0 was used after it), k5 evicts k0; from then on
        // each insert evicts the oldest of four equal instants and exactly
        // the three newest stay (a guess among the four would be right one
        // time in four, 35 times running).
        m.insert("k4".into(), 4);
        assert!(m.contains_key("k0") && !m.contains_key("k2"));
        for i in 5..40 {
            m.insert(format!("k{i}"), i);
            assert_eq!(m.len(), 3);
            for k in i - 2..=i {
                assert!(
                    m.peek(format!("k{k}").as_str()).is_some(),
                    "k{k} after k{i}"
                );
            }
        }
    }

    #[test]
    fn a_job_runs_when_due_and_is_dropped_with_its_structure() {
        let clock = Clock::manual();
        let sw = Sweeper::new(clock.clone());
        let held: Arc<Mutex<IdleMap<u32, u32>>> =
            Arc::new(Mutex::new(IdleMap::with_clock(4, clock.clone())));
        held.lock().unwrap().insert(1, 1);
        let weak: Weak<Mutex<IdleMap<u32, u32>>> = Arc::downgrade(&held);
        sw.register("map", SWEEP_EVERY, move |_| {
            Some(weak.upgrade()?.lock().unwrap().sweep())
        });
        assert!(sw.tick().is_empty(), "not due yet");
        clock.advance(25 * HOUR);
        assert_eq!(
            sw.tick(),
            vec![Swept {
                name: "map",
                released: 1
            }]
        );
        assert!(sw.tick().is_empty(), "the gate re-armed");
        drop(held);
        assert!(sw.run_all().is_empty());
        assert!(
            sw.names().is_empty(),
            "a job whose structure is gone leaves"
        );
    }
}
