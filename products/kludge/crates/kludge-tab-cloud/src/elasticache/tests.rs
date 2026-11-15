use super::*;

/// Addendum: `ELASTICACHE_CACHES` entries in every form.
#[test]
fn profile_entries_parse_in_every_form() {
    let e = |s: &str| CacheEntry::parse(s);
    assert_eq!(
        e("my-cache-x1y2z3.serverless.use1.cache.amazonaws.com"),
        Some(CacheEntry {
            name: None,
            host: "my-cache-x1y2z3.serverless.use1.cache.amazonaws.com".into(),
            port: 6379
        })
    );
    assert_eq!(
        e(" prod=master.prod-cache.abc.use1.cache.amazonaws.com:6380 "),
        Some(CacheEntry {
            name: Some("prod".into()),
            host: "master.prod-cache.abc.use1.cache.amazonaws.com".into(),
            port: 6380
        })
    );
    assert_eq!(
        e("rediss://clustercfg.orders.abc.use1.cache.amazonaws.com:6379/").map(|c| c.host),
        Some("clustercfg.orders.abc.use1.cache.amazonaws.com".into()),
        "a scheme and a trailing / are dropped"
    );
    assert_eq!(e("REDIS://h:7000").map(|c| c.port), Some(7000));
    for bad in [
        "", "h:0", "h:port", "a b=h", "=h", "x=", "user@h", "h/x", "n=h:1:2",
    ] {
        assert_eq!(e(bad), None, "{bad}");
    }
    let c = e("sess-x1.serverless.use1.cache.amazonaws.com").unwrap();
    assert!(c.serverless());
    assert_eq!(c.cache_name(), "sess");
    assert_eq!(c.text(), "sess-x1.serverless.use1.cache.amazonaws.com");
    assert_eq!(e("n=h:6380").unwrap().text(), "n=h:6380");
    let list = parse_entries("a=h1, h2:7000\n\n h1 ,bad host, rediss://H2:7000");
    assert_eq!(
        list.iter().map(CacheEntry::text).collect::<Vec<_>>(),
        ["a=h1", "h2:7000"],
        "split like S3_BUCKETS, blanks / bad skipped, an endpoint once"
    );
    assert_eq!(entries_value(&list), "a=h1,h2:7000");
    assert_eq!(parse_entries(&entries_value(&list)), list);
}

/// Addendum: the cache name derived from both endpoint shapes.
#[test]
fn cache_names_derive_from_both_endpoint_shapes() {
    for (host, want) in [
        (
            "my-cache-x1y2z3.serverless.use1.cache.amazonaws.com",
            "my-cache",
        ),
        ("sess-abc123.serverless.euw1.cache.amazonaws.com", "sess"),
        ("plain.serverless.use1.cache.amazonaws.com", "plain"),
        (
            "clustercfg.orders.abc123.use1.cache.amazonaws.com",
            "orders",
        ),
        (
            "master.prod-cache.abc123.use1.cache.amazonaws.com",
            "prod-cache",
        ),
        (
            "replica.prod-cache.abc123.use1.cache.amazonaws.com",
            "prod-cache",
        ),
        ("MASTER.Prod.x.cache.amazonaws.com", "prod"),
        ("my-node.abc123.0001.use1.cache.amazonaws.com", "my-node"),
        ("10.0.0.5", "10"),
    ] {
        assert_eq!(derive_name(host), want, "{host}");
    }
}

/// The profile's rows and `shared`'s, one per endpoint (the profile's
/// wins), each tagged by origin; a name clash gets `@<host>`.
#[test]
fn the_merged_list_has_the_profile_and_shared() {
    let own = parse_entries(
        "sess-x1y2z3.serverless.use1.cache.amazonaws.com, orders=clustercfg.orders.abc.use1.cache.amazonaws.com",
    );
    let shared = parse_entries(
        "clustercfg.orders.abc.use1.cache.amazonaws.com, sess=master.sess.def.use1.cache.amazonaws.com:6380",
    );
    let rows = merge(&own, &shared);
    let got: Vec<(String, Origin, String)> = rows
        .iter()
        .map(|r| (r.id.clone(), r.origin, r.shown()))
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "aws:sess".into(),
                Origin::Profile,
                "sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379  serverless  (profile)"
                    .into()
            ),
            (
                "aws:orders".into(),
                Origin::Profile,
                "clustercfg.orders.abc.use1.cache.amazonaws.com:6379  cluster  (profile)".into()
            ),
            (
                "aws:sess@master.sess.def.use1.cache.amazonaws.com".into(),
                Origin::Shared,
                "master.sess.def.use1.cache.amazonaws.com:6380  cluster  (shared)".into()
            ),
        ],
        "shared's orders is the profile's endpoint: listed once"
    );
}

/// Plan test 2: the cache name and the serverless flag reach the IAM
/// token (`elasticache_token`) through the connection a row makes.
#[test]
fn the_cache_name_and_serverless_reach_the_token() {
    use crate::auth::sigv4::{self, AmzTime, Key};
    let rows = merge(
        &parse_entries(
            "sess-x1y2z3.serverless.use1.cache.amazonaws.com, orders=master.orders-x.abc.use1.cache.amazonaws.com",
        ),
        &[],
    );
    let key = Key {
        access_key_id: "AKIDEXAMPLE",
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        session_token: None,
    };
    let at = AmzTime::parse("20150830T123600Z").unwrap();
    let base = CloudEnv::new(
        "dev",
        vec![("AWS_REGION".into(), "us-east-1".into())],
        vec![],
    );
    for (row, cache, serverless) in [(&rows[0], "sess", true), (&rows[1], "orders", false)] {
        let e = to_conn(row, "app").apply(&base).unwrap();
        assert!(crate::valkey::needs_creds(&e));
        let t = crate::valkey::target_from_env(&e).unwrap();
        assert_eq!(t.iam, Some((cache.to_string(), serverless)));
        assert!(t.tls && t.user.as_deref() == Some("app") && t.password.is_none());
        let tok = sigv4::elasticache_token(key, "us-east-1", cache, "app", serverless, &at);
        assert!(
            tok.starts_with(&format!("{cache}/?Action=connect&")),
            "{tok}"
        );
        assert_eq!(
            tok.contains("ResourceType=ServerlessCache"),
            serverless,
            "{tok}"
        );
    }
}
