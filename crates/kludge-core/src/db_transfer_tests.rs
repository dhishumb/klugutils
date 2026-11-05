//! `kludge db export / import` through the verb layer: scripted
//! passphrase input, a fake key provider per "Mac" (never the Keychain).

use super::*;
use kludge_storage::key::{DbKey, KeyError};
use kludge_storage::transfer::{IMPORT_STORE_HAS_DATA, IMPORT_WRONG_PASSPHRASE};
use kludge_storage::{KvStore, SqliteStore};
use std::collections::HashMap;
use std::sync::Mutex;

const PASS: &str = "a long enough passphrase 42";

#[derive(Default)]
struct Mac {
    items: Mutex<HashMap<String, DbKey>>,
    sets: Mutex<usize>,
}

impl KeyProvider for Mac {
    fn get(&self, account: &str) -> Result<Option<DbKey>, KeyError> {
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

/// Scripted stdin: a terminal answering prompts in order, or one line.
struct Script {
    tty: bool,
    answers: Vec<String>,
    prompts: Vec<String>,
}

impl Script {
    fn piped(line: &str) -> Self {
        Self {
            tty: false,
            answers: vec![line.to_string()],
            prompts: Vec::new(),
        }
    }
    fn typed(answers: &[&str]) -> Self {
        Self {
            tty: true,
            answers: answers.iter().rev().map(|s| s.to_string()).collect(),
            prompts: Vec::new(),
        }
    }
}

impl PassInput for Script {
    fn is_tty(&self) -> bool {
        self.tty
    }
    fn prompt(&mut self, label: &str) -> io::Result<String> {
        self.prompts.push(label.to_string());
        self.answers
            .pop()
            .ok_or_else(|| io::Error::other("no more input"))
    }
    fn line(&mut self) -> io::Result<String> {
        Ok(self.answers.pop().unwrap_or_default())
    }
}

fn scratch(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("kludge-dbx-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn env(db: &Path, mac: Arc<Mac>) -> Env {
    Env {
        db: db.to_path_buf(),
        provider: mac,
        server_running: false,
        stamp: "20261105T120000Z".into(),
        older_server: || None,
    }
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A store with notes-ish KV rows and a collection, under `mac`'s key.
fn filled(db: &Path, mac: &Mac) -> DbKey {
    let (k, _) = kludge_storage::encrypt_migration::prepare(db, mac, &|| None).unwrap();
    let s = SqliteStore::open_keyed(db, &k).unwrap();
    for i in 0..30u32 {
        s.put(
            "http/history",
            &u64::from(i).to_be_bytes(),
            br#"{"method":"GET","url":"https://x"}"#,
        )
        .unwrap();
    }
    s.put("http/collections", b"api", br#"{"name":"api"}"#)
        .unwrap();
    k
}

fn row_counts(db: &Path, key: &DbKey) -> Vec<(String, u64)> {
    let s = SqliteStore::open_keyed(db, key).unwrap();
    let mut v: Vec<(String, u64)> = s
        .tables()
        .unwrap()
        .into_iter()
        .map(|t| {
            let n = s.len(&t).unwrap() as u64;
            (t, n)
        })
        .collect();
    v.sort();
    v
}

fn all_output(out: &Out) -> String {
    format!("{}\n{}", out.stdout, out.notes.join("\n"))
}

#[test]
fn the_verbs_parse() {
    assert_eq!(
        parse("export", &args(&["x.kludge", "--json"])).unwrap(),
        Cmd::Export {
            file: "x.kludge".into(),
            json: true
        }
    );
    assert_eq!(
        parse("import", &args(&["x.kludge", "--replace"])).unwrap(),
        Cmd::Import {
            file: "x.kludge".into(),
            replace: true,
            json: false
        }
    );
    assert!(
        parse("export", &args(&[])).is_err(),
        "a missing file is usage"
    );
    assert!(
        parse("export", &args(&["a", "--replace"])).is_err(),
        "export has no --replace"
    );
    assert!(parse("import", &args(&["a", "--nope"])).is_err());
    assert!(parse("import", &args(&["a", "b"])).is_err());
}

#[test]
fn export_on_one_mac_imports_on_another_with_equal_rows() {
    let (a, b) = (scratch("a"), scratch("b"));
    let (mac_a, mac_b) = (Arc::new(Mac::default()), Arc::new(Mac::default()));
    let db_a = a.join("kludge.db");
    let key_a = filled(&db_a, &mac_a);
    let file = b.join("move.kludge");
    let mut typed = Script::typed(&[PASS, PASS]);
    let out = exec(
        &env(&db_a, mac_a.clone()),
        Cmd::Export {
            file: file.clone(),
            json: true,
        },
        &mut typed,
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(typed.prompts, ["passphrase: ", "passphrase again: "]);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["file"], file.display().to_string());
    assert!(v["tables"].as_u64().unwrap() > 0 && v["rows"].as_u64().unwrap() >= 31);
    assert!(!all_output(&out).contains(PASS));

    let db_b = b.join("data").join("kludge.db");
    let out = exec(
        &env(&db_b, mac_b.clone()),
        Cmd::Import {
            file: file.clone(),
            replace: false,
            json: false,
        },
        &mut Script::piped(&format!("{PASS}\n")),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.stdout,
        format!(
            "imported: {} ({} tables, {} rows)\n",
            file.display(),
            v["tables"],
            v["rows"]
        )
    );
    assert!(!all_output(&out).contains(PASS));
    let key_b = mac_b
        .get(&kludge_storage::key::account_for(&db_b))
        .unwrap()
        .unwrap();
    assert!(!key_b.same_as(&key_a));
    assert_eq!(row_counts(&db_b, &key_b), row_counts(&db_a, &key_a));
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn a_mismatched_or_short_passphrase_is_refused() {
    let a = scratch("short");
    let mac = Arc::new(Mac::default());
    let db = a.join("kludge.db");
    filled(&db, &mac);
    let file = a.join("x.kludge");
    let e = env(&db, mac.clone());
    let out = exec(
        &e,
        Cmd::Export {
            file: file.clone(),
            json: false,
        },
        &mut Script::typed(&[PASS, "something else entirely"]),
    );
    assert_eq!(out.code(), 1);
    assert_eq!(out.notes, ["kludge: the two passphrases differ"]);
    for cmd in [
        Cmd::Export {
            file: file.clone(),
            json: false,
        },
        Cmd::Import {
            file: db.clone(),
            replace: false,
            json: false,
        },
    ] {
        let out = exec(&e, cmd, &mut Script::piped("too short\n"));
        assert_eq!(out.code(), 2, "a short passphrase is usage");
        assert_eq!(
            out.notes,
            ["kludge: the passphrase needs at least 12 characters"]
        );
        assert!(!all_output(&out).contains("too short"));
    }
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn import_refuses_a_wrong_passphrase_data_and_a_running_server() {
    let a = scratch("refuse");
    let (mac_a, mac_b) = (Arc::new(Mac::default()), Arc::new(Mac::default()));
    let db_a = a.join("src").join("kludge.db");
    std::fs::create_dir_all(db_a.parent().unwrap()).unwrap();
    filled(&db_a, &mac_a);
    let file = a.join("x.kludge");
    let out = exec(
        &env(&db_a, mac_a.clone()),
        Cmd::Export {
            file: file.clone(),
            json: false,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    assert_eq!(
        out.stdout.split(" (").next().unwrap(),
        format!("exported: {}", file.display())
    );
    // The file exists now: a second export is refused.
    let again = exec(
        &env(&db_a, mac_a.clone()),
        Cmd::Export {
            file: file.clone(),
            json: false,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(again.code(), 1);
    assert_eq!(
        again.notes,
        [format!(
            "kludge: db export: {} already exists",
            file.display()
        )]
    );

    let db_b = a.join("dst").join("kludge.db");
    std::fs::create_dir_all(db_b.parent().unwrap()).unwrap();
    let key_b = filled(&db_b, &mac_b);
    let before = std::fs::read(&db_b).unwrap();
    let e = env(&db_b, mac_b.clone());

    let mut running = env(&db_b, mac_b.clone());
    running.server_running = true;
    let out = exec(
        &running,
        Cmd::Import {
            file: file.clone(),
            replace: true,
            json: false,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 1);
    assert_eq!(
        out.notes,
        ["kludge: db import needs the server stopped; run: kludge server stop"]
    );

    let wrong = "the wrong passphrase, long";
    let out = exec(
        &e,
        Cmd::Import {
            file: file.clone(),
            replace: true,
            json: false,
        },
        &mut Script::piped(wrong),
    );
    assert_eq!(out.code(), 1);
    assert_eq!(out.notes, [IMPORT_WRONG_PASSPHRASE]);
    assert!(!all_output(&out).contains(wrong));
    assert_eq!(std::fs::read(&db_b).unwrap(), before, "byte-identical");

    let out = exec(
        &e,
        Cmd::Import {
            file: file.clone(),
            replace: false,
            json: false,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 1);
    let backup = kludge_storage::transfer::backup_path(&db_b, "20261105T120000Z");
    assert_eq!(
        out.notes,
        [IMPORT_STORE_HAS_DATA.replace("<path>", &backup.display().to_string())]
    );
    assert_eq!(std::fs::read(&db_b).unwrap(), before);

    let out = exec(
        &e,
        Cmd::Import {
            file: file.clone(),
            replace: true,
            json: true,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["backup"], backup.display().to_string());
    assert!(!all_output(&out).contains(PASS));
    // The backup is the old store, opening with this Mac's (old) key.
    let s = SqliteStore::open_keyed(&backup, &key_b).unwrap();
    assert_eq!(s.len("http/history").unwrap(), 30);
    drop(s);
    let _ = std::fs::remove_dir_all(&a);
}

/// A store a server start made and nobody used is empty: import needs
/// no `--replace`.
#[test]
fn a_fresh_store_after_a_server_start_counts_as_empty() {
    let a = scratch("fresh");
    let (mac_a, mac_b) = (Arc::new(Mac::default()), Arc::new(Mac::default()));
    let db_a = a.join("src").join("kludge.db");
    std::fs::create_dir_all(db_a.parent().unwrap()).unwrap();
    filled(&db_a, &mac_a);
    let file = a.join("x.kludge");
    let out = exec(
        &env(&db_a, mac_a.clone()),
        Cmd::Export {
            file: file.clone(),
            json: false,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);

    let db_b = a.join("dst").join("kludge.db");
    std::fs::create_dir_all(db_b.parent().unwrap()).unwrap();
    {
        let (k, _) = kludge_storage::encrypt_migration::prepare(&db_b, &*mac_b, &|| None).unwrap();
        let opened = kludge_storage::open_at_with_key(&db_b, &k).unwrap();
        let services = crate::server::startup_services_on(opened).unwrap();
        // What a start writes: the seeded profiles, the config hub's rows.
        assert!(services.kv.len(kludge_storage::ENV_PROFILES_TABLE).unwrap() >= 5);
        services.kv.put("chat/help_vectors", b"k", b"blob").unwrap();
        drop(services);
    }
    let out = exec(
        &env(&db_b, mac_b.clone()),
        Cmd::Import {
            file: file.clone(),
            replace: false,
            json: true,
        },
        &mut Script::piped(PASS),
    );
    assert_eq!(out.code(), 0, "{:?}", out.notes);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["backup"], serde_json::Value::Null);
    let _ = std::fs::remove_dir_all(&a);
}
