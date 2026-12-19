//! `yoink serve` and `yoink replica` with the built binary: a master and a
//! replica in two scratch HOMEs under /tmp, Tailscale stood in for by the
//! debug-only `YOINK_TEST_TAILNET` (127.0.0.1, and a whois answer from a
//! file), keys in the debug-only test keystores. Nothing reaches the real
//! tailnet, keychain or vault. Servers bind 127.0.0.1 on ports from this
//! file's block (47600 + 10 × test number), and every process started is
//! ended with its test (`Reaped`).

use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use yoink_core::crypto::KdfParams;
use yoink_core::key::{self, Key};
use yoink_core::model::{Category, Entry};
use yoink_core::store::Store;

const PW: &str = "test-transfer-pw";

fn port(test: u16) -> u16 {
    47_600 + 10 * test
}

struct Home {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    dir: PathBuf,
    keystore: PathBuf,
    tailnet: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let t = tempfile::Builder::new()
            .prefix(&format!("yoink-replica-{name}."))
            .tempdir_in("/tmp")
            .unwrap();
        let root = std::fs::canonicalize(t.path()).unwrap();
        let home = root.join("home");
        let dir = home.join(".klugutils/data/yoink");
        for d in [
            &dir,
            &root.join("keystore"),
            &root.join("tailnet"),
            &root.join("tmp"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        Home {
            _root: t,
            keystore: root.join("keystore"),
            tailnet: root.join("tailnet"),
            root,
            home,
            dir,
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_yoink"));
        c.env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", self.root.join("tmp"))
            .env("DHISHUMB_RECOVERY_PUB", self.root.join("recovery.pub"))
            .env(key::TEST_KEYSTORE_VAR, &self.keystore)
            .env("YOINK_TEST_TAILNET", &self.tailnet)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, args: &[&str], stdin: Option<&str>) -> Output {
        let mut c = self.cmd(args);
        if stdin.is_some() {
            c.stdin(Stdio::piped());
        }
        let mut child = c.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    }

    fn config(&self, text: &str) {
        std::fs::write(self.dir.join("config.toml"), text).unwrap();
    }

    fn db(&self) -> PathBuf {
        self.dir.join("vault.db")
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

/// A master vault with `n` logins, its key in the test keystore and its
/// vault.key under [`PW`].
fn master_vault(h: &Home, n: usize) -> Key {
    let k = Key::generate();
    let s = Store::create(&h.db(), &k).unwrap();
    for i in 0..n {
        let mut e = Entry::new(Category::Login, format!("site-{i}"));
        e.password = format!("secret-{i}-value");
        s.put(&e).unwrap();
    }
    drop(s);
    std::fs::write(
        h.dir.join("vault.key"),
        key::wrap(&k, PW.as_bytes(), KdfParams::DEFAULT).unwrap(),
    )
    .unwrap();
    std::fs::write(
        h.keystore.join(key::account_for(&h.dir)),
        k.to_hex().as_bytes(),
    )
    .unwrap();
    k
}

/// A started `yoink serve`, ended (SIGTERM, then SIGKILL) with the test.
struct Reaped(Option<Child>);

impl Reaped {
    fn pid(&self) -> i32 {
        self.0.as_ref().unwrap().id() as i32
    }

    /// SIGTERM, and its output once it exits (within 5 s).
    fn stop(&mut self) -> Output {
        let mut c = self.0.take().unwrap();
        // SAFETY: a child this test started.
        unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if c.try_wait().unwrap().is_some() {
                return c.wait_with_output().unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = c.kill();
        let _ = c.wait();
        panic!("yoink serve did not stop within 5s of SIGTERM");
    }
}

impl Drop for Reaped {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn serve(h: &Home, port: u16) -> Reaped {
    let r = Reaped(Some(h.cmd(&["serve"]).spawn().unwrap()));
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            Instant::now() < until,
            "yoink serve did not listen on {port}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    r
}

/// A master serving `devices` on its port, and the stand-in tailnet on
/// both sides naming every caller `laptop`.
fn master_serving(test: u16, n: usize, devices: &str) -> (Home, Key, Reaped, u16) {
    let m = Home::new("master");
    let k = master_vault(&m, n);
    let p = port(test);
    m.config(&format!("[serve]\ndevices = [{devices}]\nport = {p}\n"));
    std::fs::write(m.tailnet.join("ip"), "127.0.0.1\n").unwrap();
    std::fs::write(m.tailnet.join("whois"), "laptop\n").unwrap();
    let s = serve(&m, p);
    (m, k, s, p)
}

/// The listening sockets of `pid`, as lsof shows them (macOS and most
/// Linux boxes have it); `None` without lsof.
fn listening(pid: i32) -> Option<Vec<String>> {
    let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof"]
        .into_iter()
        .find(|p| Path::new(p).exists())?;
    let o = Command::new(lsof)
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fn",
        ])
        .output()
        .ok()?;
    Some(
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.strip_prefix('n').map(str::to_string))
            .collect(),
    )
}

#[test]
fn serve_with_no_tailnet_address_exits_0_with_one_line_and_serves_nothing() {
    let m = Home::new("master");
    master_vault(&m, 1);
    let p = port(0);
    m.config(&format!("[serve]\ndevices = [\"laptop\"]\nport = {p}\n"));
    // No `ip` file: the stand-in has no tailnet, as with Tailscale absent.
    let start = Instant::now();
    let o = m.run(&["serve"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    let lines: Vec<_> = err(&o).lines().map(str::to_string).collect();
    assert_eq!(
        lines,
        ["yoink serve: no Tailscale address here (no tailnet (test stand-in)); serving nothing"]
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(
        TcpStream::connect(("127.0.0.1", p)).is_err(),
        "nothing listens"
    );
    assert!(!m.dir.join("serve-snapshot").exists());
}

#[test]
fn serve_binds_only_its_address_never_touches_the_keystore_and_cleans_up_on_sigterm() {
    let m = Home::new("master");
    master_vault(&m, 2);
    let p = port(1);
    m.config(&format!("[serve]\ndevices = [\"laptop\"]\nport = {p}\n"));
    std::fs::write(m.tailnet.join("ip"), "127.0.0.1\n").unwrap();
    std::fs::write(m.tailnet.join("whois"), "laptop\n").unwrap();
    // A leftover snapshot from a server that was killed: gone at start.
    std::fs::write(m.dir.join("serve-snapshot"), b"stale").unwrap();
    let tripwire = m.root.join("keystore-touched");
    let mut c = m.cmd(&["serve"]);
    c.env(
        key::TEST_KEYSTORE_VAR,
        format!("tripwire:{}", tripwire.display()),
    );
    let mut s = Reaped(Some(c.spawn().unwrap()));
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", p)).is_err() {
        assert!(Instant::now() < until, "not listening");
        std::thread::sleep(Duration::from_millis(30));
    }
    if let Some(socks) = listening(s.pid()) {
        assert_eq!(socks, [format!("127.0.0.1:{p}")], "only the given address");
    }
    assert!(TcpStream::connect(("::1", p)).is_err(), "not on IPv6 any");
    assert!(
        !m.dir.join("serve-snapshot").exists(),
        "the stale one is gone"
    );

    // A replica joins through it: the server hands out the files.
    let r = Home::new("replica");
    let o = r.run(
        &["replica", "join", &format!("127.0.0.1:{p}")],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
    let snap = m.dir.join("serve-snapshot");
    assert!(snap.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&snap).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let o = s.stop();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!snap.exists(), "removed on SIGTERM");
    assert!(
        !tripwire.exists(),
        "the server touched the keystore: {:?}",
        std::fs::read_to_string(&tripwire)
    );
    let said = format!("{}{}", out(&o), err(&o));
    assert!(
        said.contains(&format!(
            "serving {} read-only on 127.0.0.1:{p} to laptop",
            m.db().display()
        )),
        "{said}"
    );
    assert!(!said.contains("secret-"), "no secret in its output");
}

#[test]
fn the_keystore_tripwire_fires_when_touched() {
    // The sabotage check for the test above: a command that does read the
    // key leaves the mark.
    let m = Home::new("master");
    master_vault(&m, 1);
    let tripwire = m.root.join("keystore-touched");
    let mut c = m.cmd(&["ls", "--json"]);
    c.env(
        key::TEST_KEYSTORE_VAR,
        format!("tripwire:{}", tripwire.display()),
    );
    let o = c.output().unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(tripwire.exists());
}

#[test]
fn join_pull_status_and_a_device_taken_off_the_list() {
    let (m, k, _s, p) = master_serving(2, 3, "\"laptop\"");
    let target = format!("127.0.0.1:{p}");
    let r = Home::new("replica");

    let o = r.run(&["replica", "join", &target], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    assert!(
        text.starts_with(&format!(
            "Joined 127.0.0.1: a read-only replica, 3 entries at {}.\n",
            r.db().display()
        )),
        "{text}"
    );
    assert!(
        text.contains("Edits happen on 127.0.0.1; yoink replica pull fetches them"),
        "{text}"
    );
    assert!(!text.contains(PW) && !err(&o).contains(PW));
    let cfg = std::fs::read_to_string(r.dir.join("config.toml")).unwrap();
    assert!(cfg.contains(&format!("replica_of = \"{target}\"")), "{cfg}");

    let o = r.run(&["ls", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out(&o))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let o = r.run(&["replica", "pull"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).starts_with("up to date with 127.0.0.1 (as of "),
        "{}",
        out(&o)
    );

    // An edit on the master reaches the replica at the next pull.
    let s = Store::open(&m.db(), &k).unwrap();
    s.put(&Entry::new(Category::Login, "added on the master"))
        .unwrap();
    drop(s);
    let o = r.run(&["replica", "pull"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).starts_with("pulled: 4 entries from 127.0.0.1 (as of "),
        "{}",
        out(&o)
    );
    let o = r.run(&["replica", "pull", "--json"], None);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["pulled"], false);
    assert_eq!(v["replica_of"], target.as_str());
    assert!(v["as_of"].is_string());

    let o = r.run(&["replica", "status"], None);
    assert!(
        out(&o).starts_with(&format!(
            "replica of {target}: read-only; edits happen on 127.0.0.1\n"
        )),
        "{}",
        out(&o)
    );
    let o = r.run(&["store", "status"], None);
    let second = out(&o).lines().nth(1).unwrap_or("").to_string();
    assert!(
        second.starts_with("replica of 127.0.0.1 · as of ")
            && second.ends_with(" (read-only; yoink replica status says more)"),
        "{}",
        out(&o)
    );
    let o = r.run(&["store", "status", "--json"], None);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["replica_of"], target.as_str());
    assert_eq!(v["entries"], 4);

    // Off the list: refused, and the copy kept.
    m.config(&format!("[serve]\ndevices = [\"phone\"]\nport = {p}\n"));
    let before = std::fs::read(r.db()).unwrap();
    let o = r.run(&["replica", "pull"], None);
    assert_eq!(code(&o), 3);
    let line = err(&o);
    assert!(line.starts_with("yoink: 127.0.0.1 does not serve this device: add this machine's tailnet name to [serve] devices in 127.0.0.1's yoink config.toml (127.0.0.1 said: laptop refused: it is not in [serve] devices here); the copy here is kept (as of "), "{line}");
    assert_eq!(std::fs::read(r.db()).unwrap(), before);
    // And the copy still reads offline.
    assert_eq!(code(&r.run(&["ls", "--json"], None)), 0);
}

#[test]
fn every_editing_command_on_a_replica_is_refused_and_changes_no_byte() {
    let (_m, _k, _s, p) = master_serving(3, 2, "\"laptop\"");
    let r = Home::new("replica");
    let o = r.run(
        &["replica", "join", &format!("127.0.0.1:{p}")],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let csv = r.root.join("import.csv");
    std::fs::write(&csv, "name,url,username,password,note\nx,https://x,u,p,\n").unwrap();
    let csv = csv.display().to_string();
    let before = std::fs::read(r.db()).unwrap();
    let key_before = std::fs::read(r.dir.join("vault.key")).unwrap();
    let id = {
        let o = r.run(&["ls", "--json"], None);
        let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
        v[0]["id"].as_str().unwrap().to_string()
    };
    let cases: [(&[&str], &str); 9] = [
        (&["add"], "add"),
        (&["rm", &id], "rm"),
        (&["gen", "--save", "new login"], "gen --save"),
        (&["import", &csv], "import"),
        (&["password", "change"], "password change"),
        (&["migrate"], "migrate"),
        (&["rekey"], "rekey"),
        (&["adopt", "/tmp/nowhere/vault.db"], "adopt"),
        (&["init"], "init"),
    ];
    for (args, what) in cases {
        let o = r.run(args, Some("typed\ntyped\ntyped\n"));
        assert_eq!(code(&o), 2, "{args:?}: {}{}", out(&o), err(&o));
        let line = err(&o);
        if what == "init" {
            assert_eq!(
                line,
                format!(
                    "yoink: init refused: this machine is a replica of 127.0.0.1:{p}; to make a vault of its own, run yoink replica leave first\n"
                )
            );
        } else {
            assert_eq!(
                line,
                format!(
                    "yoink: {what} refused: this machine is a read-only replica of 127.0.0.1; edits happen on 127.0.0.1 (ssh 127.0.0.1 yoink), and reach this copy at the next pull\n"
                ),
                "{args:?}"
            );
        }
        assert_eq!(out(&o), "", "{args:?}");
        assert_eq!(
            std::fs::read(r.db()).unwrap(),
            before,
            "{args:?} changed vault.db"
        );
        assert_eq!(
            std::fs::read(r.dir.join("vault.key")).unwrap(),
            key_before,
            "{args:?}"
        );
    }
    // Reading still works, and a dry-run import is not an edit.
    assert_eq!(code(&r.run(&["import", &csv, "--dry-run"], None)), 0);
    assert!(
        !r.dir.join("vault.db-wal").exists(),
        "a read-only copy makes no log"
    );
}

#[test]
fn join_over_a_trial_vault_says_so_and_keeps_it_aside_with_replace() {
    let (_m, _k, _s, p) = master_serving(4, 2, "\"laptop\"");
    let target = format!("127.0.0.1:{p}");
    let r = Home::new("replica");
    let o = r.run(&["init"], Some("trial-pass-123\n"));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let trial_db = std::fs::read(r.db()).unwrap();
    let trial_key = std::fs::read(r.dir.join("vault.key")).unwrap();

    let o = r.run(&["replica", "join", &target], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 2);
    assert_eq!(
        err(&o),
        format!(
            "yoink: this machine has a vault of its own at {db}. Joining 127.0.0.1 replaces it: its vault.db and vault.key are kept aside in {dir}/before-replica-<time>/ (never deleted), and the key in this machine's test keystore (account {acct}) is replaced by 127.0.0.1's; the old vault opens again with its own transfer password (yoink adopt <that folder>/vault.db). Run again with --replace to go ahead; nothing was changed.\n",
            db = r.db().display(),
            dir = r.dir.display(),
            acct = key::account_for(&r.dir),
        )
    );
    assert_eq!(std::fs::read(r.db()).unwrap(), trial_db);

    let o = r.run(
        &["replica", "join", &target, "--replace"],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    let aside_line = text.lines().next().unwrap();
    assert!(
        aside_line.starts_with(&format!(
            "This machine's own vault is kept aside in {}/before-replica-",
            r.dir.display()
        )),
        "{text}"
    );
    assert!(
        aside_line
            .ends_with(" (vault.db, vault.key; open it again with its own transfer password)."),
        "{text}"
    );
    let aside: Vec<_> = std::fs::read_dir(&r.dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("before-replica-")
        })
        .collect();
    assert_eq!(aside.len(), 1);
    let aside = aside[0].path();
    assert_eq!(std::fs::read(aside.join("vault.db")).unwrap(), trial_db);
    assert_eq!(std::fs::read(aside.join("vault.key")).unwrap(), trial_key);
    assert!(
        text.contains("Joined 127.0.0.1: a read-only replica, 2 entries"),
        "{text}"
    );
}

#[test]
fn a_wrong_transfer_password_at_join_leaves_nothing_behind() {
    let (_m, _k, _s, p) = master_serving(5, 2, "\"laptop\"");
    let r = Home::new("replica");
    let o = r.run(
        &["replica", "join", &format!("127.0.0.1:{p}")],
        Some("not-the-password\n"),
    );
    assert_eq!(code(&o), 1);
    assert_eq!(
        err(&o),
        "yoink: wrong transfer password; nothing was changed\n"
    );
    assert_eq!(
        std::fs::read_dir(&r.dir).unwrap().count(),
        0,
        "the data folder is empty"
    );
    assert_eq!(
        std::fs::read_dir(&r.keystore).unwrap().count(),
        0,
        "no key kept"
    );
}

#[test]
fn an_empty_device_list_serves_nobody_and_rekey_makes_old_replicas_join_again() {
    let (m, _k, _s, p) = master_serving(6, 2, "");
    let target = format!("127.0.0.1:{p}");
    let r = Home::new("replica");
    let o = r.run(&["replica", "join", &target], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 3);
    assert_eq!(
        err(&o),
        "yoink: 127.0.0.1 does not serve this device: add this machine's tailnet name to [serve] devices in 127.0.0.1's yoink config.toml (127.0.0.1 said: laptop refused: [serve] devices is empty here, so this machine serves nobody)\n"
    );
    assert_eq!(std::fs::read_dir(&r.dir).unwrap().count(), 0);

    m.config(&format!("[serve]\ndevices = [\"laptop\"]\nport = {p}\n"));
    assert_eq!(
        code(&r.run(&["replica", "join", &target], Some(&format!("{PW}\n")))),
        0
    );
    let before = std::fs::read(r.db()).unwrap();
    let o = m.run(&["rekey"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).starts_with("Rekeyed: the vault has a new key; vault.key is re-wrapped with the same transfer password.\n"), "{}", out(&o));
    let o = r.run(&["replica", "pull"], None);
    assert_eq!(code(&o), 3);
    assert!(err(&o).starts_with(&format!("yoink: the vault on 127.0.0.1 no longer opens with this machine's key (it was rekeyed there); join again: yoink replica join {target}; the copy here is kept (as of ")), "{}", err(&o));
    assert_eq!(std::fs::read(r.db()).unwrap(), before);
    let o = r.run(&["replica", "join", &target], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(code(&r.run(&["ls", "--json"], None)), 0);

    let o = r.run(&["replica", "leave"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!r.db().exists() && !r.dir.join("vault.key").exists());
    let o = r.run(&["replica", "status"], None);
    assert!(out(&o).starts_with("not a replica: this machine's vault is its own\n"));
}
