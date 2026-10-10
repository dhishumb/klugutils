//! The Valkey view's `[aws]` section: ElastiCache discovery (the mock),
//! the profile's `ELASTICACHE_CACHES`, the user rule, `R`, the cached
//! list offline, refusals, `n` / `e` / `d` on the profile key, the
//! one-time conversion of typed rows, and the measurement probes.

use std::time::SystemTime;

use super::*;
use crate::elasticache::{GROUPS, SERVERLESS, USERS};
use crate::hub::{AwsListed, AwsLists};
use crate::mock::{MemStore, MockElastiCache};
use kludge_storage::{EnvProfile, Section};

fn ec_mocks(ec: MockElastiCache) -> Mocks {
    Mocks {
        ec: Arc::new(ec),
        ..Mocks::sample()
    }
}

fn with(env: CloudEnv, extra: &[(&str, &str)]) -> CloudEnv {
    env.with_overrides(
        &[],
        extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

/// The left pane's rows (the whole text, not cut to the pane).
fn left(t: &CloudTab) -> Vec<String> {
    t.valkey.base().left.rows.clone()
}

fn left_has(t: &CloudTab, needle: &str) -> bool {
    left(t).iter().any(|r| r.contains(needle))
}

/// Put the left cursor on the row containing `needle`.
fn to_row(t: &mut CloudTab, needle: &str) {
    if t.focus() != Focus::Left {
        press(t, KeyCode::Char('['));
        if t.focus() != Focus::Left {
            press(t, KeyCode::Char('['));
        }
    }
    let i = left(t)
        .iter()
        .position(|r| r.contains(needle))
        .unwrap_or_else(|| panic!("no row {needle}: {:?}", left(t)));
    press(t, KeyCode::Char('g'));
    for _ in 0..i {
        press(t, KeyCode::Char('j'));
    }
}

fn target(t: &CloudTab) -> crate::valkey::Target {
    let (_, env) = t.valkey_target().expect("a connection");
    crate::valkey::target_from_env(&env.expect("it resolves")).unwrap()
}

/// Plan test 2: the `[aws]` list renders from the mock - serverless vs
/// cluster detected, engine and status - in one page per describe; the
/// cache name and the serverless flag reach the IAM token; the user is
/// `VALKEY_USER`, else the cache's group's first IAM user, else a prompt.
#[test]
fn the_aws_list_renders_from_discovery_and_connects_with_iam() {
    let mocks = ec_mocks(MockElastiCache::sample());
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("[aws]  3") && s.contains("[manual]  1"), "{s}");
    for want in [
        "    sess  sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379  serverless  valkey  available",
        "    orders  clustercfg.orders.abc123.use1.cache.amazonaws.com:6379  cluster  valkey  available",
        "    legacy  master.legacy.abc123.use1.cache.amazonaws.com:6379  cluster  valkey  available",
    ] {
        assert!(left_has(&t, want), "{want}: {:?}", left(&t));
    }
    assert_eq!(
        mocks.ec.calls(),
        [
            "DescribeServerlessCaches -",
            "DescribeReplicationGroups -",
            "DescribeUsers -"
        ],
        "one page each"
    );

    // sess: serverless, the first IAM user of its group (app; ops is a
    // password user).
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let tg = target(&t);
    assert_eq!(tg.iam, Some(("sess".to_string(), true)));
    assert_eq!(tg.user.as_deref(), Some("app"));
    assert!(tg.tls && tg.password.is_none());
    assert_eq!(
        mocks.kv.targets.lock().unwrap().last().unwrap(),
        "rediss://sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379 (iam) creds"
    );
    assert!(
        t.status_text().contains("valkey:aws:sess"),
        "{}",
        t.status_text()
    );
    assert!(left_has(&t, "  @ sess  "), "{:?}", left(&t));
    // orders: a cluster - not serverless; the token is for `orders`.
    to_row(&mut t, "  orders  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(target(&t).iam, Some(("orders".to_string(), false)));

    // legacy: its group has no IAM user - the prompt lists the IAM users.
    to_row(&mut t, "  legacy  ");
    press(&mut t, KeyCode::Enter);
    assert!(t.captures_input(), "the prompt is up");
    let s = screen(&mut t);
    assert!(
        s.contains("IAM user for legacy") && s.contains("[app] svc"),
        "{s}"
    );
    typ(&mut t, "t\n");
    settle(&mut t);
    let tg = target(&t);
    assert_eq!(
        (tg.iam, tg.user.as_deref()),
        (Some(("legacy".to_string(), false)), Some("svc"))
    );
    // The pick holds for the next Enter (no prompt).
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Enter);
    to_row(&mut t, "  legacy  ");
    press(&mut t, KeyCode::Enter);
    assert!(!t.captures_input(), "picked once");
    assert_eq!(target(&t).user.as_deref(), Some("svc"));

    // VALKEY_USER wins over both.
    let (mut t, _) = tab(
        &mocks,
        with(configured_env("dev"), &[("VALKEY_USER", "prof")]),
    );
    settle(&mut t);
    for row in ["  sess  ", "  legacy  "] {
        to_row(&mut t, row);
        press(&mut t, KeyCode::Enter);
        assert!(!t.captures_input());
        settle(&mut t);
        assert_eq!(target(&t).user.as_deref(), Some("prof"), "{row}");
    }
    // `e` / `d` on a discovered row: read-only.
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Char('e'));
    assert!(t.status_text().contains("read-only"), "{}", t.status_text());
    press(&mut t, KeyCode::Char('d'));
    assert!(!t.captures_input() && t.status_text().contains("read-only"));
}

/// Plan test 2: `R` discovers again; the list is in the store, so a
/// restart (another `AwsLists` over it) shows it without asking while it
/// is fresh, with its age once older than a minute; offline, the cached
/// list stays up with its age; past 24 h a discovery runs on open.
#[test]
fn r_refreshes_and_the_cached_list_serves_offline_with_its_age() {
    let kv = MemStore::handle();
    let mocks = Mocks {
        aws: Arc::new(AwsLists::with_store(kv.clone())),
        ..ec_mocks(MockElastiCache::sample())
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    assert_eq!(mocks.ec.calls().len(), 3);
    let key = t.aws_key().unwrap();
    // The store has it (written on a thread).
    let deadline = Instant::now() + Duration::from_secs(60);
    while kv
        .get(kludge_storage::CLOUD_VALKEY_AWS_TABLE, key.as_bytes())
        .unwrap()
        .is_none()
    {
        assert!(Instant::now() < deadline, "never persisted");
        std::thread::sleep(Duration::from_millis(2));
    }
    // `R` in the left pane asks again.
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert_eq!(mocks.ec.calls().len(), 6, "{:?}", mocks.ec.calls());

    // A restart, 3 h later, offline: the stored list, not asked for.
    let row = kv
        .get(kludge_storage::CLOUD_VALKEY_AWS_TABLE, key.as_bytes())
        .unwrap()
        .unwrap();
    let mut listed = AwsListed::from_json(&serde_json::from_slice(&row).unwrap()).unwrap();
    assert_eq!(listed.caches.len(), 3);
    assert_eq!(listed.users.len(), 3);
    listed.at = SystemTime::now() - Duration::from_secs(3 * 3600 + 60);
    kv.put(
        kludge_storage::CLOUD_VALKEY_AWS_TABLE,
        key.as_bytes(),
        listed.to_json().to_string().as_bytes(),
    )
    .unwrap();
    let offline = MockElastiCache::sample();
    offline.set_down(Some(
        "elasticache: error sending request: network unreachable",
    ));
    let mocks = Mocks {
        aws: Arc::new(AwsLists::with_store(kv.clone())),
        ..ec_mocks(offline)
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    assert!(mocks.ec.calls().is_empty(), "fresh: not asked");
    let _ = screen(&mut t);
    assert!(left_has(&t, "[aws]  3  (cached 3h)"), "{:?}", left(&t));
    assert!(left_has(&t, "  sess  "));
    // `R` offline: the error said, the cached list stays.
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert_eq!(mocks.ec.calls().len(), 1, "the first call failed");
    assert!(
        left_has(&t, "[aws]  3  discovery failed - R retries  (cached 3h)"),
        "{:?}",
        left(&t)
    );
    // The error: in the status row until another answer clears it.
    assert!(
        t.aws
            .failed
            .as_deref()
            .is_some_and(|e| e.contains("network unreachable")),
        "{:?}",
        t.aws.failed
    );
    // Still connects (IAM is signed locally; the user from the cached users).
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(target(&t).user.as_deref(), Some("app"));

    // Older than a day: asked on open; offline, the old list with its age.
    listed.at = SystemTime::now() - Duration::from_secs(25 * 3600);
    kv.put(
        kludge_storage::CLOUD_VALKEY_AWS_TABLE,
        key.as_bytes(),
        listed.to_json().to_string().as_bytes(),
    )
    .unwrap();
    let offline = MockElastiCache::sample();
    offline.set_down(Some(
        "elasticache: error sending request: network unreachable",
    ));
    let mocks = Mocks {
        aws: Arc::new(AwsLists::with_store(kv.clone())),
        ..ec_mocks(offline)
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    assert_eq!(mocks.ec.calls().len(), 1, "stale: asked");
    assert!(
        left_has(&t, "[aws]  3  discovery failed - R retries  (cached 25h)"),
        "{:?}",
        left(&t)
    );
}

/// Plan test 2 + addendum: every describe refused - the header says so
/// and the profile's `ELASTICACHE_CACHES` rows are the list (tagged,
/// connecting through the prompt: no user known); one refused - the rest
/// listed, the refusal in the header.
#[test]
fn a_denied_discovery_shows_the_message_and_the_profile_rows() {
    let denied = MockElastiCache {
        deny: vec![SERVERLESS, GROUPS, USERS],
        ..MockElastiCache::sample()
    };
    let mocks = ec_mocks(denied);
    let env = with(
        configured_env("dev"),
        &[(
            "ELASTICACHE_CACHES",
            "orders=clustercfg.orders.abc.use1.cache.amazonaws.com,\nsess-x1.serverless.use1.cache.amazonaws.com:6380",
        )],
    );
    let (mut t, _) = tab(&mocks, env);
    settle(&mut t);
    let _ = screen(&mut t);
    assert!(
        left_has(&t, "[aws] discovery denied: AccessDenied - n adds one"),
        "{:?}",
        left(&t)
    );
    for want in [
        "    orders  clustercfg.orders.abc.use1.cache.amazonaws.com:6379  cluster  (profile)",
        "    sess  sess-x1.serverless.use1.cache.amazonaws.com:6380  serverless  (profile)",
    ] {
        assert!(left_has(&t, want), "{want}: {:?}", left(&t));
    }
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Enter);
    let s = screen(&mut t);
    assert!(s.contains("IAM user for sess") && s.contains("user"), "{s}");
    assert!(
        t.status_text().contains("no IAM user known"),
        "{}",
        t.status_text()
    );
    typ(&mut t, "app\n");
    settle(&mut t);
    let tg = target(&t);
    assert_eq!(
        (tg.iam, tg.user.as_deref(), tg.port),
        (Some(("sess".to_string(), true)), Some("app"), 6380)
    );

    // Nothing at all and refused: the panes stay (the header says it).
    let mocks = ec_mocks(MockElastiCache {
        deny: vec![SERVERLESS, GROUPS],
        ..MockElastiCache::default()
    });
    let bare = CloudEnv::new(
        "dev",
        vec![
            ("AWS_REGION".into(), "us-east-1".into()),
            ("AWS_ACCESS_KEY_ID".into(), "AKIAMOCK".into()),
            (
                "AWS_SECRET_ACCESS_KEY".into(),
                "mock-secret-do-not-show".into(),
            ),
        ],
        vec![],
    );
    let (mut t, _) = tab(&mocks, bare);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(
        left_has(&t, "[aws] discovery denied: AccessDenied - n adds one")
            && !s.contains("No Valkey connection yet"),
        "{s}"
    );

    // Only DescribeUsers refused: the caches listed, the refusal said.
    let mocks = ec_mocks(MockElastiCache {
        deny: vec![USERS],
        ..MockElastiCache::sample()
    });
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    assert!(
        left_has(
            &t,
            "[aws]  3  elasticache:DescribeUsers denied: AccessDenied"
        ),
        "{:?}",
        left(&t)
    );
}

/// Addendum: discovered, the profile's and `shared`'s rows in one list,
/// one per endpoint (discovered > profile > shared), tagged.
#[test]
fn the_merged_list_has_discovered_profile_and_shared_rows() {
    let mocks = ec_mocks(MockElastiCache::sample());
    let mut shared = EnvProfile::new(kludge_storage::SHARED_PROFILE);
    shared.set(
        Section::Env,
        "ELASTICACHE_CACHES",
        "jobs=master.jobs.abc.use1.cache.amazonaws.com, clustercfg.orders.abc123.use1.cache.amazonaws.com",
    );
    let env = with(
        configured_env("dev"),
        &[(
            "ELASTICACHE_CACHES",
            "sess-x1y2z3.serverless.use1.cache.amazonaws.com, extra=clustercfg.extra.abc.use1.cache.amazonaws.com",
        )],
    )
    .with_shared(Some(&shared));
    let (mut t, _) = tab(&mocks, env);
    settle(&mut t);
    let rows: Vec<(String, Origin)> = t
        .aws
        .rows
        .iter()
        .map(|r| (r.id.clone(), r.origin))
        .collect();
    assert_eq!(
        rows,
        [
            ("aws:sess".to_string(), Origin::Discovered),
            ("aws:orders".to_string(), Origin::Discovered),
            ("aws:legacy".to_string(), Origin::Discovered),
            ("aws:extra".to_string(), Origin::Profile),
            ("aws:jobs".to_string(), Origin::Shared),
        ]
    );
    assert!(left_has(&t, "[aws]  5"), "{:?}", left(&t));
    assert!(left_has(
        &t,
        "    extra  clustercfg.extra.abc.use1.cache.amazonaws.com:6379  cluster  (profile)"
    ));
    assert!(left_has(
        &t,
        "    jobs  master.jobs.abc.use1.cache.amazonaws.com:6379  cluster  (shared)"
    ));
    let _ = screen(&mut t);
}

/// A tab over a real profile store (`n` / `e` / `d` write it, and `poll`
/// reloads it) and the connection store on the same kv.
fn store_tab(mocks: &Mocks, kv: &kludge_storage::KvHandle) -> CloudTab {
    let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
    let mut t = CloudTab::with_parts(
        Some(EnvStore::new(kv.clone())),
        rt(),
        &ctx,
        mocks.backends(),
        Box::new(MemClip(Arc::new(Mutex::new(String::new())))),
    );
    t.set_conn_store(crate::connections::ConnStore::new(kv.clone()));
    t.profile_changed("dev");
    t
}

fn save_profile(kv: &kludge_storage::KvHandle, name: &str, vars: &[(&str, &str)]) {
    let mut p = EnvProfile::new(name);
    for (k, v) in vars {
        p.set(Section::Env, k, v);
    }
    EnvStore::new(kv.clone()).save(&p).unwrap();
}

fn stored(kv: &kludge_storage::KvHandle, name: &str, key: &str) -> Option<String> {
    EnvStore::new(kv.clone())
        .load(name)
        .unwrap()
        .and_then(|p| p.get(Section::Env, key).map(|v| v.value.clone()))
}

const KEYS: &[(&str, &str)] = &[
    ("AWS_REGION", "us-east-1"),
    ("AWS_ACCESS_KEY_ID", "AKIAMOCK"),
    ("AWS_SECRET_ACCESS_KEY", "mock-secret-do-not-show"),
];

/// Third addendum: `n` in `[aws]` appends `name=host:port` to the active
/// profile's `ELASTICACHE_CACHES` (no Lance row), `e` edits the entry, `d`
/// removes it (`y`); the list follows the profile.
#[test]
fn n_e_d_in_aws_edit_the_profile_key() {
    let kv = MemStore::handle();
    save_profile(&kv, "dev", KEYS);
    let mocks = ec_mocks(MockElastiCache::default());
    let mut t = store_tab(&mocks, &kv);
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("No Valkey connection yet"), "{s}");
    // n: alias, section -> aws (`t`), host, port.
    press(&mut t, KeyCode::Char('n'));
    typ(&mut t, "orders");
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "t");
    let s = screen(&mut t);
    assert!(
        s.contains("section    [aws] manual")
            && s.contains("- IAM token -")
            && s.contains("aws: always on"),
        "{s}"
    );
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "clustercfg.orders.abc.use1.cache.amazonaws.com\n");
    settle(&mut t);
    assert_eq!(
        stored(&kv, "dev", "ELASTICACHE_CACHES").as_deref(),
        Some("orders=clustercfg.orders.abc.use1.cache.amazonaws.com")
    );
    assert!(
        crate::connections::ConnStore::new(kv.clone())
            .list()
            .unwrap()
            .is_empty(),
        "no connection row"
    );
    assert!(
        t.status_text().contains("added orders=clustercfg"),
        "{}",
        t.status_text()
    );
    let s = screen(&mut t);
    assert!(
        left_has(
            &t,
            "  orders  clustercfg.orders.abc.use1.cache.amazonaws.com:6379  cluster  (profile)"
        ),
        "{s}"
    );
    // A second one; a repeated endpoint is refused.
    to_row(&mut t, "[aws]");
    press(&mut t, KeyCode::Char('n'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "sess-x1.serverless.use1.cache.amazonaws.com\n");
    settle(&mut t);
    assert_eq!(
        stored(&kv, "dev", "ELASTICACHE_CACHES").as_deref(),
        Some(
            "orders=clustercfg.orders.abc.use1.cache.amazonaws.com,sess-x1.serverless.use1.cache.amazonaws.com"
        )
    );
    to_row(&mut t, "[aws]");
    press(&mut t, KeyCode::Char('n'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "CLUSTERCFG.orders.abc.use1.cache.amazonaws.com\n");
    settle(&mut t);
    assert!(
        t.status_text().contains("is listed already"),
        "{}",
        t.status_text()
    );
    // A bad host stays in the form.
    to_row(&mut t, "[aws]");
    press(&mut t, KeyCode::Char('n'));
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    typ(&mut t, "u@h\n");
    assert!(t.captures_input());
    assert!(screen(&mut t).contains("aws: a host"));
    press(&mut t, KeyCode::Esc);

    // e: the entry, the section fixed; the port changed.
    to_row(&mut t, "  orders  ");
    press(&mut t, KeyCode::Char('e'));
    let s = screen(&mut t);
    assert!(
        s.contains("alias      [orders")
            && s.contains("aws: this profile")
            && s.contains("host       [clustercfg.orders"),
        "{s}"
    );
    press(&mut t, KeyCode::Tab);
    press(&mut t, KeyCode::Tab);
    for _ in 0..4 {
        press(&mut t, KeyCode::Backspace);
    }
    typ(&mut t, "6380\n");
    settle(&mut t);
    assert_eq!(
        stored(&kv, "dev", "ELASTICACHE_CACHES").as_deref(),
        Some(
            "orders=clustercfg.orders.abc.use1.cache.amazonaws.com:6380,sess-x1.serverless.use1.cache.amazonaws.com"
        )
    );
    // d + y: removed; any other key keeps it.
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Char('d'));
    assert!(screen(&mut t).contains("remove sess from profile dev's ELASTICACHE_CACHES?"));
    press(&mut t, KeyCode::Char('n'));
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Char('d'));
    press(&mut t, KeyCode::Char('y'));
    settle(&mut t);
    assert_eq!(
        stored(&kv, "dev", "ELASTICACHE_CACHES").as_deref(),
        Some("orders=clustercfg.orders.abc.use1.cache.amazonaws.com:6380")
    );
    assert!(!left_has(&t, "  sess  "), "{:?}", left(&t));
    let _ = screen(&mut t);
}

/// Third addendum: the typed `[aws]` rows convert once - IAM ones into
/// `shared`'s `ELASTICACHE_CACHES` (+ `VALKEY_USER`), password ones into
/// `[manual]` - on the first connection read, and the status says so;
/// the rows then list from the profile.
#[test]
fn typed_aws_rows_convert_on_the_first_read() {
    use crate::connections::{ConnAuth, ConnStore, ValkeyConn};
    let kv = MemStore::handle();
    save_profile(&kv, "dev", KEYS);
    let conns = ConnStore::new(kv.clone());
    conns
        .save(&ValkeyConn {
            iam: true,
            user: Some("app".into()),
            ..ValkeyConn::new(
                "prod",
                ConnAuth::Aws,
                "master.prod.abc.use1.cache.amazonaws.com",
            )
        })
        .unwrap();
    conns
        .save(&ValkeyConn {
            password: Some("AUTH-TOK".into()),
            ..ValkeyConn::new("tok", ConnAuth::Aws, "cache-3.x")
        })
        .unwrap();
    let mocks = ec_mocks(MockElastiCache::default());
    let mut t = store_tab(&mocks, &kv);
    settle(&mut t);
    assert_eq!(
        t.status_text().split(" | ").last(),
        Some(
            "valkey: converted 1 aws connection(s) into ELASTICACHE_CACHES (shared), 1 into [manual]; VALKEY_USER app set in shared"
        )
    );
    assert_eq!(
        stored(&kv, "shared", "ELASTICACHE_CACHES").as_deref(),
        Some("master.prod.abc.use1.cache.amazonaws.com")
    );
    assert_eq!(stored(&kv, "shared", "VALKEY_USER").as_deref(), Some("app"));
    let left_rows = wait_until(&mut t, "the shared row", |_| true);
    let _ = left_rows;
    let deadline = Instant::now() + Duration::from_secs(60);
    while !left_has(
        &t,
        "  prod  master.prod.abc.use1.cache.amazonaws.com:6379  cluster  (shared)",
    ) {
        assert!(Instant::now() < deadline, "{:?}", left(&t));
        t.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(left_has(&t, "  tok  cache-3.x:6379 tls"), "{:?}", left(&t));
    let tok = conns.get("tok").unwrap().unwrap();
    assert_eq!(
        (tok.auth, tok.tls, tok.password.as_deref()),
        (ConnAuth::Manual, true, Some("AUTH-TOK"))
    );
    // Connects as shared's VALKEY_USER, signed for `prod`.
    to_row(&mut t, "  prod  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let tg = target(&t);
    assert_eq!(
        (tg.iam, tg.user.as_deref()),
        (Some(("prod".to_string(), false)), Some("app"))
    );
    assert!(!screen(&mut t).contains("AUTH-TOK"));
}

/// Measurement: opening the Valkey view with a cached list - from the
/// hub's memory (another session's) and from a real LanceDB store (a
/// restart) - until its rows are drawn.
#[test]
fn measure_open_with_a_cached_list() {
    let mocks = ec_mocks(MockElastiCache::sample());
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    let key = t.aws_key().unwrap();
    let listed = mocks.aws.peek(&key).expect("listed");

    // Memory: a second session over the same hub.
    let t0 = Instant::now();
    let (mut t2, _) = tab(&mocks, configured_env("dev"));
    while !left_has(&t2, "  legacy  ") {
        t2.poll();
        assert!(t0.elapsed() < Duration::from_secs(60));
    }
    let memory = t0.elapsed();
    assert_eq!(mocks.ec.calls().len(), 3, "not asked again");

    // LanceDB: a fresh hub over a store holding the list.
    let dir = std::env::temp_dir().join(format!("kludge-aws-measure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lance: kludge_storage::KvHandle =
        Arc::new(kludge_storage::LanceStore::open(dir.join("lance"), rt()).unwrap());
    let lists = AwsLists::with_store(lance.clone());
    lists.persist(&key, &listed).unwrap();
    let mocks = Mocks {
        aws: Arc::new(AwsLists::with_store(lance)),
        ..ec_mocks(MockElastiCache::sample())
    };
    let t0 = Instant::now();
    let (mut t3, _) = tab(&mocks, configured_env("dev"));
    while !left_has(&t3, "  legacy  ") {
        t3.poll();
        assert!(t0.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_micros(200));
    }
    let lance_open = t0.elapsed();
    assert!(mocks.ec.calls().is_empty(), "fresh: not asked");
    eprintln!(
        "measure: open the Valkey view with a cached [aws] list: memory {memory:?}, LanceDB {lance_open:?}"
    );
    let _ = screen(&mut t);
    let _ = std::fs::remove_dir_all(&dir);
}
