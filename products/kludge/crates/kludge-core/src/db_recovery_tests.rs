//! `kludge db seal / recover` through the verb layer: a scratch age pair
//! made here, scripted secret input, a fake key provider per "Mac" (never
//! the Keychain), the recipient file handed in (never `$HOME`).

use super::*;
use age::secrecy::ExposeSecret;
use kludge_storage::key::KeyError;
use kludge_storage::recovery::{
    BLOB_NAME, NO_SEALED_KEY, NOT_AN_AGE_SECRET, RECOVER_NEEDS_SERVER_STOPPED,
    SEAL_NO_RECOVERY_KEY, SEALED_KEY_WRONG, SIDECAR_NAME, WRONG_SECRET,
};
use kludge_storage::{KvStore, SqliteStore};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Mutex;

#[derive(Default)]
struct Mac {
    items: Mutex<HashMap<String, DbKey>>,
    sets: Mutex<usize>,
    /// Every read: each one is a request that could raise a dialog.
    gets: Mutex<usize>,
}

impl KeyProvider for Mac {
    fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
        *self.gets.lock().unwrap() += 1;
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn set(&self, account: &str, key: &DbKey) -> Result<(), KeyError> {
        *self.sets.lock().unwrap() += 1;
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), key.clone());
        Ok(())
    }
    fn describe(&self, account: &str) -> String {
        format!("fake {account}")
    }
}

/// Scripted stdin: a terminal answering the prompt, or one piped line.
struct Script {
    tty: bool,
    answer: Option<String>,
    prompts: Vec<String>,
    reads: usize,
}

impl Script {
    fn piped(line: &str) -> Self {
        Self {
            tty: false,
            answer: Some(line.to_string()),
            prompts: Vec::new(),
            reads: 0,
        }
    }
    fn typed(answer: &str) -> Self {
        Self {
            tty: true,
            ..Self::piped(answer)
        }
    }
}

impl PassInput for Script {
    fn is_tty(&self) -> bool {
        self.tty
    }
    fn prompt(&mut self, label: &str) -> io::Result<String> {
        self.prompts.push(label.to_string());
        self.reads += 1;
        self.answer
            .take()
            .ok_or_else(|| io::Error::other("no more input"))
    }
    fn line(&mut self) -> io::Result<String> {
        self.reads += 1;
        Ok(self.answer.take().unwrap_or_default())
    }
}

fn scratch(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("kludge-dbr-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A scratch age pair: `(recovery.pub path, recipient, secret)`.
fn pair(dir: &Path) -> (PathBuf, String, String) {
    let id = age::x25519::Identity::generate();
    let recipient = id.to_public().to_string();
    let path = dir.join("recovery.pub");
    std::fs::write(&path, format!("{recipient}\n")).unwrap();
    (path, recipient, id.to_string().expose_secret().to_string())
}

fn env(db: &Path, mac: Arc<Mac>, recipient: Option<&Path>) -> Env {
    let key_db = db.to_path_buf();
    let key_mac = mac.clone();
    Env {
        db: db.to_path_buf(),
        provider: mac,
        server_running: false,
        recipient: recipient.map(Path::to_path_buf),
        key: Box::new(move || {
            kludge_storage::encrypt_migration::prepare(&key_db, &*key_mac, &|| None)
                .map(|(k, _)| k)
                .map_err(|e| e.text().to_string())
        }),
        older_server: || None,
    }
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn run(env: &Env, verb: &str, a: &[&str], input: &mut dyn PassInput) -> Out {
    match parse(verb, &args(a)) {
        Ok(c) => exec(env, c, input),
        Err(u) => Out::usage_error("usage", u),
    }
}

/// A store at `db` with rows, under `mac`'s key.
fn filled(db: &Path, mac: &Mac) -> DbKey {
    let (k, _) = kludge_storage::encrypt_migration::prepare(db, mac, &|| None).unwrap();
    let s = SqliteStore::open_keyed(db, &k).unwrap();
    for i in 0..12u32 {
        s.put(
            "http/history",
            &u64::from(i).to_be_bytes(),
            b"{\"url\":\"https://x\"}",
        )
        .unwrap();
    }
    s.put("http/collections", b"api", br#"{"name":"api"}"#)
        .unwrap();
    k
}

fn counts(db: &Path, key: &DbKey) -> Vec<(String, usize)> {
    let s = SqliteStore::open_keyed(db, key).unwrap();
    let mut v: Vec<(String, usize)> = s
        .tables()
        .unwrap()
        .into_iter()
        .map(|t| {
            let n = s.len(&t).unwrap();
            (t, n)
        })
        .collect();
    v.sort();
    v
}

#[test]
fn the_verbs_parse() {
    assert_eq!(
        parse("seal", &args(&["--check", "--json"])).unwrap(),
        Cmd::Seal {
            check: true,
            json: true
        }
    );
    assert_eq!(
        parse("recover", &args(&[])).unwrap(),
        Cmd::Recover { json: false }
    );
    assert!(parse("recover", &args(&["--check"])).is_err());
    assert!(parse("seal", &args(&["extra"])).is_err());
    // Never a secret in argv.
    assert!(parse("recover", &args(&["AGE-SECRET-KEY-1X"])).is_err());
    assert!(crate::db_cmd::usage_of("seal").starts_with("kludge db seal [--check] [--json]"));
    assert!(crate::db_cmd::usage_of("recover").starts_with("kludge db recover [--json]"));
}

#[test]
fn seal_without_a_recovery_key() {
    let d = scratch("nokey");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    filled(&db, &mac);
    let e = env(&db, mac.clone(), Some(&d.join("recovery.pub")));
    let out = run(&e, "seal", &[], &mut Script::piped(""));
    assert_eq!(out.code(), 1);
    assert_eq!(out.notes, vec![SEAL_NO_RECOVERY_KEY.to_string()]);
    let out = run(&e, "seal", &["--check"], &mut Script::piped(""));
    assert_eq!(out.code(), 0);
    assert_eq!(out.stdout, "recovery: not sealed (no recovery.pub)\n");
    let out = run(&e, "seal", &["--check", "--json"], &mut Script::piped(""));
    assert_eq!(out.code(), 0);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"recovery": "none", "recipient": null, "sealed_to": null, "blob": null})
    );
    // No recipient configured at all is the same.
    let none = env(&db, mac, None);
    assert_eq!(run(&none, "seal", &[], &mut Script::piped("")).code(), 1);
    assert!(!d.join(BLOB_NAME).exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn seal_then_check_sealed_and_stale() {
    let d = scratch("seal");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    filled(&db, &mac);
    let (pubf, recipient, _) = pair(&d);
    let e = env(&db, mac.clone(), Some(&pubf));
    let out = run(&e, "seal", &[], &mut Script::piped(""));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(out.stdout, format!("recovery: sealed to {recipient}\n"));
    assert!(d.join(BLOB_NAME).is_file() && d.join(SIDECAR_NAME).is_file());
    let out = run(&e, "seal", &["--check", "--json"], &mut Script::piped(""));
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["recovery"], "sealed");
    assert_eq!(v["recipient"], recipient.as_str());
    assert_eq!(v["sealed_to"], recipient.as_str());
    assert_eq!(v["blob"], d.join(BLOB_NAME).display().to_string());
    // Rotated: --check reports stale and writes nothing; seal reseals.
    let (_, newer, _) = pair(&d);
    let out = run(&e, "seal", &["--check"], &mut Script::piped(""));
    assert_eq!(out.code(), 0);
    assert_eq!(
        out.stdout,
        format!("recovery: sealed to an old recipient ({recipient}); current is {newer}\n")
    );
    let out = run(&e, "seal", &["--json"], &mut Script::piped(""));
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["recovery"], "sealed");
    assert_eq!(v["sealed_to"], newer.as_str());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn recover_on_a_second_mac_keeps_the_rows() {
    let src = scratch("src");
    let dst = scratch("dst");
    let (db1, db2) = (src.join("kludge.db"), dst.join("kludge.db"));
    let mac1 = Arc::new(Mac::default());
    let key = filled(&db1, &mac1);
    let before = counts(&db1, &key);
    let (pubf, _, secret) = pair(&src);
    assert_eq!(
        run(
            &env(&db1, mac1, Some(&pubf)),
            "seal",
            &[],
            &mut Script::piped("")
        )
        .code(),
        0
    );
    for f in ["kludge.db", BLOB_NAME, SIDECAR_NAME] {
        std::fs::copy(src.join(f), dst.join(f)).unwrap();
    }
    let mac2 = Arc::new(Mac::default());
    let e2 = env(&db2, mac2.clone(), None);
    let mut typed = Script::typed(&secret);
    let out = run(&e2, "recover", &[], &mut typed);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let account = kludge_storage::key::account_for(&db2);
    assert_eq!(
        out.stdout,
        format!(
            "recovered: the store key is in {} (account {account})\n",
            kludge_storage::key::KEY_STORE_HERE
        )
    );
    assert_eq!(
        typed.prompts,
        vec!["age secret key (AGE-SECRET-KEY-1...): ".to_string()]
    );
    let k2 = mac2.items.lock().unwrap()[&account].clone();
    assert_eq!(counts(&db2, &k2), before);
    // A piped line, --json: nothing to do now.
    let out = run(
        &e2,
        "recover",
        &["--json"],
        &mut Script::piped(&format!("{secret}\n")),
    );
    assert_eq!(out.code(), 0);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"account": account, "changed": false}));
    let out = run(&e2, "recover", &[], &mut Script::piped(&secret));
    assert_eq!(
        out.stdout,
        format!(
            "recovered: nothing to do, {} key already opens the store\n",
            kludge_storage::key::KEY_STORE_HERE
        )
    );
    assert_eq!(*mac2.sets.lock().unwrap(), 1);
    // The secret is in no output.
    for o in [&out] {
        assert!(!o.stdout.contains(&secret));
        assert!(o.notes.iter().all(|n| !n.contains(&secret)));
    }
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&dst);
}

#[test]
fn recover_refusals_name_their_reason() {
    let d = scratch("refuse");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    let key = filled(&db, &mac);
    let (pubf, recipient, secret) = pair(&d);
    let mac2 = Arc::new(Mac::default());
    // No blob yet.
    let mut input = Script::piped(&secret);
    let out = run(&env(&db, mac2.clone(), None), "recover", &[], &mut input);
    assert_eq!(out.code(), 1);
    let blob = d.join(BLOB_NAME);
    assert_eq!(
        out.notes,
        vec![NO_SEALED_KEY.replace("<path>", &blob.display().to_string())]
    );
    assert_eq!(input.reads, 0, "no secret is asked for without a blob");
    run(
        &env(&db, mac.clone(), Some(&pubf)),
        "seal",
        &[],
        &mut Script::piped(""),
    );
    let bytes = std::fs::read(&db).unwrap();
    // A server answers: refused before anything is read.
    let mut busy = env(&db, mac2.clone(), None);
    busy.server_running = true;
    let mut input = Script::piped(&secret);
    let out = run(&busy, "recover", &[], &mut input);
    assert_eq!(
        (out.code(), out.notes.clone()),
        (1, vec![RECOVER_NEEDS_SERVER_STOPPED.to_string()])
    );
    assert_eq!(input.reads, 0);
    // Another age secret.
    let other = age::x25519::Identity::generate();
    let other = other.to_string().expose_secret().to_string();
    let out = run(
        &env(&db, mac2.clone(), None),
        "recover",
        &[],
        &mut Script::piped(&other),
    );
    assert_eq!(
        (out.code(), out.notes.clone()),
        (1, vec![WRONG_SECRET.to_string()])
    );
    // Not an age secret at all: exit 2.
    let out = run(
        &env(&db, mac2.clone(), None),
        "recover",
        &[],
        &mut Script::piped("hunter2 hunter2"),
    );
    assert_eq!(
        (out.code(), out.notes.clone()),
        (2, vec![NOT_AN_AGE_SECRET.to_string()])
    );
    // The blob seals another store's key.
    kludge_storage::recovery::seal(&db, &DbKey::generate().unwrap(), &recipient).unwrap();
    let out = run(
        &env(&db, mac2.clone(), None),
        "recover",
        &[],
        &mut Script::piped(&secret),
    );
    assert_eq!(
        (out.code(), out.notes.clone()),
        (1, vec![SEALED_KEY_WRONG.to_string()])
    );
    assert_eq!(*mac2.sets.lock().unwrap(), 0, "no item written");
    assert_eq!(std::fs::read(&db).unwrap(), bytes, "the store untouched");
    drop(key);
    let _ = std::fs::remove_dir_all(&d);
}

/// A provider whose item exists but needs a prompt (a new build, the UI
/// off): every call is `NEEDS_PROMPT`.
struct Locked;

impl KeyProvider for Locked {
    fn get(&self, _: &str) -> Result<Option<DbKey>, KeyError> {
        Err(KeyError(kludge_storage::key::NEEDS_PROMPT.into()))
    }
    fn set(&self, _: &str, _: &DbKey) -> Result<(), KeyError> {
        panic!("never minted while the item needs a prompt")
    }
    fn describe(&self, a: &str) -> String {
        format!("locked {a}")
    }
}

#[test]
fn unlock_proves_the_key_or_says_why() {
    let d = scratch("unlock");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    let account = kludge_storage::key::account_for(&db);
    // No store: a no-op that says so; nothing minted.
    let out = run(
        &env(&db, mac.clone(), None),
        "unlock",
        &[],
        &mut Script::piped(""),
    );
    assert_eq!(out.code(), 0);
    assert_eq!(
        out.stdout,
        format!(
            "unlocked: nothing to do, there is no store at {}\n",
            db.display()
        )
    );
    assert_eq!(*mac.sets.lock().unwrap(), 0);
    filled(&db, &mac);
    let out = run(
        &env(&db, mac.clone(), None),
        "unlock",
        &["--json"],
        &mut Script::piped(""),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"account": account, "changed": false}));
    let out = run(
        &env(&db, mac.clone(), None),
        "unlock",
        &[],
        &mut Script::piped(""),
    );
    assert_eq!(
        out.stdout,
        format!("unlocked: this build reads the store key (account {account})\n")
    );
    // The item locked to another build, read with the UI off: the pinned
    // line, exit 1, nothing written.
    let locked = Env {
        provider: Arc::new(Locked),
        ..env(&db, mac, None)
    };
    let bytes = std::fs::read(&db).unwrap();
    let out = run(&locked, "unlock", &[], &mut Script::piped(""));
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        vec![kludge_storage::key::key_needs_prompt_line(&account)]
    );
    assert_eq!(std::fs::read(&db).unwrap(), bytes);
    assert!(crate::db_cmd::usage_of("unlock").starts_with("kludge db unlock [--dry-run|"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_export_leaves_the_blob_behind() {
    let d = scratch("export");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    filled(&db, &mac);
    let (pubf, _, _) = pair(&d);
    run(
        &env(&db, mac.clone(), Some(&pubf)),
        "seal",
        &[],
        &mut Script::piped(""),
    );
    let blob = std::fs::read(d.join(BLOB_NAME)).unwrap();
    let out_dir = scratch("export-out");
    let file = out_dir.join("move.kludge");
    let xenv = crate::db_transfer::Env {
        db: db.clone(),
        provider: mac,
        server_running: false,
        stamp: "20261105T120000Z".into(),
        older_server: || None,
    };
    struct Pass;
    impl PassInput for Pass {
        fn is_tty(&self) -> bool {
            false
        }
        fn prompt(&mut self, _: &str) -> io::Result<String> {
            unreachable!()
        }
        fn line(&mut self) -> io::Result<String> {
            Ok("a long enough passphrase 42\n".into())
        }
    }
    let cmd = crate::db_transfer::parse("export", &args(&[file.to_str().unwrap()])).unwrap();
    let out = crate::db_transfer::exec(&xenv, cmd, &mut Pass);
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let names: Vec<String> = std::fs::read_dir(&out_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["move.kludge".to_string()],
        "the export is the one file"
    );
    let exported = std::fs::read(&file).unwrap();
    assert!(
        !exported
            .windows(blob.len().min(64))
            .any(|w| w == &blob[..blob.len().min(64)])
    );
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&out_dir);
}

/// A 6.x-shaped plaintext store: a `kv` table with rows, a lance backup.
fn plaintext(db: &Path) {
    let c = rusqlite::Connection::open(db).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE kv (tbl TEXT NOT NULL, key BLOB NOT NULL, value BLOB NOT NULL, PRIMARY KEY (tbl, key));",
    )
    .unwrap();
    for i in 0..9u32 {
        c.execute(
            "INSERT INTO kv VALUES ('http/history', ?1, ?2)",
            rusqlite::params![
                i.to_be_bytes().to_vec(),
                b"{\"url\":\"https://x\"}".to_vec()
            ],
        )
        .unwrap();
    }
    drop(c);
    let d = db.parent().unwrap();
    std::fs::create_dir_all(d.join("lance.bak-20261010")).unwrap();
    std::fs::write(d.join("lance.bak-20261010").join("f"), b"old").unwrap();
}

fn state(db: &Path) -> kludge_storage::encrypt_migration::FileState {
    kludge_storage::encrypt_migration::file_state(db).unwrap()
}

#[test]
fn the_upgrade_verbs_parse() {
    assert_eq!(
        parse("unlock", &args(&["--dry-run", "--json"])).unwrap(),
        Cmd::Unlock {
            mode: UnlockMode::DryRun,
            json: true
        }
    );
    assert_eq!(
        parse("unlock", &args(&[])).unwrap(),
        Cmd::Unlock {
            mode: UnlockMode::Open,
            json: false
        }
    );
    for (flag, mode) in [
        ("--no-migrate", UnlockMode::NoMigrate),
        ("--keep-rollback", UnlockMode::KeepRollback),
        ("--drop-rollback", UnlockMode::DropRollback),
    ] {
        assert_eq!(
            parse("unlock", &args(&[flag])).unwrap(),
            Cmd::Unlock { mode, json: false }
        );
    }
    assert!(parse("unlock", &args(&["--dry-run", "--no-migrate"])).is_err());
    assert_eq!(
        parse("backup", &args(&["--tag", "7.1.0"])).unwrap(),
        Cmd::Backup {
            tag: "7.1.0".into(),
            keep: 2,
            json: false
        }
    );
    assert!(parse("backup", &args(&[])).is_err());
    assert!(parse("backup", &args(&["--tag", "a/b"])).is_err());
    assert!(parse("backup", &args(&["--tag", "x", "--keep", "0"])).is_err());
    assert!(crate::db_cmd::usage_of("backup").starts_with("kludge db backup --tag <t>"));
}

#[test]
fn dry_run_never_asks_the_keychain_and_changes_nothing() {
    let d = scratch("dry");
    let db = d.join("kludge.db");
    plaintext(&db);
    let before = std::fs::read(&db).unwrap();
    // A provider that would fail every call (and panic on a write).
    let e = Env {
        provider: Arc::new(Locked),
        ..env(&db, Arc::new(Mac::default()), None)
    };
    let out = run(&e, "unlock", &["--dry-run"], &mut Script::piped(""));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert!(
        out.stdout.starts_with(
            "will encrypt 1 tables, 9 rows; will remove kludge.db-wal, kludge.db-shm and 1 lance.bak-* dirs ("
        ),
        "{}",
        out.stdout
    );
    let v = run(
        &e,
        "unlock",
        &["--dry-run", "--json"],
        &mut Script::piped(""),
    );
    let v: serde_json::Value = serde_json::from_str(&v.stdout).unwrap();
    assert_eq!(
        (v["plan"].as_str(), v["tables"].as_u64(), v["rows"].as_u64()),
        (Some("encrypt"), Some(1), Some(9))
    );
    assert_eq!(std::fs::read(&db).unwrap(), before);
    assert_eq!(
        state(&db),
        kludge_storage::encrypt_migration::FileState::Plaintext
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn no_migrate_mints_the_key_and_leaves_the_store_plaintext() {
    let d = scratch("nomig");
    let db = d.join("kludge.db");
    plaintext(&db);
    let mac = Arc::new(Mac::default());
    // An older server still holds the store: fine, nothing is migrated.
    let older = Env {
        older_server: || Some("6.15.1".into()),
        ..env(&db, mac.clone(), None)
    };
    let out = run(
        &older,
        "unlock",
        &["--no-migrate", "--json"],
        &mut Script::piped(""),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let account = kludge_storage::key::account_for(&db);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"account": account, "changed": true}));
    assert_eq!(*mac.sets.lock().unwrap(), 1);
    // One read, the write, its read-back: no extra read to learn whether
    // the item was there (each read could raise a keyring dialog).
    assert_eq!(*mac.gets.lock().unwrap(), 2);
    let out = run(&older, "unlock", &["--no-migrate"], &mut Script::piped(""));
    assert_eq!(out.stdout, format!("{KEY_READY}\n"));
    assert_eq!(*mac.sets.lock().unwrap(), 1, "the item is reused");
    assert_eq!(*mac.gets.lock().unwrap(), 3, "one read for a kept item");
    assert_eq!(
        state(&db),
        kludge_storage::encrypt_migration::FileState::Plaintext
    );
    // Denied (the prompt refused, or the UI off): the pinned line, exit 1.
    let locked = Env {
        provider: Arc::new(Locked),
        ..env(&db, mac.clone(), None)
    };
    let out = run(&locked, "unlock", &["--no-migrate"], &mut Script::piped(""));
    assert_eq!(
        (out.code(), out.notes.clone()),
        (
            1,
            vec![kludge_storage::key::key_needs_prompt_line(&account)]
        )
    );
    // Encrypted: the key proved.
    run(
        &env(&db, mac.clone(), None),
        "unlock",
        &[],
        &mut Script::piped(""),
    );
    let out = run(
        &env(&db, mac, None),
        "unlock",
        &["--no-migrate"],
        &mut Script::piped(""),
    );
    assert_eq!(
        out.stdout,
        format!("unlocked: this build reads the store key (account {account})\n")
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// 8.10.0: `--no-migrate` with no store yet mints the key (written, read
/// back) and creates no file - Linux's installer proves the Secret Service
/// keeps it before the first start. A second run reuses the item.
#[test]
fn no_migrate_without_a_store_mints_the_key_and_makes_no_file() {
    let d = scratch("nomig-new");
    let db = d.join("kludge.db");
    let mac = Arc::new(Mac::default());
    let account = kludge_storage::key::account_for(&db);
    let out = run(
        &env(&db, mac.clone(), None),
        "unlock",
        &["--no-migrate", "--json"],
        &mut Script::piped(""),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"account": account, "changed": true}));
    assert_eq!(*mac.sets.lock().unwrap(), 1);
    assert_eq!(
        *mac.gets.lock().unwrap(),
        2,
        "a read, the write, its read-back"
    );
    assert!(mac.items.lock().unwrap().contains_key(&account));
    let out = run(
        &env(&db, mac.clone(), None),
        "unlock",
        &["--no-migrate"],
        &mut Script::piped(""),
    );
    assert_eq!(out.stdout, format!("{KEY_READY_NEW} (account {account})\n"));
    assert_eq!(*mac.sets.lock().unwrap(), 1, "the item is reused");
    assert!(!db.exists(), "no store is created");
    // No key store: the pinned line, exit 1, still no file.
    let locked = Env {
        provider: Arc::new(Locked),
        ..env(&db, mac, None)
    };
    let out = run(&locked, "unlock", &["--no-migrate"], &mut Script::piped(""));
    assert_eq!(
        (out.code(), out.notes.clone()),
        (
            1,
            vec![kludge_storage::key::key_needs_prompt_line(&account)]
        )
    );
    assert!(!db.exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn keep_rollback_then_drop_rollback_and_a_backup() {
    let d = scratch("keep");
    let db = d.join("kludge.db");
    plaintext(&db);
    let mac = Arc::new(Mac::default());
    let e = env(&db, mac.clone(), None);
    let out = run(&e, "backup", &["--tag", "7.1.0"], &mut Script::piped(""));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let bk = d.join("kludge.db.pre-7.1.0");
    assert_eq!(
        out.stdout,
        format!("backup: {} (1 tables, 9 rows)\n", bk.display())
    );
    let out = run(&e, "unlock", &["--keep-rollback"], &mut Script::piped(""));
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let rb = d.join("kludge.db.rollback-6x");
    assert!(rb.is_file());
    assert_eq!(
        state(&rb),
        kludge_storage::encrypt_migration::FileState::Plaintext
    );
    assert_eq!(
        state(&db),
        kludge_storage::encrypt_migration::FileState::Encrypted
    );
    assert!(d.join("lance.bak-20261010").is_dir());
    let out = run(&e, "unlock", &["--drop-rollback"], &mut Script::piped(""));
    assert_eq!(out.stdout, "rollback copy removed\n");
    assert!(!rb.exists() && !d.join("lance.bak-20261010").exists());
    let out = run(
        &e,
        "unlock",
        &["--drop-rollback", "--json"],
        &mut Script::piped(""),
    );
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"removed": false}));
    // An encrypted store's backup, as JSON; the plaintext-era one kept.
    let out = run(
        &e,
        "backup",
        &["--tag", "7.1.1", "--json"],
        &mut Script::piped(""),
    );
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["rows"], 9);
    assert!(bk.is_file() && d.join("kludge.db.pre-7.1.1").is_file());
    assert_eq!(
        *mac.sets.lock().unwrap(),
        1,
        "one key for the backup and the migration"
    );
    let _ = std::fs::remove_dir_all(&d);
}
