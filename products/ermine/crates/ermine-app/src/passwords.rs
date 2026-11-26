//! The OS secret store behind saved logins (`shell/passwords.rs` asks; this file talks to
//! the store). Every call blocks (a Keychain or Secret Service call may wait for an unlock
//! dialog), so the shell runs them on a short-lived thread of their own, never on the main
//! thread.
//!
//! - macOS: internet-password items in the Keychain through Security.framework
//!   (`SecItemAdd`/`SecItemCopyMatching`/`SecItemUpdate`/`SecItemDelete`, raw FFI): server
//!   = host, protocol http/https, port, account = username, label "Ermine: HOST" and the
//!   creator code `ErMn`, which every query names, so Ermine only ever sees its own
//!   items. `ERMINE_TEST_KEYCHAIN=<path>` (tests) uses that keychain file instead of the
//!   default one and turns the Keychain's dialogs off for the process (a call that would
//!   ask fails instead).
//! - Linux: the Secret Service (GNOME Keyring, KWallet) through `secret-tool` from
//!   libsecret: `store` reads the password from its stdin, `lookup` prints it, so a
//!   password never is on a command line. Items carry `application=ermine`,
//!   `ermine-origin` and `ermine-user`.
//! - `ERMINE_TEST_PASSWORD_STORE=<dir>` (tests only): `<dir>/passwords.json` in plain
//!   text, so the smoke test runs without a keyring. Used only while the variable is set.
//!
//! Passwords cross this module as [`Secret`]s: not printable, zeroed when dropped.

use ermine_core::passwords::{Login, Parts, TestStore};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A password in memory. `Debug` hides it; the bytes are overwritten on drop.
pub struct Secret(String);

impl Secret {
    pub fn new(s: String) -> Self {
        Self(s)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, and the string is not used again.
        let bytes = unsafe { self.0.as_mut_vec() };
        for b in bytes.iter_mut() {
            // SAFETY: `b` is a valid, aligned byte of the vector.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Where logins are kept.
pub enum Store {
    /// The macOS Keychain: the default keychain, or (tests) the file given.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Keychain(Option<PathBuf>),
    /// The Secret Service through this `secret-tool`.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SecretTool(String),
    /// `ERMINE_TEST_PASSWORD_STORE`.
    Test(PathBuf),
    /// No store on this system: why, and what to install.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Missing(String),
}

/// What Linux needs for saving logins.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const LINUX_PACKAGES: &str = "secret-tool, from libsecret (Arch: libsecret; Debian and \
     Ubuntu: libsecret-tools; Fedora: libsecret), and a Secret Service such as GNOME Keyring \
     or KWallet";

/// The store, chosen once from the environment.
pub fn store() -> &'static Store {
    static STORE: OnceLock<Store> = OnceLock::new();
    STORE.get_or_init(|| {
        if let Some(dir) = std::env::var_os("ERMINE_TEST_PASSWORD_STORE").filter(|d| !d.is_empty()) {
            tracing::warn!(
                "passwords: ERMINE_TEST_PASSWORD_STORE is set: logins go to a plain-text test store in {}",
                Path::new(&dir).display()
            );
            return Store::Test(PathBuf::from(dir));
        }
        #[cfg(target_os = "macos")]
        {
            let test = std::env::var_os("ERMINE_TEST_KEYCHAIN")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from);
            if let Some(p) = &test {
                tracing::info!("passwords: test keychain {}", p.display());
            }
            Store::Keychain(test)
        }
        // A login keyring locked at start stays unasked for the run (`secret_service`).
        #[cfg(target_os = "linux")]
        if crate::in_memory_profile()
            && let Some(line) = crate::secret_service::at_start().line()
        {
            return Store::Missing(line.to_string());
        }
        #[cfg(not(target_os = "macos"))]
        match crate::process::which("secret-tool") {
            Some(path) => Store::SecretTool(path),
            None => Store::Missing(format!("secret-tool is not installed; saving logins needs {LINUX_PACKAGES}.")),
        }
    })
}

impl Store {
    /// For messages and `ermine://passwords`.
    pub fn name(&self) -> String {
        match self {
            Store::Keychain(None) => "the macOS Keychain".into(),
            Store::Keychain(Some(p)) => format!("the test keychain {}", p.display()),
            Store::SecretTool(_) => "the Secret Service (secret-tool)".into(),
            Store::Test(d) => format!("the plain-text test store in {}", d.display()),
            Store::Missing(_) => "no secret store".into(),
        }
    }

    /// Why there is no store, if there is none.
    pub fn missing(&self) -> Option<&str> {
        match self {
            Store::Missing(why) => Some(why),
            _ => None,
        }
    }

    /// Every saved login (no passwords).
    pub fn list(&self) -> Result<Vec<Login>, String> {
        match self {
            Store::Test(dir) => Ok(test_read(dir)?.logins()),
            #[cfg(target_os = "macos")]
            Store::Keychain(kc) => keychain::list(kc.as_deref()),
            Store::SecretTool(tool) => secret_tool::list(tool),
            Store::Missing(why) => Err(why.clone()),
            #[cfg(not(target_os = "macos"))]
            Store::Keychain(_) => Err("no Keychain here".into()),
        }
    }

    /// `login`'s password, None when it is not saved.
    pub fn get(&self, login: &Login) -> Result<Option<Secret>, String> {
        match self {
            Store::Test(dir) => Ok(test_read(dir)?
                .get(login)
                .map(|p| Secret::new(p.to_string()))),
            #[cfg(target_os = "macos")]
            Store::Keychain(kc) => keychain::get(kc.as_deref(), login),
            Store::SecretTool(tool) => secret_tool::get(tool, login),
            Store::Missing(why) => Err(why.clone()),
            #[cfg(not(target_os = "macos"))]
            Store::Keychain(_) => Err("no Keychain here".into()),
        }
    }

    /// Save `login` with `password`, replacing the one saved.
    pub fn set(&self, login: &Login, password: &Secret) -> Result<(), String> {
        match self {
            Store::Test(dir) => {
                let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut s = test_read(dir)?;
                s.set(login, password.expose());
                test_write(dir, &s)
            }
            #[cfg(target_os = "macos")]
            Store::Keychain(kc) => keychain::set(kc.as_deref(), login, password),
            Store::SecretTool(tool) => secret_tool::set(tool, login, password),
            Store::Missing(why) => Err(why.clone()),
            #[cfg(not(target_os = "macos"))]
            Store::Keychain(_) => Err("no Keychain here".into()),
        }
    }

    /// Delete `login`; false when it was not saved.
    pub fn delete(&self, login: &Login) -> Result<bool, String> {
        match self {
            Store::Test(dir) => {
                let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut s = test_read(dir)?;
                let found = s.delete(login);
                test_write(dir, &s)?;
                Ok(found)
            }
            #[cfg(target_os = "macos")]
            Store::Keychain(kc) => keychain::delete(kc.as_deref(), login),
            Store::SecretTool(tool) => secret_tool::delete(tool, login),
            Store::Missing(why) => Err(why.clone()),
            #[cfg(not(target_os = "macos"))]
            Store::Keychain(_) => Err("no Keychain here".into()),
        }
    }
}

/// Navigations held while the shell reads a submitted login: browser id -> until when, and
/// the parked requests' callbacks.
struct Holds {
    until: Vec<(i32, std::time::Instant)>,
    parked: Vec<(i32, crate::shell::ThreadSafe<cef::Callback>)>,
}

static HOLDS: Mutex<Holds> = Mutex::new(Holds {
    until: Vec::new(),
    parked: Vec::new(),
});

/// A login was submitted in `browser` (main thread): its navigations wait (`park`) until
/// `release`, at most `max`, so the form's next document cannot replace the old one
/// before the shell has taken the values from it. A form posting to a fast server
/// commits its answer in a few milliseconds, sooner than a DevTools round trip.
pub fn hold(browser: i32, max: std::time::Duration) {
    let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    h.until.retain(|(b, _)| *b != browser);
    h.until.push((browser, std::time::Instant::now() + max));
}

/// From `on_before_resource_load` (IO thread), for a navigation of `browser`: true when it
/// is held, `cb` parked until `release`.
pub fn park(browser: i32, cb: crate::shell::ThreadSafe<cef::Callback>) -> bool {
    let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    h.until.retain(|(_, t)| *t > now);
    if !h.until.iter().any(|(b, _)| *b == browser) {
        return false;
    }
    h.parked.push((browser, cb));
    true
}

/// Let `browser`'s navigations go (any thread: a CEF callback may continue from any).
pub fn release(browser: i32) {
    let parked: Vec<_> = {
        let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
        h.until.retain(|(b, _)| *b != browser);
        let (go, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut h.parked)
            .into_iter()
            .partition(|(b, _)| *b == browser);
        h.parked = keep;
        go
    };
    for (_, cb) in parked {
        cef::ImplCallback::cont(&cb.0);
    }
}

static TEST_LOCK: Mutex<()> = Mutex::new(());

fn test_file(dir: &Path) -> PathBuf {
    dir.join("passwords.json")
}

fn test_read(dir: &Path) -> Result<TestStore, String> {
    match std::fs::read_to_string(test_file(dir)) {
        Ok(text) => TestStore::parse(&text).map_err(|e| format!("test store: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TestStore::default()),
        Err(e) => Err(format!("test store: {e}")),
    }
}

fn test_write(dir: &Path, s: &TestStore) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir).map_err(|e| format!("test store: {e}"))?;
    let tmp = dir.join("passwords.json.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("test store: {e}"))?;
    f.write_all(s.to_text().as_bytes())
        .and_then(|_| std::fs::rename(&tmp, test_file(dir)))
        .map_err(|e| format!("test store: {e}"))
}

/// The label of a login's item, as Keychain Access and Seahorse show it.
fn label(login: &Login) -> String {
    format!("Ermine: {}", ermine_core::passwords::host(&login.origin))
}

/// The parts of `login`'s origin, or why it has none.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parts(login: &Login) -> Result<Parts, String> {
    Parts::of(&login.origin).ok_or_else(|| format!("not an origin: {}", login.origin))
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) mod secret_tool {
    use super::*;
    use ermine_core::passwords::{APP, ATTR_APP, ATTR_ORIGIN, ATTR_USER};
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// An unlock dialog may be up: wait for the user, but not forever.
    const TIMEOUT: Duration = Duration::from_secs(120);

    fn attrs(login: &Login) -> Vec<String> {
        vec![
            ATTR_APP.into(),
            APP.into(),
            ATTR_ORIGIN.into(),
            login.origin.clone(),
            ATTR_USER.into(),
            login.user.clone(),
        ]
    }

    /// Run `tool args`, `input` on its stdin: (exit success, stdout, stderr). In the browser
    /// every call goes through `secret_service::gate` first (never while the keyring is
    /// locked, nothing more after a failed or slow call); `ermine store` in a terminal may
    /// ask, since its user is there to answer.
    pub(crate) fn run(
        tool: &str,
        args: &[String],
        input: Option<&str>,
    ) -> Result<(bool, Secret, String), String> {
        let gated = !cfg!(test) && !crate::store::cli();
        if gated {
            crate::secret_service::gate()?;
        } else if !cfg!(test) && crate::secret_service::last_call_slow() {
            // `ermine store`: the user dismissed a dialog already; never a second one.
            return Err("the keyring stayed locked; nothing more is asked".into());
        }
        let started = Instant::now();
        let what = format!("secret-tool {}", args.first().map_or("", String::as_str));
        let out = run_ungated(tool, args, input);
        crate::secret_service::record_call(matches!(&out, Ok((true, _, _))), started.elapsed());
        if gated {
            let (ok, not_found) = match &out {
                Ok((ok, _, err)) => (*ok, !*ok && err.is_empty()),
                Err(_) => (false, false),
            };
            crate::secret_service::after_call(ok, not_found, started.elapsed(), &what);
        }
        out
    }

    fn run_ungated(
        tool: &str,
        args: &[String],
        input: Option<&str>,
    ) -> Result<(bool, Secret, String), String> {
        let mut child = Command::new(tool)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("secret-tool: {e}"))?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take())
            && let Err(e) = stdin.write_all(text.as_bytes())
        {
            // It stopped reading (exited, most likely): reap it rather than leave a zombie.
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("secret-tool: {e}"));
        }
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            Secret::new(s)
        });
        let err_reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        });
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if started.elapsed() > TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("secret-tool did not answer within 2 minutes".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("secret-tool: {e}")),
            }
        };
        let stdout = reader.join().unwrap_or_else(|_| Secret::new(String::new()));
        let stderr = err_reader.join().unwrap_or_default();
        Ok((status.success(), stdout, stderr.trim().to_string()))
    }

    fn failed(what: &str, stderr: &str) -> String {
        if stderr.is_empty() {
            format!(
                "secret-tool {what} failed (is a Secret Service such as GNOME Keyring or KWallet running?)"
            )
        } else {
            format!("secret-tool {what}: {stderr}")
        }
    }

    pub fn list(tool: &str) -> Result<Vec<Login>, String> {
        let args: Vec<String> = ["search", "--all", ATTR_APP, APP]
            .map(String::from)
            .to_vec();
        let (ok, out, err) = run(tool, &args, None)?;
        // `search` finding nothing exits 1 with nothing on stderr.
        if !ok && !err.is_empty() {
            return Err(failed("search", &err));
        }
        // The attribute lines go to stdout or stderr depending on the version.
        let mut logins = ermine_core::passwords::parse_secret_tool(out.expose());
        logins.extend(ermine_core::passwords::parse_secret_tool(&err));
        Ok(ermine_core::passwords::sorted(logins))
    }

    pub fn get(tool: &str, login: &Login) -> Result<Option<Secret>, String> {
        let mut args = vec!["lookup".to_string()];
        args.extend(attrs(login));
        let (ok, out, err) = run(tool, &args, None)?;
        if !ok {
            return if err.is_empty() {
                Ok(None)
            } else {
                Err(failed("lookup", &err))
            };
        }
        let mut s = out.expose().to_string();
        // Older versions end the secret with a newline.
        if s.ends_with('\n') {
            s.pop();
        }
        Ok(Some(Secret::new(s)))
    }

    pub fn set(tool: &str, login: &Login, password: &Secret) -> Result<(), String> {
        let mut args = vec!["store".to_string(), format!("--label={}", label(login))];
        args.extend(attrs(login));
        let (ok, _out, err) = run(tool, &args, Some(password.expose()))?;
        if ok {
            Ok(())
        } else {
            Err(failed("store", &err))
        }
    }

    pub fn delete(tool: &str, login: &Login) -> Result<bool, String> {
        let found = get(tool, login)?.is_some();
        let mut args = vec!["clear".to_string()];
        args.extend(attrs(login));
        let (ok, _out, err) = run(tool, &args, None)?;
        if !ok && !err.is_empty() {
            return Err(failed("clear", &err));
        }
        Ok(found)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The input reaches the tool and its stdin is closed (`cat` ends); a tool that stops
        /// reading fails the call and is reaped, not left a zombie.
        #[test]
        fn run_feeds_stdin_and_reaps_on_a_write_error() {
            let (ok, out, _) = run("/bin/cat", &[], Some("secret")).unwrap();
            assert!(ok);
            assert_eq!(out.expose(), "secret");

            let dir = std::env::temp_dir().join(format!("ermine-run-{}", std::process::id()));
            let pidfile = dir.join("pid");
            std::fs::create_dir_all(&dir).unwrap();
            let script = format!("echo $$ > {}; exec 0<&-; exit 3", pidfile.display());
            let big = "x".repeat(1 << 20);
            let err = run("/bin/sh", &["-c".into(), script], Some(&big)).unwrap_err();
            assert!(err.starts_with("secret-tool: "), "{err}");
            let pid: libc::pid_t = std::fs::read_to_string(&pidfile)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            // SAFETY: signal 0 only checks that the process exists (a zombie does).
            assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "sh is a zombie");
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod keychain {
    //! Security.framework's SecItem calls on Keychain internet passwords, with the bits of
    //! CoreFoundation they need, as raw FFI (no crate binds them yet in this workspace).
    use super::*;
    use std::ffi::{CString, c_char, c_void};

    type CFTypeRef = *const c_void;
    type CFIndex = isize;
    type OSStatus = i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CFRange {
        location: CFIndex,
        length: CFIndex,
    }

    const UTF8: u32 = 0x0800_0100;
    const NUMBER_SINT32: CFIndex = 3;
    const ERR_NOT_FOUND: OSStatus = -25300;
    /// `ErMn`: the creator code of Ermine's items.
    const CREATOR: i32 = 0x4572_4d6e;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        static kCFTypeArrayCallBacks: u8;
        static kCFBooleanTrue: CFTypeRef;
        fn CFDictionaryCreateMutable(
            alloc: CFTypeRef,
            capacity: CFIndex,
            keys: *const u8,
            values: *const u8,
        ) -> CFTypeRef;
        fn CFDictionarySetValue(d: CFTypeRef, key: CFTypeRef, value: CFTypeRef);
        fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            bytes: *const u8,
            len: CFIndex,
            encoding: u32,
            external: u8,
        ) -> CFTypeRef;
        fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
        fn CFStringGetBytes(
            s: CFTypeRef,
            range: CFRange,
            encoding: u32,
            loss: u8,
            external: u8,
            buf: *mut u8,
            max: CFIndex,
            used: *mut CFIndex,
        ) -> CFIndex;
        fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
        fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
        fn CFDataGetLength(d: CFTypeRef) -> CFIndex;
        fn CFNumberCreate(alloc: CFTypeRef, kind: CFIndex, value: *const c_void) -> CFTypeRef;
        fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
        fn CFArrayCreate(
            alloc: CFTypeRef,
            values: *const CFTypeRef,
            n: CFIndex,
            callbacks: *const u8,
        ) -> CFTypeRef;
        fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
        fn CFGetTypeID(t: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFRelease(t: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFTypeRef;
        static kSecClassInternetPassword: CFTypeRef;
        static kSecClassGenericPassword: CFTypeRef;
        static kSecAttrService: CFTypeRef;
        static kSecAttrServer: CFTypeRef;
        static kSecAttrProtocol: CFTypeRef;
        static kSecAttrProtocolHTTP: CFTypeRef;
        static kSecAttrProtocolHTTPS: CFTypeRef;
        static kSecAttrPort: CFTypeRef;
        static kSecAttrAccount: CFTypeRef;
        static kSecAttrLabel: CFTypeRef;
        static kSecAttrComment: CFTypeRef;
        static kSecAttrCreator: CFTypeRef;
        static kSecValueData: CFTypeRef;
        static kSecReturnAttributes: CFTypeRef;
        static kSecReturnData: CFTypeRef;
        static kSecReturnRef: CFTypeRef;
        static kSecMatchLimit: CFTypeRef;
        static kSecMatchLimitAll: CFTypeRef;
        static kSecMatchLimitOne: CFTypeRef;
        static kSecMatchItemList: CFTypeRef;
        static kSecMatchSearchList: CFTypeRef;
        static kSecUseKeychain: CFTypeRef;
        fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFTypeRef, attributes: CFTypeRef) -> OSStatus;
        fn SecItemDelete(query: CFTypeRef) -> OSStatus;
        fn SecKeychainOpen(path: *const c_char, keychain: *mut CFTypeRef) -> OSStatus;
        fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> OSStatus;
        fn SecKeychainGetUserInteractionAllowed(allowed: *mut u8) -> OSStatus;
        fn SecCopyErrorMessageString(status: OSStatus, reserved: *mut c_void) -> CFTypeRef;
    }

    /// An owned CF object, released on drop.
    struct Cf(CFTypeRef);

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own one reference (a Create/Copy result).
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn string(s: &str) -> Cf {
        // SAFETY: valid UTF-8 bytes and their length.
        Cf(unsafe {
            CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, 0)
        })
    }

    fn number(n: i32) -> Cf {
        // SAFETY: `n` is a live i32 for kCFNumberSInt32Type.
        Cf(unsafe { CFNumberCreate(std::ptr::null(), NUMBER_SINT32, (&n as *const i32).cast()) })
    }

    fn data(bytes: &[u8]) -> Cf {
        // SAFETY: the slice and its length; CFData copies the bytes.
        Cf(unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) })
    }

    fn array(items: &[CFTypeRef]) -> Cf {
        // SAFETY: `items` are live CF objects; the array retains them.
        Cf(unsafe {
            CFArrayCreate(
                std::ptr::null(),
                items.as_ptr(),
                items.len() as CFIndex,
                &kCFTypeArrayCallBacks,
            )
        })
    }

    /// A mutable dictionary with CF retain/release callbacks.
    struct Dict(Cf, Vec<Cf>);

    impl Dict {
        fn new() -> Self {
            // SAFETY: the standard CFType callbacks.
            let d = unsafe {
                CFDictionaryCreateMutable(
                    std::ptr::null(),
                    0,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                )
            };
            Dict(Cf(d), Vec::new())
        }

        fn set(&mut self, key: CFTypeRef, value: CFTypeRef) -> &mut Self {
            // SAFETY: both are live CF objects; the dictionary retains them.
            unsafe { CFDictionarySetValue(self.0.0, key, value) };
            self
        }

        /// Set a value this dictionary keeps alive (it retains it; the `Cf` is ours).
        fn own(&mut self, key: CFTypeRef, value: Cf) -> &mut Self {
            self.set(key, value.0);
            self.1.push(value);
            self
        }

        fn as_ptr(&self) -> CFTypeRef {
            self.0.0
        }
    }

    fn to_string(s: CFTypeRef) -> Option<String> {
        // SAFETY: type-checked CFString; the buffer is sized by CFStringGetBytes' own count.
        unsafe {
            if s.is_null() || CFGetTypeID(s) != CFStringGetTypeID() {
                return None;
            }
            let range = CFRange {
                location: 0,
                length: CFStringGetLength(s),
            };
            let mut used: CFIndex = 0;
            CFStringGetBytes(s, range, UTF8, 0, 0, std::ptr::null_mut(), 0, &mut used);
            let mut buf = vec![0u8; used as usize];
            CFStringGetBytes(s, range, UTF8, 0, 0, buf.as_mut_ptr(), used, &mut used);
            String::from_utf8(buf).ok()
        }
    }

    fn to_i32(n: CFTypeRef) -> Option<i32> {
        // SAFETY: type-checked CFNumber, read into a live i32.
        unsafe {
            if n.is_null() || CFGetTypeID(n) != CFNumberGetTypeID() {
                return None;
            }
            let mut v: i32 = 0;
            (CFNumberGetValue(n, NUMBER_SINT32, (&mut v as *mut i32).cast()) != 0).then_some(v)
        }
    }

    fn status_text(status: OSStatus) -> String {
        // SAFETY: returns a CFString we own, or null.
        let s = Cf(unsafe { SecCopyErrorMessageString(status, std::ptr::null_mut()) });
        let text = to_string(s.0).unwrap_or_default();
        format!("Keychain: {text} ({status})")
    }

    /// The test keychain, opened once; dialogs are turned off for the process with it.
    fn test_keychain(path: &Path) -> Result<CFTypeRef, String> {
        struct Kc(CFTypeRef);
        // SAFETY: a SecKeychainRef may be used from any thread.
        unsafe impl Send for Kc {}
        unsafe impl Sync for Kc {}
        static KC: OnceLock<Result<Kc, String>> = OnceLock::new();
        let kc = KC.get_or_init(|| {
            TEST_KEYCHAIN_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
            // SAFETY: plain calls; `kc` receives a reference we keep for the process.
            unsafe {
                SecKeychainSetUserInteractionAllowed(0);
                let path = CString::new(path.as_os_str().as_encoded_bytes())
                    .map_err(|_| "a NUL in ERMINE_TEST_KEYCHAIN".to_string())?;
                let mut kc: CFTypeRef = std::ptr::null();
                match SecKeychainOpen(path.as_ptr(), &mut kc) {
                    0 => Ok(Kc(kc)),
                    st => Err(status_text(st)),
                }
            }
        });
        kc.as_ref().map(|k| k.0).map_err(Clone::clone)
    }

    /// A query for Ermine's items (class, creator), limited to the test keychain.
    fn query(kc: Option<&Path>) -> Result<Dict, String> {
        let mut q = Dict::new();
        // SAFETY: the Security constants are valid CFStrings for the process.
        unsafe {
            q.set(kSecClass, kSecClassInternetPassword);
            q.own(kSecAttrCreator, number(CREATOR));
            if let Some(path) = kc {
                let k = test_keychain(path)?;
                q.own(kSecMatchSearchList, array(&[k]));
            }
        }
        Ok(q)
    }

    /// `query` narrowed to one login.
    fn login_query(kc: Option<&Path>, login: &Login) -> Result<Dict, String> {
        let p = parts(login)?;
        let mut q = query(kc)?;
        // SAFETY: as in `query`.
        unsafe {
            q.own(kSecAttrServer, string(&p.host));
            q.set(
                kSecAttrProtocol,
                if p.https {
                    kSecAttrProtocolHTTPS
                } else {
                    kSecAttrProtocolHTTP
                },
            );
            q.own(kSecAttrPort, number(p.port as i32));
            q.own(kSecAttrAccount, string(&login.user));
        }
        Ok(q)
    }

    pub fn list(kc: Option<&Path>) -> Result<Vec<Login>, String> {
        let mut q = query(kc)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives an array we own.
        let st = unsafe {
            q.set(kSecReturnAttributes, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitAll);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        if st == ERR_NOT_FOUND {
            return Ok(Vec::new());
        }
        if st != 0 {
            return Err(status_text(st));
        }
        let out = Cf(out);
        let mut logins = Vec::new();
        // SAFETY: type-checked array of dictionaries; values are borrowed (Get rule).
        unsafe {
            if CFGetTypeID(out.0) != CFArrayGetTypeID() {
                return Err("Keychain: an unexpected answer".into());
            }
            let https_code = to_string(kSecAttrProtocolHTTPS);
            for i in 0..CFArrayGetCount(out.0) {
                let d = CFArrayGetValueAtIndex(out.0, i);
                if CFGetTypeID(d) != CFDictionaryGetTypeID() {
                    continue;
                }
                let get = |k: CFTypeRef| CFDictionaryGetValue(d, k);
                let (Some(host), Some(user)) = (
                    to_string(get(kSecAttrServer)),
                    to_string(get(kSecAttrAccount)),
                ) else {
                    continue;
                };
                let proto = get(kSecAttrProtocol);
                let https = match to_string(proto) {
                    Some(s) => Some(s) == https_code,
                    // A FourCharCode as a number: 'htps'.
                    None => to_i32(proto) == Some(0x6874_7073),
                };
                let port = to_i32(get(kSecAttrPort)).unwrap_or(0);
                let port = match port {
                    1..=65535 => port as u16,
                    _ if https => 443,
                    _ => 80,
                };
                if let Some(origin) = (Parts { https, host, port }).origin() {
                    logins.push(Login::new(origin, user));
                }
            }
        }
        Ok(ermine_core::passwords::sorted(logins))
    }

    pub fn get(kc: Option<&Path>, login: &Login) -> Result<Option<Secret>, String> {
        let mut q = login_query(kc, login)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives a CFData we own.
        let st = unsafe {
            q.set(kSecReturnData, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        if st == ERR_NOT_FOUND {
            return Ok(None);
        }
        if st != 0 {
            return Err(status_text(st));
        }
        let out = Cf(out);
        // SAFETY: type-checked CFData; its bytes are copied out before it is released.
        unsafe {
            if CFGetTypeID(out.0) != CFDataGetTypeID() {
                return Err("Keychain: an unexpected answer".into());
            }
            let bytes = std::slice::from_raw_parts(
                CFDataGetBytePtr(out.0),
                CFDataGetLength(out.0) as usize,
            );
            match std::str::from_utf8(bytes) {
                Ok(s) => Ok(Some(Secret::new(s.to_string()))),
                Err(_) => Err("Keychain: the saved password is not text".into()),
            }
        }
    }

    /// The item of `login` (a reference we own), None when it is not saved.
    fn item(kc: Option<&Path>, login: &Login) -> Result<Option<Cf>, String> {
        let mut q = login_query(kc, login)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives an item reference we own.
        let st = unsafe {
            q.set(kSecReturnRef, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        match st {
            0 => Ok(Some(Cf(out))),
            ERR_NOT_FOUND => Ok(None),
            _ => Err(status_text(st)),
        }
    }

    pub fn set(kc: Option<&Path>, login: &Login, password: &Secret) -> Result<(), String> {
        let secret = data(password.expose().as_bytes());
        if let Some(it) = item(kc, login)? {
            // The item, searched for where it is (a test keychain is in no search list).
            let mut q = query(kc)?;
            let mut attrs = Dict::new();
            // SAFETY: valid dictionaries of live CF objects.
            let st = unsafe {
                q.own(kSecMatchItemList, array(&[it.0]));
                attrs.set(kSecValueData, secret.0);
                SecItemUpdate(q.as_ptr(), attrs.as_ptr())
            };
            return if st == 0 {
                Ok(())
            } else {
                Err(status_text(st))
            };
        }
        let p = parts(login)?;
        let mut a = Dict::new();
        // SAFETY: as above; the item goes into the test keychain when one is set.
        let st = unsafe {
            a.set(kSecClass, kSecClassInternetPassword);
            a.own(kSecAttrCreator, number(CREATOR));
            a.own(kSecAttrServer, string(&p.host));
            a.set(
                kSecAttrProtocol,
                if p.https {
                    kSecAttrProtocolHTTPS
                } else {
                    kSecAttrProtocolHTTP
                },
            );
            a.own(kSecAttrPort, number(p.port as i32));
            a.own(kSecAttrAccount, string(&login.user));
            a.own(kSecAttrLabel, string(&label(login)));
            a.own(kSecAttrComment, string("Saved by Ermine"));
            a.set(kSecValueData, secret.0);
            if let Some(path) = kc {
                a.set(kSecUseKeychain, test_keychain(path)?);
            }
            SecItemAdd(a.as_ptr(), std::ptr::null_mut())
        };
        if st == 0 {
            Ok(())
        } else {
            Err(status_text(st))
        }
    }

    pub fn delete(kc: Option<&Path>, login: &Login) -> Result<bool, String> {
        let Some(it) = item(kc, login)? else {
            return Ok(false);
        };
        let mut q = query(kc)?;
        // SAFETY: a valid query naming one item reference.
        let st = unsafe {
            q.own(kSecMatchItemList, array(&[it.0]));
            SecItemDelete(q.as_ptr())
        };
        if st == 0 {
            Ok(true)
        } else {
            Err(status_text(st))
        }
    }

    // Generic passwords: the store's key (`store.rs`), service and account, as raw bytes.
    // They go into the default keychain (the login keychain: never synced to iCloud;
    // its ACL names the program that made the item, so Ermine is signed with one stable
    // identity) or, for tests, the keychain file given.

    /// Whether Keychain calls of this process may show a dialog (`ermine store` run
    /// headless turns them off: a call that would ask fails at once instead).
    pub fn set_interaction(allowed: bool) {
        // SAFETY: a plain call on a process-wide setting.
        unsafe { SecKeychainSetUserInteractionAllowed(allowed as u8) };
    }

    /// A test keychain was opened: dialogs stay off for the rest of the process.
    static TEST_KEYCHAIN_OPEN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    /// `f` with Keychain dialogs off, then the setting as it was (off for good once a test
    /// keychain was opened): a read that would ask fails at once instead (`needs_prompt`).
    /// The setting is process-wide, so the browser calls this before Chromium starts.
    pub fn without_interaction<T>(f: impl FnOnce() -> T) -> T {
        let mut before: u8 = 1;
        // SAFETY: plain calls on a process-wide setting; `before` is a live u8.
        unsafe {
            if SecKeychainGetUserInteractionAllowed(&mut before) != 0 {
                before = 1;
            }
            SecKeychainSetUserInteractionAllowed(0);
        }
        let out = f();
        let restore = before != 0 && !TEST_KEYCHAIN_OPEN.load(std::sync::atomic::Ordering::Relaxed);
        set_interaction(restore);
        out
    }

    /// Whether an error from these calls means "only a dialog would have given access"
    /// (interaction not allowed, or the access check failed without one).
    pub fn needs_prompt(err: &str) -> bool {
        err.ends_with("(-25308)") || err.ends_with("(-25293)")
    }

    /// A query for one generic password, limited to the test keychain when one is given.
    fn generic_query(kc: Option<&Path>, service: &str, account: &str) -> Result<Dict, String> {
        let mut q = Dict::new();
        // SAFETY: the Security constants are valid CFStrings for the process.
        unsafe {
            q.set(kSecClass, kSecClassGenericPassword);
            q.own(kSecAttrService, string(service));
            q.own(kSecAttrAccount, string(account));
            if let Some(path) = kc {
                let k = test_keychain(path)?;
                q.own(kSecMatchSearchList, array(&[k]));
            }
        }
        Ok(q)
    }

    /// The item's bytes, None when there is no such item.
    pub fn generic_get(
        kc: Option<&Path>,
        service: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut q = generic_query(kc, service, account)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives a CFData we own.
        let st = unsafe {
            q.set(kSecReturnData, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        if st == ERR_NOT_FOUND {
            return Ok(None);
        }
        if st != 0 {
            return Err(status_text(st));
        }
        let out = Cf(out);
        // SAFETY: type-checked CFData; its bytes are copied out before it is released.
        unsafe {
            if CFGetTypeID(out.0) != CFDataGetTypeID() {
                return Err("Keychain: an unexpected answer".into());
            }
            Ok(Some(
                std::slice::from_raw_parts(
                    CFDataGetBytePtr(out.0),
                    CFDataGetLength(out.0) as usize,
                )
                .to_vec(),
            ))
        }
    }

    /// Whether the item is there, without reading its secret (no dialog: only its
    /// attributes are asked for).
    pub fn generic_exists(kc: Option<&Path>, service: &str, account: &str) -> Result<bool, String> {
        let mut q = generic_query(kc, service, account)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives a dictionary we own.
        let st = unsafe {
            q.set(kSecReturnAttributes, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        match st {
            0 => {
                drop(Cf(out));
                Ok(true)
            }
            ERR_NOT_FOUND => Ok(false),
            _ => Err(status_text(st)),
        }
    }

    /// The item (a reference we own), None when there is none.
    fn generic_item(kc: Option<&Path>, service: &str, account: &str) -> Result<Option<Cf>, String> {
        let mut q = generic_query(kc, service, account)?;
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query; `out` receives an item reference we own.
        let st = unsafe {
            q.set(kSecReturnRef, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
            SecItemCopyMatching(q.as_ptr(), &mut out)
        };
        match st {
            0 => Ok(Some(Cf(out))),
            ERR_NOT_FOUND => Ok(None),
            _ => Err(status_text(st)),
        }
    }

    /// Keep `bytes` as the item, replacing what it held.
    pub fn generic_set(
        kc: Option<&Path>,
        service: &str,
        account: &str,
        label: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let secret = data(bytes);
        if let Some(it) = generic_item(kc, service, account)? {
            let mut q = Dict::new();
            let mut attrs = Dict::new();
            // SAFETY: valid dictionaries of live CF objects.
            let st = unsafe {
                q.set(kSecClass, kSecClassGenericPassword);
                q.own(kSecMatchItemList, array(&[it.0]));
                if let Some(path) = kc {
                    q.own(kSecMatchSearchList, array(&[test_keychain(path)?]));
                }
                attrs.set(kSecValueData, secret.0);
                SecItemUpdate(q.as_ptr(), attrs.as_ptr())
            };
            return if st == 0 {
                Ok(())
            } else {
                Err(status_text(st))
            };
        }
        let mut a = Dict::new();
        // SAFETY: as above; the item goes into the test keychain when one is set.
        let st = unsafe {
            a.set(kSecClass, kSecClassGenericPassword);
            a.own(kSecAttrService, string(service));
            a.own(kSecAttrAccount, string(account));
            a.own(kSecAttrLabel, string(label));
            a.own(
                kSecAttrComment,
                string("Made by Ermine; encrypts its store"),
            );
            a.set(kSecValueData, secret.0);
            if let Some(path) = kc {
                a.set(kSecUseKeychain, test_keychain(path)?);
            }
            SecItemAdd(a.as_ptr(), std::ptr::null_mut())
        };
        if st == 0 {
            Ok(())
        } else {
            Err(status_text(st))
        }
    }

    /// Delete the item; false when there was none.
    pub fn generic_delete(kc: Option<&Path>, service: &str, account: &str) -> Result<bool, String> {
        let Some(it) = generic_item(kc, service, account)? else {
            return Ok(false);
        };
        let mut q = Dict::new();
        // SAFETY: a valid query naming one item reference.
        let st = unsafe {
            q.set(kSecClass, kSecClassGenericPassword);
            q.own(kSecMatchItemList, array(&[it.0]));
            if let Some(path) = kc {
                q.own(kSecMatchSearchList, array(&[test_keychain(path)?]));
            }
            SecItemDelete(q.as_ptr())
        };
        if st == 0 {
            Ok(true)
        } else {
            Err(status_text(st))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_do_not_print() {
        let s = Secret::new("hunter2".into());
        assert_eq!(format!("{s:?}"), "Secret(..)");
        assert_eq!(s.expose(), "hunter2");
    }

    #[test]
    fn test_store_round_trip() {
        let dir = std::env::temp_dir().join(format!("ermine-pw-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::Test(dir.clone());
        let l = Login::new("http://localhost:1", "bob");
        assert_eq!(store.list().unwrap(), []);
        store.set(&l, &Secret::new("pw".into())).unwrap();
        store.set(&l, &Secret::new("pw2".into())).unwrap();
        assert_eq!(store.get(&l).unwrap().unwrap().expose(), "pw2");
        assert_eq!(store.list().unwrap(), std::slice::from_ref(&l));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("passwords.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "the test store is the user's only");
        assert!(store.delete(&l).unwrap());
        assert!(!store.delete(&l).unwrap());
        assert!(store.get(&l).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Keychain backend against a throwaway keychain, never the user's: runs only with
    /// `ERMINE_TEST_KEYCHAIN` naming one (`security create-keychain -p PW PATH` first).
    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_round_trip() {
        let Some(path) = std::env::var_os("ERMINE_TEST_KEYCHAIN").filter(|p| !p.is_empty()) else {
            eprintln!("ERMINE_TEST_KEYCHAIN not set: Keychain test skipped");
            return;
        };
        let store = Store::Keychain(Some(PathBuf::from(path)));
        let a = Login::new("http://127.0.0.1:8790", "ermine-test-amy");
        let b = Login::new("https://example.invalid", "ermine test bob");
        for l in [&a, &b] {
            let _ = store.delete(l);
        }
        store.set(&a, &Secret::new("first".into())).unwrap();
        store.set(&a, &Secret::new("second".into())).unwrap();
        store.set(&b, &Secret::new("third".into())).unwrap();
        assert_eq!(store.get(&a).unwrap().unwrap().expose(), "second");
        assert_eq!(store.get(&b).unwrap().unwrap().expose(), "third");
        let listed = store.list().unwrap();
        assert!(listed.contains(&a) && listed.contains(&b), "{listed:?}");
        assert!(store.delete(&a).unwrap());
        assert!(!store.delete(&a).unwrap());
        assert!(store.get(&a).unwrap().is_none());
        assert!(store.delete(&b).unwrap());
        assert!(!store.list().unwrap().contains(&b));
    }
}
