//! End-to-end scenarios for klugutils' terminal products: the real
//! binary in a pty, what it draws read through a terminal emulator, the
//! tty's state read back, every path inside one scratch folder, and no
//! process left behind. Dev-only: a product lists it under
//! `[dev-dependencies]`, never in its binary.
//!
//! - [`term`] - a program in a pty: keys in, resizes, the screen as a
//!   grid ([`Shot`]), waits on what it shows, the tty's echo / canonical
//!   flags, an answering or a silent terminal.
//! - [`scratch`] - one scenario's folder: a temp dir with `home/`,
//!   `klug/`, `run/`, `bin/`, the child's environment an allowlist
//!   pointing into it, CLI calls with a time cap, a cap on scenarios at
//!   once, and a drop guard that kills anything still naming the folder
//!   and fails the scenario for it.
//! - [`procs`] - processes by what their arguments name, process groups,
//!   signals: on macOS through `ps`, on Linux through `/proc`.
//! - [`keys`] - keys as a terminal sends them.
//! - [`child`] - a scenario run in a child process of the test binary
//!   with the folder's environment as its whole environment: a GUI driven
//!   headless in-process (Pluck's panel), which reads its environment
//!   from the process.
//!
//! Each product builds its own layer on top (Kludge's server and fakes,
//! Issei's fixture projects, Ply's daemon, Pluck's headless panel) in its
//! own tests; see the product's `docs/TESTING.md`.

pub mod child;
pub mod keys;
pub mod procs;
pub mod scratch;
pub mod term;

/// For signal numbers (`libc::SIGTERM`) without a product depending on it.
pub use libc;
/// The command a [`Term`] runs (portable-pty's), for a product's layer.
pub use portable_pty::CommandBuilder;
pub use scratch::{Scratch, ScratchOptions};
pub use term::{Shot, Term, TermOptions, TtyModes};

use std::time::{Duration, Instant};

/// Seconds, for timeouts: `secs(10)`.
pub fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Milliseconds.
pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Poll `cond` every 20 ms until it holds (true) or `timeout` passes
/// (false). For state no screen shows - a file, a process, a socket; a
/// screen is waited on with [`Term::wait_until`].
pub fn poll_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// [`poll_until`], panicking with `what` when it does not hold in time.
#[track_caller]
pub fn wait_for(what: &str, timeout: Duration, cond: impl FnMut() -> bool) {
    if !poll_until(timeout, cond) {
        panic!("timed out after {timeout:?} waiting for: {what}");
    }
}
