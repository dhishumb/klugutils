//! "Nothing held over a day": the one helper every long-lived map in a
//! long-running earwig uses. An `AgedMap` (crate-internal) has a size
//! bound, and lets go of entries nobody has used for [`UNUSED`] when it is
//! swept. Sweeps are slow (at most every [`SWEEP_EVERY_MS`], from a loop
//! the owner already runs) and the clock is a parameter, so tests move it
//! instead of waiting. [`RecentIds`] is the bounded "seen already" set
//! for id streams.
//!
//! Times are milliseconds ([`Millis`]): wall-clock for the callers that
//! stamp rows with it, or any monotonic count a test chooses. A clock
//! that goes backwards makes entries look fresh, never stale.

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

use crate::model::Millis;

/// An entry unused this long is let go: a window or a proxy can run for
/// days.
pub const UNUSED_MS: Millis = 24 * 60 * 60 * 1000;
/// [`UNUSED_MS`] as a duration.
pub const UNUSED: std::time::Duration = std::time::Duration::from_millis(UNUSED_MS);
/// How often a sweep from a running loop actually runs.
pub const SWEEP_EVERY_MS: Millis = 10 * 60 * 1000;

/// A map with a size bound whose entries go after a day unused.
#[derive(Debug)]
pub(crate) struct AgedMap<K, V> {
    map: HashMap<K, (V, Millis)>,
    cap: usize,
    swept: Option<Millis>,
}

/// An [`AgedMap`] of keys only.
pub(crate) type AgedSet<K> = AgedMap<K, ()>;

impl<K: Eq + Hash + Clone, V> AgedMap<K, V> {
    /// At most `cap` entries (at least one).
    pub(crate) fn new(cap: usize) -> Self {
        AgedMap {
            map: HashMap::new(),
            cap: cap.max(1),
            swept: None,
        }
    }

    fn stale(used: Millis, now: Millis) -> bool {
        now.saturating_sub(used) >= UNUSED_MS
    }

    /// The value, marking it used; `None` (and gone) once unused for a
    /// day.
    pub(crate) fn get<Q>(&mut self, k: &Q, now: Millis) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if self
            .map
            .get(k)
            .is_some_and(|(_, used)| Self::stale(*used, now))
        {
            self.map.remove(k);
            return None;
        }
        let e = self.map.get_mut(k)?;
        e.1 = e.1.max(now);
        Some(&e.0)
    }

    /// Whether `k` is there (and fresh), marking it used.
    pub(crate) fn contains<Q>(&mut self, k: &Q, now: Millis) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get(k, now).is_some()
    }

    /// The value to change, marking it used; `None` (and gone) once
    /// unused for a day.
    pub(crate) fn get_mut<Q>(&mut self, k: &Q, now: Millis) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get(k, now)?;
        self.map.get_mut(k).map(|(v, _)| v)
    }

    /// Take `k` out.
    pub(crate) fn remove<Q>(&mut self, k: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.remove(k).map(|(v, _)| v)
    }

    /// The value without marking it used (for readers that only hold
    /// `&self`). A stale entry still answers until the next sweep.
    pub(crate) fn peek<Q>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(k).map(|(v, _)| v)
    }

    /// Insert or replace, marking it used. At the bound, the entries
    /// unused for a day go first, then the least recently used eighth.
    pub(crate) fn insert(&mut self, k: K, v: V, now: Millis) -> Option<V> {
        if self.map.len() >= self.cap && !self.map.contains_key(&k) {
            self.sweep(now);
            if self.map.len() >= self.cap {
                self.evict_oldest((self.cap / 8).max(1));
            }
        }
        self.map.insert(k, (v, now)).map(|(v, _)| v)
    }

    fn evict_oldest(&mut self, n: usize) {
        let mut used: Vec<Millis> = self.map.values().map(|(_, u)| *u).collect();
        let n = n.min(used.len());
        if n == 0 {
            return;
        }
        let (_, cut, _) = used.select_nth_unstable(n - 1);
        let cut = *cut;
        let mut left = n;
        self.map.retain(|_, (_, u)| {
            if left > 0 && *u <= cut {
                left -= 1;
                false
            } else {
                true
            }
        });
    }

    /// Let go of every entry unused for a day; returns how many went.
    pub(crate) fn sweep(&mut self, now: Millis) -> usize {
        self.swept = Some(now);
        let before = self.map.len();
        self.map.retain(|_, (_, used)| !Self::stale(*used, now));
        let gone = before - self.map.len();
        if self.map.capacity() > 64 && self.map.len() < self.map.capacity() / 4 {
            self.map.shrink_to_fit();
        }
        gone
    }

    /// [`AgedMap::sweep`], at most every [`SWEEP_EVERY_MS`]: call it from
    /// a loop that runs anyway.
    pub(crate) fn tick(&mut self, now: Millis) -> usize {
        match self.swept {
            Some(t) if now.saturating_sub(t) < SWEEP_EVERY_MS && now >= t => 0,
            _ => self.sweep(now),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The values, in no order, without marking them used.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.map.values_mut().map(|(v, _)| v)
    }
}

/// The last `cap` ids seen, for "have I handled this one already"
/// questions about a stream that never ends (requests on a keep-alive
/// connection, flows printed by `earwig stream`). An id older than the
/// last `cap` is forgotten, so it would count as new again; callers pick
/// `cap` well above how far back a repeat can come.
#[derive(Debug)]
pub struct RecentIds {
    order: VecDeque<u64>,
    set: std::collections::HashSet<u64>,
    cap: usize,
}

impl RecentIds {
    pub fn new(cap: usize) -> RecentIds {
        RecentIds {
            order: VecDeque::new(),
            set: std::collections::HashSet::new(),
            cap: cap.max(1),
        }
    }

    /// Remember `id`; true when it was not among the last `cap`.
    pub fn insert(&mut self, id: u64) -> bool {
        if !self.set.insert(id) {
            return false;
        }
        self.order.push_back(id);
        if self.order.len() > self.cap
            && let Some(old) = self.order.pop_front()
        {
            self.set.remove(&old);
        }
        true
    }

    pub fn contains(&self, id: u64) -> bool {
        self.set.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Millis = 3_600_000;

    #[test]
    fn entries_unused_for_a_day_go_and_used_ones_stay() {
        let mut m: AgedMap<u32, &str> = AgedMap::new(100);
        let t0 = 1_000_000;
        m.insert(1, "one", t0);
        m.insert(2, "two", t0);
        // Used an hour before the day is up: stays a day from then.
        assert_eq!(m.get(&1, t0 + UNUSED_MS - HOUR), Some(&"one"));
        assert_eq!(m.sweep(t0 + UNUSED_MS), 1, "2 was never used again");
        assert_eq!(m.peek(&2), None);
        assert_eq!(m.peek(&1), Some(&"one"));
        // Asked for after a day unused: gone, even before a sweep.
        assert_eq!(m.get(&1, t0 + 2 * UNUSED_MS), None);
        assert!(m.is_empty());
        // A clock that went back keeps entries.
        m.insert(3, "three", t0 + 5 * HOUR);
        assert!(m.contains(&3, t0));
        assert_eq!(m.sweep(t0), 0);
    }

    #[test]
    fn tick_sweeps_only_every_ten_minutes() {
        let mut m: AgedSet<u32> = AgedMap::new(10);
        let t0 = 5 * UNUSED_MS;
        m.insert(1, (), t0 - UNUSED_MS);
        assert_eq!(m.tick(t0), 1, "the first tick sweeps");
        m.insert(2, (), t0 - UNUSED_MS);
        assert_eq!(m.tick(t0 + SWEEP_EVERY_MS - 1), 0, "too soon");
        assert_eq!(m.tick(t0 + SWEEP_EVERY_MS), 1);
    }

    #[test]
    fn never_more_than_the_bound_and_the_least_recently_used_go_first() {
        let mut m: AgedMap<u32, u32> = AgedMap::new(64);
        let t0 = 1_000_000;
        for k in 0..64 {
            m.insert(k, k, t0 + k as Millis);
        }
        // Touch the oldest: it is now the most recently used.
        assert!(m.contains(&0, t0 + 1000));
        for k in 64..1000 {
            m.insert(k, k, t0 + 2000 + k as Millis);
            assert!(m.len() <= 64);
        }
        assert!(m.peek(&999).is_some());
        // Stale entries go before fresh ones at the bound.
        let mut s: AgedSet<u32> = AgedMap::new(4);
        s.insert(1, (), 0);
        s.insert(2, (), UNUSED_MS);
        s.insert(3, (), UNUSED_MS);
        s.insert(4, (), UNUSED_MS);
        s.insert(5, (), UNUSED_MS + 1);
        assert!(s.peek(&1).is_none() && s.peek(&2).is_some() && s.len() == 4);
    }

    #[test]
    fn recent_ids_remember_the_last_n() {
        let mut r = RecentIds::new(3);
        assert!(r.insert(1) && r.insert(2) && r.insert(3));
        assert!(!r.insert(2));
        assert!(r.insert(4));
        assert_eq!(r.len(), 3);
        assert!(!r.contains(1) && r.contains(4));
        for i in 0..100_000 {
            r.insert(10 + i);
        }
        assert_eq!(r.len(), 3);
        assert_eq!(r.set.len(), 3);
    }
}
