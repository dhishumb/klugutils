//! The age rule for memory kept for convenience: a long-lived copy that
//! nothing used for [`MAX_IDLE`] (a day) is released, and comes back
//! from where it came from (the store, a file, the login shell) the
//! next time it is wanted. Never the user's content: only copies.
//!
//! One rule for every structure: each keeps a [`Stamp`] (when it was
//! last used) and a sweep asks [`Stamp::stale`]. The sweeps run off a
//! clock the process already has (the TUI's tick, a headless launch's
//! watch), paced by [`Pace`] to once per [`EVERY`]: nothing wakes for
//! them while idle. Every check takes `now`, so a test moves the clock
//! instead of waiting a day.

use std::time::{Duration, Instant};

/// Unused this long: released.
pub const MAX_IDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the sweeps look (an `Instant` compared at most once per
/// tick in between).
pub const EVERY: Duration = Duration::from_secs(10 * 60);

/// When something was last used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp(Instant);

impl Stamp {
    pub fn new(now: Instant) -> Self {
        Self(now)
    }

    pub fn touch(&mut self, now: Instant) {
        if now > self.0 {
            self.0 = now;
        }
    }

    /// Unused for [`MAX_IDLE`] or more at `now`.
    pub fn stale(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.0) >= MAX_IDLE
    }
}

/// Paces a sweep to once per [`EVERY`] on a clock that ticks faster.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    next: Instant,
}

impl Pace {
    /// The first sweep is due [`EVERY`] after `now`.
    pub fn new(now: Instant) -> Self {
        Self { next: now + EVERY }
    }

    /// Whether a sweep is due at `now`; consumes it.
    pub fn due(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + EVERY;
        true
    }
}

/// The sweeps of what the process holds outside any view or session
/// (the login shell's environment); the TUI and a headless launch call
/// it when their [`Pace`] is due.
pub fn process(now: Instant) {
    crate::launch::shellenv::sweep(now);
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Duration = Duration::from_secs(3600);

    #[test]
    fn a_stamp_goes_stale_after_a_day_unused_and_a_use_renews_it() {
        let t0 = Instant::now();
        let mut s = Stamp::new(t0);
        assert!(!s.stale(t0 + 23 * H));
        assert!(s.stale(t0 + 24 * H));
        s.touch(t0 + 20 * H);
        assert!(!s.stale(t0 + 25 * H), "used at 20 h: fresh at 25 h");
        assert!(s.stale(t0 + 44 * H));
        // A clock that is behind never makes it younger than it is.
        s.touch(t0);
        assert!(s.stale(t0 + 44 * H));
    }

    #[test]
    fn pace_is_due_once_per_period() {
        let t0 = Instant::now();
        let mut p = Pace::new(t0);
        assert!(!p.due(t0));
        assert!(!p.due(t0 + EVERY - Duration::from_secs(1)));
        assert!(p.due(t0 + EVERY));
        assert!(!p.due(t0 + EVERY + Duration::from_secs(1)));
        assert!(p.due(t0 + 3 * EVERY));
    }
}
