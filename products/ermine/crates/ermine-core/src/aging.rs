//! The one-day rule for what a long-running Ermine holds in memory for convenience: every
//! such structure has a size bound and an age rule, unused for [`MAX_AGE`] means released.
//! The shell runs one slow sweep ([`Sweep`], at most hourly, never while nothing is held)
//! that calls each structure's `sweep(now)`. Never the user's content on disk: history,
//! bookmarks and sessions stay where they are. Nor what the user made that lives only in
//! memory (command lines, marks, macros): those are [`AgedList::kept`]/[`AgedMap::kept`],
//! held to their bound but never let go for age.
//!
//! Pure: every call takes `now`, so tests drive the clock.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Unused this long, a held thing is released.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the sweep runs while something is held: an idle browser wakes for it at most
/// once an hour, so a thing is released between 24 and 25 hours after its last use.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// Whether something last used at `used` is past the age rule at `now`.
pub fn expired(used: Instant, now: Instant) -> bool {
    now.saturating_duration_since(used) >= MAX_AGE
}

/// The sweep's clock: when the next sweep is due. The shell asks [`Sweep::deadline`] for
/// its wake-up list (None while nothing is held, so an idle browser that holds nothing
/// never wakes for it) and calls [`Sweep::due`] on each tick.
#[derive(Debug, Clone, Default)]
pub struct Sweep {
    next: Option<Instant>,
}

impl Sweep {
    /// The next sweep, given whether anything aging is held now. Starts the clock the
    /// first time something is held; stops it when nothing is.
    pub fn deadline(&mut self, holding: bool, now: Instant) -> Option<Instant> {
        if !holding {
            self.next = None;
        } else if self.next.is_none() {
            self.next = Some(now + SWEEP_EVERY);
        }
        self.next
    }

    /// The next sweep as last armed by [`Sweep::deadline`].
    pub fn next(&self) -> Option<Instant> {
        self.next
    }

    /// Whether the sweep should run now; if so, the next one is an hour on.
    pub fn due(&mut self, now: Instant) -> bool {
        match self.next {
            Some(at) if at <= now => {
                self.next = Some(now + SWEEP_EVERY);
                true
            }
            _ => false,
        }
    }
}

/// A list with a count bound and the age rule, oldest first: what `undo` holds. `cap` 0
/// holds nothing.
#[derive(Debug, Clone)]
pub struct AgedList<T> {
    items: VecDeque<(Instant, T)>,
    cap: usize,
    /// Whether `sweep` lets go of what was unused for [`MAX_AGE`].
    ages: bool,
}

impl<T> AgedList<T> {
    /// Bounded, and released after a day unused.
    pub fn new(cap: usize) -> Self {
        Self {
            items: VecDeque::new(),
            cap,
            ages: true,
        }
    }

    /// Bounded only: what the user made and has no other copy of (the command history).
    /// `sweep` keeps everything.
    pub fn kept(cap: usize) -> Self {
        Self {
            ages: false,
            ..Self::new(cap)
        }
    }

    /// Change the bound; the oldest go when it shrinks.
    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
        self.trim();
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    fn trim(&mut self) {
        while self.items.len() > self.cap {
            self.items.pop_front();
        }
    }

    /// Add `item` as the newest, used `now`; the oldest goes past the bound.
    pub fn push(&mut self, now: Instant, item: T) {
        self.items.push_back((now, item));
        self.trim();
    }

    /// Take the newest.
    pub fn pop(&mut self) -> Option<T> {
        self.items.pop_back().map(|(_, t)| t)
    }

    /// Take the item at `index` (oldest first).
    pub fn remove(&mut self, index: usize) -> Option<T> {
        self.items.remove(index).map(|(_, t)| t)
    }

    /// Mark the item at `index` used `now` (oldest first).
    pub fn touch(&mut self, index: usize, now: Instant) {
        if let Some(item) = self.items.get_mut(index) {
            item.0 = now;
        }
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.items.get(index).map(|(_, t)| t)
    }

    /// The newest.
    pub fn last(&self) -> Option<&T> {
        self.items.back().map(|(_, t)| t)
    }

    /// Keep only what `keep` takes.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.items.retain(|(_, t)| keep(t));
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator {
        self.items.iter().map(|(_, t)| t)
    }

    /// Release what was not used for [`MAX_AGE`] (nothing when [`AgedList::kept`]); how
    /// many went.
    pub fn sweep(&mut self, now: Instant) -> usize {
        if !self.ages {
            return 0;
        }
        let before = self.items.len();
        self.items.retain(|(used, _)| !expired(*used, now));
        before - self.items.len()
    }

    /// Whether anything here can age out (for the sweep's clock).
    pub fn ages(&self) -> bool {
        self.ages && !self.items.is_empty()
    }
}

/// A map with a count bound (the least recently used goes past it) and, unless
/// [`AgedMap::kept`], the age rule: download locations not yet used.
#[derive(Debug, Clone)]
pub struct AgedMap<K, V> {
    items: HashMap<K, (Instant, V)>,
    cap: usize,
    /// Whether `sweep` lets go of what was unused for [`MAX_AGE`].
    ages: bool,
}

impl<K: Eq + Hash + Clone, V> AgedMap<K, V> {
    /// Bounded, and released after a day unused.
    pub fn new(cap: usize) -> Self {
        Self {
            items: HashMap::new(),
            cap,
            ages: true,
        }
    }

    /// Bounded only (the least recently used goes past it): what the user made and has
    /// no other copy of (marks, macros). `sweep` keeps everything.
    pub fn kept(cap: usize) -> Self {
        Self {
            ages: false,
            ..Self::new(cap)
        }
    }

    /// Insert or replace `key`, used `now`; past the bound the least recently used goes.
    pub fn insert(&mut self, now: Instant, key: K, value: V) {
        self.items.insert(key, (now, value));
        while self.items.len() > self.cap {
            let Some(oldest) = self
                .items
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.items.remove(&oldest);
        }
    }

    /// The value of `key`, marked used `now`.
    pub fn get(&mut self, now: Instant, key: &K) -> Option<&V> {
        let item = self.items.get_mut(key)?;
        item.0 = now;
        Some(&item.1)
    }

    /// The value of `key` without counting it as a use.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.items.get(key).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.items.contains_key(key)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.items.remove(key).map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.items.iter().map(|(k, (_, v))| (k, v))
    }

    /// Release what was not used for [`MAX_AGE`] (nothing when [`AgedMap::kept`]); how
    /// many went.
    pub fn sweep(&mut self, now: Instant) -> usize {
        if !self.ages {
            return 0;
        }
        let before = self.items.len();
        self.items.retain(|_, (used, _)| !expired(*used, now));
        before - self.items.len()
    }

    /// Whether anything here can age out (for the sweep's clock).
    pub fn ages(&self) -> bool {
        self.ages && !self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn list_releases_what_was_unused_for_a_day() {
        let t0 = Instant::now();
        let mut l = AgedList::new(10);
        l.push(t0, "old");
        l.push(t0 + 20 * HOUR, "recent");
        assert_eq!(l.sweep(t0 + 23 * HOUR), 0);
        assert_eq!(l.sweep(t0 + 24 * HOUR), 1);
        assert_eq!(l.iter().copied().collect::<Vec<_>>(), ["recent"]);
        // Used again, it stays another day.
        l.touch(0, t0 + 40 * HOUR);
        assert_eq!(l.sweep(t0 + 63 * HOUR), 0);
        assert_eq!(l.sweep(t0 + 64 * HOUR), 1);
        assert!(l.is_empty());
    }

    #[test]
    fn list_bound_holds() {
        let t0 = Instant::now();
        let mut l = AgedList::new(3);
        for i in 0..1000 {
            l.push(t0, i);
        }
        assert_eq!(l.len(), 3);
        assert_eq!(l.iter().copied().collect::<Vec<_>>(), [997, 998, 999]);
        assert_eq!(l.pop(), Some(999));
        l.set_cap(1);
        assert_eq!(l.iter().copied().collect::<Vec<_>>(), [998]);
        let mut none = AgedList::new(0);
        none.push(t0, 1);
        assert!(none.is_empty());
    }

    #[test]
    fn map_releases_unused_and_keeps_used() {
        let t0 = Instant::now();
        let mut m = AgedMap::new(10);
        m.insert(t0, "a", 1);
        m.insert(t0, "b", 2);
        // `a` is used at 23 h; `b` is not.
        assert_eq!(m.get(t0 + 23 * HOUR, &"a"), Some(&1));
        assert_eq!(m.sweep(t0 + 25 * HOUR), 1);
        assert!(m.contains_key(&"a") && !m.contains_key(&"b"));
        // peek does not count as a use.
        assert_eq!(m.peek(&"a"), Some(&1));
        assert_eq!(m.sweep(t0 + 47 * HOUR), 1);
        assert!(m.is_empty());
    }

    #[test]
    fn map_bound_drops_the_least_recently_used() {
        let t0 = Instant::now();
        let mut m = AgedMap::new(100);
        for i in 0..10_000u32 {
            m.insert(t0 + Duration::from_secs(u64::from(i)), i, i);
        }
        assert_eq!(m.len(), 100);
        assert!(m.contains_key(&9_999) && !m.contains_key(&9_899));
        // A use keeps an old one in.
        let _ = m.get(t0 + Duration::from_secs(20_000), &9_900);
        m.insert(t0 + Duration::from_secs(20_001), 1, 1);
        assert!(m.contains_key(&9_900) && !m.contains_key(&9_901));
    }

    /// What the user made is held to its bound but never let go for age.
    #[test]
    fn kept_ones_never_age_out() {
        let t0 = Instant::now();
        let mut l = AgedList::kept(3);
        l.push(t0, 1);
        assert_eq!(l.sweep(t0 + 100 * MAX_AGE), 0);
        assert_eq!(l.len(), 1);
        assert!(!l.ages());
        for i in 0..10 {
            l.push(t0, i);
        }
        assert_eq!(l.len(), 3);
        let mut m = AgedMap::kept(2);
        m.insert(t0, "a", 1);
        assert_eq!(m.sweep(t0 + 100 * MAX_AGE), 0);
        assert_eq!(m.peek(&"a"), Some(&1));
        assert!(!m.ages());
        m.insert(t0, "b", 2);
        m.insert(t0 + HOUR, "c", 3);
        assert_eq!(m.len(), 2);
        assert!(AgedList::<u8>::new(1).iter().next().is_none());
        let mut aging = AgedList::new(3);
        aging.push(t0, 1);
        assert!(aging.ages());
    }

    #[test]
    fn sweep_wakes_hourly_only_while_something_is_held() {
        let t0 = Instant::now();
        let mut s = Sweep::default();
        assert_eq!(s.deadline(false, t0), None);
        assert_eq!(s.deadline(true, t0), Some(t0 + HOUR));
        // Asked again, the clock does not move.
        assert_eq!(s.deadline(true, t0 + HOUR / 2), Some(t0 + HOUR));
        assert!(!s.due(t0 + HOUR / 2));
        assert!(s.due(t0 + HOUR));
        assert_eq!(s.deadline(true, t0 + HOUR), Some(t0 + 2 * HOUR));
        assert!(!s.due(t0 + HOUR + Duration::from_secs(1)));
        assert_eq!(s.deadline(false, t0 + HOUR), None);
        assert!(!s.due(t0 + 10 * HOUR));
    }
}
