//! Linux only: the clipboard on X11 and the vault key in the Secret
//! Service, through the built `yoink` in scratch HOMEs under /tmp.
//!
//! - **The copy outlives the command** (`yoink get --copy` hands it to the
//!   `serve-clipboard` helper): read by another X client after `yoink`
//!   has exited, cleared after the vault's clear timeout, and left alone
//!   when another program has taken the clipboard. Needs an X server
//!   (`DISPLAY`: a scratch Xvfb in the Linux runs, never :0); without one
//!   the copy fails with exit 1 and a line, which is checked instead.
//! - **The Secret Service** (only with `YOINK_TEST_SECRET_SERVICE=1`, set
//!   inside a scratch `dbus-run-session` with its own gnome-keyring
//!   unlocked by a test password; anywhere else it says why it did not
//!   run): `yoink init` and `yoink adopt` keep the key there, and the
//!   vault opens from it with nothing typed. Accounts are scratch
//!   (`db-key-<hash>`) and deleted at the end.
//! - **No Secret Service** on the bus: `init` keeps no key anywhere and the
//!   transfer password opens the vault each run (2.0's rule for a box
//!   without one), the line naming gnome-keyring.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use yoink_core::key::{self, Key};
use yoink_core::store::Store;

const PW: &str = "test-transfer-pw";

struct Scratch {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    /// The data folder, `~/.klugutils/data/yoink`.
    dir: PathBuf,
    keystore: PathBuf,
}

/// Where this run's key is kept.
#[derive(Clone, Copy, PartialEq)]
enum Keys {
    /// `YOINK_TEST_KEYSTORE=<dir>`.
    Dir,
    /// The platform's: the Secret Service on the session bus.
    Platform,
}

impl Scratch {
    fn new() -> Scratch {
        let t = tempfile::Builder::new()
            .prefix("yoink-linux.")
            .tempdir_in("/tmp")
            .unwrap();
        let root = std::fs::canonicalize(t.path()).unwrap();
        let home = root.join("home");
        let dir = home.join(".klugutils/data/yoink");
        let keystore = root.join("keystore");
        for d in [&dir, &keystore, &root.join("tmp"), &root.join("run")] {
            std::fs::create_dir_all(d).unwrap();
        }
        Scratch {
            _root: t,
            root,
            home,
            dir,
            keystore,
        }
    }

    fn cmd(&self, keys: Keys, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_yoink"));
        c.env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", self.root.join("tmp"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("PLY_STATE_DIR", self.root.join("ply"))
            .env("DHISHUMB_RECOVERY_PUB", self.root.join("recovery.pub"))
            .args(args)
            .stdin(Stdio::null());
        for var in ["DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(v) = std::env::var_os(var) {
                c.env(var, v);
            }
        }
        if keys == Keys::Dir {
            c.env(key::TEST_KEYSTORE_VAR, &self.keystore);
        }
        c
    }

    fn run(&self, keys: Keys, args: &[&str], stdin: Option<&str>) -> Output {
        self.run_cmd(self.cmd(keys, args), stdin)
    }

    fn run_cmd(&self, mut c: Command, stdin: Option<&str>) -> Output {
        if stdin.is_some() {
            c.stdin(Stdio::piped());
        }
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        if let Some(input) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    }

    fn account(&self) -> String {
        key::account_for(&self.dir)
    }

    /// `yoink init` and one saved login; its password.
    fn vault_with_a_login(&self, keys: Keys, title: &str) -> String {
        let o = self.run(keys, &["init"], Some(&format!("{PW}\n")));
        assert_eq!(code(&o), 0, "init: {}", err(&o));
        let o = self.run(keys, &["gen", "--save", title, "--username", "me"], None);
        assert_eq!(code(&o), 0, "gen: {}", err(&o));
        out(&o)
    }

    /// The vault's clipboard clear timeout, set through the store (the TUI
    /// is where a person sets it). Test-keystore vaults only.
    fn set_clear_secs(&self, secs: u64) {
        let hex = std::fs::read_to_string(self.keystore.join(self.account())).unwrap();
        let k = Key::from_hex(&hex).unwrap();
        let st = Store::open(&self.dir.join("vault.db"), &k).unwrap();
        let mut settings = st.settings().unwrap();
        settings.clipboard_clear_secs = secs;
        st.save_settings(&settings).unwrap();
    }

    /// Helpers (`serve-clipboard`) still running for this scratch HOME.
    fn helpers(&self) -> Vec<u32> {
        let home = format!("HOME={}", self.home.display());
        let mut pids = Vec::new();
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let cmdline = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
            let environ = std::fs::read(e.path().join("environ")).unwrap_or_default();
            let has = |hay: &[u8], needle: &str| {
                hay.split(|b| *b == 0).any(|part| part == needle.as_bytes())
            };
            if has(&cmdline, "serve-clipboard") && has(&environ, &home) {
                pids.push(pid);
            }
        }
        pids
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

/// The CLIPBOARD selection as another X client sees it: `xclip` when it
/// is installed, else arboard in this test process (a client of its own
/// that owns nothing, so it asks the owner).
fn clipboard_text() -> Option<String> {
    if let Ok(o) = Command::new("xclip")
        .args(["-o", "-selection", "clipboard"])
        .stderr(Stdio::null())
        .output()
    {
        return o
            .status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).into_owned());
    }
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn wait_for(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

/// One X test at a time: they share the display's CLIPBOARD.
static X: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_copy_outlives_the_command_and_is_cleared_after_the_timeout() {
    let _x = X.lock().unwrap_or_else(|e| e.into_inner());
    let s = Scratch::new();
    let pw = s.vault_with_a_login(Keys::Dir, "github");
    s.set_clear_secs(3);

    let o = s.run(Keys::Dir, &["get", "github", "--copy"], None);
    if std::env::var_os("DISPLAY").is_none() {
        assert_eq!(code(&o), 1, "{}", err(&o));
        assert!(err(&o).contains("no clipboard here"), "{}", err(&o));
        eprintln!("X11 read-back not run: no DISPLAY (run under Xvfb to check it)");
        return;
    }
    // `yoink` has exited (Output is after wait): the copy is still there.
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("clears in 3s"), "{}", out(&o));
    assert_eq!(clipboard_text().as_deref(), Some(pw.as_str()));
    assert_eq!(s.helpers().len(), 1, "one helper serves it");
    // The password is on no command line.
    for pid in s.helpers() {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        assert!(!String::from_utf8_lossy(&cmdline).contains(&pw));
    }
    // After the timeout: cleared, and the helper gone.
    wait_for(
        "the helper to clear and exit",
        Duration::from_secs(8),
        || s.helpers().is_empty(),
    );
    assert_ne!(clipboard_text().as_deref(), Some(pw.as_str()), "cleared");
}

#[test]
fn a_copy_taken_over_by_another_program_is_left_alone() {
    let _x = X.lock().unwrap_or_else(|e| e.into_inner());
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("not run: no DISPLAY (run under Xvfb to check it)");
        return;
    }
    let s = Scratch::new();
    let pw = s.vault_with_a_login(Keys::Dir, "github");
    s.set_clear_secs(3);
    let o = s.run(Keys::Dir, &["get", "github", "--copy"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(clipboard_text().as_deref(), Some(pw.as_str()));

    // Another program copies something: the helper lets go at once.
    let mut other = arboard::Clipboard::new().unwrap();
    other.set_text("someone else's text").unwrap();
    wait_for("the helper to let go", Duration::from_secs(3), || {
        s.helpers().is_empty()
    });
    // Past the timeout: the other program's copy is untouched.
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        other.get_text().unwrap(),
        "someone else's text",
        "never cleared by yoink"
    );
    drop(other);

    // A second copy's helper takes over from the first.
    let o = s.run(Keys::Dir, &["get", "github", "--copy"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = s.run(Keys::Dir, &["get", "github", "--copy"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    wait_for("one helper left", Duration::from_secs(3), || {
        s.helpers().len() == 1
    });
    wait_for("the last helper to exit", Duration::from_secs(8), || {
        s.helpers().is_empty()
    });
}

/// secret-tool on the session bus's Secret Service. keyring 3 files an
/// item under the attributes `service` and `username` (the account).
fn secret_tool(args: &[&str]) -> Output {
    Command::new("secret-tool")
        .args(args)
        .output()
        .expect("secret-tool")
}

fn secret_service_item(account: &str) -> Option<String> {
    let o = secret_tool(&["lookup", "service", key::SERVICE, "username", account]);
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn forget(account: &str) {
    assert!(account.starts_with("db-key-"), "{account}");
    let _ = secret_tool(&["clear", "service", key::SERVICE, "username", account]);
}

#[test]
fn the_vault_key_goes_to_the_secret_service_and_adopt_keeps_it_there() {
    if std::env::var("YOINK_TEST_SECRET_SERVICE").as_deref() != Ok("1") {
        eprintln!(
            "not run: YOINK_TEST_SECRET_SERVICE=1 is set only inside a scratch dbus-run-session with its own gnome-keyring"
        );
        return;
    }
    // A: `yoink init` keeps the new key in the Secret Service.
    let a = Scratch::new();
    let pw = a.vault_with_a_login(Keys::Platform, "carried");
    let a_hex = secret_service_item(&a.account()).expect("A's key in the Secret Service");
    assert_eq!(a_hex.len(), 64);
    assert!(
        std::fs::read_dir(&a.keystore).unwrap().next().is_none(),
        "no test keystore used"
    );
    // The vault opens from it, nothing typed, for a program (no terminal).
    let o = a.run(Keys::Platform, &["get", "carried", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = a.run(Keys::Platform, &["store", "status", "--json"], None);
    let st: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(st["keystore"], "secret-service", "{st}");
    assert_eq!(st["key"], "ok", "{st}");

    // B: `yoink adopt` of A's files keeps the key in B's account.
    let b = Scratch::new();
    let usb = b.root.join("usb");
    std::fs::create_dir(&usb).unwrap();
    for f in ["vault.db", "vault.key"] {
        std::fs::copy(a.dir.join(f), usb.join(f)).unwrap();
    }
    let src = usb.join("vault.db");
    let o = b.run(
        Keys::Platform,
        &["adopt", src.to_str().unwrap()],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "adopt: {}", err(&o));
    assert_eq!(
        secret_service_item(&b.account()).as_deref(),
        Some(a_hex.as_str()),
        "the same key, under B's account"
    );
    let o = b.run(Keys::Platform, &["get", "carried", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let id = v[0]["id"].as_str().unwrap().to_string();
    let o = b.run(Keys::Platform, &["reveal", &id], None);
    assert_eq!(out(&o), pw, "{}", err(&o));

    forget(&a.account());
    forget(&b.account());
    // With the item gone a program's call is exit 3, naming store unlock.
    let o = b.run(Keys::Platform, &["ls", "--json"], None);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("yoink store unlock"), "{}", err(&o));
}

#[test]
fn with_no_secret_service_the_transfer_password_opens_the_vault() {
    let s = Scratch::new();
    let bus = format!("unix:path={}", s.root.join("no-bus").display());
    let mut c = s.cmd(Keys::Platform, &["init"]);
    c.env("DBUS_SESSION_BUS_ADDRESS", &bus);
    let o = s.run_cmd(c, Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        err(&o).contains("start gnome-keyring") && err(&o).contains("transfer password"),
        "{}",
        err(&o)
    );
    let mut c = s.cmd(Keys::Platform, &["ls", "--json", "--password-stdin"]);
    c.env("DBUS_SESSION_BUS_ADDRESS", &bus);
    let o = s.run_cmd(c, Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    // No key file anywhere: only the vault and its wrapped key.
    let mut names: Vec<String> = std::fs::read_dir(&s.dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["vault.db", "vault.key"], "{names:?}");
    assert!(Path::new(&s.keystore).read_dir().unwrap().next().is_none());
}
