use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use super::*;
use crate::auth::{CredKind, Creds};

const NS: &str = r#"xmlns="http://elasticache.amazonaws.com/doc/2015-02-02/""#;

/// A `DescribeServerlessCachesResponse` with `names`, and `NextToken`.
pub(crate) fn serverless_xml(names: &[&str], next: Option<&str>) -> String {
    let members: String = names
        .iter()
        .map(|n| {
            format!(
                "<member><ServerlessCacheName>{n}</ServerlessCacheName><Status>available</Status>\
                 <Engine>valkey</Engine><MajorEngineVersion>8</MajorEngineVersion>\
                 <Endpoint><Address>{n}-x1y2z3.serverless.use1.cache.amazonaws.com</Address><Port>6379</Port></Endpoint>\
                 <ReaderEndpoint><Address>{n}-x1y2z3.serverless.use1.cache.amazonaws.com</Address><Port>6380</Port></ReaderEndpoint>\
                 <UserGroupId>grp-{n}</UserGroupId><ARN>arn:aws:elasticache:us-east-1:111111111111:serverlesscache:{n}</ARN></member>"
            )
        })
        .collect();
    let next = next
        .map(|t| format!("<NextToken>{t}</NextToken>"))
        .unwrap_or_default();
    format!(
        "<?xml version=\"1.0\"?><DescribeServerlessCachesResponse {NS}><DescribeServerlessCachesResult>\
         <ServerlessCaches>{members}</ServerlessCaches>{next}</DescribeServerlessCachesResult>\
         <ResponseMetadata><RequestId>r1</RequestId></ResponseMetadata></DescribeServerlessCachesResponse>"
    )
}

/// A `DescribeReplicationGroupsResponse`: `(id, cluster mode)` each, and
/// `Marker`.
pub(crate) fn groups_xml(groups: &[(&str, bool)], marker: Option<&str>) -> String {
    let members: String = groups
        .iter()
        .map(|(id, cluster)| {
            let cfg = if *cluster {
                format!(
                    "<ConfigurationEndpoint><Address>clustercfg.{id}.abc123.use1.cache.amazonaws.com</Address><Port>6379</Port></ConfigurationEndpoint>"
                )
            } else {
                String::new()
            };
            format!(
                "<ReplicationGroup><ReplicationGroupId>{id}</ReplicationGroupId><Status>available</Status>\
                 <Engine>valkey</Engine><ClusterEnabled>{cluster}</ClusterEnabled>{cfg}\
                 <NodeGroups><NodeGroup><NodeGroupId>0001</NodeGroupId>\
                 <PrimaryEndpoint><Address>master.{id}.abc123.use1.cache.amazonaws.com</Address><Port>6380</Port></PrimaryEndpoint>\
                 <ReaderEndpoint><Address>replica.{id}.abc123.use1.cache.amazonaws.com</Address><Port>6380</Port></ReaderEndpoint>\
                 </NodeGroup></NodeGroups>\
                 <AuthTokenEnabled>false</AuthTokenEnabled><TransitEncryptionEnabled>true</TransitEncryptionEnabled>\
                 <UserGroupIds><member>grp-{id}</member></UserGroupIds></ReplicationGroup>"
            )
        })
        .collect();
    let marker = marker
        .map(|m| format!("<Marker>{m}</Marker>"))
        .unwrap_or_default();
    format!(
        "<DescribeReplicationGroupsResponse {NS}><DescribeReplicationGroupsResult>{marker}\
         <ReplicationGroups>{members}</ReplicationGroups></DescribeReplicationGroupsResult>\
         </DescribeReplicationGroupsResponse>"
    )
}

/// A `DescribeUsersResponse`: `(id, auth type, groups)` each, and `Marker`.
pub(crate) fn users_xml(users: &[(&str, &str, &[&str])], marker: Option<&str>) -> String {
    let members: String = users
        .iter()
        .map(|(id, kind, groups)| {
            let g: String = groups
                .iter()
                .map(|g| format!("<member>{g}</member>"))
                .collect();
            format!(
                "<member><UserId>{id}</UserId><UserName>{id}</UserName><Status>active</Status>\
                 <Engine>valkey</Engine><AccessString>on ~* +@all</AccessString>\
                 <UserGroupIds>{g}</UserGroupIds><Authentication><Type>{kind}</Type></Authentication>\
                 <ARN>arn:aws:elasticache:us-east-1:111111111111:user:{id}</ARN></member>"
            )
        })
        .collect();
    let marker = marker
        .map(|m| format!("<Marker>{m}</Marker>"))
        .unwrap_or_default();
    format!(
        "<DescribeUsersResponse {NS}><DescribeUsersResult><Users>{members}</Users>{marker}\
         </DescribeUsersResult></DescribeUsersResponse>"
    )
}

const DENIED: &str = r#"<ErrorResponse xmlns="http://elasticache.amazonaws.com/doc/2015-02-02/"><Error><Type>Sender</Type><Code>AccessDenied</Code><Message>User: arn:aws:sts::111111111111:assumed-role/reader/me is not authorized to perform: elasticache:DescribeServerlessCaches</Message></Error><RequestId>req-9</RequestId></ErrorResponse>"#;

fn access(extra: &[(&str, &str)]) -> Access {
    let mut env = vec![("AWS_REGION".to_string(), "eu-west-1".to_string())];
    env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Access {
        env: CloudEnv::new("dev", env, vec![]),
        creds: Some(Creds {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: Some("tok".into()),
            region: "eu-west-1".into(),
            expires_at: None,
            kind: CredKind::Static,
            stored: false,
        }),
    }
}

/// Plan test 1: the three describes' fixtures parse into the rows, with
/// `NextToken` / `Marker` for the next page and none on the last.
#[test]
fn describe_fixtures_parse_with_paging() {
    let p = parse_serverless(&serverless_xml(&["sess", "jobs"], Some("tok-2"))).unwrap();
    assert_eq!(p.next.as_deref(), Some("tok-2"));
    assert_eq!(p.items.len(), 2);
    let s = &p.items[0];
    assert_eq!(
        (s.name.as_str(), s.host.as_str(), s.port, s.serverless),
        (
            "sess",
            "sess-x1y2z3.serverless.use1.cache.amazonaws.com",
            6379,
            true
        )
    );
    assert_eq!(
        (s.engine.as_str(), s.status.as_str()),
        ("valkey", "available")
    );
    assert_eq!(s.user_groups, vec!["grp-sess"]);
    assert_eq!(
        parse_serverless(&serverless_xml(&[], None)).unwrap(),
        Page::default()
    );

    let p = parse_replication_groups(&groups_xml(
        &[("orders", true), ("legacy", false)],
        Some("m2"),
    ))
    .unwrap();
    assert_eq!(p.next.as_deref(), Some("m2"));
    let (a, b) = (&p.items[0], &p.items[1]);
    assert_eq!(
        (a.name.as_str(), a.host.as_str(), a.port, a.cluster_mode),
        (
            "orders",
            "clustercfg.orders.abc123.use1.cache.amazonaws.com",
            6379,
            true
        ),
        "cluster mode: the configuration endpoint"
    );
    assert_eq!(
        (b.host.as_str(), b.port, b.cluster_mode),
        ("master.legacy.abc123.use1.cache.amazonaws.com", 6380, false),
        "no configuration endpoint: the primary"
    );
    assert!(!a.serverless && a.transit_encryption && !a.auth_token);
    assert_eq!(a.user_groups, vec!["grp-orders"]);
    assert_eq!(
        parse_replication_groups(&groups_xml(&[], None))
            .unwrap()
            .next,
        None
    );

    let p = parse_users(&users_xml(
        &[
            ("app", "iam", &["grp-sess", "grp-orders"]),
            ("ops", "password", &[]),
        ],
        Some("u2"),
    ))
    .unwrap();
    assert_eq!(p.next.as_deref(), Some("u2"));
    assert_eq!(
        p.items[0].groups,
        vec!["grp-sess", "grp-orders"],
        "only its own members"
    );
    assert!(p.items[0].iam() && !p.items[1].iam());
    assert_eq!(p.items[1].auth, "password");
    assert!(parse_users("<nope").is_err());

    // The rows survive the cache's JSON.
    for c in parse_serverless(&serverless_xml(&["a"], None))
        .unwrap()
        .items
        .iter()
        .chain(
            &parse_replication_groups(&groups_xml(&[("b", true)], None))
                .unwrap()
                .items,
        )
    {
        assert_eq!(AwsCache::from_json(&c.to_json()).as_ref(), Some(c));
    }
    let u = &parse_users(&users_xml(&[("app", "iam", &["g"])], None))
        .unwrap()
        .items[0];
    assert_eq!(CacheUser::from_json(&u.to_json()).as_ref(), Some(u));
}

/// Plan test 1: each request is a SigV4-signed GET for `elasticache` in
/// the profile's region, with its `Action`, `Version`, page size and
/// marker in the (signed) query.
#[test]
fn requests_are_signed_for_elasticache_with_action_and_version() {
    let a = access(&[]);
    let r = request(&a, USERS, Some("m/1")).unwrap();
    assert_eq!(
        r.url(),
        "https://elasticache.eu-west-1.amazonaws.com/?Action=DescribeUsers&Marker=m%2F1&MaxRecords=100&Version=2015-02-02"
    );
    let r = request(&a, SERVERLESS, None).unwrap();
    assert_eq!(
        r.url(),
        "https://elasticache.eu-west-1.amazonaws.com/?Action=DescribeServerlessCaches&MaxResults=50&Version=2015-02-02"
    );
    let r = request(&a, GROUPS, Some("tok")).unwrap();
    assert!(
        r.url().contains(
            "Action=DescribeReplicationGroups&Marker=tok&MaxRecords=100&Version=2015-02-02"
        )
    );
    let h = r.signed_headers(
        a.creds().unwrap(),
        a.region_for("elasticache"),
        SystemTime::UNIX_EPOCH,
    );
    let get = |k: &str| h.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let auth = get("authorization").unwrap();
    assert!(
        auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/19700101/eu-west-1/elasticache/aws4_request"
        ),
        "{auth}"
    );
    assert!(
        auth.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token"),
        "{auth}"
    );
    assert_eq!(
        get("host").as_deref(),
        Some("elasticache.eu-west-1.amazonaws.com")
    );
    assert_eq!(get("x-amz-security-token").as_deref(), Some("tok"));
    // The secret is never in what is sent.
    assert!(h.iter().all(|(_, v)| !v.contains("wJalrXUtnFEMI")));
    // An endpoint override, and no region.
    let a = access(&[("ELASTICACHE_ENDPOINT", "http://127.0.0.1:4566")]);
    assert_eq!(
        request(&a, USERS, None).unwrap().url(),
        "http://127.0.0.1:4566/?Action=DescribeUsers&MaxRecords=100&Version=2015-02-02"
    );
    let none = Access {
        env: CloudEnv::default(),
        creds: None,
    };
    assert!(request(&none, USERS, None).is_err());
}

#[test]
fn error_lines_and_refusals() {
    let l = error_line(403, SERVERLESS, DENIED, None);
    assert!(
        l.starts_with(
            "elasticache 403 DescribeServerlessCaches: AccessDenied: User: arn:aws:sts::"
        ) && l.ends_with("(request id req-9)"),
        "{l}"
    );
    assert_eq!(denied_code(&l).as_deref(), Some("AccessDenied"));
    let throttled = error_line(
        400,
        USERS,
        "<ErrorResponse><Error><Code>Throttling</Code><Message>slow down</Message></Error></ErrorResponse>",
        Some("hdr"),
    );
    assert_eq!(
        throttled,
        "elasticache 400 DescribeUsers: Throttling: slow down (request id hdr)"
    );
    assert_eq!(denied_code(&throttled), None);
    assert_eq!(
        denied_code("elasticache 403 DescribeUsers: SignatureDoesNotMatch: x").as_deref(),
        Some("SignatureDoesNotMatch"),
        "any 403"
    );
    assert_eq!(
        denied_code("elasticache 400 DescribeUsers: UnauthorizedOperation: no").as_deref(),
        Some("UnauthorizedOperation")
    );
    assert_eq!(denied_code("elasticache: connect refused"), None);
}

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
    assert!(c.serverless() && c.cache().serverless);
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

/// Addendum: discovered rows, the profile's and `shared`'s, one per
/// endpoint (discovered > profile > shared), each tagged by origin.
#[test]
fn the_merged_list_has_all_three_sources() {
    let discovered = parse_serverless(&serverless_xml(&["sess"], None))
        .unwrap()
        .items;
    let own = parse_entries(
        "sess-x1y2z3.serverless.use1.cache.amazonaws.com, orders=clustercfg.orders.abc.use1.cache.amazonaws.com",
    );
    let shared = parse_entries(
        "clustercfg.orders.abc.use1.cache.amazonaws.com, sess=master.sess.def.use1.cache.amazonaws.com:6380",
    );
    let rows = merge(&discovered, &own, &shared);
    let got: Vec<(String, Origin, String)> = rows
        .iter()
        .map(|r| (r.id.clone(), r.origin, r.shown()))
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "aws:sess".into(),
                Origin::Discovered,
                "sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379  serverless  valkey  available".into()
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
        "the profile's sess endpoint is the discovered one; shared's orders is the profile's"
    );
}

/// Plan test 2 (the user): `VALKEY_USER`, else the pick, else the first
/// IAM user of the cache's groups, else none (the prompt).
#[test]
fn the_user_is_valkey_user_then_the_groups_first_iam_user() {
    let cache = AwsCache {
        user_groups: vec!["g2".into()],
        ..AwsCache::default()
    };
    let users = parse_users(&users_xml(
        &[
            ("pw-user", "password", &["g2"]),
            ("other", "iam", &["g1"]),
            ("app", "iam", &["g1", "g2"]),
            ("app2", "iam", &["g2"]),
        ],
        None,
    ))
    .unwrap()
    .items;
    assert_eq!(
        pick_user(Some("prof"), Some("p"), &cache, &users).as_deref(),
        Some("prof")
    );
    assert_eq!(
        pick_user(None, Some("p"), &cache, &users).as_deref(),
        Some("p")
    );
    assert_eq!(
        pick_user(None, None, &cache, &users).as_deref(),
        Some("app")
    );
    assert_eq!(
        pick_user(Some("  "), None, &cache, &users).as_deref(),
        Some("app")
    );
    assert_eq!(
        pick_user(None, None, &AwsCache::default(), &users),
        None,
        "no groups: ask"
    );
    assert_eq!(pick_user(None, None, &cache, &[]), None);
    assert_eq!(iam_users(&users), ["other", "app", "app2"]);
}

/// Plan test 2: the cache name and the serverless flag reach the IAM
/// token (`elasticache_token`) through the connection a row makes.
#[test]
fn the_cache_name_and_serverless_reach_the_token() {
    use crate::auth::sigv4::{self, AmzTime, Key};
    let rows = merge(
        &parse_serverless(&serverless_xml(&["sess"], None))
            .unwrap()
            .items,
        &parse_entries("orders=master.orders-x.abc.use1.cache.amazonaws.com"),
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

/// The fake ElastiCache Query API on loopback: `answer(action, marker)`
/// -> `(status, body)`; every request line logged.
struct Fake {
    endpoint: String,
    log: Arc<Mutex<Vec<String>>>,
}

fn fake(answer: impl Fn(&str, Option<&str>) -> (u16, String) + Send + 'static) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", l.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = Vec::new();
            let mut b = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&b[..n]),
                }
            }
            let head = String::from_utf8_lossy(&buf).into_owned();
            let line = head.lines().next().unwrap_or("").to_string();
            let target = line.split(' ').nth(1).unwrap_or("").to_string();
            let q = target.split_once('?').map(|x| x.1).unwrap_or("");
            let param = |k: &str| {
                q.split('&')
                    .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
                    .map(str::to_string)
            };
            let action = param("Action").unwrap_or_default();
            let marker = param("Marker").or_else(|| param("NextToken"));
            assert!(
                head.to_ascii_lowercase()
                    .contains("/elasticache/aws4_request"),
                "signed for elasticache: {head}"
            );
            seen.lock().unwrap().push(format!(
                "{action} {}",
                marker.clone().unwrap_or_else(|| "-".into())
            ));
            let (status, body) = answer(&action, marker.as_deref());
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\ncontent-type: text/xml\r\nx-amzn-requestid: fake-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Fake { endpoint, log }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Measurement: 50 caches (30 serverless, 20 replication groups) and 12
/// users come back in one page per describe - 3 round trips - and
/// `Marker` / `NextToken` pages are followed.
#[test]
fn real_client_pages_and_counts_round_trips() {
    let sls: Vec<String> = (0..30).map(|i| format!("s{i:02}")).collect();
    let rgs: Vec<String> = (0..20).map(|i| format!("g{i:02}")).collect();
    let f = fake(move |action, _| {
        let s: Vec<&str> = sls.iter().map(String::as_str).collect();
        let g: Vec<(&str, bool)> = rgs.iter().map(|g| (g.as_str(), true)).collect();
        let u: Vec<(&str, &str, &[&str])> = (0..12).map(|_| ("app", "iam", &[][..])).collect();
        match action {
            SERVERLESS => (200, serverless_xml(&s, None)),
            GROUPS => (200, groups_xml(&g, None)),
            _ => (200, users_xml(&u, None)),
        }
    });
    let a = access(&[("ELASTICACHE_ENDPOINT", &f.endpoint)]);
    let runtime = rt();
    // The first call builds the process-wide HTTP client; time the second.
    let _ = runtime.block_on(discover(&RealElastiCache, &a)).unwrap();
    let t = Instant::now();
    let d = runtime.block_on(discover(&RealElastiCache, &a)).unwrap();
    let took = t.elapsed();
    assert_eq!((d.caches.len(), d.users.len(), d.calls), (50, 12, 3));
    assert_eq!(f.log.lock().unwrap().len(), 6);
    eprintln!(
        "measure: discovery of 50 caches + 12 users: {} round trips, {took:?}",
        d.calls
    );

    // Paged: two pages each, the marker of the first sent with the second.
    let f = fake(|action, m| match (action, m) {
        (SERVERLESS, None) => (200, serverless_xml(&["a"], Some("n2"))),
        (SERVERLESS, Some(_)) => (200, serverless_xml(&["b"], None)),
        (GROUPS, None) => (200, groups_xml(&[("c", false)], Some("m2"))),
        (GROUPS, Some(_)) => (200, groups_xml(&[("d", true)], None)),
        (_, None) => (200, users_xml(&[("u1", "iam", &[])], Some("m9"))),
        (_, Some(_)) => (200, users_xml(&[("u2", "password", &[])], None)),
    });
    let a = access(&[("ELASTICACHE_ENDPOINT", &f.endpoint)]);
    let d = rt().block_on(discover(&RealElastiCache, &a)).unwrap();
    assert_eq!(
        d.caches.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c", "d"]
    );
    assert_eq!(d.users.len(), 2);
    assert_eq!(
        *f.log.lock().unwrap(),
        [
            "DescribeServerlessCaches -",
            "DescribeServerlessCaches n2",
            "DescribeReplicationGroups -",
            "DescribeReplicationGroups m2",
            "DescribeUsers -",
            "DescribeUsers m9"
        ]
    );

    // Refused describes are recorded, not errors; another error is one.
    let f = fake(|action, _| match action {
        USERS => (200, users_xml(&[("u1", "iam", &["g"])], None)),
        _ => (403, DENIED.to_string()),
    });
    let a = access(&[("ELASTICACHE_ENDPOINT", &f.endpoint)]);
    let d = rt().block_on(discover(&RealElastiCache, &a)).unwrap();
    assert_eq!(d.all_denied(), Some("AccessDenied"));
    assert_eq!(
        d.problems(),
        [
            "elasticache:DescribeServerlessCaches denied: AccessDenied",
            "elasticache:DescribeReplicationGroups denied: AccessDenied"
        ]
    );
    assert_eq!(
        d.summary(),
        "DescribeServerlessCaches: denied (AccessDenied), DescribeReplicationGroups: denied (AccessDenied), DescribeUsers: 1 (1 iam)"
    );
    let f = fake(|_, _| {
        (500, "<ErrorResponse><Error><Code>InternalFailure</Code><Message>x</Message></Error></ErrorResponse>".into())
    });
    let a = access(&[("ELASTICACHE_ENDPOINT", &f.endpoint)]);
    let e = rt().block_on(discover(&RealElastiCache, &a)).unwrap_err();
    assert_eq!(
        e,
        "elasticache 500 DescribeServerlessCaches: InternalFailure: x (request id fake-1)"
    );
}
