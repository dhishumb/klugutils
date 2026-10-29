//! The cloud verbs over the kludge-tab-cloud mocks (`MockS3`,
//! `MockDynamo`, `MockKv`) and the loopback fake Vault, on a SQLite store
//! in a temp dir. Nothing reaches AWS, a Valkey or a Vault.

use std::path::PathBuf;
use std::sync::Arc;

use kludge_storage::{ConfigStore, EnvStore, KvStore, Section};
use kludge_tab_cloud::auth::CredCache;
use kludge_tab_cloud::connections::{ConnAuth, ConnStore, ValkeyConn};
use kludge_tab_cloud::mock::{
    FakeVault, MockKv, MockS3, Mocks, VAULT_ROLE_ARN, VAULT_SECRET, VaultState, vault_fake,
};
use kludge_tab_cloud::s3::ObjectStore;

use super::*;
use crate::cli_out::{EXIT_FAILED, EXIT_OK, EXIT_USAGE};

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Every value the fake Vault's sample holds: none may be printed.
const VAULT_VALUES: &[&str] = &[
    VAULT_SECRET,
    "svc-user",
    "svc-old",
    "db.example.invalid",
    "db-token-do-not-show",
    "api-key-do-not-show",
    "svc-token-do-not-show",
];

/// A store in a temp dir with profile `dev` (static keys, the fake Vault,
/// `VALKEY_URL`, an `[aws]` cache), a stored `[manual]` connection
/// `cache1`, `[profiles] active = "dev"`; the mocks behind a hub of its
/// own.
pub(crate) struct Fixture {
    pub dir: PathBuf,
    pub kv: Arc<dyn KvStore>,
    pub mocks: Mocks,
    pub vault: FakeVault,
    pub tty: bool,
    rt: tokio::runtime::Runtime,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    /// Over the sample mocks with the typed Valkey keys.
    pub(crate) fn new() -> Self {
        Self::with(Mocks {
            kv: Arc::new(MockKv::typed()),
            ..Mocks::sample()
        })
    }

    pub(crate) fn with(mocks: Mocks) -> Self {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("kludge-cloud-verbs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kv: Arc<dyn KvStore> =
            Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let vault = vault_fake(VaultState::sample());
        let envs = EnvStore::new(kv.clone());
        envs.seed_defaults().unwrap();
        let mut dev = envs.load("dev").unwrap().unwrap();
        for (k, v) in [
            ("AWS_REGION", "us-east-1"),
            ("AWS_ACCESS_KEY_ID", "AKIAMOCK"),
            ("AWS_SECRET_ACCESS_KEY", "mock-secret-do-not-show"),
            ("VAULT_ADDRESS", vault.address.as_str()),
            ("CLOUD_ROLE", VAULT_ROLE_ARN),
            ("VALKEY_URL", "redis://own.local:6379"),
            ("VALKEY_USER", "svc-cache"),
            (
                kludge_tab_cloud::elasticache::PROFILE_KEY,
                "orders=orders-abc.serverless.use1.cache.amazonaws.com",
            ),
        ] {
            dev.set(Section::Env, k, v);
        }
        envs.save(&dev).unwrap();
        let c = ValkeyConn::new("cache1", ConnAuth::Manual, "cache-1.local")
            .checked()
            .unwrap();
        ConnStore::new(kv.clone()).save(&c).unwrap();
        let fx = Self {
            dir,
            kv,
            mocks,
            vault,
            tty: false,
            rt: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        };
        fx.config("");
        fx
    }

    /// The `config` document: `[profiles] active = "dev"`, writes allowed
    /// (no verb may write anyway), then `extra`.
    pub(crate) fn config(&self, extra: &str) {
        let text =
            format!("[profiles]\nactive = \"dev\"\n\n[cloud]\nallow_writes = true\n\n{extra}\n");
        ConfigStore::new(self.kv.clone())
            .save("config", &text)
            .unwrap();
    }

    /// The verbs' environment, the config read from the store now.
    pub(crate) fn env(&self) -> CloudCli {
        CloudCli::over(
            self.kv.clone(),
            &crate::config_hub::Overrides::default(),
            self.rt.handle().clone(),
            kludge_tab_cloud::hub::CloudHub::with_parts(
                Arc::new(CredCache::new()),
                self.mocks.backends(),
            ),
            self.dir.clone(),
            self.tty,
        )
    }

    fn run(&self, args: &[&str]) -> Reply {
        run_reply(&self.env(), &s(args))
    }

    /// Valkey targets asked for since `from` (`MockKv::targets`).
    fn targets(&self, from: usize) -> Vec<String> {
        self.mocks.kv.targets.lock().unwrap()[from..].to_vec()
    }
}

/// stdout and stderr of `r`, together.
fn all_text(r: &Reply) -> String {
    format!(
        "{}\n{}\n{}",
        r.out.stdout,
        r.out.notes.join("\n"),
        String::from_utf8_lossy(r.raw.as_deref().unwrap_or_default())
    )
}

#[test]
fn the_verbs_parse() {
    let p = |args: &[&str]| parse_verb(args[0], args[1], &s(&args[2..]));
    assert_eq!(
        p(&["s3", "ls", "s3://logs/2024/", "--all"]).unwrap().verb,
        Verb::S3Ls {
            bucket: "logs".into(),
            prefix: "2024/".into(),
            all: true
        }
    );
    assert_eq!(
        p(&["s3", "get", "logs/a/b.txt", "-o", "x"]).unwrap().verb,
        Verb::S3Get {
            bucket: "logs".into(),
            key: "a/b.txt".into(),
            to: Some("x".into())
        }
    );
    assert!(p(&["s3", "get", "logs/"]).is_err());
    let c = p(&[
        "ddb",
        "get",
        "t",
        r#"{"pk":"a","n":3,"x":{"S":"y"}}"#,
        "--env",
        "QA",
    ])
    .unwrap();
    assert_eq!(c.profile.as_deref(), Some("QA"));
    assert_eq!(
        c.verb,
        Verb::DdbGet {
            table: "t".into(),
            key: json!({"pk": {"S": "a"}, "n": {"N": "3"}, "x": {"S": "y"}}),
            raw: false
        }
    );
    assert!(p(&["ddb", "get", "t", "[1]"]).is_err());
    assert!(p(&["ddb", "get", "t", r#"{"pk":[1]}"#]).is_err());
    assert_eq!(
        p(&["valkey", "keys"]).unwrap().verb,
        Verb::ValkeyKeys {
            pattern: "*".into(),
            n: 200,
            conn: None
        }
    );
    assert!(
        p(&["s3", "ls", "--conn", "x"]).is_err(),
        "--conn is Valkey's"
    );
    assert!(p(&["s3", "rm", "x"]).is_err());
    // `cloud valkey list` / `add` / `rm` stay the connection manager.
    assert!(is_verb("valkey", "keys") && is_verb("valkey", "get"));
    assert!(!is_verb("valkey", "list") && !is_verb("valkey", "add"));
    assert_eq!(vault_dir("/ap000001/plat"), "ap000001/plat/");
    assert_eq!(vault_dir(""), "");
    // An unknown verb lists its service's verbs.
    let u = usage("s3 rm", Usage("unknown verb `s3 rm`".into()));
    assert_eq!(u.code(), EXIT_USAGE);
    let err = u.notes.join("\n");
    assert!(err.contains("kludge cloud s3 ls") && err.contains("kludge cloud s3 get"));
    assert!(!err.contains("ddb"), "{err}");
}

#[test]
fn s3_ls_lists_buckets_keys_and_every_page_with_all() {
    let fx = Fixture::new();
    let r = fx.run(&["s3", "ls"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    assert_eq!(
        r.out.stdout,
        "assets  2023-05-06T07:08:09.000Z\nlogs    2024-01-02T03:04:05.000Z\n"
    );
    let r = fx.run(&["s3", "ls", "logs"]);
    let lines: Vec<Vec<&str>> = r
        .out
        .stdout
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines,
        [
            vec!["PRE", "2024/"],
            vec!["33", "2024-02-01T00:00:00.000Z", "config.json"],
            vec!["5", "2024-02-01T00:00:00.000Z", "readme.txt"],
        ],
        "{}",
        r.out.stdout
    );
    let r = fx.run(&["s3", "ls", "s3://logs/2024/", "--json"]);
    assert_eq!(
        r.out.value,
        json!([{"type": "prefix", "key": "2024/01/"}, {"type": "prefix", "key": "2024/02/"}])
    );

    // One entry per page: one page without --all, every one with it.
    let mut s3 = MockS3::sample();
    s3.page = 1;
    let fx = Fixture::with(Mocks {
        s3: Arc::new(s3),
        ..Mocks::sample()
    });
    let r = fx.run(&["s3", "ls", "logs"]);
    assert_eq!(r.out.stdout.lines().count(), 1);
    assert!(
        r.out.notes[0].contains("--all lists every page"),
        "{:?}",
        r.out.notes
    );
    let r = fx.run(&["s3", "ls", "logs", "--all", "--json"]);
    assert_eq!(r.out.value.as_array().unwrap().len(), 3);
    assert!(r.out.notes.is_empty(), "{:?}", r.out.notes);
}

#[test]
fn s3_get_writes_the_bytes_as_stored() {
    let bytes = vec![0u8, 159, 146, 150, 255, b'\n'];
    let fx = Fixture::new();
    fx.mocks
        .s3
        .objects
        .lock()
        .unwrap()
        .insert(("assets".into(), "bin.dat".into()), bytes.clone());
    let r = fx.run(&["s3", "get", "assets/bin.dat"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    assert_eq!(r.raw.as_deref(), Some(bytes.as_slice()), "bytes equal");
    assert!(r.out.stdout.is_empty());
    let r = fx.run(&["s3", "get", "assets/bin.dat", "-o", "out.bin"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    assert_eq!(std::fs::read(fx.dir.join("out.bin")).unwrap(), bytes);
    assert!(r.raw.is_none() && r.out.stdout.is_empty());
    assert!(r.out.notes[0].ends_with("out.bin"), "{:?}", r.out.notes);
    let r = fx.run(&["s3", "get", "assets/bin.dat", "--json"]);
    assert_eq!(r.out.value["body_base64"], "AJ+Slv8K");
    assert_eq!(r.out.value["size"], 6);
    let r = fx.run(&["s3", "get", "logs/readme.txt", "--json"]);
    assert_eq!(r.out.value["body"], "hello");
    let r = fx.run(&["s3", "get", "logs/missing.txt"]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(r.out.notes[0].contains("NoSuchKey"), "{:?}", r.out.notes);

    // A terminal gets no binary.
    let mut fx = fx;
    fx.tty = true;
    let r = fx.run(&["s3", "get", "assets/bin.dat"]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(r.raw.is_none());
    assert!(r.out.notes[0].contains("-o <file>"), "{:?}", r.out.notes);
    assert_eq!(
        fx.run(&["s3", "get", "logs/readme.txt"]).raw.unwrap(),
        b"hello"
    );
}

#[test]
fn ddb_ls_scan_and_get() {
    let fx = Fixture::new();
    let r = fx.run(&["ddb", "ls"]);
    assert_eq!(r.out.stdout, "orders\nusers\n", "{:?}", r.out.notes);
    let r = fx.run(&["ddb", "scan", "users", "-n", "2"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    let lines: Vec<&str> = r.out.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "two items: {}", r.out.stdout);
    let first: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
        first,
        json!({"pk": "user#1", "sk": "profile", "name": "Ada", "age": 36})
    );
    assert!(
        r.out.notes[0].contains("first 2 items"),
        "{:?}",
        r.out.notes
    );
    let r = fx.run(&["ddb", "scan", "users", "--raw", "--json"]);
    assert_eq!(r.out.value.as_array().unwrap().len(), 3);
    assert_eq!(r.out.value[0]["pk"], json!({"S": "user#1"}));
    assert!(r.out.notes.is_empty(), "all three: {:?}", r.out.notes);
    let r = fx.run(&["ddb", "scan", "orders"]);
    assert!(r.out.stdout.is_empty() && r.out.notes[0].contains("no items"));

    let r = fx.run(&["ddb", "get", "users", r#"{"pk":"user#2","sk":"profile"}"#]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    let v: Value = serde_json::from_str(&r.out.stdout).unwrap();
    assert_eq!(v["name"], "Bob");
    let r = fx.run(&[
        "ddb",
        "get",
        "users",
        r#"{"pk":{"S":"user#1"},"sk":{"S":"profile"}}"#,
        "--raw",
    ]);
    assert_eq!(r.out.value["age"], json!({"N": "36"}));
    let r = fx.run(&["ddb", "get", "users", r#"{"pk":"user#9","sk":"x"}"#]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(
        r.out.notes[0].contains("no item in users"),
        "{:?}",
        r.out.notes
    );
}

#[test]
fn valkey_keys_respects_n_and_get_reads_every_type() {
    let fx = Fixture::new();
    let r = fx.run(&["valkey", "keys", "--conn", "cache1", "-n", "3"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    assert_eq!(r.out.stdout, "big:hash\nbig:list\nbig:set\n");
    assert!(r.out.notes[0].contains("first 3 keys"), "{:?}", r.out.notes);
    let r = fx.run(&["valkey", "keys", "user:*", "--conn", "cache1", "--json"]);
    assert_eq!(r.out.value, json!(["user:1", "user:2"]));
    assert!(r.out.notes.is_empty());

    let get = |key: &str| fx.run(&["valkey", "get", key, "--conn", "cache1"]);
    let r = get("user:2");
    assert_eq!(r.out.stdout, "plain text value\n");
    assert!(
        r.out.notes[0].starts_with("string  ttl 3600s"),
        "{:?}",
        r.out.notes
    );
    let r = get("profile:1");
    assert_eq!(r.out.stdout, "name  Ada\nrole  admin\n");
    assert_eq!(get("tags").out.stdout.lines().count(), 2);
    assert_eq!(get("leaderboard").out.stdout, "42   ada\n7.5  bob\n");
    let r = get("events");
    assert!(
        r.out.stdout.contains("type=logout user=ada"),
        "{}",
        r.out.stdout
    );
    let r = fx.run(&["valkey", "get", "big:list", "--conn", "cache1", "--json"]);
    assert_eq!(r.out.value["value"].as_array().unwrap().len(), 200);
    assert_eq!(r.out.value["truncated"], true);
    assert!(
        r.out.notes.iter().any(|n| n.contains("the first 200")),
        "{:?}",
        r.out.notes
    );
    let r = get("no:such");
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(
        r.out.notes[0].contains("no key `no:such`"),
        "{:?}",
        r.out.notes
    );
}

/// `--conn` with a stored name, `aws:<name>`, `profile` and a URL each
/// reach their target; no `--conn` is `[http.providers] valkey`, else
/// `profile`; a URL's password is never printed.
#[test]
fn valkey_connection_choice() {
    let fx = Fixture::new();
    let reach = |args: &[&str]| -> (Reply, Vec<String>) {
        let from = fx.mocks.kv.targets.lock().unwrap().len();
        let r = fx.run(args);
        (r, fx.targets(from))
    };
    let all = |t: &[String], want: &str| {
        assert!(
            !t.is_empty() && t.iter().all(|x| x.starts_with(want)),
            "{want}: {t:?}"
        );
    };
    let (r, t) = reach(&["valkey", "keys", "user:*", "--conn", "cache1"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    all(&t, "redis://cache-1.local:6379 nocreds");
    let (r, t) = reach(&["valkey", "keys", "user:*", "--conn", "aws:orders"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    all(
        &t,
        "rediss://orders-abc.serverless.use1.cache.amazonaws.com:6379 (iam) creds",
    );
    let (_, t) = reach(&["valkey", "keys", "user:*", "--conn", "orders"]);
    all(&t, "rediss://orders-abc.serverless");
    let (_, t) = reach(&["valkey", "keys", "user:*", "--conn", "profile"]);
    all(&t, "redis://own.local:6379");
    let url = "redis://u:sekret@10.0.0.9:6390";
    // The mock records a target per SCAN, so `keys` shows where it went;
    // `get` (no SCAN) shows the masked URL in its type line.
    let (r, t) = reach(&["valkey", "keys", "user:*", "--conn", url]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    all(&t, "redis://10.0.0.9:6390");
    assert!(!all_text(&r).contains("sekret"), "{:?}", r.out.notes);
    let r = fx.run(&["valkey", "get", "user:1", "--conn", url]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    let text = all_text(&r);
    assert!(!text.contains("sekret"), "never the password: {text}");
    assert!(
        text.contains("10.0.0.9:6390"),
        "the masked URL names it: {text}"
    );
    let r = fx.run(&["valkey", "keys", "--conn", "redis://u:sekret@", "--json"]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(!all_text(&r).contains("sekret"), "{:?}", r.out.notes);
    let r = fx.run(&["valkey", "keys", "--conn", "nope"]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    assert!(
        r.out.notes[0].starts_with("cloud valkey keys: valkey nope: no Valkey connection `nope`")
    );

    // No --conn: `profile`, then `[http.providers] valkey` once set.
    let (_, t) = reach(&["valkey", "keys", "user:*"]);
    all(&t, "redis://own.local:6379");
    fx.config("[http.providers]\nvalkey = \"cache1\"\nprefix = \"adaptv2:dev:\"\n");
    let (_, t) = reach(&["valkey", "keys", "user:*"]);
    all(&t, "redis://cache-1.local:6379");
}

/// `vault ls` lists paths and nothing else: no value from the fake's
/// secrets on stdout or stderr in any mode, and no secret read sent.
#[test]
fn vault_ls_prints_paths_never_values() {
    let fx = Fixture::new();
    let r = fx.run(&["vault", "ls"]);
    assert_eq!(r.out.code(), EXIT_OK, "{:?}", r.out.notes);
    assert_eq!(r.out.stdout, "ap000001/\nap000002/\n");
    let r = fx.run(&["vault", "ls", "ap000001/plat"]);
    assert_eq!(
        r.out.stdout,
        "ap000001/plat/tenant01/\nap000001/plat/tenant02/\n"
    );
    let mut seen = String::new();
    for args in [
        &["vault", "ls"][..],
        &["vault", "ls", "ap000001/plat/tenant01/", "--json"],
        &["vault", "ls", "ap000001/plat/tenant01/userName"],
        &["vault", "ls", "ap000002/plat/svc", "--json"],
    ] {
        let r = fx.run(args);
        assert_eq!(r.out.code(), EXIT_OK, "{args:?}: {:?}", r.out.notes);
        seen.push_str(&all_text(&r));
        if args.contains(&"--json") {
            serde_json::from_str::<Value>(&r.out.stdout).unwrap();
        }
    }
    assert!(seen.contains("ap000001/plat/tenant01/userName"), "{seen}");
    assert!(seen.contains("ap000002/plat/svc/token"), "{seen}");
    for v in VAULT_VALUES {
        assert!(!seen.contains(v), "a Vault value printed: {v}\n{seen}");
    }
    let lines = fx.vault.lines();
    assert!(
        lines.iter().all(|l| !l.contains("/data/")),
        "LIST only, never a read: {lines:?}"
    );

    // A profile without VAULT_ADDRESS.
    let r = fx.run(&["vault", "ls", "--profile", "local"]);
    assert_eq!(r.out.code(), EXIT_FAILED);
    let r2 = fx.run(&["vault", "ls", "--profile", "nope"]);
    assert_eq!(r2.out.code(), EXIT_FAILED);
    assert!(
        r2.out.notes[0].contains("no profile `nope`"),
        "{:?}",
        r2.out.notes
    );
    assert!(
        r.out.notes[0].contains("no AWS credentials") || r.out.notes[0].contains("VAULT_ADDRESS"),
        "{:?}",
        r.out.notes
    );
}

/// No verb calls a write on the mocks, with `[cloud] allow_writes = true`
/// in the config the verbs read; the counter itself counts a write.
#[test]
fn no_verb_writes_even_with_allow_writes() {
    let fx = Fixture::new();
    for args in [
        &["s3", "ls"][..],
        &["s3", "ls", "logs", "--all"],
        &["s3", "get", "logs/config.json"],
        &["s3", "get", "logs/config.json", "-o", "c.json"],
        &["ddb", "ls"],
        &["ddb", "scan", "users"],
        &["ddb", "get", "users", r#"{"pk":"user#1","sk":"profile"}"#],
        &["valkey", "keys", "--conn", "cache1"],
        &["valkey", "get", "profile:1", "--conn", "cache1"],
        &["vault", "ls", "ap000001/plat"],
    ] {
        let r = fx.run(args);
        assert_eq!(r.out.code(), EXIT_OK, "{args:?}: {:?}", r.out.notes);
    }
    assert_eq!(fx.mocks.s3.writes(), 0);
    assert_eq!(fx.mocks.ddb.writes(), 0);
    let lines = fx.vault.lines();
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("GET ") || l.starts_with("POST /v1/auth/aws/login")),
        "{lines:?}"
    );
    // The counter counts.
    let a = Access {
        env: kludge_tab_cloud::mock::configured_env("dev"),
        creds: None,
    };
    fx.rt
        .block_on(fx.mocks.s3.put(&a, "logs", "x", vec![1]))
        .unwrap();
    assert_eq!(fx.mocks.s3.writes(), 1);
}
