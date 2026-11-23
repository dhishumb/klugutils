//! The built `yoink` binary, in scratch HOMEs under /tmp: the CLI contract
//! Pluck uses (golden JSON, the four exit codes), the key paths (keystore,
//! transfer password, adopt, password change, recovery, no keystore), the
//! 1.x migration and the file modes.
//!
//! Every run clears the environment and sets HOME, TMPDIR,
//! XDG_RUNTIME_DIR and PLY_STATE_DIR to the scratch folder, so nothing
//! reads the user's real folders. Keys come from the debug-only test
//! keystores (`YOINK_TEST_KEY`, `YOINK_TEST_KEYSTORE`), honoured for
//! scratch (hashed) accounts only: no test touches the login keychain, and
//! none can reach the account `db-key`.

use chrono::{TimeZone, Utc};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use yoink_core::crypto::KdfParams;
use yoink_core::key::{self, Key};
use yoink_core::model::{CardFields, Category, Entry};
use yoink_core::store::Store;

const PW: &str = "test-transfer-pw";

struct Scratch {
    root: tempfile::TempDir,
    home: PathBuf,
    /// The data folder, `~/.klugutils/data/yoink`.
    dir: PathBuf,
    /// The test keystore folder.
    keystore: PathBuf,
}

/// What a test keystore this run uses.
#[derive(Clone)]
enum Keys {
    Dir,
    Fixed(Key),
    None,
    Refuse,
}

impl Scratch {
    fn new() -> Scratch {
        let root = tempfile::Builder::new()
            .prefix("yoink-cli.")
            .tempdir_in("/tmp")
            .unwrap();
        let r = std::fs::canonicalize(root.path()).unwrap();
        let home = r.join("home");
        let dir = home.join(".klugutils/data/yoink");
        let keystore = r.join("keystore");
        for d in [
            &dir,
            &keystore,
            &r.join("tmp"),
            &r.join("run"),
            &r.join("ply"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        Scratch {
            root,
            home,
            dir,
            keystore,
        }
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.root.path()).unwrap()
    }

    fn cmd(&self, keys: &Keys, args: &[&str]) -> Command {
        let r = self.root();
        let mut c = Command::new(env!("CARGO_BIN_EXE_yoink"));
        c.args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", r.join("tmp"))
            .env("XDG_RUNTIME_DIR", r.join("run"))
            .env("PLY_STATE_DIR", r.join("ply"))
            .env("DHISHUMB_RECOVERY_PUB", r.join("recovery.pub"))
            .stdin(Stdio::null());
        match keys {
            Keys::Dir => c.env(key::TEST_KEYSTORE_VAR, &self.keystore),
            Keys::Fixed(k) => c.env(key::TEST_KEY_VAR, k.to_hex().as_str()),
            Keys::None => c.env(key::TEST_KEYSTORE_VAR, "none"),
            Keys::Refuse => c.env(key::TEST_KEYSTORE_VAR, "refuse"),
        };
        c
    }

    fn run(&self, keys: &Keys, args: &[&str], stdin: Option<&str>) -> Output {
        let mut c = self.cmd(keys, args);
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

    /// The account the binary files this vault's key under.
    fn account(&self) -> String {
        key::account_for(&self.dir)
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

fn at(min: i64) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap() + chrono::Duration::minutes(min)
}

/// A vault with fixed ids and times in `s.dir`, and its `vault.key` under
/// [`PW`]. Returns the key.
fn fixture_vault(s: &Scratch) -> Key {
    let k = Key::generate();
    let st = Store::create(&s.dir.join("vault.db"), &k).unwrap();
    let mut gh = Entry::new(Category::Login, "github");
    gh.id = "11111111-1111-4111-8111-111111111111".parse().unwrap();
    gh.username = Some("pat".into());
    gh.password = "s3cret-test".into();
    gh.url = Some("https://github.com".into());
    gh.tags = vec!["work".into(), "code".into()];
    gh.created_at = at(0);
    gh.updated_at = at(1);
    st.put(&gh).unwrap();
    let mut card = Entry::new(Category::CreditCard, "amex");
    card.id = "22222222-2222-4222-8222-222222222222".parse().unwrap();
    card.card = Some(CardFields {
        holder: Some("Pat Example".into()),
        number: Some("3782 822463 10005".into()),
        expiry: Some("12/29".into()),
        cvv: Some("1234".into()),
    });
    card.created_at = at(2);
    card.updated_at = at(2);
    st.put(&card).unwrap();
    let mut note = Entry::new(Category::SecureNote, "wifi");
    note.id = "33333333-3333-4333-8333-333333333333".parse().unwrap();
    note.notes = Some("home: hunter2".into());
    note.created_at = at(3);
    note.updated_at = at(4);
    st.put(&note).unwrap();
    drop(st);
    std::fs::write(
        s.dir.join("vault.key"),
        key::wrap(&k, PW.as_bytes(), KdfParams::DEFAULT).unwrap(),
    )
    .unwrap();
    k
}

const GH: &str = r#"{"category":"login","id":"11111111-1111-4111-8111-111111111111","tags":["work","code"],"title":"github","updated_at":"2026-01-02T03:05:05Z","url":"https://github.com","username":"pat"}"#;
const CARD: &str = r#"{"category":"card","id":"22222222-2222-4222-8222-222222222222","tags":[],"title":"amex","updated_at":"2026-01-02T03:06:05Z","url":null,"username":null}"#;
const NOTE: &str = r#"{"category":"note","id":"33333333-3333-4333-8333-333333333333","tags":[],"title":"wifi","updated_at":"2026-01-02T03:08:05Z","url":null,"username":null}"#;

#[test]
fn golden_json_for_ls_get_and_reveal() {
    let s = Scratch::new();
    let k = Keys::Fixed(fixture_vault(&s));

    let o = s.run(&k, &["ls", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), format!("[{GH},{CARD},{NOTE}]\n"));
    assert!(
        !out(&o).contains("s3cret-test") && !out(&o).contains("3782"),
        "no secrets"
    );

    let o = s.run(&k, &["ls", "--json", "--category", "card"], None);
    assert_eq!(out(&o), format!("[{CARD}]\n"));

    // get matches title, username, url and tags.
    for q in ["github", "PAT", "github.com", "code"] {
        let o = s.run(&k, &["get", q, "--json"], None);
        assert_eq!(code(&o), 0, "{q}: {}", err(&o));
        assert_eq!(out(&o), format!("[{GH}]\n"), "{q}");
    }
    let o = s.run(&k, &["get", "nothing-like-it", "--json"], None);
    assert_eq!(code(&o), 1, "not found is exit 1");
    assert_eq!(out(&o), "[]\n");

    // reveal: exactly the value, no newline.
    let reveal = |id: &str, field: &str| s.run(&k, &["reveal", id, "--field", field], None);
    let o = reveal("11111111-1111-4111-8111-111111111111", "password");
    assert_eq!((code(&o), out(&o).as_str()), (0, "s3cret-test"));
    let o = reveal("1111", "username");
    assert_eq!(out(&o), "pat");
    assert_eq!(out(&reveal("22222222", "card.number")), "3782 822463 10005");
    assert_eq!(out(&reveal("22222222", "card.cvv")), "1234");
    assert_eq!(out(&reveal("33333333", "notes")), "home: hunter2");
    let o = s.run(&k, &["reveal", "1111"], None);
    assert_eq!(out(&o), "s3cret-test", "password is the default field");

    // The exit codes: 1 not found, 2 usage.
    let o = reveal("99999999", "password");
    assert_eq!((code(&o), out(&o).as_str()), (1, ""));
    let o = reveal("33333333", "password");
    assert_eq!(code(&o), 1, "a note has no password: {}", err(&o));
    let o = reveal("1111", "pin");
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    assert_eq!(code(&s.run(&k, &["ls", "--no-such-flag"], None)), 2);
    assert_eq!(code(&s.run(&k, &["reveal"], None)), 2);
}

#[test]
fn gen_prints_one_password_and_save_stores_a_login() {
    let s = Scratch::new();
    let k = Keys::Fixed(fixture_vault(&s));

    let o = s.run(&k, &["gen", "--length", "32", "--no-symbols"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let pw = out(&o);
    assert_eq!(pw.len(), 32, "{pw:?}: no newline for a program");
    assert!(pw.chars().all(|c| c.is_ascii_alphanumeric()), "{pw}");
    assert_eq!(err(&o), "", "nothing on stderr for a program");
    let o = s.run(&k, &["gen"], None);
    assert_eq!(out(&o).len(), 20, "the default length");

    let o = s.run(
        &k,
        &[
            "gen",
            "--length",
            "24",
            "--save",
            "new site",
            "--username",
            "me@x",
            "--url",
            "https://new.example",
        ],
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let saved = out(&o);
    assert_eq!(saved.len(), 24);
    let id: serde_json::Value = serde_json::from_str(err(&o).trim()).unwrap();
    let id = id["id"].as_str().unwrap().to_string();
    assert_eq!(err(&o), format!("{{\"id\":\"{id}\"}}\n"));
    let o = s.run(&k, &["reveal", &id, "--field", "password"], None);
    assert_eq!(out(&o), saved, "the stored password is the one printed");
    let o = s.run(&k, &["get", "new site", "--json"], None);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v[0]["username"], "me@x");
    assert_eq!(v[0]["url"], "https://new.example");
    assert_eq!(v[0]["category"], "login");

    assert_eq!(
        code(&s.run(&k, &["gen", "--username", "u"], None)),
        2,
        "--username needs --save"
    );
    assert_eq!(code(&s.run(&k, &["gen", "--length", "0"], None)), 2);
}

#[test]
fn a_missing_keystore_item_exits_3_naming_store_unlock_and_store_recover() {
    let s = Scratch::new();
    fixture_vault(&s);
    let k = Keys::Dir; // an empty test keystore
    for args in [
        &["ls", "--json"][..],
        &["get", "github", "--json"],
        &["reveal", "1111", "--field", "password"],
        &["gen", "--save", "x"],
    ] {
        let o = s.run(&k, args, None);
        assert_eq!(code(&o), 3, "{args:?}: {}", err(&o));
        assert_eq!(out(&o), "", "{args:?}: nothing on stdout");
        assert!(err(&o).contains("yoink store unlock"), "{}", err(&o));
        assert!(err(&o).contains("yoink store recover"), "{}", err(&o));
        assert!(err(&o).contains(&s.account()), "names the account");
    }
    let st: serde_json::Value =
        serde_json::from_str(&out(&s.run(&k, &["store", "status", "--json"], None))).unwrap();
    assert_eq!(st["key"], "missing");

    // `store unlock`: the transfer password puts the key in the keystore.
    let o = s.run(&k, &["store", "unlock"], Some("wrong-password\n"));
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        std::fs::read_dir(&s.keystore).unwrap().next().is_none(),
        "nothing kept"
    );
    let o = s.run(&k, &["store", "unlock"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("unlocked"), "{}", out(&o));
    let o = s.run(&k, &["ls", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), format!("[{GH},{CARD},{NOTE}]\n"));
    // Again: nothing to do.
    let o = s.run(&k, &["store", "unlock"], None);
    assert!(out(&o).contains("reads the vault key"), "{}", out(&o));
}

#[test]
fn a_refused_keystore_exits_3_and_no_vault_exits_1_and_a_1x_vault_exits_3() {
    let s = Scratch::new();
    let o = s.run(&Keys::Dir, &["ls", "--json"], None);
    assert_eq!(code(&o), 1, "no vault: {}", err(&o));
    assert!(err(&o).contains("yoink init"), "{}", err(&o));

    fixture_vault(&s);
    let o = s.run(&Keys::Refuse, &["reveal", "1111"], None);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("not yet allowed") && err(&o).contains("yoink store unlock"));
    assert_eq!(out(&o), "");

    let t = Scratch::new();
    std::fs::copy(legacy_fixture(), t.dir.join("vault.yoink")).unwrap();
    let o = t.run(&Keys::Dir, &["ls", "--json"], None);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("yoink migrate"), "{}", err(&o));
}

/// `reveal`'s value is on stdout only: not in any process's argv while it
/// runs, and in no file under the scratch root (the vault is encrypted,
/// and yoink writes no log).
#[test]
fn the_revealed_value_is_never_in_argv_or_a_file() {
    let s = Scratch::new();
    let k = Keys::Fixed(fixture_vault(&s));
    let secret = "s3cret-test";
    let mut c = s.cmd(&k, &["reveal", "1111", "--field", "password"]);
    c.env("YOINK_TEST_HOLD_MS", "1500")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    let pid = child.id().to_string();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let ps = Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,command="])
        .output()
        .unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout);
    assert!(
        ps.lines()
            .any(|l| l.trim_start().starts_with(&format!("{pid} "))),
        "the reveal is running while ps looks"
    );
    assert!(!ps.contains(secret), "the value is in no process's argv");
    let o = child.wait_with_output().unwrap();
    assert_eq!(out(&o), secret);
    assert_eq!(err(&o), "");
    let mut files = Vec::new();
    walk(&s.root(), &mut files);
    assert!(files.len() >= 2, "{files:?}");
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        assert!(
            !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{} holds the value",
            f.display()
        );
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

#[test]
fn adopt_with_the_right_password_keeps_the_key_and_a_wrong_one_changes_nothing() {
    // Machine A makes a vault and a login.
    let a = Scratch::new();
    let o = a.run(&Keys::Dir, &["init"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = a.run(
        &Keys::Dir,
        &["gen", "--save", "carried", "--username", "me"],
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let pw = out(&o);
    // The files go across.
    let b = Scratch::new();
    let usb = b.root().join("usb");
    std::fs::create_dir(&usb).unwrap();
    for f in ["vault.db", "vault.key"] {
        std::fs::copy(a.dir.join(f), usb.join(f)).unwrap();
    }
    let src = usb.join("vault.db");
    let src = src.to_str().unwrap();

    let o = b.run(&Keys::Dir, &["adopt", src], Some("not-the-password\n"));
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("wrong transfer password"), "{}", err(&o));
    assert!(
        std::fs::read_dir(&b.dir).unwrap().next().is_none(),
        "nothing in the data folder"
    );
    assert!(
        std::fs::read_dir(&b.keystore).unwrap().next().is_none(),
        "no key kept"
    );

    let o = b.run(&Keys::Dir, &["adopt", src], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(b.dir.join("vault.db").exists() && b.dir.join("vault.key").exists());
    assert!(
        b.keystore.join(b.account()).exists(),
        "the key is in B's keystore"
    );
    let o = b.run(&Keys::Dir, &["get", "carried", "--json"], None);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let id = v[0]["id"].as_str().unwrap().to_string();
    assert_eq!(out(&b.run(&Keys::Dir, &["reveal", &id], None)), pw);
    // A second adopt is refused: this machine has a vault.
    let o = b.run(&Keys::Dir, &["adopt", src], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 1, "{}", err(&o));
}

#[test]
fn password_change_rewraps_the_key_and_the_old_password_stops_working() {
    let s = Scratch::new();
    let o = s.run(&Keys::Dir, &["init"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let db_before = std::fs::read(s.dir.join("vault.db")).unwrap();
    let new = "a-new-transfer-pw";
    let o = s.run(
        &Keys::Dir,
        &["password", "change"],
        Some(&format!("wrong-one\n{new}\n")),
    );
    assert_eq!(code(&o), 1, "{}", err(&o));
    let o = s.run(
        &Keys::Dir,
        &["password", "change"],
        Some(&format!("{PW}\nshort\n")),
    );
    assert_eq!(code(&o), 2, "too short: {}", err(&o));
    let o = s.run(
        &Keys::Dir,
        &["password", "change"],
        Some(&format!("{PW}\n{new}\n")),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        std::fs::read(s.dir.join("vault.db")).unwrap(),
        db_before,
        "the database is unchanged"
    );
    let wrapped = std::fs::read(s.dir.join("vault.key")).unwrap();
    assert!(
        key::unwrap(&wrapped, PW.as_bytes()).is_err(),
        "the old password fails"
    );
    let k = key::unwrap(&wrapped, new.as_bytes()).unwrap();
    assert!(
        Store::open(&s.dir.join("vault.db"), &k).is_ok(),
        "the new one opens it"
    );
    // With the keystore emptied, the new password unlocks.
    std::fs::remove_file(s.keystore.join(s.account())).unwrap();
    let o = s.run(&Keys::Dir, &["store", "unlock"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 1);
    let o = s.run(&Keys::Dir, &["store", "unlock"], Some(&format!("{new}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn with_no_keystore_a_password_per_run_session_works_and_writes_no_key_file() {
    let s = Scratch::new();
    let o = s.run(&Keys::None, &["init"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("No keystore here"), "{}", out(&o));
    let o = s.run(&Keys::None, &["gen", "--save", "site"], None);
    assert_eq!(
        code(&o),
        3,
        "no terminal and no --password-stdin: {}",
        err(&o)
    );
    let o = s.run(
        &Keys::None,
        &["gen", "--save", "site", "--password-stdin"],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = s.run(
        &Keys::None,
        &["ls", "--json", "--password-stdin"],
        Some(&format!("{PW}\n")),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("\"site\""), "{}", out(&o));
    let o = s.run(
        &Keys::None,
        &["ls", "--json", "--password-stdin"],
        Some("wrong-pw\n"),
    );
    assert_eq!(code(&o), 1);
    // The key itself is in no file: only vault.db and its wrapped copy.
    let k = key::unwrap(
        &std::fs::read(s.dir.join("vault.key")).unwrap(),
        PW.as_bytes(),
    )
    .unwrap();
    let hex = k.to_hex();
    let mut files = Vec::new();
    walk(&s.root(), &mut files);
    for f in &files {
        let b = std::fs::read(f).unwrap();
        assert!(!b.windows(32).any(|w| w == k.as_bytes()), "{}", f.display());
        assert!(
            !b.windows(64).any(|w| w == hex.as_bytes()),
            "{}",
            f.display()
        );
    }
    assert!(std::fs::read_dir(&s.keystore).unwrap().next().is_none());
    let st: serde_json::Value = serde_json::from_str(&out(&s.run(
        &Keys::None,
        &["store", "status", "--json"],
        None,
    )))
    .unwrap();
    assert_eq!(st["key"], "locked");
}

#[test]
fn recovery_seals_db_key_age_and_store_recover_rebuilds_the_keystore_item() {
    use age::secrecy::ExposeSecret;
    let s = Scratch::new();
    let id = age::x25519::Identity::generate();
    std::fs::write(
        s.root().join("recovery.pub"),
        format!("{}\n", id.to_public()),
    )
    .unwrap();
    let o = s.run(&Keys::Dir, &["init"], Some(&format!("{PW}\n")));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        s.dir.join("db-key.age").exists(),
        "sealed when recovery.pub exists"
    );
    let st: serde_json::Value = serde_json::from_str(&out(&s.run(
        &Keys::Dir,
        &["store", "status", "--json"],
        None,
    )))
    .unwrap();
    assert_eq!(st["recovery"], "sealed");
    assert_eq!(st["sealed_to"], id.to_public().to_string());
    let o = s.run(&Keys::Dir, &["gen", "--save", "kept"], None);
    assert_eq!(code(&o), 0);

    // The keystore loses the key: exit 3, then recover from db-key.age.
    std::fs::remove_file(s.keystore.join(s.account())).unwrap();
    assert_eq!(code(&s.run(&Keys::Dir, &["ls", "--json"], None)), 3);
    let o = s.run(
        &Keys::Dir,
        &["store", "recover", "--json"],
        Some("AGE-SECRET-KEY-1NOPE\n"),
    );
    assert_ne!(code(&o), 0);
    let secret = id.to_string();
    let o = s.run(
        &Keys::Dir,
        &["store", "recover", "--json"],
        Some(&format!("{}\n", secret.expose_secret())),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["changed"], true);
    assert_eq!(v["account"], s.account());
    let o = s.run(&Keys::Dir, &["get", "kept", "--json"], None);
    assert_eq!(code(&o), 0, "the vault opens again: {}", err(&o));
}

#[test]
fn store_status_json_has_the_shared_shape() {
    let s = Scratch::new();
    let st: serde_json::Value = serde_json::from_str(&out(&s.run(
        &Keys::Dir,
        &["store", "status", "--json"],
        None,
    )))
    .unwrap();
    assert_eq!(
        (st["exists"].as_bool(), st["key"].as_str()),
        (Some(false), Some("none"))
    );
    let k = Keys::Fixed(fixture_vault(&s));
    let o = s.run(&k, &["store", "status", "--json"], None);
    assert_eq!(code(&o), 0);
    let st: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    for f in [
        "store",
        "exists",
        "encrypted",
        "service",
        "account",
        "keystore",
        "key",
        "error",
        "entries",
        "key_file",
        "legacy",
        "data_dir",
        "recovery",
        "recipient",
        "sealed_to",
        "blob",
    ] {
        assert!(st.get(f).is_some(), "{f} in {st}");
    }
    assert_eq!(st["store"], s.dir.join("vault.db").display().to_string());
    assert_eq!(st["encrypted"], true);
    assert_eq!(st["key"], "ok");
    assert_eq!(st["entries"], 3);
    assert_eq!(st["service"], "dev.dhishumb.yoink");
    assert_eq!(st["keystore"], "test-key");
    assert_eq!(st["recovery"], "none");
    assert!(st["account"].as_str().unwrap().starts_with("db-key-"));
    assert!(st["cipher"].as_str().unwrap().starts_with("4.20"), "{st}");
}

fn legacy_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../yoink-core/tests/fixtures/vault-1.2.0.yoink")
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn migrate_moves_the_1_2_0_vault_and_leaves_0700_and_0600() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    let master = "fixture-password-1\n";
    std::fs::copy(legacy_fixture(), s.dir.join("vault.yoink")).unwrap();
    std::fs::copy(legacy_fixture(), s.dir.join("vault.yoink.bak")).unwrap();
    std::fs::write(s.dir.join("config.toml"), "").unwrap();
    // What 1.x left: 0755 and 0644.
    std::fs::set_permissions(&s.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    for f in ["vault.yoink", "vault.yoink.bak", "config.toml"] {
        std::fs::set_permissions(s.dir.join(f), std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    // A wrong password changes nothing.
    let o = s.run(&Keys::Dir, &["migrate"], Some("wrong-password\n"));
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(s.dir.join("vault.yoink").exists() && !s.dir.join("vault.db").exists());
    // A failure after vault.db is written leaves vault.yoink the vault.
    let mut c = s.cmd(&Keys::Dir, &["migrate"]);
    c.env("YOINK_MIGRATE_FAIL_AT", "after-db")
        .stdin(Stdio::piped());
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(master.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(s.dir.join("vault.yoink").exists() && !s.dir.join("vault.db").exists());
    assert_eq!(
        code(&s.run(&Keys::Dir, &["ls", "--json"], None)),
        3,
        "still 1.x"
    );

    let o = s.run(&Keys::Dir, &["migrate"], Some(master));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("Migrated 3 entries"), "{}", out(&o));
    assert!(s.dir.join("vault.yoink.pre-2.0.0").exists());
    assert!(s.dir.join("vault.yoink.bak").exists(), "the .bak is kept");
    assert!(!s.dir.join("vault.yoink").exists());
    assert_eq!(mode(&s.dir), 0o700);
    for e in std::fs::read_dir(&s.dir).unwrap().flatten() {
        assert_eq!(mode(&e.path()), 0o600, "{}", e.path().display());
    }
    let o = s.run(
        &Keys::Dir,
        &["reveal", "11111111", "--field", "password"],
        None,
    );
    assert_eq!(out(&o), "s3cret-test");
    let o = s.run(
        &Keys::Dir,
        &["reveal", "22222222", "--field", "card.number"],
        None,
    );
    assert_eq!(out(&o), "3782 822463 10005");
    // The old master password is the transfer password now.
    let k = key::unwrap(
        &std::fs::read(s.dir.join("vault.key")).unwrap(),
        b"fixture-password-1",
    )
    .unwrap();
    assert!(Store::open(&s.dir.join("vault.db"), &k).is_ok());
    // Again: nothing to do.
    let o = s.run(&Keys::Dir, &["migrate"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("Nothing to migrate"), "{}", out(&o));
    assert_eq!(
        out(&s.run(&Keys::Dir, &["path"], None)),
        format!("{}\n", s.dir.join("vault.db").display())
    );
}

#[test]
fn a_1x_vault_path_elsewhere_migrates_into_the_data_folder() {
    let s = Scratch::new();
    let drive = s.home.join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::copy(legacy_fixture(), drive.join("vault.yoink")).unwrap();
    std::fs::write(
        s.dir.join("config.toml"),
        format!("vault_path = \"{}\"\n", drive.join("vault.yoink").display()),
    )
    .unwrap();
    // `store unlock` migrates a 1.x vault first (Pluck's locked row runs it).
    let o = s.run(
        &Keys::Dir,
        &["store", "unlock"],
        Some("fixture-password-1\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(s.dir.join("vault.db").exists());
    assert!(
        drive.join("vault.yoink.pre-2.0.0").exists(),
        "renamed where it was"
    );
    assert!(!drive.join("vault.yoink").exists());
    assert!(!s.dir.join("config.toml").exists(), "vault_path dropped");
    let o = s.run(&Keys::Dir, &["ls", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out(&o))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        3
    );
}
