//! Cluster routing against the loopback fake cluster
//! ([`super::cluster_fake`]): redirects, per-node pipelines, the
//! cluster-wide SCAN, the standalone path unchanged, authentication on
//! every node. Every wait is on a reply; the topology's TTL is driven by
//! [`RealValkey::age_topologies`], never slept on.

use std::collections::BTreeSet;
use std::time::Duration;

use super::cluster::key_slot;
use super::cluster_fake::{self, Cluster, State, halves, moving, names_on};
use super::fake::{self, Keys, Val};
use super::*;
use crate::auth::{CredKind, Creds};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn access(url: &str) -> Access {
    Access {
        env: CloudEnv::new("dev", vec![("VALKEY_URL".into(), url.into())], vec![]),
        creds: None,
    }
}

/// Strings `v:<key>` with `ttl`.
fn strs(names: &[String], ttl: i64) -> Keys {
    names
        .iter()
        .map(|k| (k.clone(), (Val::Str(format!("v:{k}")), ttl)))
        .collect()
}

fn count(log: &[String], what: &str) -> usize {
    log.iter().filter(|l| l.starts_with(what)).count()
}

fn text(v: Option<Vec<u8>>) -> String {
    String::from_utf8(v.expect("a value")).unwrap()
}

/// Plan test 3 (and the steady-state measurement): the published map is
/// stale for one key (its slot moved to node 2 right after discovery).
/// The first `GET` goes to node 1, gets `MOVED`, is retried on node 2;
/// the map follows (and `CLUSTER SLOTS` is asked again), so a second
/// `GET` is exactly one command to node 2 and none to the seed or node
/// 1. The typed detail (the Cloud tab's open) does the same.
#[test]
fn a_moved_key_is_retried_on_its_owner_and_then_routed_there() {
    rt().block_on(async {
        let base = halves();
        let k = names_on(&base, 1, "moved:", 1).remove(0);
        let real = moving(&base, key_slot(k.as_bytes()), 2);
        let c = cluster_fake::serve(
            vec![Keys::new(), strs(std::slice::from_ref(&k), -1)],
            State {
                published: base.clone(),
                then: Some(real.clone()),
                actual: real.clone(),
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url(""));
        let kv = RealValkey::default();
        assert_eq!(text(kv.get(&a, &k).await.unwrap()), format!("v:{k}"));
        assert_eq!(c.log(1), [format!("GET {k}")], "asked once, answered MOVED");
        assert_eq!(c.log(2), [format!("GET {k}")]);
        assert_eq!(
            c.log(0),
            ["CLUSTER SLOTS", "CLUSTER SLOTS"],
            "found, refreshed"
        );

        // Steady state: one command to the owner, none anywhere else.
        let before = (c.log(0).len(), c.log(1).len(), c.log(2).len());
        assert_eq!(text(kv.get(&a, &k).await.unwrap()), format!("v:{k}"));
        let after = (c.log(0).len(), c.log(1).len(), c.log(2).len());
        assert_eq!(after, (before.0, before.1, before.2 + 1), "{:?}", c.log(2));
        eprintln!(
            "MEASURE second GET after a MOVED: seed +{}, old owner +{}, owner +{}",
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2
        );
        // The typed open goes straight to node 2 too.
        let t = inspect_typed(&kv, &a, &k).await.unwrap();
        assert_eq!(t.kind, "string");
        assert!(matches!(&t.shape, Shape::Text(s) if *s == format!("v:{k}")));
        assert_eq!((c.log(0).len(), c.log(1).len()), (before.0, before.1));

        // A fresh pool whose first read is the typed one: MOVED on `TYPE`,
        // the read moves to node 2, and the next open asks node 2 only.
        c.with(|s| {
            s.published = base.clone();
            s.then = Some(real.clone());
        });
        let kv = RealValkey::default();
        let t = inspect_typed(&kv, &a, &k).await.unwrap();
        assert!(matches!(&t.shape, Shape::Text(s) if *s == format!("v:{k}")));
        let n1 = c.log(1).len();
        let seed = c.log(0).len();
        let t = inspect_typed(&kv, &a, &k).await.unwrap();
        assert_eq!(t.kind, "string");
        assert_eq!((c.log(0).len(), c.log(1).len()), (seed, n1));
    });
}

/// Plan test 4: a key missing from its migrating slot's owner answers
/// `ASK`; the client sends `ASKING` and the command on one connection
/// (one batch on node 2) and keeps node 1 as the owner - the next read
/// asks node 1 first again, and no refresh is asked.
#[test]
fn ask_sends_asking_and_the_command_together_and_keeps_the_owner() {
    rt().block_on(async {
        let base = halves();
        let k = names_on(&base, 1, "ask:", 1).remove(0);
        let slot = key_slot(k.as_bytes());
        let c = cluster_fake::serve(
            vec![Keys::new(), strs(std::slice::from_ref(&k), -1)],
            State {
                published: base.clone(),
                actual: base.clone(),
                migrating: [(slot, 2)].into(),
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url(""));
        let kv = RealValkey::default();
        assert_eq!(text(kv.get(&a, &k).await.unwrap()), format!("v:{k}"));
        assert_eq!(c.log(1), [format!("GET {k}")]);
        assert_eq!(
            c.batches(2),
            [vec!["ASKING".to_string(), format!("GET {k}")]]
        );
        assert_eq!(text(kv.get(&a, &k).await.unwrap()), format!("v:{k}"));
        assert_eq!(count(&c.log(1), "GET"), 2, "the owner is unchanged");
        assert_eq!(c.batches(2).len(), 2);
        assert_eq!(c.batches(2)[1], ["ASKING".to_string(), format!("GET {k}")]);
        assert_eq!(c.log(0), ["CLUSTER SLOTS"], "an ASK refreshes nothing");
        // The typed open reads call by call, each after ASKING.
        let t = inspect_typed(&kv, &a, &k).await.unwrap();
        assert_eq!(t.kind, "string");
        assert!(matches!(&t.shape, Shape::Text(s) if *s == format!("v:{k}")));
        assert!(
            c.batches(2)
                .iter()
                .any(|b| *b == ["ASKING".to_string(), format!("TYPE {k}")])
        );
    });
}

/// Plan test 5: a two-node loop is caught as a loop; a ring through five
/// primaries stops after three redirects; both errors name the slot,
/// never the password.
#[test]
fn redirect_loops_and_endless_moves_stop_at_the_bound() {
    rt().block_on(async {
        let base = halves();
        let k = names_on(&base, 1, "loop:", 1).remove(0);
        let slot = key_slot(k.as_bytes());
        let ring = |n: usize| {
            State {
                published: base.clone(),
                actual: base.clone(),
                ring: true,
                ..State::default()
            }
            .with_nodes(n)
        };
        // Two primaries: 1 -> 2 -> 1 is a loop.
        let (keys, st) = ring(2);
        let c = cluster_fake::serve(keys, st).await;
        let a = access(&c.url("app:sekret@"));
        let kv = RealValkey::default();
        let e = kv.get(&a, &k).await.unwrap_err();
        assert!(
            e.contains("cluster redirect handling exhausted")
                && e.contains(&format!("slot {slot}"))
                && e.contains("loop"),
            "{e}"
        );
        assert!(!e.contains("sekret"), "{e}");
        assert_eq!((count(&c.log(1), "GET"), count(&c.log(2), "GET")), (1, 1));

        // Five primaries in a ring: 1 -> 2 -> 3 -> 4, then the bound.
        let (keys, st) = ring(5);
        let c = cluster_fake::serve(keys, st).await;
        let a = access(&c.url("app:sekret@"));
        let kv = RealValkey::default();
        let e = kv.get(&a, &k).await.unwrap_err();
        assert!(
            e.contains("cluster redirect handling exhausted")
                && e.contains(&format!("slot {slot}"))
                && e.contains("after 3 redirects"),
            "{e}"
        );
        assert!(!e.contains("sekret"), "{e}");
        let gets: Vec<usize> = (1..=5).map(|n| count(&c.log(n), "GET")).collect();
        assert_eq!(gets, [1, 1, 1, 1, 0]);
        // The typed open and a badge pipeline stop the same way.
        let e = inspect_typed(&kv, &a, &k).await.unwrap_err();
        assert!(e.contains("cluster redirect handling exhausted"), "{e}");
        let e = meta_batch(&kv, &a, std::slice::from_ref(&k))
            .await
            .unwrap_err();
        assert!(e.contains("cluster redirect handling exhausted"), "{e}");
        assert!(!e.contains("sekret"), "{e}");
    });
}

impl State {
    /// `n` empty primaries for this state.
    fn with_nodes(self, n: usize) -> (Vec<Keys>, State) {
        ((0..n).map(|_| Keys::new()).collect(), self)
    }
}

/// Plan test 6 (and the round-trip measurement): the badges of keys in
/// two slots' nodes are one pipeline per node, the replies back in the
/// caller's order; the detail opens its own connection on its node only.
#[test]
fn a_badge_pipeline_is_split_by_node_and_kept_in_order() {
    rt().block_on(async {
        let base = halves();
        let ones = names_on(&base, 1, "b:", 2);
        let twos = names_on(&base, 2, "b:", 2);
        let mut n1 = Keys::new();
        let mut n2 = Keys::new();
        n1.insert(ones[0].clone(), (Val::Str("a".into()), 10));
        n2.insert(
            twos[0].clone(),
            (Val::Hash(vec![("f".into(), "v".into())]), 20),
        );
        n1.insert(ones[1].clone(), (Val::Str("c".into()), 30));
        n2.insert(twos[1].clone(), (Val::Str("d".into()), 40));
        let c = cluster_fake::serve(
            vec![n1, n2],
            State {
                published: base.clone(),
                actual: base.clone(),
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url(""));
        let kv = RealValkey::default();
        let keys = vec![
            ones[0].clone(),
            twos[0].clone(),
            ones[1].clone(),
            twos[1].clone(),
        ];
        let m = meta_batch(&kv, &a, &keys).await.unwrap();
        assert_eq!(
            m,
            [
                (ones[0].clone(), "string".to_string(), 10),
                (twos[0].clone(), "hash".to_string(), 20),
                (ones[1].clone(), "string".to_string(), 30),
                (twos[1].clone(), "string".to_string(), 40),
            ]
        );
        let tt = |k: &String| [format!("TYPE {k}"), format!("TTL {k}")];
        assert_eq!(c.batches(1), [[tt(&ones[0]), tt(&ones[1])].concat()]);
        assert_eq!(c.batches(2), [[tt(&twos[0]), tt(&twos[1])].concat()]);
        assert_eq!(
            c.batches(0),
            [["CLUSTER SLOTS"]],
            "nothing else on the seed"
        );
        eprintln!(
            "MEASURE badge pipeline over 4 keys on 2 nodes: {} + {} round trips (one per node)",
            c.batches(1).len(),
            c.batches(2).len()
        );
        // The detail: node 1's own detail connection; node 2 keeps one.
        inspect_typed(&kv, &a, &ones[0]).await.unwrap();
        assert_eq!((c.accepts(0), c.accepts(1), c.accepts(2)), (1, 2, 1));
        assert_eq!(kv.connects(), 4);
        assert_eq!(kv.entries(), 1);
    });
}

/// Plan test 7: `SCAN` visits every primary, follows each one's cursor
/// to its end, keeps `MATCH`, never asks the seed, and ends only after
/// the last primary; the job's batch drops a key two primaries listed.
#[test]
fn a_cluster_scan_visits_every_primary_to_the_end() {
    rt().block_on(async {
        let base = halves();
        let mut one = names_on(&base, 1, "s:", 25);
        let mut two = names_on(&base, 2, "s:", 25);
        // A stale copy on both (a slot moving): listed by both nodes.
        one.push("dup".into());
        two.push("dup".into());
        let c = cluster_fake::serve(
            vec![strs(&one, -1), strs(&two, -1)],
            State {
                published: base.clone(),
                actual: base.clone(),
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url(""));
        let kv = RealValkey::default();
        let mut pages = Vec::new();
        let mut cursor = ScanCursor::START;
        loop {
            let p = kv.scan(&a, cursor, "*", 10).await.unwrap();
            assert!(
                !p.keys.is_empty() || !p.cursor.more(),
                "empty pages skipped"
            );
            cursor = p.cursor;
            pages.push(p);
            if !cursor.more() {
                break;
            }
        }
        let all: Vec<String> = pages.iter().flat_map(|p| p.keys.clone()).collect();
        let want: BTreeSet<String> = one.iter().chain(&two).cloned().collect();
        assert_eq!(all.iter().cloned().collect::<BTreeSet<_>>(), want);
        assert_eq!(all.len(), 52, "dup is on both primaries");
        for n in [1, 2] {
            let scans: Vec<String> = c
                .log(n)
                .into_iter()
                .filter(|l| l.starts_with("SCAN"))
                .collect();
            assert_eq!(
                scans,
                [
                    "SCAN 0 MATCH * COUNT 10",
                    "SCAN 10 MATCH * COUNT 10",
                    "SCAN 20 MATCH * COUNT 10"
                ],
                "node {n}"
            );
        }
        assert_eq!(count(&c.log(0), "SCAN"), 0);
        assert!(pages[..pages.len() - 1].iter().all(|p| p.cursor.more()));

        // MATCH stays server-side on every primary.
        let mut got = BTreeSet::new();
        let mut cursor = ScanCursor::START;
        loop {
            let p = kv.scan(&a, cursor, "s:1*", 10).await.unwrap();
            got.extend(p.keys);
            cursor = p.cursor;
            if !cursor.more() {
                break;
            }
        }
        let want: BTreeSet<String> = want.into_iter().filter(|k| k.starts_with("s:1")).collect();
        assert_eq!(got, want);
        assert!(c.log(1).iter().any(|l| l == "SCAN 0 MATCH s:1* COUNT 10"));
        assert!(c.log(2).iter().any(|l| l == "SCAN 0 MATCH s:1* COUNT 10"));

        // The view's job: one batch, sorted, `dup` once.
        let b = crate::Backends {
            kv: Arc::new(RealValkey::default()),
            ..crate::mock::Mocks::sample().backends()
        };
        let o = crate::jobs::execute(
            crate::jobs::Job::KvScan {
                cursor: ScanCursor::START,
                pattern: "*".into(),
                append: false,
            },
            &b,
            &a,
            std::path::Path::new("/"),
            &|_| {},
        )
        .await
        .unwrap();
        let crate::jobs::Outcome::KvScan { page, .. } = o else {
            panic!("a scan outcome")
        };
        assert_eq!(page.keys.len(), 51);
        assert!(!page.cursor.more());
    });
}

/// Plan test 8: the primaries change under a listing (a third primary,
/// seen when the TTL ran out): the listing starts again once, the view
/// shows no row twice; a second change during the restarted listing is
/// an error instead of another loop.
#[test]
fn a_topology_change_restarts_a_scan_once_and_twice_is_an_error() {
    use crate::views::View;
    rt().block_on(async {
        let base = halves();
        let three: cluster_fake::Layout = vec![(0, 5000, 1), (5001, 10000, 2), (10001, 16383, 3)];
        let one = names_on(&base, 1, "t:", 25);
        let two = names_on(&base, 2, "t:", 25);
        let more: Vec<String> = (0..5).map(|i| format!("third:{i}")).collect();
        let c = cluster_fake::serve(
            vec![strs(&one, -1), strs(&two, -1), strs(&more, -1)],
            State {
                published: base.clone(),
                actual: base.clone(),
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url(""));
        let kv = RealValkey::default();
        let mut v = crate::views::valkey::ValkeyView::default();
        v.pattern = "*".into();
        v.ns = "*".into();
        let first = kv.scan(&a, ScanCursor::START, "*", 10).await.unwrap();
        assert!(first.cursor.more() && !first.cursor.restarted());
        let mut cursor = first.cursor;
        v.merge(crate::jobs::Outcome::KvScan {
            pattern: "*".into(),
            page: first,
            append: false,
        });
        c.with(|s| s.published = three.clone());
        kv.age_topologies(Duration::from_secs(61));
        let mut restarted = false;
        loop {
            let p = kv.scan(&a, cursor, "*", 10).await.unwrap();
            restarted |= p.cursor.restarted();
            cursor = p.cursor;
            v.merge(crate::jobs::Outcome::KvScan {
                pattern: "*".into(),
                page: p,
                append: true,
            });
            if !cursor.more() {
                break;
            }
        }
        assert!(restarted, "the listing started again");
        let rows = v.base.mid.rows.len();
        let want = one.len() + two.len() + more.len();
        assert_eq!(rows, want, "every key once, the third primary's included");

        // Twice in one listing: an error, no loop.
        c.with(|s| s.published = base.clone());
        kv.age_topologies(Duration::from_secs(61));
        let p = kv.scan(&a, ScanCursor::START, "*", 10).await.unwrap();
        c.with(|s| s.published = three.clone());
        kv.age_topologies(Duration::from_secs(61));
        let p = kv.scan(&a, p.cursor, "*", 10).await.unwrap();
        assert!(p.cursor.restarted());
        c.with(|s| s.published = base.clone());
        kv.age_topologies(Duration::from_secs(61));
        let e = kv.scan(&a, p.cursor, "*", 10).await.unwrap_err();
        assert!(e.contains("changed twice during one SCAN"), "{e}");
    });
}

/// Plan test 9 (and the standalone measurement): a standalone server
/// answers `CLUSTER SLOTS` with `ERR ... cluster support disabled` once
/// per pool entry; everything else is as before - one connection per
/// slot, `SELECT` once on each, the same replies. Any other answer to
/// `CLUSTER SLOTS` but `NOPERM` / an unknown command (the "no topology"
/// tests below) is a visible error, and a cluster with a database
/// other than 0 is refused.
#[test]
fn standalone_is_unchanged_and_other_discovery_failures_show() {
    rt().block_on(async {
        let f = fake::serve_with(fake::sample(), Duration::ZERO).await;
        let a = access(&format!("redis://127.0.0.1:{}/2", f.port));
        let kv = RealValkey::default();
        let mut keys = Vec::new();
        let mut cursor = ScanCursor::START;
        loop {
            let p = kv.scan(&a, cursor, "*", 10).await.unwrap();
            keys.extend(p.keys);
            cursor = p.cursor;
            if !cursor.more() {
                break;
            }
        }
        assert_eq!(keys.len(), fake::sample().len());
        let m = meta_batch(&kv, &a, &keys[..3]).await.unwrap();
        assert_eq!(m.len(), 3);
        let t = inspect_typed(&kv, &a, "profile:1").await.unwrap();
        assert_eq!(t.kind, "hash");
        assert_eq!(text(kv.get(&a, "plain").await.unwrap()), "just text");
        let log = f.log();
        assert_eq!(
            &log[..3],
            ["CLUSTER SLOTS", "SELECT 2", "SCAN 0 MATCH * COUNT 10"]
        );
        assert_eq!(count(&log, "CLUSTER"), 1, "asked once per entry");
        assert_eq!(count(&log, "SELECT"), 2, "once per connection");
        assert_eq!((f.accepts(), kv.connects(), kv.entries()), (2, 2, 1));
        eprintln!(
            "MEASURE standalone: {} connections, {} CLUSTER SLOTS for {} commands",
            f.accepts(),
            count(&log, "CLUSTER"),
            log.len()
        );

        // A refusal that is neither "disabled" nor "not readable"
        // (NOPERM / unknown command - see below): a visible error.
        let c = cluster_fake::serve(
            vec![Keys::new()],
            State {
                slots_error: Some("LOADING Valkey is loading the dataset in memory".into()),
                ..State::default()
            },
        )
        .await;
        let e = RealValkey::default()
            .ping(&access(&c.url("")))
            .await
            .unwrap_err();
        assert!(
            e.contains("cluster discovery (CLUSTER SLOTS): LOADING"),
            "{e}"
        );

        // A cluster has database 0 only.
        let c = cluster_fake::serve(
            vec![Keys::new(), Keys::new()],
            State {
                published: halves(),
                actual: halves(),
                ..State::default()
            },
        )
        .await;
        let a = access(&format!("{}/3", c.url("")));
        let e = RealValkey::default().ping(&a).await.unwrap_err();
        assert!(e.contains("database 0 only") && e.contains("db 3"), "{e}");
        let a = access(&format!("{}/0", c.url("")));
        assert_eq!(RealValkey::default().ping(&a).await.unwrap(), "PONG");
    });
}

/// Plan test 10: a password / ACL user authenticates on every node it
/// reaches (each connection once), and an IAM target mints a token per
/// connection for the seed's cache name and user - never the redirected
/// host's. No error carries a secret.
#[test]
fn every_node_connection_authenticates() {
    rt().block_on(async {
        let base = halves();
        let one = names_on(&base, 1, "auth:", 2);
        let two = names_on(&base, 2, "auth:", 2);
        let state = || State {
            published: base.clone(),
            actual: base.clone(),
            ..State::default()
        };
        let c = cluster_fake::serve(vec![strs(&one, -1), strs(&two, -1)], state()).await;
        let a = access(&c.url("app:sekret@"));
        let kv = RealValkey::default();
        for k in one.iter().chain(&two) {
            assert_eq!(text(kv.get(&a, k).await.unwrap()), format!("v:{k}"));
        }
        inspect_typed(&kv, &a, &two[0]).await.unwrap();
        for n in 0..3 {
            let auths: Vec<String> = c
                .log(n)
                .into_iter()
                .filter(|l| l.starts_with("AUTH"))
                .collect();
            assert_eq!(auths.len(), c.accepts(n), "node {n}: {auths:?}");
            assert!(auths.iter().all(|l| l == "AUTH app sekret"), "{auths:?}");
        }
        assert_eq!(c.accepts(2), 2, "list + detail on node 2");

        // IAM: the token names the seed's cache and the user on every node.
        let c = cluster_fake::serve(vec![strs(&one, -1), strs(&two, -1)], state()).await;
        let a = Access {
            env: CloudEnv::new(
                "dev",
                vec![
                    ("VALKEY_HOST".into(), "127.0.0.1".into()),
                    ("VALKEY_PORT".into(), c.ports[0].to_string()),
                    ("VALKEY_USER".into(), "app".into()),
                    ("VALKEY_TLS".into(), "false".into()),
                    ("VALKEY_CACHE".into(), "mycache".into()),
                ],
                vec![],
            ),
            creds: Some(Creds {
                access_key_id: "AKIDEXAMPLE".into(),
                secret_access_key: "iam-secret-never-shown".into(),
                session_token: None,
                region: "us-east-1".into(),
                expires_at: None,
                kind: CredKind::Static,
                stored: false,
            }),
        };
        let kv = RealValkey::default();
        for k in one.iter().chain(&two) {
            assert_eq!(text(kv.get(&a, k).await.unwrap()), format!("v:{k}"));
        }
        for n in 0..3 {
            let auths: Vec<String> = c
                .log(n)
                .into_iter()
                .filter(|l| l.starts_with("AUTH"))
                .collect();
            assert_eq!(auths.len(), c.accepts(n));
            assert!(
                auths
                    .iter()
                    .all(|l| l.starts_with("AUTH app mycache/?Action=connect&User=app&")),
                "{auths:?}"
            );
            assert!(auths.iter().all(|l| !l.contains("iam-secret-never-shown")));
        }
        // A failure's error names no secret either.
        c.with(|s| s.ring = true);
        let e = kv.get(&a, &one[0]).await.unwrap_err();
        assert!(
            !e.contains("iam-secret") && !e.contains("AKIDEXAMPLE"),
            "{e}"
        );
    });
}

/// The pure half's `Cluster` helper names its seed (a guard against the
/// fixture drifting from the URL form the tests use).
#[test]
fn the_fixture_url_is_the_seed() {
    rt().block_on(async {
        let c: Cluster = cluster_fake::serve(vec![Keys::new()], State::default()).await;
        assert_eq!(
            c.url("u:p@"),
            format!("redis://u:p@127.0.0.1:{}", c.ports[0])
        );
        let t = parse_url(&c.url("")).unwrap();
        assert_eq!(t.node().addr(), format!("127.0.0.1:{}", c.ports[0]));
        let on = t.on(&cluster::Node {
            host: "::1".into(),
            port: 7000,
        });
        assert_eq!((on.host.as_str(), on.port, on.tls), ("::1", 7000, false));
        assert_eq!(on.node().addr(), "[::1]:7000");
    });
}

const NOPERM: &str = "NOPERM User app has no permissions to run the 'cluster|slots' command";
const UNKNOWN: &str = "ERR unknown command 'CLUSTER', with args beginning with: 'SLOTS'";
const UNKNOWN_SUB: &str = "ERR unknown subcommand 'SLOTS'. Try CLUSTER HELP.";

/// The 6.3.1 script against one server: a full SCAN, a badge batch, the
/// typed detail and a GET; what the server saw, its accepts, the
/// listing's note.
async fn standalone_script(f: &fake::Fake, db: u32) -> (Vec<String>, usize, Option<String>) {
    let a = access(&format!("redis://127.0.0.1:{}/{db}", f.port));
    let kv = RealValkey::default();
    let mut keys = Vec::new();
    let mut note = None;
    let mut cursor = ScanCursor::START;
    loop {
        let p = kv.scan(&a, cursor, "*", 10).await.unwrap();
        keys.extend(p.keys);
        note = note.or(p.note);
        cursor = p.cursor;
        if !cursor.more() {
            break;
        }
    }
    assert_eq!(keys.len(), fake::sample().len());
    assert_eq!(meta_batch(&kv, &a, &keys[..3]).await.unwrap().len(), 3);
    assert_eq!(
        inspect_typed(&kv, &a, "profile:1").await.unwrap().kind,
        "hash"
    );
    assert_eq!(text(kv.get(&a, "plain").await.unwrap()), "just text");
    assert_eq!(kv.connects(), f.accepts());
    (f.log(), f.accepts(), note)
}

/// A standalone server whose `CLUSTER SLOTS` is refused with `NOPERM` (a
/// restricted ACL user) or an unknown command (a proxy) behaves exactly
/// as one that says `cluster support disabled` - the 6.3.1 commands plus
/// the one refused `CLUSTER SLOTS`, the same connections - except that
/// its listing carries the "one node only" note.
#[test]
fn a_refused_cluster_slots_on_one_server_is_6_3_1() {
    rt().block_on(async {
        let plain = fake::serve_with(fake::sample(), Duration::ZERO).await;
        let (want, accepts, note) = standalone_script(&plain, 2).await;
        assert_eq!(note, None);
        assert_eq!(count(&want, "CLUSTER"), 1);
        for (err, why) in [
            (NOPERM, "NOPERM"),
            (UNKNOWN, "unknown command"),
            (UNKNOWN_SUB, "unknown command"),
        ] {
            let f = fake::serve_refusing(fake::sample(), err).await;
            let (log, n, note) = standalone_script(&f, 2).await;
            assert_eq!(log, want, "{err}");
            assert_eq!(n, accepts, "{err}");
            assert_eq!(
                note.as_deref(),
                Some(format!("cluster topology not readable ({why}): listing one node only").as_str())
            );
        }
        eprintln!(
            "MEASURE standalone with CLUSTER SLOTS refused: {} commands, {} connections - the same as `cluster support disabled`",
            want.len(),
            accepts
        );
    });
}

/// "No topology" mode on a real cluster (`CLUSTER SLOTS` refused, the
/// layout unknown to the client): every command starts at the seed, a
/// `MOVED` is followed and learned - the second `GET` of a key on another
/// shard goes straight to its owner, never `CLUSTER SLOTS` again -, the
/// typed open follows too, and `SCAN` lists the seed only with the note.
#[test]
fn a_cluster_without_a_readable_topology_follows_and_learns_moves() {
    rt().block_on(async {
        let base = halves();
        let one = names_on(&base, 1, "nt:", 2);
        let two = names_on(&base, 2, "nt:", 2);
        for (err, why) in [
            (NOPERM, "NOPERM"),
            (UNKNOWN, "unknown command"),
            (UNKNOWN_SUB, "unknown command"),
        ] {
            let c = cluster_fake::serve(
                vec![strs(&one, -1), strs(&two, -1)],
                State {
                    actual: base.clone(),
                    slots_error: Some(err.into()),
                    ..State::default()
                },
            )
            .await;
            let a = access(&c.url("app:sekret@"));
            let kv = RealValkey::default();
            let k = &two[0];
            assert_eq!(text(kv.get(&a, k).await.unwrap()), format!("v:{k}"));
            assert_eq!(c.log(0)[..1], ["AUTH app sekret"]);
            assert!(c.log(0).contains(&format!("GET {k}")), "asked at the seed");
            assert!(c.log(2).contains(&format!("GET {k}")), "followed");
            // Learned: the next GET goes to node 2 only.
            let before = (c.log(0).len(), c.log(1).len(), c.log(2).len());
            assert_eq!(text(kv.get(&a, k).await.unwrap()), format!("v:{k}"));
            let after = (c.log(0).len(), c.log(1).len(), c.log(2).len());
            assert_eq!(after, (before.0, before.1, before.2 + 1), "{err}");
            assert_eq!(count(&c.log(0), "CLUSTER"), 1, "never asked again");
            // The typed open of a key on node 1 follows the MOVED too.
            let t = inspect_typed(&kv, &a, &one[0]).await.unwrap();
            assert!(matches!(&t.shape, Shape::Text(s) if *s == format!("v:{}", one[0])));
            // A badge pipeline over both shards: every reply in order.
            let m = meta_batch(&kv, &a, &[one[1].clone(), two[1].clone()])
                .await
                .unwrap();
            assert!(
                m.iter().all(|(_, t, ttl)| t == "string" && *ttl == -1),
                "{m:?}"
            );
            // SCAN: the seed only, with the note.
            let p = kv.scan(&a, ScanCursor::START, "*", 10).await.unwrap();
            assert_eq!(
                p.note.as_deref(),
                Some(
                    format!("cluster topology not readable ({why}): listing one node only")
                        .as_str()
                )
            );
            assert!(!p.cursor.more());
            assert_eq!(count(&c.log(1), "SCAN") + count(&c.log(2), "SCAN"), 0);
            assert_eq!(count(&c.log(0), "SCAN"), 1);
        }
    });
}

/// In "no topology" mode the redirect bound and the loop check hold.
#[test]
fn no_topology_mode_keeps_the_redirect_bound() {
    rt().block_on(async {
        let base = halves();
        let k = names_on(&base, 1, "ntl:", 1).remove(0);
        let c = cluster_fake::serve(
            vec![Keys::new(), Keys::new()],
            State {
                actual: base.clone(),
                slots_error: Some(NOPERM.into()),
                ring: true,
                ..State::default()
            },
        )
        .await;
        let a = access(&c.url("app:sekret@"));
        let kv = RealValkey::default();
        let e = kv.get(&a, &k).await.unwrap_err();
        assert!(e.contains("cluster redirect handling exhausted"), "{e}");
        assert!(!e.contains("sekret"), "{e}");
    });
}
