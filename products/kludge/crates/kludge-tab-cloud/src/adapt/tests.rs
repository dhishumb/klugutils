//! The Adapt model: table discovery (plan test 2), the hash's key and
//! provider id, the requests' bodies, the health rules, the people and
//! the masking of a user record (plan tests 3 - 5's model half).

use serde_json::json;

use super::*;
use crate::mock;

fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| s.to_string()).collect()
}

/// Plan test 2: with two deployments' tables, the one covering every
/// role wins and is named; a missing suffix is that role's message; an
/// override wins.
#[test]
fn tables_are_discovered_by_suffix() {
    let full = |p: &str| -> Vec<String> {
        Role::ALL
            .iter()
            .map(|r| format!("{p}{}", r.suffix()))
            .collect()
    };
    // One deployment: every role, no note.
    let mut list = full("alpha");
    list.push("orders".into());
    let t = discover(&list, &AdaptConfig::default(), "dev");
    for r in Role::ALL {
        assert_eq!(t.of(r), &Ok(format!("alpha{}", r.suffix())), "{r:?}");
    }
    assert_eq!(t.note, None);

    // Two deployments, one partial: the complete one, consistently.
    let mut two = full("alpha");
    two.extend(names(&[
        "beta-adapt-provider-store",
        "beta-adapt-rbac-store",
    ]));
    let t = discover(&two, &AdaptConfig::default(), "");
    for r in Role::ALL {
        assert!(t.of(r).as_ref().unwrap().starts_with("alpha-"), "{t:?}");
    }
    let note = t.note.unwrap();
    assert!(
        note.contains("2 deployments")
            && note.contains("using alpha-adapt-*")
            && note.contains("beta"),
        "{note}"
    );

    // Two complete ones: the key's environment breaks the tie, else the
    // alphabetically first.
    let mut both = full("team-prod");
    both.extend(full("team-dev"));
    let t = discover(&both, &AdaptConfig::default(), "prod");
    assert!(
        t.of(Role::User).as_ref().unwrap().starts_with("team-prod-"),
        "{t:?}"
    );
    let t = discover(&both, &AdaptConfig::default(), "");
    assert!(
        t.of(Role::Runtime)
            .as_ref()
            .unwrap()
            .starts_with("team-dev-"),
        "{t:?}"
    );

    // A missing suffix: that role's message, the others found.
    let partial: Vec<String> = full("alpha")
        .into_iter()
        .filter(|n| !n.ends_with("-adapt-user-store"))
        .collect();
    let t = discover(&partial, &AdaptConfig::default(), "");
    assert_eq!(
        t.of(Role::User),
        &Err("no table ending -adapt-user-store".into())
    );
    assert!(t.of(Role::Provider).is_ok());

    // An override wins, whatever the list says.
    let env = CloudEnv::new(
        "p",
        vec![("ADAPT_PROVIDER_TABLE".into(), "my-providers".into())],
        vec![],
    );
    let cfg = AdaptConfig::from_env(&env);
    assert!(cfg.needs_list());
    let t = discover(&list, &cfg, "");
    assert_eq!(t.of(Role::Provider), &Ok("my-providers".into()));
    assert_eq!(t.of(Role::Rbac), &Ok("alpha-adapt-rbac-store".into()));
    // Every role overridden: no list needed.
    let all = CloudEnv::new(
        "p",
        Role::ALL
            .iter()
            .map(|r| (r.key().to_string(), format!("t-{}", r.label())))
            .collect(),
        vec![],
    );
    assert!(!AdaptConfig::from_env(&all).needs_list());
    // The table list failing: each role says so, and names its key.
    let t = Tables::failed("dynamodb 403 ListTables: AccessDenied", &cfg);
    assert_eq!(t.of(Role::Provider), &Ok("my-providers".into()));
    let e = t.of(Role::Rbac).clone().unwrap_err();
    assert!(
        e.contains("AccessDenied") && e.contains("ADAPT_RBAC_TABLE"),
        "{e}"
    );
}

#[test]
fn the_key_names_the_provider_and_its_environment() {
    assert_eq!(
        key_parts("adaptv2:rest:Alpha"),
        ("Alpha".into(), "rest".into())
    );
    assert_eq!(key_parts("a:b:c:Name"), ("Name".into(), "c".into()));
    assert_eq!(key_parts("solo:Name"), ("Name".into(), String::new()));
    let h = Hash {
        key: "k".into(),
        fields: vec![(
            "metadata".into(),
            json!({"provider_id": "p-1", "version": 3}).to_string(),
        )],
    };
    assert_eq!(h.provider_id().as_deref(), Some("p-1"));
    assert_eq!(h.metadata_version(), Some(3));
    let none = Hash {
        key: "k".into(),
        fields: vec![("metadata".into(), json!({"version": 1}).to_string())],
    };
    assert_eq!(none.provider_id(), None);
    assert_eq!(Hash::default().provider_id(), None);
}

#[test]
fn the_requests_name_the_right_keys() {
    let cfg = AdaptConfig::default();
    let b = crate::dynamo::query_body("t", &versions_query("p-1"), 100, None);
    assert_eq!(b["ExpressionAttributeNames"]["#k0"], "id");
    assert_eq!(b["ExpressionAttributeValues"][":k0"], json!({"S": "p-1"}));
    assert_eq!(b["ScanIndexForward"], false);
    assert!(b.get("IndexName").is_none());
    let b = crate::dynamo::query_body("t", &installs_query(&cfg, "p-1"), 50, None);
    assert_eq!(b["IndexName"], "provider-id-index");
    assert_eq!(b["ExpressionAttributeNames"]["#k0"], "provider_id");
    assert_eq!(b["ScanIndexForward"], false);
    let b = crate::dynamo::query_body("t", &runtime_query("p-1"), 10, None);
    assert_eq!(b["ExpressionAttributeNames"]["#k0"], "provider_id");
    assert!(b.get("IndexName").is_none());
    assert!(b["ProjectionExpression"].is_string(), "no mappings");
    assert_eq!(rbac_key("p-1"), json!({"entityId": {"S": "p-1"}}));
    assert_eq!(install_key("i-1"), json!({"install_id": {"S": "i-1"}}));
    assert_eq!(user_key("a000001"), json!({"userId": {"S": "a000001"}}));
}

#[test]
fn the_latest_sentinel_is_recognised() {
    assert_eq!(LATEST_VERSION, (1u64 << 53) - 1);
    assert!(is_latest(&json!({"version": 9_007_199_254_740_991_u64})));
    assert!(is_latest(&json!({"version": "9007199254740991"})));
    assert!(!is_latest(&json!({"version": 3})));
    assert_eq!(version_label(&json!({"version": 3})), "v3");
    assert_eq!(version_label(&json!({"version": LATEST_VERSION})), "LATEST");
}

/// Plan test 4's model half: the masked user record holds no `apiKey`
/// and no raw `jwt`; the claims are there; an expired key is seen.
#[test]
fn a_user_record_is_masked_and_its_claims_shown() {
    let now = 1_760_000_000_000_i64;
    let jwt = mock::adapt_jwt(7, now / 1000 - 60);
    let raw = json!({
        "userId": "a000007",
        "apiKey": "mock-secret-do-not-show-key7",
        "apiKeyExpiresAt": now - 1000,
        "session": {"expiresAt": now + 3_600_000, "jwt": jwt, "refreshToken": "rt-secret"},
    });
    let p = Person::from_record("a000007", &raw, now);
    let text = p.masked.to_string();
    assert!(!text.contains("mock-secret-do-not-show"), "{text}");
    assert!(!text.contains(&jwt), "{text}");
    assert!(!text.contains("rt-secret"), "{text}");
    assert_eq!(p.masked["apiKey"], MASKED);
    let c = &p.masked["session"]["jwt_claims"];
    assert_eq!(c["name"], "Given7 Family7");
    assert_eq!(c["email"], "given7.family@example.com");
    assert_eq!(c["employeeid"], "e0007");
    assert_eq!(c["expired"], true);
    assert_eq!(c["groups_count"], 3);
    assert!(c.get("companyname").is_none() && c.get("aud").is_none());
    assert_eq!(p.name, "Given7 Family7");
    assert_eq!(
        p.line(),
        "a000007  Given7 Family7  dept-7  given7.family@example.com"
    );
    assert_eq!(p.expired(now), ["api key"]);
    // A jwt that is no JWT: masked, not shown.
    let odd = mask_user(&json!({"session": {"jwt": "opaque-token"}}), now);
    assert_eq!(odd["session"]["jwt_claims"], MASKED);
    // Seconds and milliseconds.
    assert_eq!(epoch_ms(1_760_000_000), 1_760_000_000_000);
    assert_eq!(epoch_ms(now), now);
}

#[test]
fn people_are_gathered_with_their_tags() {
    let latest = json!({
        "createdBy": "a1", "updatedBy": "a2", "disabledBy": "",
        "installNotificationList": ["a3, a4", "a1"],
    });
    let i1 = Install::from_plain(
        &json!({"install_id": "i1", "installedBy": "a1", "status": "COMPLETED"}),
    );
    let i2 =
        Install::from_plain(&json!({"install_id": "i2", "installedBy": "a1", "status": "FAILED"}));
    let rbac =
        json!({"rbac": [{"role": "ADMIN", "users": ["a1"]}, {"role": "READ", "users": ["a5"]}]});
    let p = people(Some(&latest), &[&i1, &i2], Some(&rbac));
    let ids: Vec<&str> = p.iter().map(|(i, _)| i.as_str()).collect();
    assert_eq!(ids, ["a1", "a2", "a5", "a3", "a4"]);
    assert_eq!(p[0].1.label(), "created installed x2 ADMIN notify");
    assert_eq!(p[1].1.label(), "updated");
    assert_eq!(p[3].1.label(), "notify");
    assert_eq!(notify_ids(&latest), ["a3", "a4", "a1"]);
}

fn runtime(seg: &str, v: i64, install: &str) -> Runtime {
    Runtime::from_plain(&json!({
        "provider_id": "p1", "segment": seg, "install_id": install, "metadata": {"version": v}
    }))
    .unwrap()
}

fn install(id: &str, status: &str, v: i64, by: &str) -> Install {
    Install::from_plain(&json!({
        "install_id": id, "provider_id": "p1", "status": status, "installedBy": by,
        "metadata": {"version": v}
    }))
}

fn levels(f: &[Flag]) -> Vec<Level> {
    f.iter().map(|x| x.level).collect()
}

/// Each health rule flags its case (plan test 4's Health).
#[test]
fn each_health_rule_flags_its_case() {
    use Level::{Ok as O, Unknown as U, Warn as W};
    let now = 1_760_000_000_000_i64;
    let latest = |v: i64, disabled: bool| -> Loaded<Option<Value>> {
        Loaded::Ready(Some(json!({"latestVersion": v, "disabled": disabled})))
    };
    let rt = Loaded::Ready(vec![runtime("LIVE", 3, "i1")]);
    let inst = Loaded::Ready(vec![install("i1", "COMPLETED", 3, "a1")]);
    let cache = |v: i64| Hash {
        key: "k".into(),
        fields: vec![(
            "metadata".into(),
            json!({"provider_id": "p1", "version": v}).to_string(),
        )],
    };
    let rbac = |admins: &[&str]| -> Loaded<Option<Value>> {
        Loaded::Ready(Some(
            json!({"entityId": "p1", "rbac": [{"role": "ADMIN", "users": admins}]}),
        ))
    };
    let ok_user = |_: &str| -> Loaded<Option<Person>> {
        Loaded::Ready(Some(Person {
            api_key_expires: Some(now + 1),
            ..Person::default()
        }))
    };
    let page = |id: &str| -> Loaded<Option<Install>> {
        match id {
            "i1" => Loaded::Ready(Some(install("i1", "COMPLETED", 3, "a1"))),
            "i2" => Loaded::Ready(Some(install("i2", "IN_PROGRESS", 3, "a1"))),
            _ => Loaded::Ready(None),
        }
    };
    let c3 = cache(3);
    let healthy = health(&Facts {
        latest: &latest(3, false),
        runtime: &rt,
        install: &page,
        installs: &inst,
        cache: Some(&c3),
        rbac: &rbac(&["a1"]),
        user: &ok_user,
        now,
    });
    assert_eq!(levels(&healthy), [O, O, O, O, O, O, O], "{healthy:?}");
    assert_eq!(warnings(&healthy), 0);

    // 1. LATEST newer than LIVE; 3. the cache behind LIVE.
    let c2 = cache(2);
    let f = health(&Facts {
        latest: &latest(5, false),
        runtime: &rt,
        install: &page,
        installs: &inst,
        cache: Some(&c2),
        rbac: &rbac(&["a1"]),
        user: &ok_user,
        now,
    });
    assert_eq!(levels(&f), [W, O, W, O, O, O, O], "{f:?}");
    assert!(
        f[0].text.contains("LATEST v5 is newer than LIVE v3"),
        "{f:?}"
    );
    assert!(
        f[2].text
            .contains("LIVE v3 != the cache's metadata.version v2"),
        "{f:?}"
    );

    // 2. the LIVE install not COMPLETED; 4. no ADMIN; 5. disabled + LIVE;
    // 6. an install_id without a record (STAGING's).
    let rt2 = Loaded::Ready(vec![runtime("LIVE", 3, "i2"), runtime("STAGING", 4, "i9")]);
    let f = health(&Facts {
        latest: &latest(3, true),
        runtime: &rt2,
        install: &page,
        installs: &inst,
        cache: Some(&c3),
        rbac: &rbac(&[]),
        user: &ok_user,
        now,
    });
    assert_eq!(levels(&f), [O, W, O, W, W, W, O], "{f:?}");
    assert!(f[1].text.contains("i2 is IN_PROGRESS"), "{f:?}");
    assert!(f[3].text.contains("no ADMIN user"));
    assert!(f[4].text.contains("disabled but has a LIVE runtime"));
    assert!(
        f[5].text.contains("no install record for STAGING i9"),
        "{f:?}"
    );
    // No RBAC record at all.
    let f = health(&Facts {
        latest: &latest(3, false),
        runtime: &rt,
        install: &page,
        installs: &inst,
        cache: Some(&c3),
        rbac: &Loaded::Ready(None),
        user: &ok_user,
        now,
    });
    assert_eq!(f[3].level, W);
    assert!(f[3].text.contains("no RBAC record"));

    // 7. an installer whose API key has expired.
    let expired = |_: &str| -> Loaded<Option<Person>> {
        Loaded::Ready(Some(Person {
            api_key_expires: Some(now - 1),
            ..Person::default()
        }))
    };
    let f = health(&Facts {
        latest: &latest(3, false),
        runtime: &rt,
        install: &page,
        installs: &inst,
        cache: Some(&c3),
        rbac: &rbac(&["a1"]),
        user: &expired,
        now,
    });
    assert_eq!(f[6].level, W);
    assert!(f[6].text.contains("a1 (api key)"), "{f:?}");

    // A store that failed or is still in flight: unknown, saying which.
    let failed: Loaded<Vec<Runtime>> = Loaded::Failed("dynamodb 400 Query: boom".into());
    let pending = |_: &str| -> Loaded<Option<Person>> { Loaded::Pending };
    let f = health(&Facts {
        latest: &Loaded::Pending,
        runtime: &failed,
        install: &page,
        installs: &inst,
        cache: Some(&c3),
        rbac: &Loaded::Pending,
        user: &pending,
        now,
    });
    assert_eq!(levels(&f), [U, U, U, U, U, U, U], "{f:?}");
    assert!(
        f[1].text
            .contains("runtime failed: dynamodb 400 Query: boom"),
        "{f:?}"
    );
    assert!(f[6].text.contains("user store: loading"), "{f:?}");
}

#[test]
fn epoch_ms_renders_as_age_and_stamp() {
    let now = 1_760_000_000_000_i64;
    assert_eq!(ago(now - 2 * 3_600_000, now), "2h ago");
    assert_eq!(ago(now - 30_000, now), "30s ago");
    assert_eq!(ago(now + 5 * 60_000, now), "in 5m");
    assert_eq!(stamp(now), "2025-10-09 08:53:20Z");
    assert_eq!(when(None, now), "-");
}

#[test]
fn the_mapping_diff_is_unified() {
    let old = json!({"mappings": {"README": "# a\nv1\n", "schema": "{}"}});
    let new = json!({"mappings": {"README": "# a\nv2\n", "schema": "{}", "zz": "x"}});
    let (a, b) = (mappings_doc(&old), mappings_doc(&new));
    assert!(a.starts_with("== schema ==\n{}\n== README ==\n"), "{a}");
    let d = unified(&a, &b, "v1", "LATEST");
    assert!(d.contains("--- v1") && d.contains("+++ LATEST"), "{d}");
    assert!(
        d.contains("-v1") && d.contains("+v2") && d.contains("+== zz =="),
        "{d}"
    );
    assert!(unified(&a, &a, "v1", "LATEST").contains("the mappings are the same"));
}
