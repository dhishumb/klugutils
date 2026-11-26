//! Linux: whether asking the Secret Service may raise its unlock dialog,
//! and the one rule that keeps issei from raising it (copied from
//! Kludge's `secret_gate.rs`, as Ermine's `secret_service.rs` before it).
//! GNOME Keyring's dialog (gcr-prompter) grabs the whole keyboard and
//! pointer; a call nobody watches (Pluck's, a script's) that asked a
//! locked keyring left the desktop unusable (2026-11-25).
//!
//! - **Before every request** [`Gate::ask`] probes the default collection
//!   ([`probe`]: the `Locked` property of
//!   `/org/freedesktop/secrets/aliases/default`, read over D-Bus; reading
//!   a property never prompts) and asks only while it is unlocked, or
//!   when nothing answers for the Secret Service at all (the request then
//!   fails at once by itself). Locked, no default keyring, or no answer:
//!   no request, a plain line naming the fix (`key::Refused`).
//! - **`issei store unlock` at a terminal** (`key::allow_unlock_prompt`)
//!   is the one caller that asks a locked (or missing) keyring on purpose.
//! - **After a request that failed or did not answer** in its bound the
//!   gate closes for the rest of the process: every later request is
//!   refused with the same line, so a process raises at most one dialog
//!   (a collection locked between the probe and the request, or an item
//!   in another, locked collection) and leaves at most one parked thread.
//!
//! macOS never comes through here (its Keychain reads have their own
//! rule: dialogs off for a program's call).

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
    /// The service runs but has no default collection: writing an item
    /// would raise the dialog that makes a new keyring.
    NoKeyring,
    /// No Secret Service on the session bus (or no session bus): why. A
    /// request fails at once by itself, so it may be made.
    NoService(String),
    /// The service did not answer within [`PROBE_TIMEOUT`].
    NoAnswer,
}

impl State {
    /// Whether a request may be made by any caller: it cannot raise a
    /// dialog for the default collection.
    pub fn may_ask(&self) -> bool {
        matches!(self, State::Unlocked | State::NoService(_))
    }

    /// Whether the explicit unlock command (a person at a terminal) may
    /// make a request: also when the keyring is locked or missing - the
    /// dialog is what it is for. Not when the service does not answer.
    pub fn unlock_may_ask(&self) -> bool {
        !matches!(self, State::NoAnswer)
    }
}

/// How long a probe waits (gnome-keyring may be started on demand first).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The probe's outcome as a state: `Ok(locked)`, or the D-Bus error's
/// name (None for a local error such as a timeout) and message. Pure.
pub fn classify(outcome: Result<bool, (Option<String>, String)>) -> State {
    match outcome {
        Ok(true) => State::Locked,
        Ok(false) => State::Unlocked,
        Err((Some(name), msg)) => match name.as_str() {
            // The alias names no collection (gnome-keyring with no
            // default keyring answers "object does not exist" as one of
            // these).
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

/// Probe the default collection now: never prompts, at most
/// [`PROBE_TIMEOUT`]. Not Linux: [`State::Unlocked`] (nothing to guard).
pub fn probe() -> State {
    #[cfg(target_os = "linux")]
    {
        classify(dbus_probe::default_collection_locked())
    }
    #[cfg(not(target_os = "linux"))]
    {
        State::Unlocked
    }
}

/// Why a request was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// An earlier request of this process failed or did not answer: its
    /// reason, repeated.
    Earlier(String),
    /// The probe's state forbids it now.
    Now(State),
}

/// What [`Gate::ask`] gives back when it has no value.
#[derive(Debug)]
pub enum Asked<E> {
    /// No request was made.
    Blocked(Blocked),
    /// The request failed (after `took`).
    Failed(E, Duration),
    /// The request did not answer within its bound; it is left to finish
    /// on its thread (the gate is closed, so no other joins it).
    NoAnswer(Duration),
}

/// The process's gate: open until a request fails or runs out of time.
pub struct Gate {
    closed: Mutex<Option<String>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    /// An open gate.
    pub const fn new() -> Self {
        Self {
            closed: Mutex::new(None),
        }
    }

    /// The reason this gate closed with, if it did.
    pub fn closed(&self) -> Option<String> {
        self.closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn close(&self, why: String) {
        let mut c = self.closed.lock().unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            *c = Some(why);
        }
    }

    /// Make one request through the gate: refused when an earlier one
    /// failed, or when `probe` says it could raise a dialog (`unlock`: the
    /// explicit unlock command, which may ask a locked keyring); else `f`
    /// on a `thread` of its own, waited on at most `bound`. A failure or
    /// no answer closes the gate with `reason` of it.
    pub fn ask<T: Send + 'static, E: Send + 'static>(
        &self,
        thread: &str,
        unlock: bool,
        bound: Duration,
        probe: impl FnOnce() -> State,
        f: impl FnOnce() -> Result<T, E> + Send + 'static,
        reason: impl FnOnce(&Asked<E>) -> String,
    ) -> Result<T, Asked<E>> {
        if let Some(why) = self.closed() {
            return Err(Asked::Blocked(Blocked::Earlier(why)));
        }
        let state = probe();
        let allowed = if unlock {
            state.unlock_may_ask()
        } else {
            state.may_ask()
        };
        if !allowed {
            return Err(Asked::Blocked(Blocked::Now(state)));
        }
        let started = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                let _ = tx.send(f());
            });
        let out = match spawned {
            Err(e) => {
                // No thread, no request: not a reason to close.
                return Err(Asked::Blocked(Blocked::Earlier(format!(
                    "no thread for the Secret Service: {e}"
                ))));
            }
            Ok(_) => match rx.recv_timeout(bound) {
                Ok(Ok(v)) => return Ok(v),
                Ok(Err(e)) => Asked::Failed(e, started.elapsed()),
                Err(_) => Asked::NoAnswer(bound),
            },
        };
        self.close(reason(&out));
        Err(out)
    }
}

#[cfg(target_os = "linux")]
mod dbus_probe {
    //! One property read through libdbus (the `dbus` crate keyring's
    //! Secret Service backend already links; no new package).
    use dbus::blocking::Connection;
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;

    /// `org.freedesktop.DBus.Properties.Get("org.freedesktop.Secret.Collection",
    /// "Locked")` on the default alias.
    pub fn default_collection_locked() -> Result<bool, (Option<String>, String)> {
        // Without an address libdbus would try to autolaunch a bus
        // (dbus-launch): there is none to reach.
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
        for n in [
            "org.freedesktop.Secret.Error.NoSuchObject",
            "org.freedesktop.DBus.Error.UnknownObject",
            "org.freedesktop.DBus.Error.UnknownMethod",
        ] {
            assert_eq!(classify(err(n)), State::NoKeyring, "{n}");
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
    }

    #[test]
    fn what_each_state_allows() {
        assert!(State::Unlocked.may_ask());
        assert!(State::NoService(String::new()).may_ask());
        for s in [State::Locked, State::NoKeyring, State::NoAnswer] {
            assert!(!s.may_ask(), "{s:?}");
        }
        assert!(State::Locked.unlock_may_ask());
        assert!(State::NoKeyring.unlock_may_ask());
        assert!(!State::NoAnswer.unlock_may_ask());
    }

    /// A request that counts itself and answers `ok`.
    fn request(
        n: &Arc<AtomicUsize>,
        ok: bool,
    ) -> impl FnOnce() -> Result<u8, String> + Send + 'static {
        let n = n.clone();
        move || {
            n.fetch_add(1, Ordering::SeqCst);
            if ok { Ok(7) } else { Err("boom".into()) }
        }
    }

    fn why<E: std::fmt::Debug>(a: &Asked<E>) -> String {
        format!("{a:?}")
    }

    #[test]
    fn a_locked_keyring_is_never_asked() {
        let gate = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        for s in [State::Locked, State::NoKeyring, State::NoAnswer] {
            let r = gate.ask(
                "t",
                false,
                Duration::from_secs(60),
                || s.clone(),
                request(&n, true),
                why,
            );
            assert!(
                matches!(&r, Err(Asked::Blocked(Blocked::Now(got))) if *got == s),
                "{r:?}"
            );
        }
        assert_eq!(n.load(Ordering::SeqCst), 0, "no request made");
        // A refusal by the probe is not a failed request: once unlocked,
        // the same process asks.
        assert_eq!(gate.closed(), None);
        let r = gate.ask(
            "t",
            false,
            Duration::from_secs(60),
            || State::Unlocked,
            request(&n, true),
            why,
        );
        assert_eq!(r.unwrap(), 7);
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_the_unlock_command_asks_a_locked_keyring() {
        let gate = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        let r = gate.ask(
            "t",
            true,
            Duration::from_secs(60),
            || State::Locked,
            request(&n, true),
            why,
        );
        assert_eq!(r.unwrap(), 7);
        let r = gate.ask(
            "t",
            true,
            Duration::from_secs(60),
            || State::NoKeyring,
            request(&n, true),
            why,
        );
        assert_eq!(r.unwrap(), 7);
        let r = gate.ask(
            "t",
            true,
            Duration::from_secs(60),
            || State::NoAnswer,
            request(&n, true),
            why,
        );
        assert!(matches!(
            r,
            Err(Asked::Blocked(Blocked::Now(State::NoAnswer)))
        ));
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn after_a_failed_request_nothing_more_is_asked() {
        let gate = Gate::new();
        let n = Arc::new(AtomicUsize::new(0));
        let r = gate.ask(
            "t",
            false,
            Duration::from_secs(60),
            || State::Unlocked,
            request(&n, false),
            |_| "first".to_string(),
        );
        assert!(
            matches!(r, Err(Asked::Failed(ref e, _)) if e == "boom"),
            "{r:?}"
        );
        let probes = Arc::new(AtomicUsize::new(0));
        for unlock in [false, true] {
            let p = probes.clone();
            let r = gate.ask(
                "t",
                unlock,
                Duration::from_secs(60),
                move || {
                    p.fetch_add(1, Ordering::SeqCst);
                    State::Unlocked
                },
                request(&n, true),
                why,
            );
            assert!(
                matches!(&r, Err(Asked::Blocked(Blocked::Earlier(w))) if w == "first"),
                "{r:?}"
            );
        }
        assert_eq!(n.load(Ordering::SeqCst), 1, "one request in all");
        assert_eq!(probes.load(Ordering::SeqCst), 0, "not even a probe");
    }

    /// A request that does not answer in its bound (a dialog nobody
    /// answers) closes the gate: one parked thread at most.
    #[test]
    fn a_request_with_no_answer_closes_the_gate() {
        let gate = Gate::new();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let started = Arc::new(AtomicUsize::new(0));
        let s = started.clone();
        let r = gate.ask(
            "t",
            false,
            Duration::from_millis(20),
            || State::Unlocked,
            move || {
                s.fetch_add(1, Ordering::SeqCst);
                let _ = held.recv();
                Ok::<u8, String>(1)
            },
            |_| "no answer".to_string(),
        );
        assert!(matches!(r, Err(Asked::NoAnswer(_))), "{r:?}");
        let n = Arc::new(AtomicUsize::new(0));
        let r = gate.ask(
            "t",
            false,
            Duration::from_secs(60),
            || State::Unlocked,
            request(&n, true),
            why,
        );
        assert!(matches!(r, Err(Asked::Blocked(Blocked::Earlier(ref w))) if w == "no answer"));
        assert_eq!(n.load(Ordering::SeqCst), 0);
        let _ = release.send(());
    }
}
