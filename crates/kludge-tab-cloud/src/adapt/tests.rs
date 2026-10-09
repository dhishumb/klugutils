//! The Adapt model (plan test 1) and its queries (plan test 2's request
//! half: what each query sends, run against the mocks).

use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::aws::Access;
use crate::jobs::{self, AdaptData, AdaptTag, AdaptWork, Job, Outcome};
use crate::mock::{self, ADAPT_INSTALLS, ADAPT_PROVIDERS, ADAPT_RUNTIME, adapt_env, adapt_mocks};

fn provider(id: &str, name: &str, latest: i64) -> Provider {
    Provider::from_plain(&json!({
        "id": id, "name": name, "version": LATEST_VERSION, "latestVersion": latest
    }))
    .unwrap()
}

fn runtime(seg: &str, v: i64) -> Runtime {
    Runtime::from_plain(&json!({
        "provider_id": "p1", "segment": seg, "metadata": {"version": v}
    }))
    .unwrap()
}

fn install(status: &str, v: i64) -> Install {
    Install::from_plain(&json!({"id": "i1", "provider_id": "p1", "status": status, "version": v}))
}

fn cache(meta_v: i64) -> Cache {
    Cache {
        key: "live:alpha".into(),
        fields: vec![
            ("readme".into(), "# a".into()),
            ("metadata".into(), json!({"version": meta_v}).to_string()),
        ],
    }
}

#[test]
fn the_latest_sentinel_is_recognised() {
    assert_eq!(LATEST_VERSION, (1u64 << 53) - 1);
    assert!(is_latest(&json!({"version": 9_007_199_254_740_991_u64})));
    assert!(is_latest(&json!({"version": "9007199254740991"})));
    assert!(!is_latest(&json!({"version": 3})));
    assert!(!is_latest(&json!({"id": "x"})));
    // The list query asks the version index for exactly that number.
    let cfg = AdaptConfig::from_env(&adapt_env("t")).unwrap();
    let body = crate::dynamo::query_body("providers", &latest_query(&cfg), 1000, None);
    assert_eq!(body["IndexName"], "provider-version-index");
    assert_eq!(body["KeyConditionExpression"], "#k0 = :k0");
    assert_eq!(body["ExpressionAttributeNames"]["#k0"], "version");
    assert_eq!(
        body["ExpressionAttributeValues"][":k0"],
        json!({"N": "9007199254740991"})
    );
    // Without the mappings (megabytes per provider).
    let p = body["ProjectionExpression"].as_str().unwrap();
    let names: Vec<&str> = p
        .split(", ")
        .map(|x| body["ExpressionAttributeNames"][x].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"name") && names.contains(&"changeGroup"),
        "{names:?}"
    );
    assert!(!names.contains(&"mappings"));
}

#[test]
fn the_config_names_what_is_missing_and_parses_extras() {
    let e = AdaptConfig::from_env(&CloudEnv::new("p", vec![], vec![])).unwrap_err();
    for (k, _) in REQUIRED_KEYS {
        assert!(e.iter().any(|l| l.starts_with(k)), "{k}: {e:?}");
    }
    let mut env = adapt_env("p").env_part().to_vec();
    env.push((
        KEY_EXTRA_TABLES.into(),
        "audit:provider-audit:provider_id, notes:provider-notes:pid:by-pid".into(),
    ));
    env.push(("ADAPT_INDEX_INSTALL".into(), "by-provider".into()));
    let c = AdaptConfig::from_env(&CloudEnv::new("p", env.clone(), vec![])).unwrap();
    assert_eq!(c.install_index, "by-provider");
    assert_eq!(c.version_index, "provider-version-index");
    assert_eq!(c.segment_index, "segment-index");
    assert_eq!(c.valkey, None);
    assert_eq!(
        c.extra,
        vec![
            ExtraTable {
                label: "audit".into(),
                table: "provider-audit".into(),
                key_attr: "provider_id".into(),
                index: None
            },
            ExtraTable {
                label: "notes".into(),
                table: "provider-notes".into(),
                key_attr: "pid".into(),
                index: Some("by-pid".into())
            },
        ]
    );
    env.push((KEY_EXTRA_TABLES.into(), "bad:entry".into()));
    let e = AdaptConfig::from_env(&CloudEnv::new("p", env, vec![])).unwrap_err();
    assert!(e[0].contains("bad:entry"), "{e:?}");
}

#[test]
fn the_list_joins_by_name_and_flags_one_sided_rows() {
    let providers = vec![
        provider("id-b", "beta", 2),
        provider("id-a", "Alpha", 1),
        provider("id-d", "dynamo-only", 4),
    ];
    let keys = vec![
        "live:alpha".to_string(),
        "live:beta".into(),
        "live:valkey-only".into(),
        "other:beta".into(),
    ];
    let rows = join(&providers, &keys, "live:");
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "beta", "dynamo-only", "valkey-only"]);
    // Case ignored when there is no exact match.
    assert_eq!(rows[0].cache_key.as_deref(), Some("live:alpha"));
    assert_eq!(rows[1].cache_key.as_deref(), Some("live:beta"));
    // Dynamo only: no key. Valkey only: no record (and no id).
    assert_eq!(rows[2].cache_key, None);
    assert!(rows[2].provider.is_some());
    assert!(rows[3].provider.is_none() && rows[3].id().is_none());
    assert_eq!(rows[3].cache_key.as_deref(), Some("live:valkey-only"));
    // The cache column: missing without a key, stale against LIVE.
    assert_eq!(cache_col(Some(false), None, Some(3)), CacheCol::Missing);
    assert_eq!(cache_col(None, None, Some(3)), CacheCol::Unknown);
    assert_eq!(
        cache_col(Some(true), Some(&Loaded::Ready(Some(2))), Some(3)),
        CacheCol::Stale
    );
    assert_eq!(
        cache_col(Some(true), Some(&Loaded::Ready(Some(3))), Some(3)),
        CacheCol::Ok
    );
    assert_eq!(
        cache_col(Some(true), Some(&Loaded::Ready(None)), Some(3)),
        CacheCol::NoMeta
    );
}

fn levels(f: &[Flag]) -> Vec<Level> {
    f.iter().map(|x| x.level).collect()
}

#[test]
fn each_health_rule_flags_its_case() {
    use Level::{Ok as O, Unknown as U, Warn as W};
    let p = provider("p1", "alpha", 3);
    let rt = Loaded::Ready(vec![runtime("LIVE", 3)]);
    let inst = Loaded::Ready(vec![install("COMPLETED", 3)]);
    let ca = Loaded::Ready(Some(cache(3)));
    let rb = Loaded::Ready(Some(json!({"entityId": "p1"})));
    let healthy = health(&Facts {
        provider: Some(&p),
        runtime: &rt,
        installs: &inst,
        cache: &ca,
        rbac: &rb,
    });
    assert_eq!(levels(&healthy), [O, O, O, O, O, O], "{healthy:?}");
    assert_eq!(warnings(&healthy), 0);

    // 1. $LATEST newer than LIVE; 2. LIVE != the last COMPLETED install.
    let newer = provider("p1", "alpha", 5);
    let inst2 = Loaded::Ready(vec![install("FAILED", 5), install("COMPLETED", 4)]);
    let f = health(&Facts {
        provider: Some(&newer),
        runtime: &rt,
        installs: &inst2,
        cache: &ca,
        rbac: &rb,
    });
    assert_eq!(f[0].level, W);
    assert!(
        f[0].text.contains("LATEST v5 is newer than LIVE v3"),
        "{:?}",
        f[0]
    );
    assert_eq!(f[1].level, W);
    assert!(
        f[1].text
            .contains("LIVE v3 != the last COMPLETED install v4"),
        "{:?}",
        f[1]
    );

    // 3. cache missing while LIVE exists; 5. RBAC missing; 6. disabled + LIVE.
    let mut off = p.clone();
    off.disabled = true;
    let none: Loaded<Option<Cache>> = Loaded::Ready(None);
    let no_rbac: Loaded<Option<Value>> = Loaded::Ready(None);
    let f = health(&Facts {
        provider: Some(&off),
        runtime: &rt,
        installs: &inst,
        cache: &none,
        rbac: &no_rbac,
    });
    assert_eq!(levels(&f), [O, O, W, U, W, W], "{f:?}");
    assert!(f[2].text.contains("cache missing while LIVE exists"));
    assert!(f[4].text.contains("RBAC record missing"));
    assert!(f[5].text.contains("disabled but has a LIVE runtime"));

    // 4. the cache's metadata.version behind LIVE.
    let stale = Loaded::Ready(Some(cache(2)));
    let f = health(&Facts {
        provider: Some(&p),
        runtime: &rt,
        installs: &inst,
        cache: &stale,
        rbac: &rb,
    });
    assert_eq!(f[3].level, W);
    assert!(f[3].text.contains("v2 != LIVE v3 (stale)"), "{:?}", f[3]);

    // A store that failed or is still loading: unknown, saying which.
    let failed: Loaded<Vec<Runtime>> = Loaded::Failed("dynamodb 400 Query: boom".into());
    let pending: Loaded<Option<Value>> = Loaded::Pending;
    let f = health(&Facts {
        provider: Some(&p),
        runtime: &failed,
        installs: &inst,
        cache: &ca,
        rbac: &pending,
    });
    assert_eq!(levels(&f), [U, U, U, U, U, U], "{f:?}");
    assert!(
        f[0].text
            .contains("runtime failed: dynamodb 400 Query: boom")
    );
    assert!(f[4].text.contains("loading"));
    // No LIVE row at all.
    let empty = Loaded::Ready(Vec::new());
    let f = health(&Facts {
        provider: Some(&p),
        runtime: &empty,
        installs: &inst,
        cache: &ca,
        rbac: &rb,
    });
    assert_eq!(f[0].level, W);
    assert!(f[0].text.contains("no LIVE runtime row"));
}

#[test]
fn epoch_ms_renders_as_age_and_stamp() {
    let now = 1_760_000_000_000_i64;
    assert_eq!(ago(now - 2 * 3_600_000, now), "2h ago");
    assert_eq!(ago(now - 30_000, now), "30s ago");
    assert_eq!(ago(now - 5 * 60_000, now), "5m ago");
    assert_eq!(ago(now - 3 * 86_400_000, now), "3d ago");
    assert_eq!(ago(now + 5 * 60_000, now), "in 5m");
    assert_eq!(age(now - 47 * 3_600_000, now), "47h");
    // 1760000000 s = 2025-10-09 08:53:20 UTC.
    assert_eq!(stamp(now), "2025-10-09 08:53:20Z");
    assert_eq!(stamp(0), "1970-01-01 00:00:00Z");
    assert_eq!(
        when(Some(now - 7_200_000), now),
        "2025-10-09 06:53:20Z (2h ago)"
    );
    assert_eq!(when(None, now), "-");
}

#[test]
fn the_mapping_diff_is_unified() {
    let old = json!({"mappings": {"README": "# a\nv1\n", "schema": "{}"}});
    let new = json!({"mappings": {"README": "# a\nv2\n", "schema": "{}", "zz": "x"}});
    let (a, b) = (mappings_doc(&old), mappings_doc(&new));
    assert!(a.starts_with("== schema ==\n{}\n== README ==\n"), "{a}");
    let d = unified(&a, &b, "v1", "$LATEST");
    assert!(d.contains("--- v1") && d.contains("+++ $LATEST"), "{d}");
    assert!(
        d.contains("-v1") && d.contains("+v2") && d.contains("+== zz =="),
        "{d}"
    );
    assert!(unified(&a, &a, "v1", "$LATEST").contains("the mappings are the same"));
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn run(m: &mock::Mocks, job: Job) -> Outcome {
    let a = Access {
        env: adapt_env("t"),
        creds: None,
    };
    rt().block_on(jobs::execute(
        job,
        &m.backends(),
        &a,
        Path::new("/"),
        &|_| {},
    ))
    .unwrap()
}

/// Plan test 2: every read is a `Query` with the right index and key
/// condition; the `$LATEST` list pages; the registry is read once per
/// segment over `segment-index`.
#[test]
fn every_read_is_a_query_on_the_right_index() {
    let mut m = adapt_mocks(7, 0);
    // Pages of 2: the 7 `$LATEST` records take 4 requests.
    Arc::get_mut(&mut m.ddb).unwrap().page = 2;
    let cfg = AdaptConfig::from_env(&adapt_env("t")).unwrap();
    let out = run(
        &m,
        Job::Adapt {
            tag: AdaptTag::Providers,
            work: AdaptWork::Query {
                table: ADAPT_PROVIDERS.into(),
                specs: vec![latest_query(&cfg)],
                pages: LIST_PAGES,
            },
        },
    );
    let Outcome::Adapt {
        result: Ok(AdaptData::Items(items)),
        ..
    } = out
    else {
        panic!("{out:?}")
    };
    assert_eq!(items[0].len(), 7, "every $LATEST record, over the pages");
    assert!(items[0].iter().all(is_latest));
    assert!(
        items[0].iter().all(|i| i.get("mappings").is_none()),
        "projected"
    );
    let bodies = m.ddb.bodies();
    assert_eq!(bodies.len(), 4, "{bodies:#?}");
    assert!(bodies[0].get("ExclusiveStartKey").is_none());
    assert!(
        bodies[1..]
            .iter()
            .all(|b| b.get("ExclusiveStartKey").is_some())
    );
    assert!(
        bodies
            .iter()
            .all(|b| b["IndexName"] == "provider-version-index")
    );

    // The registry: LIVE and STAGING, one query each on segment-index.
    let out = run(
        &m,
        Job::Adapt {
            tag: AdaptTag::Registry,
            work: AdaptWork::Query {
                table: ADAPT_RUNTIME.into(),
                specs: SEGMENTS.iter().map(|s| segment_query(&cfg, s)).collect(),
                pages: LIST_PAGES,
            },
        },
    );
    let Outcome::Adapt {
        result: Ok(AdaptData::Items(segs)),
        ..
    } = out
    else {
        panic!()
    };
    assert_eq!((segs[0].len(), segs[1].len()), (7, 1), "7 LIVE, 1 STAGING");
    let reg: Vec<_> = m.ddb.bodies().into_iter().skip(4).collect();
    let segs: Vec<&Value> = reg
        .iter()
        .map(|b| &b["ExpressionAttributeValues"][":k0"])
        .collect();
    assert!(
        reg.iter().all(|b| b["IndexName"] == "segment-index"),
        "{reg:#?}"
    );
    assert!(segs.contains(&&json!({"S": "LIVE"})) && segs.contains(&&json!({"S": "STAGING"})));

    // Per provider: versions by PK newest first, installs on the
    // install index newest first, the registry by PK.
    let (id, _) = mock::adapt_provider(1);
    let n = m.ddb.bodies().len();
    for (table, q) in [
        (ADAPT_PROVIDERS, versions_query(&id)),
        (ADAPT_INSTALLS, installs_query(&cfg, &id, 1)),
        (ADAPT_RUNTIME, runtime_query(&id)),
    ] {
        run(
            &m,
            Job::Adapt {
                tag: AdaptTag::Registry,
                work: AdaptWork::Query {
                    table: table.into(),
                    specs: vec![q],
                    pages: 1,
                },
            },
        );
    }
    let b: Vec<Value> = m.ddb.bodies().into_iter().skip(n).collect();
    assert_eq!(b[0]["ExpressionAttributeNames"]["#k0"], "id");
    assert_eq!(b[0]["ScanIndexForward"], false);
    assert!(b[0].get("IndexName").is_none());
    assert_eq!(b[1]["IndexName"], "provider-id-index");
    assert_eq!(b[1]["ExpressionAttributeNames"]["#k0"], "provider_id");
    assert_eq!(b[1]["ScanIndexForward"], false);
    assert_eq!(b[1]["Limit"], 1);
    assert_eq!(b[2]["ExpressionAttributeNames"]["#k0"], "provider_id");
    assert!(b[2].get("IndexName").is_none());
    // Never a Scan.
    let calls = m.ddb.calls.lock().unwrap().clone();
    assert!(calls.iter().all(|c| c.starts_with("Query ")), "{calls:?}");
}
