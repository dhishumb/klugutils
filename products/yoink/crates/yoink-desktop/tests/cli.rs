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
use std::time::Duration;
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
        let mut c = self.cmd_for(env!("CARGO_BIN_EXE_yoink"), keys);
        c.args(args);
        c
    }

    /// `program` with the scratch environment and `keys`.
    fn cmd_for(&self, program: impl AsRef<std::ffi::OsStr>, keys: &Keys) -> Command {
        let r = self.root();
        let mut c = Command::new(program);
        c.env_clear()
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

    /// The binary at a terminal: expect(1) runs it in a pty and types
    /// `answers` at its password prompts in turn (an empty line once they
    /// run out). Its exit code, its output (each prompt as `<<PROMPT: …>>`)
    /// and the prompts.
    fn at_terminal(
        &self,
        keys: &Keys,
        args: &[&str],
        answers: &[&str],
    ) -> (i32, String, Vec<String>) {
        let script = self.root().join("answer.exp");
        std::fs::write(&script, ANSWER_EXP).unwrap();
        let mut c = self.cmd_for(expect_bin(), keys);
        c.arg(&script).arg(env!("CARGO_BIN_EXE_yoink")).args(args);
        for (i, a) in answers.iter().enumerate() {
            c.env(format!("ANSWER_{i}"), a);
        }
        let o = c
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let text = out(&o).replace('\r', "");
        let prompts = text
            .lines()
            .filter_map(|l| l.strip_prefix("<<PROMPT: ")?.strip_suffix(">>"))
            .map(str::to_string)
            .collect();
        (code(&o), format!("{text}{}", err(&o)), prompts)
    }

    /// The account the binary files this vault's key under.
    fn account(&self) -> String {
        key::account_for(&self.dir)
    }
}

/// Answers each password prompt from `ANSWER_<n>`; prints the output with
/// each prompt marked, and exits as the program did.
const ANSWER_EXP: &str = r#"set timeout 300
log_user 0
set out ""
set n 0
spawn -noecho {*}$argv
expect {
    -re {[^\r\n]*\r?\n} { append out $expect_out(0,string); exp_continue }
    -re {[^\r\n]*[Pp]assword[^:\r\n]*: $} {
        append out "<<PROMPT: $expect_out(0,string)>>\n"
        if {[info exists env(ANSWER_$n)]} { send -- "$env(ANSWER_$n)\r" } else { send "\r" }
        incr n
        exp_continue
    }
    eof { append out $expect_out(buffer) }
}
puts -nonewline $out
catch wait result
exit [lindex $result 3]
"#;

const EXPECT_PATHS: [&str; 4] = [
    "/usr/bin/expect",
    "/bin/expect",
    "/usr/local/bin/expect",
    "/opt/homebrew/bin/expect",
];

/// expect(1): in /usr/bin on macOS.
fn expect_bin() -> PathBuf {
    EXPECT_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .expect("the terminal tests need expect(1)")
}

/// Whether the terminal tests can run here. macOS ships expect(1), so
/// there they always run (and fail loudly without it). A Linux box may
/// lack it (megabox has no expect and nothing is installed for tests):
/// there they say so and do not run.
fn terminal_tests_run(test: &str) -> bool {
    if cfg!(target_os = "macos") || EXPECT_PATHS.iter().any(|p| Path::new(p).exists()) {
        return true;
    }
    eprintln!(
        "{test}: not run: no expect(1) on this machine (the terminal tests drive yoink through it)"
    );
    false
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

const GH: &str = r#"{"category":"login","fields":["password","username","url"],"id":"11111111-1111-4111-8111-111111111111","tags":["work","code"],"title":"github","updated_at":"2026-01-02T03:05:05Z","url":"https://github.com","username":"pat"}"#;
const CARD: &str = r#"{"category":"card","fields":["card.holder","card.number","card.expiry","card.cvv"],"id":"22222222-2222-4222-8222-222222222222","tags":[],"title":"amex","updated_at":"2026-01-02T03:06:05Z","url":null,"username":null}"#;
const NOTE: &str = r#"{"category":"note","fields":["notes"],"id":"33333333-3333-4333-8333-333333333333","tags":[],"title":"wifi","updated_at":"2026-01-02T03:08:05Z","url":null,"username":null}"#;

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

    // `fields` names only what an entry has, each a field reveal takes.
    let all: serde_json::Value =
        serde_json::from_str(&out(&s.run(&k, &["ls", "--json"], None))).unwrap();
    for e in all.as_array().unwrap() {
        let id = e["id"].as_str().unwrap();
        for f in e["fields"].as_array().unwrap() {
            let o = s.run(&k, &["reveal", id, "--field", f.as_str().unwrap()], None);
            assert_eq!(code(&o), 0, "{id} {f}: {}", err(&o));
            assert!(!out(&o).is_empty(), "{id} {f}");
        }
    }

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

/// No secret value is anywhere in what `ls --json` and `get --json`
/// print: `fields` carries names only.
#[test]
fn no_secret_value_is_in_ls_or_get_json() {
    let s = Scratch::new();
    let k = Keys::Fixed(fixture_vault(&s));
    let secrets = [
        "s3cret-test",
        "Pat Example",
        "3782 822463 10005",
        "3782",
        "12/29",
        "1234",
        "home: hunter2",
        "hunter2",
    ];
    let mut printed = vec![
        out(&s.run(&k, &["ls", "--json"], None)),
        out(&s.run(&k, &["ls", "--json", "--category", "card"], None)),
        out(&s.run(&k, &["ls", "--json", "--category", "note"], None)),
    ];
    for q in ["github", "amex", "wifi", "a"] {
        let o = s.run(&k, &["get", q, "--json"], None);
        assert_eq!(code(&o), 0, "{q}: {}", err(&o));
        printed.push(out(&o));
    }
    for json in &printed {
        assert!(json.contains("\"fields\":["), "{json}");
        for secret in secrets {
            assert!(!json.contains(secret), "{secret:?} in {json}");
        }
        // Every string in it is a field name, a public field, or metadata.
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        for e in v.as_array().unwrap() {
            for f in e["fields"].as_array().unwrap() {
                assert!(
                    [
                        "password",
                        "username",
                        "url",
                        "notes",
                        "card.holder",
                        "card.number",
                        "card.expiry",
                        "card.cvv"
                    ]
                    .contains(&f.as_str().unwrap()),
                    "{f}"
                );
            }
        }
    }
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
    let holding: Vec<&str> = ps.lines().filter(|l| l.contains(secret)).collect();
    assert!(
        holding.is_empty(),
        "the value is in no process's argv: {holding:?}"
    );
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

/// `yoink keys` prints the TUI's key table, every row of it, as text,
/// JSON or TSV, filtered by a query; it needs no vault and asks no
/// keystore (here one that refuses), and a query that keeps nothing
/// exits 1.
#[test]
fn keys_prints_the_whole_table_as_json_tsv_and_text() {
    let s = Scratch::new();
    let k = Keys::Refuse;
    let all = yoink_desktop::keys::help().rows().len();

    let o = s.run(&k, &["keys", "--json"], None);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(
        (v["schema"].as_u64(), v["product"].as_str()),
        (Some(1), Some("yoink"))
    );
    let rows = v["keys"].as_array().unwrap();
    assert_eq!(rows.len(), all);
    assert!(rows.len() >= 66);
    for b in yoink_desktop::keys::BINDINGS {
        assert!(
            rows.iter()
                .any(|r| r["what"] == b.what && r["topic"] == b.scope.title()),
            "{:?} {} not in the JSON",
            b.scope,
            b.what
        );
    }
    assert!(
        rows.iter()
            .any(|r| r["keys"] == "Tab" && r["topic"] == "List")
    );

    let o = s.run(&k, &["keys", "--tsv"], None);
    assert_eq!(code(&o), 0);
    assert_eq!(out(&o).lines().count(), all + 1, "a header, then every row");

    let o = s.run(&k, &["keys", "lock", "the"], None);
    assert_eq!(code(&o), 0);
    assert!(out(&o).contains("lock the vault"), "{}", out(&o));
    assert!(!out(&o).contains("copy the password"));

    let o = s.run(&k, &["keys", "--json", "no-such-key-anywhere"], None);
    assert_eq!(code(&o), 1);
    assert!(out(&o).is_empty());
    assert!(!s.dir.join("vault.db").exists(), "nothing written");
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
    // vault_path dropped; the file stays as the commented template.
    let config = std::fs::read_to_string(s.dir.join("config.toml")).unwrap();
    assert!(
        !config.contains("vault_path"),
        "vault_path dropped: {config}"
    );
    assert!(config.contains("# replica_of = \"\""), "{config}");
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

/// What a data folder holds, by name.
fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

const MASTER_PROMPTS: [&str; 2] = [
    "Master password (Yoink 1.x): ",
    "Confirm the master password: ",
];

/// A 1.x vault at a terminal, migrated by `args`: two different answers
/// are exit 2 and change nothing; the same twice migrates.
fn migrates_at_a_terminal_only_when_both_answers_agree(args: &[&str], done: &str) {
    if !terminal_tests_run(&format!("{args:?} at a terminal")) {
        return;
    }
    let s = Scratch::new();
    std::fs::copy(legacy_fixture(), s.dir.join("vault.yoink")).unwrap();
    let before = std::fs::read(s.dir.join("vault.yoink")).unwrap();

    let (c, o, prompts) = s.at_terminal(
        &Keys::Dir,
        args,
        &["fixture-password-1", "fixture-password-2"],
    );
    assert_eq!(c, 2, "{args:?}: {o}");
    assert_eq!(prompts, MASTER_PROMPTS, "{args:?}: {o}");
    assert!(
        o.contains("the two passwords differ; nothing was changed"),
        "{o}"
    );
    assert_eq!(
        std::fs::read(s.dir.join("vault.yoink")).unwrap(),
        before,
        "vault.yoink byte for byte"
    );
    assert_eq!(
        names_in(&s.dir),
        ["vault.yoink"],
        "no vault.db, vault.key or *.migrating"
    );
    assert!(names_in(&s.keystore).is_empty(), "no key kept");

    let (c, o, prompts) = s.at_terminal(
        &Keys::Dir,
        args,
        &["fixture-password-1", "fixture-password-1"],
    );
    assert_eq!(c, 0, "{args:?}: {o}");
    assert_eq!(prompts, MASTER_PROMPTS, "{args:?}: no more prompts: {o}");
    assert!(o.contains(done), "{o}");
    assert!(s.dir.join("vault.db").exists() && s.dir.join("vault.key").exists());
    assert!(!s.dir.join("vault.yoink").exists());
    assert_eq!(
        std::fs::read(s.dir.join("vault.yoink.pre-2.0.0")).unwrap(),
        before
    );
    let o = s.run(
        &Keys::Dir,
        &["reveal", "11111111", "--field", "password"],
        None,
    );
    assert_eq!(out(&o), "s3cret-test", "{}", err(&o));
}

#[test]
fn migrate_at_a_terminal_asks_the_master_password_twice() {
    migrates_at_a_terminal_only_when_both_answers_agree(&["migrate"], "Migrated 3 entries");
}

#[test]
fn store_unlock_on_a_1x_vault_at_a_terminal_asks_the_master_password_twice() {
    migrates_at_a_terminal_only_when_both_answers_agree(&["store", "unlock"], "unlocked");
}

/// `--password-stdin` at a terminal: one prompt, as a script expects.
#[test]
fn migrate_with_password_stdin_asks_once_even_at_a_terminal() {
    if !terminal_tests_run("migrate --password-stdin at a terminal") {
        return;
    }
    let s = Scratch::new();
    std::fs::copy(legacy_fixture(), s.dir.join("vault.yoink")).unwrap();
    let (c, o, prompts) = s.at_terminal(
        &Keys::Dir,
        &["migrate", "--password-stdin"],
        &["fixture-password-1"],
    );
    assert_eq!(c, 0, "{o}");
    assert_eq!(prompts, MASTER_PROMPTS[..1], "{o}");
    assert!(s.dir.join("vault.db").exists());
}

// --- The clipboard copy outlives `get --copy` and is cleared ------------
//
// A file stands in for the clipboard (`YOINK_TEST_CLIPBOARD`, debug builds
// only): the text in it, `<file>.stamp` counting the writes, `<file>.pid`
// the helper that wrote last. The real clipboard is never touched.

/// The board, its stamp and the helper that wrote it last.
struct Board(PathBuf);

impl Board {
    fn side(&self, ext: &str) -> PathBuf {
        PathBuf::from(format!("{}{ext}", self.0.display()))
    }
    fn text(&self) -> String {
        std::fs::read_to_string(&self.0).unwrap_or_default()
    }
    fn pid(&self) -> i32 {
        std::fs::read_to_string(self.side(".pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
    /// Another program copies `text`.
    fn other_copies(&self, text: &str) {
        let n: u64 = std::fs::read_to_string(self.side(".stamp"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        std::fs::write(&self.0, text).unwrap();
        std::fs::write(self.side(".stamp"), (n + 1).to_string()).unwrap();
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Every helper a test started is ended with it, also when it fails.
struct Helpers(Vec<i32>);

impl Drop for Helpers {
    fn drop(&mut self) {
        for &pid in &self.0 {
            if alive(pid) {
                // SAFETY: a helper this test started (its pid file).
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
}

fn wait_until(what: &str, limit: std::time::Duration, mut done: impl FnMut() -> bool) {
    let until = std::time::Instant::now() + limit;
    while std::time::Instant::now() < until {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

impl Scratch {
    fn board(&self) -> Board {
        Board(self.root().join("board"))
    }

    /// `get <q> --copy` onto the test board.
    fn copy(&self, k: &Keys, q: &str) -> Output {
        self.cmd(k, &["get", q, "--copy"])
            .env("YOINK_TEST_CLIPBOARD", &self.board().0)
            .output()
            .unwrap()
    }

    /// The vault's two timeouts, set through the store (the TUI is where a
    /// person sets them).
    fn set_timeouts(&self, k: &Key, idle: u64, clear: u64) {
        let st = Store::open(&self.dir.join("vault.db"), k).unwrap();
        let mut settings = st.settings().unwrap();
        settings.idle_lock_secs = idle;
        settings.clipboard_clear_secs = clear;
        st.save_settings(&settings).unwrap();
    }
}

#[test]
fn a_copy_outlives_get_and_is_cleared_after_the_timeout() {
    let s = Scratch::new();
    let key = fixture_vault(&s);
    s.set_timeouts(&key, 300, 1);
    let k = Keys::Fixed(key);
    let board = s.board();

    let o = s.copy(&k, "github");
    // `yoink` has exited (Output is after wait): the copy is there.
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("clears in 1s"), "{}", out(&o));
    assert_eq!(board.text(), "s3cret-test");
    let helper = board.pid();
    let _h = Helpers(vec![helper]);
    // The helper is not this test, and the password is on no command line.
    assert_ne!(helper as u32, std::process::id());
    let ps = Command::new("ps")
        .args(["-o", "command=", "-p", &helper.to_string()])
        .output()
        .unwrap();
    assert!(!out(&ps).contains("s3cret-test"), "not in argv");
    // After the timeout: cleared, and the helper gone on its own.
    wait_until("the copy to be cleared", Duration::from_secs(5), || {
        board.text().is_empty()
    });
    wait_until("the helper to exit", Duration::from_secs(3), || {
        !alive(helper)
    });
}

#[test]
fn a_newer_copy_ends_the_older_clearer_and_is_never_cleared_by_it() {
    let s = Scratch::new();
    let key = fixture_vault(&s);
    s.set_timeouts(&key, 300, 3);
    let k = Keys::Fixed(key);
    let board = s.board();

    assert_eq!(code(&s.copy(&k, "github")), 0);
    let first = board.pid();
    let _h1 = Helpers(vec![first]);
    assert_eq!(code(&s.copy(&k, "github")), 0);
    let second = board.pid();
    let _h2 = Helpers(vec![second]);
    assert_ne!(first, second);
    // One clearer at most: the first lets go within a moment.
    wait_until("the first helper to exit", Duration::from_secs(2), || {
        !alive(first)
    });
    assert!(alive(second));

    // Another program copies: the second lets go too, and its copy stays.
    board.other_copies("someone else's text");
    wait_until("the second helper to exit", Duration::from_secs(2), || {
        !alive(second)
    });
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        board.text(),
        "someone else's text",
        "never cleared by yoink"
    );
}

#[test]
fn timeouts_set_to_never_are_held_to_a_day_and_status_says_so() {
    let s = Scratch::new();
    let key = fixture_vault(&s);
    s.set_timeouts(&key, u64::MAX, u64::MAX);
    let k = Keys::Fixed(key);
    let board = s.board();

    let o = s.copy(&k, "github");
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("clears in 86400s"), "{}", out(&o));
    let helper = board.pid();
    let _h = Helpers(vec![helper]);
    // Serving it, not crashed on the huge value.
    std::thread::sleep(Duration::from_millis(600));
    assert!(alive(helper));
    assert_eq!(board.text(), "s3cret-test");

    let o = s.run(&k, &["store", "status", "--json"], None);
    let st: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(st["idle_lock_secs"], 86_400);
    assert_eq!(st["idle_lock_set_secs"], u64::MAX);
    assert_eq!(st["clipboard_clear_secs"], 86_400);
    assert_eq!(st["clipboard_clear_set_secs"], u64::MAX);
    let o = s.run(&k, &["store", "status"], None);
    let want = format!(
        "idle auto-lock: 86400s (set to {}s, held to 24 h at most)",
        u64::MAX
    );
    assert!(out(&o).contains(&want), "{}", out(&o));
    assert!(
        out(&o).contains("clipboard clear: 86400s (set to"),
        "{}",
        out(&o)
    );
}
