//! The age rule for memory a long-running daemon keeps: nothing is held
//! for more than a day unused. Every cache and table that outlives a
//! step has a size bound where it grows and a `last used` stamp, and one
//! sweep (`SWEEP_EVERY`, driven by the daemon's single timer) releases
//! what has not been touched for `UNUSED_FOR`. The clock is passed in,
//! never read here, so a test can let a day pass in a line.

use std::time::{Duration, Instant};

/// Unused this long, it is released.
pub const UNUSED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the sweep runs. It is the only wake-up the rule adds, and
/// an idle daemon pays for it once an hour.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// Last used at `last`, it is due to go at `now`.
pub fn unused(last: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last) >= UNUSED_FOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_unused_is_due_and_less_is_not() {
        let t0 = Instant::now();
        assert!(!unused(t0, t0));
        assert!(!unused(t0, t0 + UNUSED_FOR - Duration::from_secs(1)));
        assert!(unused(t0, t0 + UNUSED_FOR));
        // A stamp from after `now` (a clock read out of order) is fresh.
        assert!(!unused(t0 + Duration::from_secs(5), t0));
    }
}
