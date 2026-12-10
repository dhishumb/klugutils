//! The main thread's watchdog, on a thread of its own, for what the shell's pump watch
//! (`shell/watch.rs`) cannot see: a main thread that does not come back to its event
//! loop (stuck inside Chromium's pump, or in Ermine's own code). It can only write to the
//! log (at error level, which is kept a day), the statusbar being drawn by that thread.
//! The startup watchdog (`startup.rs`, Linux) covers the start; this one the run, on
//! both platforms.
//!
//! And the shutdown guard: once the event loop has ended, Chromium's shutdown gets
//! [`SHUTDOWN_GRACE`]; a stalled engine that does not finish it no longer keeps the
//! process (and the profile lock `:restart`'s new process waits for) alive.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How often the watchdog looks.
const EVERY: Duration = Duration::from_secs(5);
/// The loop not back for this long is logged.
const HANG_AFTER: Duration = Duration::from_secs(15);
/// What Chromium's shutdown may take before the process ends anyway (Chromium's own
/// teardown watchdog on macOS gives its part 10 s).
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(20);
/// The exit status of a shutdown the guard ended (Chromium's `RESULT_CODE_HUNG`).
pub const SHUTDOWN_EXIT: i32 = 2;

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    start().elapsed().as_millis() as u64 + 1
}

/// The loop's last turn (ms since start; 0 before the first).
static BEAT: AtomicU64 = AtomicU64::new(0);
/// When the running pump started (0: none runs).
static PUMP: AtomicU64 = AtomicU64::new(0);

/// The event loop came round (`shell::after`).
pub fn beat() {
    BEAT.store(now_ms(), Ordering::Relaxed);
}

/// A pump starts and ends (`shell::pump`).
pub fn pump_started() {
    PUMP.store(now_ms(), Ordering::Relaxed);
}

pub fn pump_ended() {
    PUMP.store(0, Ordering::Relaxed);
}

/// What the watchdog says about a loop last seen `beat_ms` ago, with a pump that started
/// `pump_ms` ago (or none), given what it said last (`reported`).
fn verdict(beat_ms: u64, pump_ms: Option<u64>, reported: bool) -> Option<(bool, String)> {
    let stuck = beat_ms >= HANG_AFTER.as_millis() as u64;
    match (stuck, reported) {
        (true, false) => Some((
            true,
            match pump_ms {
                Some(p) => format!(
                    "main thread: not back in its event loop for {} s, inside Chromium's pump for {} s",
                    beat_ms / 1000,
                    p / 1000
                ),
                None => format!(
                    "main thread: not back in its event loop for {} s, outside Chromium's pump \
                     (a menu or a dialog held open looks the same)",
                    beat_ms / 1000
                ),
            },
        )),
        (false, true) => Some((false, "main thread: back in its event loop".to_string())),
        _ => None,
    }
}

/// Start the watchdog thread (once).
pub fn watch() {
    start();
    let spawned = std::thread::Builder::new()
        .name("hang-watch".into())
        .spawn(|| {
            let mut reported = false;
            loop {
                std::thread::sleep(EVERY);
                let beat = BEAT.load(Ordering::Relaxed);
                if beat == 0 {
                    continue; // the loop has not started
                }
                let now = now_ms();
                let pump = PUMP.load(Ordering::Relaxed);
                let pump_ms = (pump != 0).then(|| now.saturating_sub(pump));
                if let Some((stuck, line)) = verdict(now.saturating_sub(beat), pump_ms, reported) {
                    tracing::error!("{line}");
                    reported = stuck;
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("hang-watch: no thread ({e})");
    }
}

/// The event loop ended: end the process if Chromium's shutdown takes longer than
/// [`SHUTDOWN_GRACE`].
pub fn guard_shutdown() {
    let _ = std::thread::Builder::new()
        .name("shutdown-guard".into())
        .spawn(|| {
            std::thread::sleep(SHUTDOWN_GRACE);
            tracing::error!(
                "quit: Chromium's shutdown has not ended after {} s; exiting",
                SHUTDOWN_GRACE.as_secs()
            );
            // SAFETY: _exit ends the process without running anything else.
            unsafe { libc::_exit(SHUTDOWN_EXIT) };
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_once_when_stuck_and_once_when_back() {
        assert_eq!(verdict(2_000, None, false), None);
        let (stuck, line) = verdict(16_000, Some(15_500), false).unwrap();
        assert!(stuck);
        assert!(line.contains("inside Chromium's pump for 15 s"), "{line}");
        let (_, line) = verdict(16_000, None, false).unwrap();
        assert!(line.contains("outside Chromium's pump"), "{line}");
        assert_eq!(verdict(30_000, None, true), None);
        let (stuck, line) = verdict(1_000, None, true).unwrap();
        assert!(!stuck);
        assert!(line.contains("back"), "{line}");
    }
}
