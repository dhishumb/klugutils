//! SIGTERM/SIGINT/SIGHUP/SIGUSR1 → a message on the main channel. The
//! main thread saves state, un-parks every window and exits (or, for
//! SIGUSR1, hot-swaps to the `tatamid` on disk). SIGKILL skips all of
//! that, which is why startup also scans for parked strays.
//!
//! A stop signal is never at the main thread's mercy: if it has not
//! begun shutting down `START_WITHIN` after one (it is stuck), or not
//! finished `FINISH_WITHIN` after (un-parking waits on every hung app),
//! this thread exits the process itself, and a second stop signal exits
//! at once. What is lost is the last save and the un-park; the next
//! start un-parks strays and restores from the last `state.json`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGUSR1};
use signal_hook::iterator::Signals;

use crate::MainMsg;
use crate::ipc::Waker;

/// How long the main thread has to take up a stop signal.
const START_WITHIN: Duration = Duration::from_secs(2);
/// And to have exited, counted from the signal.
const FINISH_WITHIN: Duration = Duration::from_secs(10);

/// The main thread has begun shutting down.
static BEGUN: AtomicBool = AtomicBool::new(false);

/// Called by the main thread as it takes up a stop.
pub fn shutdown_begun() {
    BEGUN.store(true, Ordering::Release);
}

pub fn start(tx: Sender<MainMsg>, wake: Waker) -> std::io::Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP, SIGUSR1])?;
    thread::Builder::new()
        .name("tatami-signals".into())
        .spawn(move || {
            let mut stopping = false;
            for sig in signals.forever() {
                let msg = match sig {
                    SIGHUP => MainMsg::ReloadConfig,
                    SIGUSR1 => MainMsg::HotSwap("SIGUSR1".into()),
                    _ if stopping => exit_now(&format!("signal {sig} again while shutting down")),
                    _ => {
                        stopping = true;
                        let spawned = thread::Builder::new()
                            .name("tatami-deadline".into())
                            .spawn(move || deadline(sig));
                        if spawned.is_err() {
                            // No deadline without a thread: the second
                            // signal still works.
                            tracing::warn!("signal {sig}: no deadline thread");
                        }
                        MainMsg::Shutdown(format!("signal {sig}"))
                    }
                };
                // The main thread may be gone already (it is exiting);
                // keep listening, so a second stop still ends us.
                if tx.send(msg).is_ok() {
                    wake();
                }
            }
        })?;
    Ok(())
}

/// The main thread's time to shut down after stop signal `sig`.
fn deadline(sig: i32) {
    thread::sleep(START_WITHIN);
    if !BEGUN.load(Ordering::Acquire) {
        exit_now(&format!(
            "signal {sig}: the main thread did not take it up within {} s",
            START_WITHIN.as_secs()
        ));
    }
    thread::sleep(FINISH_WITHIN - START_WITHIN);
    exit_now(&format!(
        "signal {sig}: shutting down took more than {} s",
        FINISH_WITHIN.as_secs()
    ));
}

/// Exit 0, as a quit does (a stop that was asked for; launchd must not
/// restart it), after saying why. The log line and the clean-quit mark
/// are written on a thread of their own and given a moment: a writer the
/// stuck main thread holds must not keep us from exiting.
fn exit_now(why: &str) -> ! {
    let why = why.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = thread::Builder::new()
        .name("tatami-last-word".into())
        .spawn(move || {
            tracing::error!("{why}; exiting without saving or un-parking");
            crate::os::note_clean_quit();
            let _ = tx.send(());
        });
    let _ = rx.recv_timeout(Duration::from_millis(300));
    std::process::exit(0);
}
