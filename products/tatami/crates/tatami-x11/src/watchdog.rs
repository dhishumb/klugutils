//! The watchdog: the keyboard and the pointer are never ours to hold
//! while the main thread is stuck.
//!
//! X freezes or diverts input on our behalf in two places: a mode, the
//! overview or a prompt grabs the whole keyboard (`set_key_scope`), and
//! every managed window has a synchronous button grab, so a click
//! freezes the pointer until the main thread answers it
//! (`AllowEvents ReplayPointer`). A main thread that blocks (a child
//! that never exits, a bug) would leave the keyboard and the pointer
//! dead for as long as it blocks. This thread watches the main loop's
//! heartbeat and, once a pass has run for `BUDGET`, does what the main
//! thread would have: replays the frozen click to its window and lets go
//! of the keyboard and of a drag's pointer grab. It keeps doing so every
//! `TICK` while the pass lasts, so a later click is held at most that
//! long, then sets `rescued` for the main thread to tidy up after.
//!
//! Grabs belong to the connection that made them (another client's
//! `UngrabKeyboard` or `AllowEvents` does nothing), so the watchdog
//! writes on the main thread's own connection; x11rb's connection is
//! shared between threads behind its own locks. It only writes requests
//! that need no reply, all of them harmless when nothing is grabbed or
//! frozen. Nothing else may be added here: no reply to wait for, no
//! lock the main thread holds while it works.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use x11rb::CURRENT_TIME;
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xproto::{Allow, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::mainloop::Heartbeat;

/// How long one pass of the main loop may run before the watchdog hands
/// the keyboard and the pointer back.
pub(crate) const BUDGET: Duration = Duration::from_secs(1);
/// How often it does so again while the pass lasts.
const TICK: Duration = Duration::from_millis(50);

/// What the watchdog should do now, `busy_since` being when the main
/// loop's current pass began (`None`: asleep), and how long to sleep
/// before it looks again. Asleep, a pass that begins just after the look
/// is caught at the next one plus what was left of its budget, so the
/// worst case is about `BUDGET` + `TICK`.
fn verdict(busy_since: Option<Instant>, now: Instant) -> (bool, Duration) {
    match busy_since {
        Some(since) if now.duration_since(since) >= BUDGET => (true, TICK),
        Some(since) => (
            false,
            (since + BUDGET)
                .saturating_duration_since(now)
                .max(Duration::from_millis(1)),
        ),
        None => (false, BUDGET),
    }
}

/// Start the thread. `rescued` is set after every release, for the main
/// thread's `after_rescue`.
pub(crate) fn start(conn: Arc<RustConnection>, hb: Arc<Heartbeat>, rescued: Arc<AtomicBool>) {
    let spawned = thread::Builder::new()
        .name("tatami-watchdog".into())
        .spawn(move || {
            // The pass already reported, so a stall is logged once.
            let mut told: Option<Instant> = None;
            loop {
                let since = hb.busy_since();
                let (release_now, wait) = verdict(since, Instant::now());
                if release_now {
                    if release(&conn).is_err() {
                        // The connection is gone; the main thread exits
                        // on it, and every grab went with it.
                        return;
                    }
                    // After the requests are written: whatever the main
                    // thread grabs once it sees this comes after them.
                    rescued.store(true, Ordering::Release);
                    if told != since {
                        told = since;
                        tracing::warn!(
                            "main loop stuck for {} ms: keyboard and pointer handed back to the apps \
                             until it catches up",
                            since.map_or(0, |s| s.elapsed().as_millis())
                        );
                    }
                }
                thread::sleep(wait);
            }
        });
    if let Err(e) = spawned {
        tracing::error!("watchdog not started: {e}");
    }
}

/// Replay a click the main thread has not answered to the window it was
/// meant for, end a drag's pointer grab and the keyboard grab. Each is a
/// no-op when there is nothing to release.
fn release(conn: &RustConnection) -> Result<(), ConnectionError> {
    conn.allow_events(Allow::REPLAY_POINTER, CURRENT_TIME)?;
    conn.ungrab_pointer(CURRENT_TIME)?;
    conn.ungrab_keyboard(CURRENT_TIME)?;
    conn.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_past_its_budget_is_released_and_watched_closely() {
        let now = Instant::now() + Duration::from_secs(10);
        assert_eq!(
            verdict(None, now),
            (false, BUDGET),
            "asleep: look again later"
        );
        let (go, wait) = verdict(Some(now - Duration::from_millis(300)), now);
        assert!(!go);
        assert_eq!(
            wait,
            Duration::from_millis(700),
            "looks again when the budget runs out"
        );
        assert_eq!(verdict(Some(now - BUDGET), now), (true, TICK));
        assert_eq!(
            verdict(Some(now - Duration::from_secs(5)), now),
            (true, TICK),
            "and every tick while the pass lasts"
        );
    }
}
