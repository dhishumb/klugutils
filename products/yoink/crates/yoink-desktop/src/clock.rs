//! Time as the idle lock and the clipboard clearer count it.
//!
//! `Instant` on macOS (and `CLOCK_MONOTONIC` on Linux) stands still while
//! the machine sleeps, so a TUI left unlocked overnight on a closed laptop
//! would count only its waking minutes. [`Since`] counts the larger of the
//! monotonic time and the wall-clock time since its start: a sleep counts,
//! and a wall clock set back does not shorten anything.

use std::time::{Duration, Instant, SystemTime};

/// Time passing, injectable: the real one is [`Since`].
pub trait Clock {
    /// How long since this clock started.
    fn elapsed(&self) -> Duration;
    /// Wait `d` (a test clock moves itself on instead).
    fn sleep(&self, d: Duration);
}

/// The real clock: monotonic and wall-clock time since `start`, the larger.
#[derive(Debug, Clone, Copy)]
pub struct Since {
    mono: Instant,
    wall: SystemTime,
}

impl Since {
    pub fn now() -> Since {
        Since {
            mono: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    /// The larger of the two clocks' `elapsed` (a wall clock set back
    /// counts nothing).
    pub fn larger(mono: Duration, wall: Option<Duration>) -> Duration {
        mono.max(wall.unwrap_or_default())
    }
}

impl Clock for Since {
    fn elapsed(&self) -> Duration {
        Since::larger(self.mono.elapsed(), self.wall.elapsed().ok())
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// A test clock: `sleep` moves it on at once.
#[derive(Debug, Default)]
pub struct FakeClock {
    now: std::cell::Cell<Duration>,
}

impl FakeClock {
    pub fn new() -> FakeClock {
        FakeClock::default()
    }

    /// Jump `d` ahead (a machine waking from sleep).
    pub fn jump(&self, d: Duration) {
        self.now.set(self.now.get().saturating_add(d));
    }
}

impl Clock for FakeClock {
    fn elapsed(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&self, d: Duration) {
        self.jump(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sleep_counts_and_a_clock_set_back_does_not() {
        let m = Duration::from_secs(60);
        // Asleep for a day: the wall clock moved on, the monotonic one did not.
        assert_eq!(
            Since::larger(m, Some(Duration::from_secs(86_400))),
            Duration::from_secs(86_400)
        );
        // The wall clock set back: its error counts nothing.
        assert_eq!(Since::larger(m, None), m);
        assert_eq!(Since::larger(m, Some(Duration::from_secs(1))), m);
    }
}
