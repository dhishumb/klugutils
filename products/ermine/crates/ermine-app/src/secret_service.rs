//! Linux: whether asking the Secret Service may show a dialog, and the one rule that keeps
//! Ermine from showing one. The Secret Service (GNOME Keyring, KWallet, KeePassXC) holds
//! the store's key (`store.rs`), saved logins (`passwords.rs`) and, through Chromium's
//! `--password-store=gnome-libsecret`, the cookie key. Reading an item from a locked
//! collection makes the service raise its unlock dialog (gcr-prompter), which grabs the
//! whole keyboard and pointer; under dwm that dialog came back for every caller, and
//! Ermine's own focus handling fought it (`shell::platform::x_focus_within`).
//!
//! - **Before asking**: [`probe`] reads the `Locked` property of the default collection
//!   (`/org/freedesktop/secrets/aliases/default`) over D-Bus. Reading a property never
//!   prompts. [`at_start`] is the browser's first answer, taken before Chromium starts.
//! - **Locked or no keyring**: the browser starts with the store closed, saved logins off
//!   and Chromium on a throwaway profile (`main.rs`, `early::password_store`), and shows
//!   [`LOCKED_LINE`] or [`NO_KEYRING_LINE`] in the statusbar. Nothing raises a dialog.
//! - **[`gate`]** runs before every `secret-tool` call of the browser: it probes again and
//!   refuses while the collection is locked, and once a call failed or took long enough to
//!   have shown a dialog ([`after_call`]), every later call of this run is refused. So a
//!   start causes at most one dialog (a collection locked between the probe and the call,
//!   or an item in another, locked collection) and never asks again after a refusal,
//!   a dismissal or a timeout.
//! - `ermine store unlock` in a terminal is the one place that asks on purpose.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The default collection as the Secret Service reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Items can be read and written without a dialog.
    Unlocked,
    /// Reading an item would raise the unlock dialog.
    Locked,
    /// The service runs but has no default collection: writing would raise the dialog that
    /// makes a new keyring.
    NoKeyring,
    /// No Secret Service on the session bus (or no session bus): why.
    NoService(String),
    /// The service did not answer within [`PROBE_TIMEOUT`].
    NoAnswer,
}

impl State {
    /// Whether `secret-tool` may be run (it cannot show a dialog for the default
    /// collection). `NoService` passes: `secret-tool` then fails at once by itself.
    pub fn may_ask(&self) -> bool {
        matches!(self, State::Unlocked | State::NoService(_))
    }

    /// Whether Chromium must stay away from the Secret Service this run (it would raise
    /// the dialog), so the browser runs on a throwaway profile.
    pub fn keep_chromium_away(&self) -> bool {
        matches!(self, State::Locked | State::NoKeyring | State::NoAnswer)
    }

    /// The one line the window shows, for the states that close things.
    pub fn line(&self) -> Option<&'static str> {
        match self {
            State::Locked => Some(LOCKED_LINE),
            State::NoKeyring => Some(NO_KEYRING_LINE),
            State::NoAnswer => Some(NO_ANSWER_LINE),
            State::Unlocked | State::NoService(_) => None,
        }
    }
}

/// What the window says when the login keyring is locked.
pub const LOCKED_LINE: &str = "The login keyring is locked, so this run keeps no history, \
     sessions, saved logins or cookies; to unlock it run `ermine store unlock` in a \
     terminal (it asks for the keyring password), then restart Ermine.";

/// What the window says when the Secret Service has no default keyring.
pub const NO_KEYRING_LINE: &str = "There is no default keyring, so this run keeps no \
     history, sessions, saved logins or cookies; to make one run `ermine store unlock` in a \
     terminal (it asks for a password for the new keyring), then restart Ermine.";

/// What the window says when the Secret Service does not answer.
pub const NO_ANSWER_LINE: &str = "The Secret Service did not answer, so this run keeps no \
     history, sessions, saved logins or cookies; restart Ermine once it answers \
     (`ermine store unlock` in a terminal checks it).";

/// How long a probe waits for the service (it may be started on demand first).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// A `secret-tool` call that took this long without succeeding may have shown a dialog
/// that was dismissed or left unanswered: no further call this run.
pub const SLOW_CALL: Duration = Duration::from_secs(1);

/// The state from a probe's outcome: `Ok(locked)`, or the D-Bus error's name (None for a
/// local error such as a timeout) and message.
pub fn classify(outcome: Result<bool, (Option<String>, String)>) -> State {
    match outcome {
        Ok(true) => State::Locked,
        Ok(false) => State::Unlocked,
        Err((Some(name), msg)) => match name.as_str() {
            // The alias names no collection.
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
        // GLib's own words for its timeout are "Timeout was reached" (G_IO_ERROR_TIMED_OUT):
        // a keyring daemon that holds the name and never answers (stopped, hung). Read as
        // "no service" it left the store waiting 30 s on a `secret-tool` that never returned.
        Err((None, msg)) if is_timeout(&msg) => State::NoAnswer,
        Err((None, msg)) => State::NoService(msg),
    }
}

/// A local error that says the call ran out of time.
fn is_timeout(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("timed out") || m.contains("timeout")
}

/// How long a probe may take in all, connecting to the bus included: GIO's connect and
/// `Hello` (`g_bus_get_sync`) have no timeout of their own, so a bus that accepts and never
/// answers held the main thread before the window existed.
pub const PROBE_BOUND: Duration = Duration::from_secs(4);

/// Probe the default collection now (never prompts; at most [`PROBE_BOUND`]: the D-Bus
/// work runs on a thread, and one that has not answered by then is left to finish alone
/// and read as [`State::NoAnswer`]).
pub fn probe() -> State {
    #[cfg(target_os = "linux")]
    {
        bounded(PROBE_BOUND, dbus::default_collection_locked)
    }
    #[cfg(not(target_os = "linux"))]
    {
        State::Unlocked
    }
}

/// `ask` on a thread of its own, classified; [`State::NoAnswer`] when it has not answered
/// within `bound` (or the thread could not start: no answer either).
fn bounded(
    bound: Duration,
    ask: impl FnOnce() -> Result<bool, (Option<String>, String)> + Send + 'static,
) -> State {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("secret-probe".into())
        .spawn(move || {
            let _ = tx.send(ask());
        });
    if spawned.is_err() {
        return State::NoAnswer;
    }
    match rx.recv_timeout(bound) {
        Ok(outcome) => classify(outcome),
        Err(_) => State::NoAnswer,
    }
}

/// The browser's first probe, taken once before Chromium starts (`main`): it decides
/// Chromium's `--password-store` and profile and whether the store opens at all.
pub fn at_start() -> &'static State {
    static AT_START: OnceLock<State> = OnceLock::new();
    AT_START.get_or_init(|| {
        let started = std::time::Instant::now();
        let s = probe();
        tracing::info!(state = ?s, elapsed = ?started.elapsed(), "secret service: default collection");
        s
    })
}

/// Why `secret-tool` may no longer be run this run, once something closed the gate.
static CLOSED: Mutex<Option<String>> = Mutex::new(None);

fn close(why: String) {
    let mut c = CLOSED.lock().unwrap_or_else(|e| e.into_inner());
    if c.is_none() {
        tracing::warn!("secret service: no more requests this run: {why}");
        *c = Some(why);
    }
}

/// Before a `secret-tool` call of the browser: `Err(why)` when it could show a dialog
/// (the default collection is locked or missing now) or when an earlier call failed or may
/// have shown one. The command line (`ermine store unlock`) does not come through here.
pub fn gate() -> Result<(), String> {
    gate_with(probe)
}

fn gate_with(probe: impl FnOnce() -> State) -> Result<(), String> {
    if let Some(why) = CLOSED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Err(why);
    }
    let s = probe();
    if s.may_ask() {
        return Ok(());
    }
    let why = s.line().unwrap_or(LOCKED_LINE).to_string();
    close(why.clone());
    Err(why)
}

/// After a browser's `secret-tool` call: one that failed, or that took [`SLOW_CALL`] or
/// longer without succeeding (a dialog was up), closes the gate for the rest of the run.
/// `not_found` is the plain "no such item" answer, which is not a failure when quick.
pub fn after_call(ok: bool, not_found: bool, took: Duration, what: &str) {
    if ok || (not_found && took < SLOW_CALL) {
        return;
    }
    let dialog = if took >= SLOW_CALL {
        " (an unlock dialog may have been dismissed)"
    } else {
        ""
    };
    close(format!(
        "{what} failed after {} ms{dialog}; Ermine asks the Secret Service nothing more \
         until it restarts",
        took.as_millis()
    ));
}

/// Whether the last `secret-tool` call failed after [`SLOW_CALL`] or more: a dialog was up
/// and dismissed or left unanswered (`ermine store unlock` then asks nothing more).
static LAST_CALL_SLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// After every `secret-tool` call (browser or command line).
pub fn record_call(ok: bool, took: Duration) {
    LAST_CALL_SLOW.store(
        !ok && took >= SLOW_CALL,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// See [`LAST_CALL_SLOW`].
pub fn last_call_slow() -> bool {
    LAST_CALL_SLOW.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    *CLOSED.lock().unwrap() = None;
}

#[cfg(target_os = "linux")]
mod dbus {
    //! One D-Bus property read through GIO (libgio is there wherever libcef is).
    use std::ffi::{CStr, CString, c_char, c_int, c_void};

    #[repr(C)]
    struct GError {
        domain: u32,
        code: c_int,
        message: *mut c_char,
    }

    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        fn g_bus_get_sync(
            bus_type: c_int,
            cancellable: *mut c_void,
            error: *mut *mut GError,
        ) -> *mut c_void;
        fn g_dbus_connection_call_sync(
            connection: *mut c_void,
            bus_name: *const c_char,
            object_path: *const c_char,
            interface_name: *const c_char,
            method_name: *const c_char,
            parameters: *mut c_void,
            reply_type: *const c_void,
            flags: c_int,
            timeout_msec: c_int,
            cancellable: *mut c_void,
            error: *mut *mut GError,
        ) -> *mut c_void;
        fn g_dbus_error_get_remote_error(error: *const GError) -> *mut c_char;
        fn g_dbus_error_strip_remote_error(error: *mut GError) -> c_int;
    }

    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        fn g_variant_new_string(s: *const c_char) -> *mut c_void;
        fn g_variant_new_tuple(children: *const *mut c_void, n: usize) -> *mut c_void;
        fn g_variant_get_child_value(v: *mut c_void, i: usize) -> *mut c_void;
        fn g_variant_get_variant(v: *mut c_void) -> *mut c_void;
        fn g_variant_is_of_type(v: *mut c_void, t: *const c_void) -> c_int;
        fn g_variant_get_boolean(v: *mut c_void) -> c_int;
        fn g_variant_unref(v: *mut c_void);
        fn g_error_free(e: *mut GError);
        fn g_free(p: *mut c_void);
    }

    const G_BUS_TYPE_SESSION: c_int = 2;
    const G_DBUS_CALL_FLAGS_NONE: c_int = 0;

    /// The session bus connection, made once. None without a session bus to reach:
    /// without an address GIO would try to launch one (`dbus-launch --autolaunch`).
    fn session_bus() -> Result<*mut c_void, String> {
        static BUS: std::sync::OnceLock<Result<usize, String>> = std::sync::OnceLock::new();
        BUS.get_or_init(|| {
            let address = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").filter(|a| !a.is_empty());
            let socket = std::env::var_os("XDG_RUNTIME_DIR")
                .map(|d| std::path::Path::new(&d).join("bus"))
                .filter(|p| p.exists());
            if address.is_none() && socket.is_none() {
                return Err("no session bus (DBUS_SESSION_BUS_ADDRESS is not set)".into());
            }
            let mut err: *mut GError = std::ptr::null_mut();
            // SAFETY: plain GIO call; the connection is GIO's shared one, kept for the run.
            let bus = unsafe { g_bus_get_sync(G_BUS_TYPE_SESSION, std::ptr::null_mut(), &mut err) };
            if bus.is_null() {
                return Err(take_error(err).1);
            }
            Ok(bus as usize)
        })
        .clone()
        .map(|b| b as *mut c_void)
    }

    /// The error's D-Bus name (None for a local error) and message; frees it.
    fn take_error(err: *mut GError) -> (Option<String>, String) {
        if err.is_null() {
            return (None, "unknown error".into());
        }
        // SAFETY: `err` is a GError GIO handed us; read, then freed once.
        unsafe {
            let name = g_dbus_error_get_remote_error(err);
            let remote = if name.is_null() {
                None
            } else {
                let s = CStr::from_ptr(name).to_string_lossy().into_owned();
                g_free(name.cast());
                g_dbus_error_strip_remote_error(err);
                Some(s)
            };
            let msg = if (*err).message.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*err).message)
                    .to_string_lossy()
                    .into_owned()
            };
            g_error_free(err);
            (remote, msg)
        }
    }

    /// `org.freedesktop.DBus.Properties.Get("org.freedesktop.Secret.Collection", "Locked")`
    /// on the default alias.
    pub fn default_collection_locked() -> Result<bool, (Option<String>, String)> {
        let bus = session_bus().map_err(|e| (None, e))?;
        let c = |s: &str| CString::new(s).expect("no NUL");
        let (dest, path, iface, method) = (
            c("org.freedesktop.secrets"),
            c("/org/freedesktop/secrets/aliases/default"),
            c("org.freedesktop.DBus.Properties"),
            c("Get"),
        );
        let (prop_iface, prop) = (c("org.freedesktop.Secret.Collection"), c("Locked"));
        let mut err: *mut GError = std::ptr::null_mut();
        // SAFETY: GVariant/GIO calls with valid strings; the floating tuple is consumed by
        // the call, the reply and its children are unreffed once each.
        unsafe {
            let args = [
                g_variant_new_string(prop_iface.as_ptr()),
                g_variant_new_string(prop.as_ptr()),
            ];
            let params = g_variant_new_tuple(args.as_ptr(), 2);
            let reply = g_dbus_connection_call_sync(
                bus,
                dest.as_ptr(),
                path.as_ptr(),
                iface.as_ptr(),
                method.as_ptr(),
                params,
                std::ptr::null(),
                G_DBUS_CALL_FLAGS_NONE,
                super::PROBE_TIMEOUT.as_millis() as c_int,
                std::ptr::null_mut(),
                &mut err,
            );
            if reply.is_null() {
                return Err(take_error(err));
            }
            let boxed = g_variant_get_child_value(reply, 0);
            let value = g_variant_get_variant(boxed);
            let boolean = c"b";
            let out = if g_variant_is_of_type(value, boolean.as_ptr().cast()) != 0 {
                Ok(g_variant_get_boolean(value) != 0)
            } else {
                Err((None, "Locked is not a boolean".into()))
            };
            g_variant_unref(value);
            g_variant_unref(boxed);
            g_variant_unref(reply);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(name: &str) -> Result<bool, (Option<String>, String)> {
        Err((Some(name.into()), "x".into()))
    }

    #[test]
    fn probe_outcomes() {
        assert_eq!(classify(Ok(false)), State::Unlocked);
        assert_eq!(classify(Ok(true)), State::Locked);
        assert_eq!(
            classify(err("org.freedesktop.Secret.Error.NoSuchObject")),
            State::NoKeyring
        );
        assert_eq!(
            classify(err("org.freedesktop.DBus.Error.UnknownObject")),
            State::NoKeyring
        );
        assert_eq!(
            classify(err("org.freedesktop.DBus.Error.NoReply")),
            State::NoAnswer
        );
        assert_eq!(
            classify(Err((None, "Timeout was reached: timed out".into()))),
            State::NoAnswer
        );
        // What GLib says when the keyring daemon holds the name and never answers (seen
        // with gnome-keyring-daemon stopped by SIGSTOP; klugutils' hostile rehearsal).
        assert_eq!(
            classify(Err((None, "Timeout was reached".into()))),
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
    fn a_probe_that_hangs_is_no_answer_in_time() {
        let started = std::time::Instant::now();
        let s = bounded(Duration::from_millis(200), || {
            std::thread::sleep(Duration::from_secs(5));
            Ok(false)
        });
        assert_eq!(s, State::NoAnswer);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(bounded(Duration::from_secs(5), || Ok(true)), State::Locked);
        assert_eq!(
            bounded(Duration::from_secs(5), || Err((
                Some("org.freedesktop.Secret.Error.NoSuchObject".into()),
                "x".into()
            ))),
            State::NoKeyring
        );
    }

    #[test]
    fn what_each_state_allows() {
        assert!(State::Unlocked.may_ask());
        assert!(State::NoService(String::new()).may_ask());
        for s in [State::Locked, State::NoKeyring, State::NoAnswer] {
            assert!(!s.may_ask(), "{s:?}");
            assert!(s.keep_chromium_away(), "{s:?}");
            assert!(s.line().is_some(), "{s:?}");
        }
        assert!(!State::Unlocked.keep_chromium_away());
        assert!(!State::NoService(String::new()).keep_chromium_away());
    }

    /// The gate: refused while locked, and after a failed or slow call nothing more is
    /// asked this run, even once the collection reads as unlocked again. (The only test
    /// that touches the gate: `secret_tool::run` skips it under `cfg(test)`.)
    #[test]
    fn the_gate_never_asks_twice() {
        reset_for_tests();
        assert!(gate_with(|| State::Unlocked).is_ok());
        // A quick "no such item" keeps it open; a slow or failed call closes it.
        after_call(false, true, Duration::from_millis(20), "a lookup");
        assert!(gate_with(|| State::Unlocked).is_ok());
        after_call(false, true, SLOW_CALL, "a lookup");
        let why = gate_with(|| State::Unlocked).unwrap_err();
        assert!(why.contains("nothing more until it restarts"), "{why}");

        reset_for_tests();
        assert_eq!(gate_with(|| State::Locked).unwrap_err(), LOCKED_LINE);
        assert!(
            gate_with(|| State::Unlocked).is_err(),
            "locked once, closed for the run"
        );

        reset_for_tests();
        after_call(false, false, Duration::from_millis(5), "a store");
        assert!(
            gate_with(|| State::Unlocked).is_err(),
            "a failure closes it"
        );
        reset_for_tests();

        // `ermine store unlock` stores after a lookup only when that lookup showed no
        // dialog (it failed quickly, or succeeded).
        record_call(false, SLOW_CALL);
        assert!(last_call_slow());
        record_call(false, Duration::from_millis(30));
        assert!(!last_call_slow());
        record_call(true, SLOW_CALL * 3);
        assert!(!last_call_slow());
    }
}
