//! Unreleased: nothing is held for more than a day ("we should not be
//! holding on for things more than a day", the user). The daemon runs for
//! weeks with the panel hidden, so what a source keeps for convenience
//! (levels loaded, details, finished runs, listings, interned names) gets
//! a size bound and an age rule:
//!
//! - **The sweep** (`Source::sweep`): once an hour, also while the panel
//!   is hidden (eframe then runs `App::logic` only: no pass, no paint),
//!   whatever a source has not used for `UNUSED` (24 h) goes; finished
//!   runs are also capped at `MAX_RUNS`, the oldest first.
//! - **Values** (`Source::forget_values`): a listing's values (a
//!   profile's, a project's env) go `VALUES_HOLD` after the panel hid.
//! - **The arenas** (`Arena`): a tree source's nodes are freed once
//!   nothing reaches them (`Source::compact`, when the source opens and
//!   at each sweep).
//!
//! What the panel shows is never swept: `InUse` carries the rows shown,
//! the open detail and a tucked or set-aside view's, and a run still
//! running stays whatever its age. The user's content is not touched:
//! clipboard history, pins, notes and secrets are not caches.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::{Index, IndexMut};
use std::time::{Duration, Instant};

/// Unused this long, released.
pub const UNUSED: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the sweep runs.
pub const EVERY: Duration = Duration::from_secs(60 * 60);

/// How long after the panel hid a listing's values stay.
pub const VALUES_HOLD: Duration = Duration::from_secs(5 * 60);

/// Finished runs kept per source, the newest.
pub const MAX_RUNS: usize = 32;

/// Nodes an arena may gain over its live count before opening the source
/// compacts it.
pub const COMPACT_SLACK: usize = 512;

/// What the panel holds of one source: the rows it shows (at the root's
/// search or in the source), the open detail, a tucked or set-aside
/// view's level, rows and detail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    /// Row ids (a detail's included).
    pub ids: HashSet<u64>,
    /// The levels shown (a tree's path from its top), and each row's
    /// level below them (the path a row's `child` opens).
    pub paths: Vec<Vec<usize>>,
}

impl InUse {
    pub fn holds(&self, id: u64) -> bool {
        self.ids.contains(&id)
    }

    /// Whether nothing of the source is held (it may be rebuilt freely).
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.paths.is_empty()
    }

    /// Whether the panel holds a level at or below the child `c` of the
    /// top (Repos' targets, Artifactory's packages).
    pub fn holds_top(&self, c: usize) -> bool {
        self.paths.iter().any(|p| p.first() == Some(&c))
    }
}

/// Whether `at` was longer ago than `UNUSED` at `now`.
pub fn stale(at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(at) > UNUSED
}

/// Finished runs: those started more than `UNUSED` ago go, then the
/// oldest past `MAX_RUNS`. A run still running, or kept (viewed, held by
/// the panel), stays and is not counted.
pub fn prune_runs<K: Clone + Eq + std::hash::Hash, R>(
    runs: &mut HashMap<K, R>,
    now: Instant,
    since: impl Fn(&R) -> Instant,
    keep: impl Fn(&K, &R) -> bool,
) -> usize {
    let before = runs.len();
    runs.retain(|k, r| keep(k, r) || !stale(since(r), now));
    let mut done: Vec<(Instant, K)> = runs
        .iter()
        .filter(|(k, r)| !keep(k, r))
        .map(|(k, r)| (since(r), k.clone()))
        .collect();
    if done.len() > MAX_RUNS {
        done.sort_by_key(|(at, _)| *at);
        let over = done.len() - MAX_RUNS;
        for (_, k) in done.into_iter().take(over) {
            runs.remove(&k);
        }
    }
    before - runs.len()
}

/// A hasher for small integer keys (node ids): one multiply.
#[derive(Default)]
pub struct IdHash(u64);

impl Hasher for IdHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

pub type IdMap<V> = HashMap<usize, V, BuildHasherDefault<IdHash>>;

/// A tree source's nodes by id. Ids are handed out in order and never
/// again, so a freed node's id can only miss: it never names another
/// node. `get` says None for it; indexing gives `gone` (and a write
/// lands in a scratch node), counted in `misses`, so a row a level
/// dropped shows nothing rather than another row's text.
pub struct Arena<T> {
    map: IdMap<T>,
    next: usize,
    gone: T,
    scratch: T,
    misses: Cell<u64>,
}

impl<T: Clone> Arena<T> {
    pub fn new(gone: T) -> Arena<T> {
        Arena {
            map: IdMap::default(),
            next: 0,
            scratch: gone.clone(),
            gone,
            misses: Cell::new(0),
        }
    }

    pub fn push(&mut self, v: T) -> usize {
        let id = self.next;
        self.next += 1;
        self.map.insert(id, v);
        id
    }

    pub fn get(&self, id: usize) -> Option<&T> {
        self.map.get(&id)
    }

    pub fn get_mut(&mut self, id: usize) -> Option<&mut T> {
        self.map.get_mut(&id)
    }

    pub fn contains(&self, id: usize) -> bool {
        self.map.contains_key(&id)
    }

    /// Nodes alive.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[allow(dead_code)] // clippy's len_without_is_empty
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Ids handed out so far (alive or freed).
    #[allow(dead_code)] // the tests'
    pub fn made(&self) -> usize {
        self.next
    }

    /// Reads and writes of a freed id so far.
    #[allow(dead_code)] // the tests'
    pub fn misses(&self) -> u64 {
        self.misses.get()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.map.iter().map(|(k, v)| (*k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        self.map.iter_mut().map(|(k, v)| (*k, v))
    }

    /// Free every node `keep` says no to; how many went. The map's room
    /// shrinks once it is mostly empty.
    pub fn retain(&mut self, keep: impl Fn(usize) -> bool) -> usize {
        let before = self.map.len();
        self.map.retain(|k, _| keep(*k));
        if self.map.capacity() > 64 && self.map.capacity() > 4 * self.map.len() {
            self.map.shrink_to_fit();
        }
        before - self.map.len()
    }
}

impl<T: Clone> Index<usize> for Arena<T> {
    type Output = T;
    fn index(&self, id: usize) -> &T {
        match self.map.get(&id) {
            Some(v) => v,
            None => {
                self.misses.set(self.misses.get() + 1);
                &self.gone
            }
        }
    }
}

impl<T: Clone> IndexMut<usize> for Arena<T> {
    fn index_mut(&mut self, id: usize) -> &mut T {
        if self.map.contains_key(&id) {
            return self.map.get_mut(&id).expect("checked");
        }
        self.misses.set(self.misses.get() + 1);
        self.scratch = self.gone.clone();
        &mut self.scratch
    }
}

/// The nodes reachable from `roots`, following `edges` (a node's kids,
/// the ids its item names, what a map keeps under it).
pub fn reach(
    roots: impl IntoIterator<Item = usize>,
    edges: impl Fn(usize, &mut Vec<usize>),
) -> HashSet<usize> {
    let mut seen: HashSet<usize> = HashSet::new();
    let mut todo: Vec<usize> = roots.into_iter().collect();
    let mut out = Vec::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(n) {
            continue;
        }
        out.clear();
        edges(n, &mut out);
        todo.extend(out.iter().copied().filter(|c| !seen.contains(c)));
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_freed_id_is_never_handed_out_again_and_reads_as_gone() {
        let mut a: Arena<String> = Arena::new("gone".into());
        let x = a.push("x".into());
        let y = a.push("y".into());
        assert_eq!(a.retain(|id| id != x), 1);
        let z = a.push("z".into());
        assert!(z != x && z != y);
        assert_eq!(a.get(x), None);
        assert_eq!(a.misses(), 0);
        assert_eq!(a[x], "gone");
        a[x] = "written".into();
        assert_eq!(a[x], "gone", "a write to a freed id lands nowhere");
        assert_eq!(a.misses(), 3);
        assert_eq!((a.len(), a.made()), (2, 3));
    }

    #[test]
    fn reach_follows_edges_once() {
        let kids: HashMap<usize, Vec<usize>> = [(0, vec![1, 2]), (1, vec![3]), (3, vec![0])]
            .into_iter()
            .collect();
        let r = reach([0], |n, out| out.extend(kids.get(&n).into_iter().flatten()));
        let mut v: Vec<usize> = r.into_iter().collect();
        v.sort();
        assert_eq!(v, [0, 1, 2, 3]);
    }

    #[test]
    fn finished_runs_go_after_a_day_and_past_the_cap_the_oldest_first() {
        let t0 = Instant::now();
        // (started, running)
        let mut runs: HashMap<usize, (Instant, bool)> = HashMap::new();
        for i in 0..(MAX_RUNS + 10) {
            runs.insert(i, (t0 + Duration::from_secs(i as u64), false));
        }
        runs.insert(1000, (t0, true));
        let gone = prune_runs(
            &mut runs,
            t0 + Duration::from_secs(100),
            |r| r.0,
            |_, r| r.1,
        );
        assert_eq!(gone, 10);
        assert!(runs.contains_key(&1000), "a running run stays");
        assert!(
            !runs.contains_key(&0) && runs.contains_key(&10),
            "the oldest went"
        );
        // A day on: every finished run goes, the running one stays.
        let later = t0 + UNUSED + Duration::from_secs(1000);
        prune_runs(&mut runs, later, |r| r.0, |_, r| r.1);
        assert_eq!(runs.keys().copied().collect::<Vec<_>>(), [1000]);
    }
}
