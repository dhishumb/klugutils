//! The Valkey view's `[aws]` section: the profile's and `shared`'s
//! `ELASTICACHE_CACHES` (no ElastiCache call), the user rule, `R`, the
//! empty section's hint, `n` / `e` / `d` on the profile key, the
//! one-time conversion of typed rows and the obsolete list's clearing.

use super::*;
use crate::mock::MemStore;
use kludge_storage::{EnvProfile, Section};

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

/// Every call any mock saw (Valkey, S3, DynamoDB, Lambda).
fn requests(m: &Mocks) -> Vec<String> {
    let mut all = m.kv.calls.lock().unwrap().clone();
    all.extend(m.s3.calls.lock().unwrap().iter().cloned());
    all.extend(m.ddb.calls.lock().unwrap().iter().cloned());
    all.extend(m.lambda.calls());
    all
}

/// The profile's two entries and `shared`'s one are the `[aws]` rows
/// (tagged, `[aws]  3`), with no request anywhere through polls and `R`;
/// `Enter` signs for the entry's cache as `VALKEY_USER` (`shared`'s when
/// the profile has none), and no user anywhere is said.
#[test]
fn the_aws_section_lists_the_profile_names_and_makes_no_requests() {
    let mocks = Mocks::sample();
    let mut shared = EnvProfile::new(kludge_storage::SHARED_PROFILE);
    shared.set(
        Section::Env,
        "ELASTICACHE_CACHES",
        "jobs=master.jobs.abc.use1.cache.amazonaws.com, clustercfg.orders.abc.use1.cache.amazonaws.com",
    );
    let env = configured_env("dev").with_overrides(
        &["VALKEY_URL"],
        vec![(
            "ELASTICACHE_CACHES".into(),
            "sess-x1y2z3.serverless.use1.cache.amazonaws.com, orders=clustercfg.orders.abc.use1.cache.amazonaws.com".into(),
        )],
    );
    let (mut t, _) = tab(&mocks, env.clone().with_shared(Some(&shared)));
    settle(&mut t);
    let rows: Vec<(String, Origin)> = t
        .aws_rows
        .iter()
        .map(|r| (r.id.clone(), r.origin))
        .collect();
    assert_eq!(
        rows,
        [
            ("aws:sess".to_string(), Origin::Profile),
            ("aws:orders".to_string(), Origin::Profile),
            ("aws:jobs".to_string(), Origin::Shared),
        ],
        "shared's orders is the profile's endpoint: once"
    );
    assert!(left_has(&t, "[aws]  3"), "{:?}", left(&t));
    for want in [
        "    sess  sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379  serverless  (profile)",
        "    orders  clustercfg.orders.abc.use1.cache.amazonaws.com:6379  cluster  (profile)",
        "    jobs  master.jobs.abc.use1.cache.amazonaws.com:6379  cluster  (shared)",
    ] {
        assert!(left_has(&t, want), "{want}: {:?}", left(&t));
    }
    settle(&mut t);
    assert_eq!(requests(&mocks), Vec::<String>::new(), "no request");
    // R re-reads the profile: the same rows, still no request.
    to_row(&mut t, "[aws]");
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert!(
        left_has(&t, "[aws]  3") && left_has(&t, "  jobs  "),
        "{:?}",
        left(&t)
    );
    assert_eq!(requests(&mocks), Vec::<String>::new(), "R asks nothing");
    let _ = screen(&mut t);

    // No VALKEY_USER anywhere: Enter says where to set it.
    to_row(&mut t, "  sess  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert!(
        t.status_text()
            .contains("aws cache sess: no IAM user - set VALKEY_USER in the profile"),
        "{}",
        t.status_text()
    );

    // shared's VALKEY_USER: sess is serverless, orders a cluster.
    shared.set(Section::Env, "VALKEY_USER", "app");
    let (mut t, _) = tab(&mocks, env.clone().with_shared(Some(&shared)));
    settle(&mut t);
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
    assert!(left_has(&t, "  @ sess  "), "{:?}", left(&t));
    to_row(&mut t, "  orders  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(target(&t).iam, Some(("orders".to_string(), false)));
    // The profile's own VALKEY_USER wins over shared's.
    let (mut t, _) = tab(
        &mocks,
        with(env, &[("VALKEY_USER", "prof")]).with_shared(Some(&shared)),
    );
    settle(&mut t);
    to_row(&mut t, "  jobs  ");
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(target(&t).user.as_deref(), Some("prof"));
}

/// No `ELASTICACHE_CACHES` anywhere: the `[aws]` header says where its
/// rows come from, in the entry format `CacheEntry::parse` takes.
#[test]
fn no_names_shows_the_hint() {
    let mocks = Mocks::sample();
    // The profile's own VALKEY_URL is a [manual] row: the sections show.
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    assert!(t.aws_rows.is_empty());
    assert!(
        left_has(&t, "[aws]  none"),
        "{:?}",
        left(&t)
    );
    assert!(left_has(&t, "[manual]  1"), "{:?}", left(&t));
    let parsed = crate::elasticache::CacheEntry::parse("name=host:6380").unwrap();
    assert_eq!(parsed.text(), "name=host:6380", "the hint's format parses");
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
/// profile's `ELASTICACHE_CACHES` (no store row), `e` edits the entry, `d`
/// removes it (`y`); the list follows the profile.
#[test]
fn n_e_d_in_aws_edit_the_profile_key() {
    let kv = MemStore::handle();
    save_profile(&kv, "dev", KEYS);
    let mocks = Mocks::sample();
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
    // A row of the removed discovery's list: gone after the first read.
    kv.put(
        kludge_storage::CLOUD_VALKEY_AWS_TABLE,
        b"list|dev|x|us-east-1",
        b"{}",
    )
    .unwrap();
    let mocks = Mocks::sample();
    let mut t = store_tab(&mocks, &kv);
    settle(&mut t);
    assert_eq!(kv.len(kludge_storage::CLOUD_VALKEY_AWS_TABLE).unwrap(), 0);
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
