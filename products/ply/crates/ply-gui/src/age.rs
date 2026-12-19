//! How long the window keeps what it holds for convenience.
//!
//! A window stays open for weeks. Anything it caches (shaped rows of a
//! pane not drawn lately, font tables, glyph atlases, picture textures,
//! file lists, stale notices) goes once nothing has used it for
//! `UNUSED_FOR`, swept every `SWEEP_EVERY` from `about_to_wait`, so a
//! long-lived window settles at what its screen needs instead of
//! everything it ever showed. Sizes are bounded as well; this is on top.
//!
//! Every sweep takes `now` from its caller, so tests move the clock.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Unused this long, it goes.
pub const UNUSED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the window looks. A wake-up an hour costs nothing; the
/// sweep itself walks a few small maps.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// Whether something last used at `used` is past keeping at `now`.
pub fn stale(used: Instant, now: Instant) -> bool {
    now.saturating_duration_since(used) > UNUSED_FOR
}

/// The clock's origin for `stamp`: the first time anything asked.
fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

/// `now` as whole seconds since `origin`, for a last-used time kept in
/// an atomic (touched from many threads under a read lock).
pub fn stamp(now: Instant) -> u64 {
    now.saturating_duration_since(origin()).as_secs()
}

/// `stale` for a `stamp`.
pub fn stale_stamp(used: u64, now: Instant) -> bool {
    stamp(now).saturating_sub(used) > UNUSED_FOR.as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_unused_is_stale_and_a_moment_is_not() {
        let t = Instant::now();
        assert!(!stale(t, t + Duration::from_secs(60)));
        assert!(!stale(t, t + UNUSED_FOR));
        assert!(stale(t, t + UNUSED_FOR + Duration::from_secs(1)));
        let s = stamp(t);
        assert!(!stale_stamp(s, t + Duration::from_secs(3600)));
        assert!(stale_stamp(s, t + UNUSED_FOR + Duration::from_secs(2)));
    }
}
