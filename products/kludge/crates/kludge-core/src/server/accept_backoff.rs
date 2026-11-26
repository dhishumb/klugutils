//! What the server's accept loop does after a failed `accept` (out of
//! file descriptors, out of memory, ...): it waits before the next one,
//! longer each time in a row (`FIRST` doubling to `MAX`), and logs the
//! failure at most once per `LOG_EVERY`, counting the ones it left out.
//! Before, it logged and retried at once: a persistent failure spun a core
//! and filled the log. Pure, so the schedule is tested without a socket.

use std::time::{Duration, Instant};

/// The wait after the first failure in a row.
pub const FIRST: Duration = Duration::from_millis(10);
/// The longest wait between two accepts.
pub const MAX: Duration = Duration::from_secs(1);
/// At most one log line per this long.
pub const LOG_EVERY: Duration = Duration::from_secs(60);

/// The loop's state across accepts.
#[derive(Debug, Default)]
pub struct AcceptBackoff {
    wait: Option<Duration>,
    last_log: Option<Instant>,
    unlogged: u64,
}

impl AcceptBackoff {
    /// A loop with no failure yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// An accept succeeded: the next failure waits `FIRST` again. The log
    /// limit stays, so a flapping failure is not logged on every flap.
    pub fn succeeded(&mut self) {
        self.wait = None;
    }

    /// An accept failed with `err` at `now`: how long to wait before the
    /// next one, and the line to log, if this one is logged.
    pub fn failed(&mut self, err: &str, now: Instant) -> (Duration, Option<String>) {
        let wait = match self.wait {
            None => FIRST,
            Some(w) => (w * 2).min(MAX),
        };
        self.wait = Some(wait);
        let due = self
            .last_log
            .is_none_or(|t| now.saturating_duration_since(t) >= LOG_EVERY);
        if !due {
            self.unlogged += 1;
            return (wait, None);
        }
        let line = if self.unlogged > 0 {
            format!(
                "kludge server: accept failed: {err} ({} more since the last line)",
                self.unlogged
            )
        } else {
            format!("kludge server: accept failed: {err}")
        };
        self.last_log = Some(now);
        self.unlogged = 0;
        (wait, Some(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_in_a_row_wait_longer_up_to_the_max() {
        let mut b = AcceptBackoff::new();
        let t = Instant::now();
        let waits: Vec<Duration> = (0..10).map(|_| b.failed("x", t).0).collect();
        assert_eq!(waits[0], FIRST);
        assert_eq!(waits[1], FIRST * 2);
        assert!(waits.windows(2).all(|w| w[1] >= w[0]));
        assert_eq!(*waits.last().unwrap(), MAX);
        // A success starts over.
        b.succeeded();
        assert_eq!(b.failed("x", t).0, FIRST);
    }

    #[test]
    fn the_log_line_is_rate_limited_and_counts_what_it_left_out() {
        let mut b = AcceptBackoff::new();
        let t = Instant::now();
        assert_eq!(
            b.failed("Too many open files", t).1.as_deref(),
            Some("kludge server: accept failed: Too many open files")
        );
        for i in 1..=500 {
            assert_eq!(
                b.failed("Too many open files", t + Duration::from_millis(i))
                    .1,
                None
            );
        }
        assert_eq!(
            b.failed("Too many open files", t + LOG_EVERY).1.as_deref(),
            Some(
                "kludge server: accept failed: Too many open files (500 more since the last line)"
            )
        );
        assert_eq!(
            b.failed("x", t + LOG_EVERY + Duration::from_secs(1)).1,
            None
        );
    }
}
