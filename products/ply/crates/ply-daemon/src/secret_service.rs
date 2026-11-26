//! Linux: the one rule that keeps plyd from putting up the Secret
//! Service's unlock dialog. Reading an item from a locked collection (or
//! writing into one, or into a default collection that does not exist)
//! makes GNOME Keyring raise gcr-prompter, which grabs the whole keyboard
//! and pointer; from a background service nobody asked, that made a Linux
//! desktop unusable (2026-11-25). Ermine's `secret_service.rs` is the model.
//!
//! - **Before every call** ([`Gate::run`]) the `Locked` property of the
//!   default collection (`/org/freedesktop/secrets/aliases/default`) is
//!   read over D-Bus ([`probe`]): reading a property never prompts. Only
//!   [`State::Unlocked`] (and [`State::NoService`], where the call fails at
//!   once by itself) lets the call through; locked, no default keyring or
//!   no answer is a [`Refusal`] and nothing is asked.
//! - **One failure ends it**: a call that failed, or did not answer within
//!   its bound, closes the gate for the rest of the process (not a quick
//!   failure with no Secret Service on the bus: no dialog was possible,
//!   and a fallback may need the next call to fail the same way). A dialog
//!   shown in a race (the collection locked between the probe and the
//!   call, an item in another, locked collection) is shown at most once.
//! - `ply store unlock`, typed in a terminal, is the one call that asks on
//!   purpose (`keystore::Keystore::read` with `interactive`); it does not
//!   come through here, and its answer opens the gate again. plyd reads its
//!   key at start and on every cold restart, with every shell waiting: a
//!   locked keyring there means the 0600 key file when there is one, else
//!   no persistence this run and a line naming `ply store unlock`.
//!
//! The probe goes through the `dbus` crate (libdbus), which `keyring`'s
//! Secret Service store already links. Elsewhere [`probe`] says
//! [`State::Unlocked`] and nothing here is used.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The default collection as the Secret Service reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Items can be read and written without a dialog.
    Unlocked,
    /// Reading an item would raise the unlock dialog.
    Locked,
    /// The service runs but has no default collection: writing would
    /// raise the dialog that makes a new keyring.
    NoKeyring,
    /// No Secret Service on the session bus (or no session bus): why.
    NoService(String),
    /// The service did not answer within [`PROBE_TIMEOUT`].
    NoAnswer,
}

impl State {
    /// Whether a Secret Service call may be made: it cannot show a dialog
    /// for the default collection. `NoService` passes: the call then fails
    /// at once by itself.
    pub fn may_ask(&self) -> bool {
        matches!(self, State::Unlocked | State::NoService(_))
    }
}

/// Why a call was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Locked,
    NoKeyring,
    NoAnswer,
    /// The call did not answer within its bound (a dialog may be up).
    Timeout(Duration),
    /// An earlier call of this process failed or did not answer.
    Closed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Locked => f.write_str(
                "the login keyring is locked, and plyd asks nothing that would put up its \
                 unlock dialog",
            ),
            Refusal::NoKeyring => f.write_str(
                "the Secret Service has no default keyring, and making one would put up a dialog",
            ),
            Refusal::NoAnswer => write!(
                f,
                "the Secret Service did not answer within {} s",
                PROBE_TIMEOUT.as_secs()
            ),
            Refusal::Timeout(d) => write!(
                f,
                "the Secret Service did not answer within {} ms",
                d.as_millis()
            ),
            Refusal::Closed(why) => f.write_str(why),
        }
    }
}

/// How long a probe waits for the service (it may be started on demand).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// A call that took this long without succeeding may have shown a dialog
/// that was dismissed or left unanswered.
pub const SLOW_CALL: Duration = Duration::from_secs(1);

/// The state from a probe's outcome: `Ok(locked)`, or the D-Bus error's
/// name (None for a local error such as a timeout) and message.
pub fn classify(outcome: Result<bool, (Option<String>, String)>) -> State {
    match outcome {
        Ok(true) => State::Locked,
        Ok(false) => State::Unlocked,
        Err((Some(name), msg)) => match name.as_str() {
            // The alias names no collection (gnome-keyring answers
            // UnknownMethod / "Object does not exist at path").
            "org.freedesktop.Secret.Error.NoSuchObject"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownProperty"
            | "org.freedesktop.DBus.Error.InvalidArgs" => State::NoKeyring,
            "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Timeout" => {
                State::NoAnswer
            }
            _ => State::NoService(format!("{name}: {msg}")),
        },
        Err((None, msg)) if msg.to_ascii_lowercase().contains("timed out") => State::NoAnswer,
        Err((None, msg)) => State::NoService(msg),
    }
}

/// Probe the default collection now: never prompts, at most about
/// [`PROBE_TIMEOUT`] (on a thread of its own, so a wedged bus cannot hold
/// the caller longer).
pub fn probe() -> State {
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("secret-service-probe".into())
            .spawn(move || {
                let _ = tx.send(dbus_probe::default_collection_locked());
            });
        if let Err(e) = spawned {
            return State::NoService(format!("no thread for the probe: {e}"));
        }
        match rx.recv_timeout(PROBE_TIMEOUT + Duration::from_millis(500)) {
            Ok(outcome) => classify(outcome),
            Err(_) => State::NoAnswer,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        State::Unlocked
    }
}

/// Whether this process may still ask the Secret Service anything.
pub struct Gate {
    closed: Mutex<Option<String>>,
}

/// The process's gate.
pub static GATE: Gate = Gate::new();

impl Default for Gate {
    fn default() -> Self {
        Gate::new()
    }
}

impl Gate {
    pub const fn new() -> Gate {
        Gate {
            closed: Mutex::new(None),
        }
    }

    /// After a call that asked on purpose (`ply store unlock`) and got an
    /// answer: the keyring is open again, so the gate is too.
    pub fn reopen(&self) {
        *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn closed(&self) -> Option<String> {
        self.closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn close(&self, why: String) {
        let mut c = self.closed.lock().unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            tracing::warn!("secret service: no more requests this run: {why}");
            *c = Some(why);
        }
    }

    /// Before a call: refused when an earlier call closed the gate, or when
    /// the default collection is locked, missing or silent now. A refusal
    /// from the probe does not close the gate: the next call probes again,
    /// so a keyring unlocked in the meantime is used.
    /// The state the call is let through in.
    pub fn check(&self, probe: impl FnOnce() -> State) -> Result<State, Refusal> {
        if let Some(why) = self.closed() {
            return Err(Refusal::Closed(why));
        }
        match probe() {
            s if s.may_ask() => Ok(s),
            State::Locked => Err(Refusal::Locked),
            State::NoKeyring => Err(Refusal::NoKeyring),
            _ => Err(Refusal::NoAnswer),
        }
    }

    /// After a call made in `state`: one that failed closes the gate for
    /// the rest of the process (a dialog may have been dismissed). Except a
    /// quick failure with no service on the bus, which cannot have shown
    /// one: the product's own way round it (a key file, the transfer
    /// password) may need the next call to fail the same way.
    pub fn after_call(&self, state: &State, ok: bool, took: Duration, what: &str) {
        if ok || (matches!(state, State::NoService(_)) && took < SLOW_CALL) {
            return;
        }
        let dialog = if took >= SLOW_CALL {
            " (an unlock dialog may have been dismissed)"
        } else {
            ""
        };
        self.close(format!(
            "{what} failed after {} ms{dialog}; plyd asks the Secret Service nothing more \
             until it restarts (or `ply store unlock`)",
            took.as_millis()
        ));
    }

    /// `f`, one Secret Service call, after [`Gate::check`], on a thread
    /// and for at most `bound`. `ok` says whether its answer is a success
    /// ("no such item" is one); a failure or a timeout closes the gate.
    pub fn run<T: Send + 'static>(
        &self,
        probe: impl FnOnce() -> State,
        what: &str,
        bound: Duration,
        ok: impl FnOnce(&T) -> bool,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Refusal> {
        let state = self.check(probe)?;
        let started = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(bound) {
            Ok(v) => {
                self.after_call(&state, ok(&v), started.elapsed(), what);
                Ok(v)
            }
            Err(_) => {
                self.after_call(&state, false, bound, what);
                Err(Refusal::Timeout(bound))
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod dbus_probe {
    //! One D-Bus property read through libdbus (the `dbus` crate that
    //! `keyring`'s Secret Service store is built on).
    use dbus::blocking::Connection;
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;

    /// `org.freedesktop.DBus.Properties.Get("org.freedesktop.Secret.Collection",
    /// "Locked")` on the default alias.
    pub fn default_collection_locked() -> Result<bool, (Option<String>, String)> {
        // Without an address libdbus would try to autolaunch a bus.
        let address = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").filter(|a| !a.is_empty());
        let socket = std::env::var_os("XDG_RUNTIME_DIR")
            .map(|d| std::path::Path::new(&d).join("bus"))
            .filter(|p| p.exists());
        if address.is_none() && socket.is_none() {
            return Err((
                None,
                "no session bus (DBUS_SESSION_BUS_ADDRESS is not set)".into(),
            ));
        }
        let err = |e: dbus::Error| {
            (
                e.name().map(str::to_string),
                e.message().unwrap_or_default().to_string(),
            )
        };
        let conn = Connection::new_session().map_err(err)?;
        let proxy = conn.with_proxy(
            "org.freedesktop.secrets",
            "/org/freedesktop/secrets/aliases/default",
            super::PROBE_TIMEOUT,
        );
        proxy
            .get::<bool>("org.freedesktop.Secret.Collection", "Locked")
            .map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn err(name: &str) -> Result<bool, (Option<String>, String)> {
        Err((Some(name.into()), "x".into()))
    }

    #[test]
    fn probe_outcomes() {
        assert_eq!(classify(Ok(false)), State::Unlocked);
        assert_eq!(classify(Ok(true)), State::Locked);
        for name in [
            "org.freedesktop.Secret.Error.NoSuchObject",
            "org.freedesktop.DBus.Error.UnknownObject",
            "org.freedesktop.DBus.Error.UnknownMethod",
        ] {
            assert_eq!(classify(err(name)), State::NoKeyring, "{name}");
        }
        assert_eq!(
            classify(err("org.freedesktop.DBus.Error.NoReply")),
            State::NoAnswer
        );
        assert_eq!(
            classify(Err((None, "Connection timed out".into()))),
            State::NoAnswer
        );
        assert!(matches!(
            classify(err("org.freedesktop.DBus.Error.ServiceUnknown")),
            State::NoService(_)
        ));
        assert!(matches!(
            classify(Err((None, "no session bus".into()))),
            State::NoService(_)
        ));
        assert!(State::Unlocked.may_ask());
        assert!(State::NoService(String::new()).may_ask());
        for s in [State::Locked, State::NoKeyring, State::NoAnswer] {
            assert!(!s.may_ask(), "{s:?}");
        }
    }

    /// A call that counts how often it ran, answering `answer`.
    fn counted(
        n: &Arc<AtomicUsize>,
        answer: Result<(), ()>,
    ) -> impl FnOnce() -> Result<(), ()> + Send + 'static {
        let n = n.clone();
        move || {
            n.fetch_add(1, Ordering::SeqCst);
            answer
        }
    }

    const B: Duration = Duration::from_secs(2);

    #[test]
    fn a_locked_or_missing_keyring_is_never_asked() {
        let g = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        for (state, refusal) in [
            (State::Locked, Refusal::Locked),
            (State::NoKeyring, Refusal::NoKeyring),
            (State::NoAnswer, Refusal::NoAnswer),
        ] {
            let r = g.run(|| state, "a read", B, |r| r.is_ok(), counted(&n, Ok(())));
            assert_eq!(r, Err(refusal));
        }
        assert_eq!(n.load(Ordering::SeqCst), 0, "the call never ran");
        // A refusal by the probe does not close the gate: once unlocked,
        // the call runs.
        let r = g.run(
            || State::Unlocked,
            "a read",
            B,
            |r| r.is_ok(),
            counted(&n, Ok(())),
        );
        assert_eq!(r, Ok(Ok(())));
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn after_one_failed_or_slow_call_nothing_more_is_asked() {
        // A failure closes the gate, even with the keyring unlocked.
        let g = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        let ok = |r: &Result<(), ()>| r.is_ok();
        let r = g.run(|| State::Unlocked, "a read", B, ok, counted(&n, Err(())));
        assert_eq!(r, Ok(Err(())));
        let again = g.run(|| State::Unlocked, "a read", B, ok, counted(&n, Ok(())));
        assert!(
            matches!(&again, Err(Refusal::Closed(why)) if why.contains("nothing more")),
            "{again:?}"
        );
        assert_eq!(n.load(Ordering::SeqCst), 1, "asked once");

        // A call that outlives its bound (a dialog up) is a refusal, and
        // closes the gate too.
        let g = Gate::new();
        let t = Instant::now();
        let r = g.run(
            || State::Unlocked,
            "a write",
            Duration::from_millis(100),
            |_: &()| true,
            || std::thread::sleep(Duration::from_secs(3)),
        );
        assert_eq!(r, Err(Refusal::Timeout(Duration::from_millis(100))));
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        let n = Arc::new(AtomicUsize::new(0));
        assert!(matches!(
            g.run(|| State::Unlocked, "a read", B, ok, counted(&n, Ok(()))),
            Err(Refusal::Closed(_))
        ));
        assert_eq!(n.load(Ordering::SeqCst), 0);

        // No service: the call runs (and fails at once by itself), and
        // so does the next one (a fallback may need it to fail too).
        let g = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let r = g.run(
                || State::NoService("none".into()),
                "a read",
                B,
                ok,
                counted(&n, Err(())),
            );
            assert_eq!(r, Ok(Err(())));
        }
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }
}
