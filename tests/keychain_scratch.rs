//! Live, against this Mac's real login keychain, but only ever under
//! scratch accounts: every data dir here is a scratch `PLUCK_HOME`, so
//! its items are `db-key-<12 hex>` (and Secret values `<id>-<12 hex>`),
//! never the user's `db-key`. The recovery recipient is a scratch file
//! (`DHISHUMB_RECOVERY_PUB`); the real `~/.config/dhishumb` is never read
//! or written. A drop guard deletes each scratch dir's items with
//! `pluck store forget-keychain` (refused for the default dir) and checks
//! with `security find-generic-password` that they are gone.
//!
//! macOS, GUI session: `cargo test --test keychain_scratch -- --ignored`.

#![cfg(target_os = "macos")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_pluck");
const PASS: &str = "fake passphrase for a scratch test";

struct Scratch {
    root: PathBuf,
    homes: Vec<PathBuf>,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("pk-kc-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Scratch {
            root: root.canonicalize().unwrap(),
            homes: Vec::new(),
        }
    }

    fn home(&mut self, name: &str) -> PathBuf {
        let h = self.root.join(name);
        std::fs::create_dir_all(&h).unwrap();
        self.homes.push(h.clone());
        h
    }

    fn recipient_file(&self) -> PathBuf {
        self.root.join("dhishumb").join("recovery.pub")
    }
}

/// The account a scratch dir's key lives under, from `pluck doctor`.
fn account(s: &Scratch, home: &Path) -> String {
    let out = run(s, home, &["doctor"], None);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let a = text
        .split("account ")
        .nth(1)
        .and_then(|t| t.split(')').next())
        .unwrap_or_default()
        .to_string();
    assert!(
        a.starts_with("db-key-") && a.len() == 19,
        "scratch account: {a:?}\n{text}"
    );
    a
}

fn item_exists(account: &str) -> bool {
    Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            "dev.dhishumb.pluck",
            "-a",
            account,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for h in &self.homes {
            let acct = {
                let out = run(self, h, &["doctor"], None);
                let t = String::from_utf8_lossy(&out.stdout).to_string();
                t.split("account ")
                    .nth(1)
                    .and_then(|t| t.split(')').next())
                    .map(str::to_string)
            };
            let out = run(self, h, &["store", "forget-keychain"], None);
            eprintln!(
                "cleanup {}: {}",
                h.display(),
                String::from_utf8_lossy(&out.stdout).trim()
            );
            if let Some(a) = acct {
                assert!(a != "db-key", "never the user's item");
                assert!(!item_exists(&a), "{a} still in the Keychain");
                eprintln!("cleanup: {a} removed (security find-generic-password finds nothing)");
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn cmd(s: &Scratch, home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.args(args)
        .env("PLUCK_HOME", home)
        .env("PLUCK_ISOLATED", "1")
        .env("DHISHUMB_RECOVERY_PUB", s.recipient_file())
        .env_remove("PLUCK_TEST_KEY");
    c
}

fn run(s: &Scratch, home: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = cmd(s, home, args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn ok(s: &Scratch, home: &Path, args: &[&str], stdin: Option<&str>) -> String {
    let out = run(s, home, args, stdin);
    assert!(
        out.status.success(),
        "pluck {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

struct Daemon(Child);

impl Daemon {
    fn start(s: &Scratch, home: &Path) -> Daemon {
        let child = cmd(s, home, &["daemon"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let d = Daemon(child);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !run(s, home, &["status"], None).status.success() {
            assert!(Instant::now() < deadline, "daemon did not answer");
            std::thread::sleep(Duration::from_millis(100));
        }
        d
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ls(s: &Scratch, home: &Path) -> Vec<String> {
    ok(s, home, &["ls"], None)
        .lines()
        .map(|l| l.split_whitespace().last().unwrap_or("").to_string())
        .collect()
}

fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
#[ignore = "uses the login keychain (scratch accounts only); needs a macOS GUI session"]
fn export_import_seal_and_recover_on_scratch_accounts() {
    let mut s = Scratch::new("x");
    let a = s.home("a");
    let b = s.home("b");
    let c = s.home("c");

    // A: a daemon makes its key in the Keychain; two fake items.
    {
        let _d = Daemon::start(&s, &a);
        ok(&s, &a, &["copy"], Some("fake-alpha"));
        ok(&s, &a, &["copy"], Some("fake-bravo"));
        assert_eq!(ls(&s, &a).len(), 2);
    }
    let acct_a = account(&s, &a);
    assert!(item_exists(&acct_a));
    assert!(!a.join(".key").exists(), "no key file");
    assert_eq!(mode(&a), 0o700);
    assert_eq!(mode(&a.join("items.json")), 0o600);
    assert_eq!(mode(&a.join("pluck.log")), 0o600);
    let log = std::fs::read_to_string(a.join("pluck.log")).unwrap();
    assert!(
        log.contains("made a new store key in the Keychain"),
        "{log}"
    );
    assert!(!log.contains("fake-alpha"), "no clipboard text in the log");

    // The recovery key: create refuses a second time; seal A.
    let created = ok(&s, &a, &["recovery", "create"], None);
    let secret = created
        .lines()
        .find(|l| l.starts_with("AGE-SECRET-KEY-1"))
        .expect("the secret is printed once")
        .to_string();
    assert_eq!(mode(&s.recipient_file()), 0o600);
    assert_eq!(mode(s.recipient_file().parent().unwrap()), 0o700);
    assert!(!run(&s, &a, &["recovery", "create"], None).status.success());
    assert!(ok(&s, &a, &["store", "seal"], None).starts_with("recovery: sealed to age1"));
    assert_eq!(mode(&a.join("db-key.age")), 0o600);
    let st = ok(&s, &a, &["store", "seal", "--check", "--json"], None);
    assert!(st.contains(r#""recovery":"sealed""#), "{st}");

    // Export: a short passphrase is refused (exit 2), then a good one.
    let out = s.root.join("pluck.export");
    let short = run(
        &s,
        &a,
        &["store", "export", out.to_str().unwrap()],
        Some("short\n"),
    );
    assert_eq!(short.status.code(), Some(2));
    let e = ok(
        &s,
        &a,
        &["store", "export", out.to_str().unwrap()],
        Some(&format!("{PASS}\n")),
    );
    assert!(e.starts_with("exported: "), "{e}");
    assert_eq!(mode(&out), 0o600);

    // Import into B (other accounts): a wrong passphrase first.
    let wrong = run(
        &s,
        &b,
        &["store", "import", out.to_str().unwrap()],
        Some("wrong passphrase here\n"),
    );
    assert_eq!(wrong.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("wrong passphrase or not a pluck export")
    );
    assert!(!b.join("items.json").exists(), "nothing touched");
    let i = ok(
        &s,
        &b,
        &["store", "import", out.to_str().unwrap()],
        Some(&format!("{PASS}\n")),
    );
    assert!(i.starts_with("imported: "), "{i}");
    let acct_b = account(&s, &b);
    assert_ne!(acct_a, acct_b);
    {
        let _d = Daemon::start(&s, &b);
        assert_eq!(ls(&s, &b), ls_of_a_again(&s, &a));
    }

    // Recover: C has A's files and sealed key, no Keychain item.
    for f in ["items.json", "db-key.age", "db-key.age.recipient"] {
        std::fs::copy(a.join(f), c.join(f)).unwrap();
    }
    let doctor = ok(&s, &c, &["doctor"], None);
    assert!(doctor.contains("CLOSED"), "{doctor}");
    let other_secret = {
        let alt = s.root.join("alt.pub");
        let o = Command::new(BIN)
            .args(["recovery", "create"])
            .env("DHISHUMB_RECOVERY_PUB", &alt)
            .env("PLUCK_HOME", &c)
            .output()
            .unwrap();
        String::from_utf8(o.stdout)
            .unwrap()
            .lines()
            .find(|l| l.starts_with("AGE-SECRET-KEY-1"))
            .unwrap()
            .to_string()
    };
    let bad = run(
        &s,
        &c,
        &["store", "recover"],
        Some(&format!("{other_secret}\n")),
    );
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("that secret does not open db-key.age"));
    let notkey = run(&s, &c, &["store", "recover"], Some("hunter2\n"));
    assert_eq!(notkey.status.code(), Some(2));
    let r = ok(&s, &c, &["store", "recover"], Some(&format!("{secret}\n")));
    assert!(
        r.starts_with("recovered: the store key is in this Mac's Keychain (account db-key-"),
        "{r}"
    );
    let r = ok(&s, &c, &["store", "recover"], Some(&format!("{secret}\n")));
    assert!(r.starts_with("recovered: nothing to do"), "{r}");
    {
        let _d = Daemon::start(&s, &c);
        assert_eq!(ls(&s, &c).len(), 2);
    }
    drop(s); // the guard removes A's, B's and C's items and checks
}

fn ls_of_a_again(s: &Scratch, a: &Path) -> Vec<String> {
    let _d = Daemon::start(s, a);
    ls(s, a)
}

/// Two builds of the same code whose cdhashes differ: A as cargo built it,
/// B re-signed ad hoc under another identifier. Every account here is a
/// scratch one (`db-key-<12 hex>`); the guard deletes A's item with A
/// itself (the item's maker, so no dialog) and checks it is gone, even
/// when the test fails.
struct TwoBuilds {
    root: PathBuf,
    home: PathBuf,
    a: PathBuf,
    b: PathBuf,
    account: Option<String>,
}

impl TwoBuilds {
    fn new() -> TwoBuilds {
        let root = std::env::temp_dir().join(format!("pk-cd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("h")).unwrap();
        let root = root.canonicalize().unwrap();
        let (a, b) = (root.join("pluck-a"), root.join("pluck-b"));
        std::fs::copy(BIN, &a).unwrap();
        std::fs::copy(BIN, &b).unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args([
                "--force",
                "--sign",
                "-",
                "--identifier",
                "dev.dhishumb.pluck.cdhash-b",
            ])
            .arg(&b)
            .output()
            .unwrap();
        assert!(signed.status.success(), "{:?}", signed);
        TwoBuilds {
            home: root.join("h"),
            root,
            a,
            b,
            account: None,
        }
    }

    fn cmd(&self, bin: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(bin);
        c.args(args)
            .env("PLUCK_HOME", &self.home)
            .env("PLUCK_ISOLATED", "1")
            .env("DHISHUMB_RECOVERY_PUB", self.root.join("none.pub"))
            .env_remove("PLUCK_TEST_KEY")
            // Headless, as launchd or Pluck's own calls run it.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, bin: &Path, args: &[&str]) -> Output {
        self.cmd(bin, args).output().unwrap()
    }
}

impl Drop for TwoBuilds {
    fn drop(&mut self) {
        let _ = self.run(&self.a, &["daemon", "stop"]);
        let out = self.run(&self.a, &["store", "forget-keychain"]);
        eprintln!("cleanup: {}", String::from_utf8_lossy(&out.stdout).trim());
        if let Some(a) = &self.account {
            assert!(a != "db-key", "never the user's item");
            assert!(!item_exists(a), "{a} still in the Keychain");
            eprintln!("cleanup: {a} removed (security find-generic-password finds nothing)");
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn cdhash(bin: &Path) -> String {
    let o = Command::new("/usr/bin/codesign")
        .args(["-dvvv"])
        .arg(bin)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("CDHash=").map(str::to_string))
        .expect("a CDHash line")
}

const LOCKED: &str = "Pluck's data is locked: run `pluck store unlock` in a terminal";

#[test]
#[ignore = "uses the login keychain (a scratch account only); needs a macOS GUI session"]
fn a_rebuild_is_locked_headless_without_a_prompt_and_never_mints_a_key() {
    let mut t = TwoBuilds::new();
    let (ha, hb) = (cdhash(&t.a), cdhash(&t.b));
    eprintln!("cdhash A {ha}, B {hb}");
    assert_ne!(ha, hb, "two builds, two cdhashes");

    // A: its daemon makes the key; two fake items.
    let mut d = t
        .cmd(&t.a, &["daemon"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !t.run(&t.a, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "daemon A did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
    for v in ["fake-alpha", "fake-bravo"] {
        let mut c = t
            .cmd(&t.a, &["copy"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(v.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
    }
    let _ = t.run(&t.a, &["daemon", "stop"]);
    let _ = d.wait();
    let doc_a = String::from_utf8(t.run(&t.a, &["doctor", "--json"]).stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(&doc_a).unwrap();
    let account = v["store"]["account"].as_str().unwrap().to_string();
    assert!(
        account.starts_with("db-key-") && account.len() == 19,
        "{account}"
    );
    t.account = Some(account.clone());
    assert!(item_exists(&account));
    assert_eq!(v["store"]["open"], true, "A reads its own item: {doc_a}");
    let items = std::fs::read(t.home.join("items.json")).unwrap();

    // B, headless: the locked line at once, no dialog, no key minted.
    let started = Instant::now();
    let doc_b = t.run(&t.b, &["doctor"]);
    let took = started.elapsed();
    let text = String::from_utf8_lossy(&doc_b.stdout).to_string();
    eprintln!("B doctor ({} ms):\n{text}", took.as_millis());
    assert!(text.contains("store key: CLOSED"), "{text}");
    assert!(text.contains(&format!("  {LOCKED}\n")), "{text}");
    assert!(took < Duration::from_secs(7), "bounded: {took:?}");
    let json_b: serde_json::Value =
        serde_json::from_slice(&t.run(&t.b, &["doctor", "--json"]).stdout).unwrap();
    assert_eq!(json_b["store"]["open"], false);
    assert_eq!(json_b["store"]["line"], LOCKED);
    eprintln!("B the Keychain said: {}", json_b["store"]["why"]);

    // B's daemon, headless: up, its store closed and said so in one log
    // line; the files are not touched; the item is still A's.
    let mut d = t
        .cmd(&t.b, &["daemon"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !t.run(&t.b, &["status"]).status.success() {
        assert!(Instant::now() < deadline, "daemon B did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
    let seen: serde_json::Value =
        serde_json::from_slice(&t.run(&t.b, &["doctor", "--json"]).stdout).unwrap();
    assert_eq!(seen["daemon"]["store_open"], false, "{seen}");
    assert_eq!(seen["daemon"]["store_line"], LOCKED);
    let _ = t.run(&t.b, &["daemon", "stop"]);
    let _ = d.wait();
    let log = std::fs::read_to_string(t.home.join("pluck.log")).unwrap();
    let locked: Vec<&str> = log.lines().filter(|l| l.contains(LOCKED)).collect();
    assert_eq!(locked.len(), 1, "one line: {locked:?}");
    eprintln!("B daemon log: {}", locked[0]);
    assert!(
        !log.contains("made a new store key") || log.matches("made a new store key").count() == 1
    );
    assert!(!log.contains("fake-alpha"));
    assert_eq!(
        std::fs::read(t.home.join("items.json")).unwrap(),
        items,
        "untouched"
    );
    assert!(item_exists(&account));

    // A still opens it (B changed nothing).
    let again: serde_json::Value =
        serde_json::from_slice(&t.run(&t.a, &["doctor", "--json"]).stdout).unwrap();
    assert_eq!(again["store"]["open"], true);
    drop(t); // the guard removes the scratch item and checks
}
