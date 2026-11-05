//! What a Valkey connect lists: one bounded sample page (`SCAN 0 MATCH *
//! COUNT 1000`) draws the namespace tree, then the first group's keys
//! (`SCAN MATCH <group>*`, paged) - never every key. No group (no `:`,
//! an empty keyspace): nothing listed, the hint, no full scan. `*  all
//! keys` works as before once picked; a reconnect keeps the group.
//! Over the RESP fakes, which page by 10 whatever `COUNT` says, so a full
//! walk of these keyspaces takes more than one `SCAN`.

use super::*;
use crate::connections::{ConnAuth, ConnStore, ValkeyConn};
use crate::valkey::RealValkey;
use crate::valkey::cluster::key_slot;
use crate::valkey::cluster_fake::{self, State, halves, owner};
use crate::valkey::fake::{self, Keys, Val};
use crate::views::valkey::PICK_GROUP;

fn strs(names: &[String]) -> Keys {
    names
        .iter()
        .map(|k| (k.clone(), (Val::Str(format!("v:{k}")), -1)))
        .collect()
}

fn names(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i:02}")).collect()
}

/// The `SCAN`s a log holds with `MATCH <pattern>`.
fn scans(log: &[String], pattern: &str) -> usize {
    let want = format!(" MATCH {pattern} COUNT ");
    log.iter()
        .filter(|l| l.starts_with("SCAN ") && l.contains(&want))
        .count()
}

fn over(port: u16) -> CloudTab {
    let mocks = Mocks::sample();
    let b = Backends {
        kv: Arc::new(RealValkey::default()),
        ..mocks.backends()
    };
    let env = CloudEnv::new(
        "dev",
        vec![("VALKEY_URL".into(), format!("redis://127.0.0.1:{port}"))],
        vec![],
    );
    tab_over(b, env)
}

/// What the left cursor is on: a namespace's prefix (or a connection's
/// name - none here looks like a prefix).
fn left_ns(t: &CloudTab) -> Option<String> {
    t.valkey.copy_row(Focus::Left)
}

/// Groups `a:` and `b:` and a few keys of no group (13 keys: two fake
/// pages). The connect reads one page, selects `a:` and lists exactly its
/// keys; `*  all keys` then lists all 13, as before.
#[test]
fn a_connect_lists_the_first_group_after_one_sample_page() {
    let mut keys = strs(&names("a:", 5));
    keys.extend(strs(&names("b:", 5)));
    keys.extend(strs(&["plain".into(), "solo".into(), "zed".into()]));
    let f = rt().block_on(fake::serve_with(keys, Duration::ZERO));
    let mut t = over(f.port);
    settle(&mut t);

    let log = f.log();
    assert_eq!(
        log.iter()
            .filter(|l| l.starts_with("SCAN ") && l.contains(" MATCH * "))
            .cloned()
            .collect::<Vec<_>>(),
        ["SCAN 0 MATCH * COUNT 1000"],
        "one sample page, no walk of every key: {log:?}"
    );
    assert!(scans(&log, "a:*") >= 1, "{log:?}");
    assert_eq!(scans(&log, "b:*"), 0, "{log:?}");
    assert_eq!(t.valkey.pattern, "a:*");
    assert_eq!(t.valkey.listed(), names("a:", 5));
    assert_eq!(left_ns(&t).as_deref(), Some("a:"), "the group is selected");
    assert_eq!(t.focus(), Focus::Middle);
    let s = screen(&mut t);
    assert!(
        s.contains("keys  match a:*  5")
            && s.contains("*  all keys  10")
            && s.contains("  a:  5")
            && s.contains("  b:  5")
            && !s.contains("plain"),
        "{s}"
    );

    // `*  all keys`, picked: every key, the whole walk, as before.
    all_keys(&mut t);
    assert_eq!(t.valkey.listed().len(), 13);
    let log = f.log();
    assert!(
        log.iter().any(|l| l == "SCAN 10 MATCH * COUNT 1000"),
        "the full walk: {log:?}"
    );
    let s = screen(&mut t);
    assert!(s.contains("keys  match *  13") && s.contains("zed"), "{s}");
}

/// No group: keys without a `:` (two pages of them), and an empty
/// keyspace. Nothing listed, the hint on the keys pane, the left pane
/// takes the keys - and one `SCAN` in all.
#[test]
fn no_group_lists_nothing_and_says_so() {
    for keys in [strs(&names("flat-", 15)), Keys::new()] {
        let n = keys.len();
        let f = rt().block_on(fake::serve_with(keys, Duration::ZERO));
        let mut t = over(f.port);
        settle(&mut t);
        let log = f.log();
        assert_eq!(
            log.iter()
                .filter(|l| l.starts_with("SCAN "))
                .cloned()
                .collect::<Vec<_>>(),
            ["SCAN 0 MATCH * COUNT 1000"],
            "{n} keys: {log:?}"
        );
        assert!(t.valkey.pattern.is_empty() && t.valkey.listed().is_empty());
        assert_eq!(t.focus(), Focus::Left);
        let s = screen(&mut t);
        assert!(s.contains(PICK_GROUP) && !s.contains("flat-"), "{s}");
        assert!(!s.contains("keys  match"), "{s}");
        // `R` reads the sample again, still no walk; `*` lists them all.
        press(&mut t, KeyCode::Char('R'));
        settle(&mut t);
        assert_eq!(scans(&f.log(), "*"), 2);
        assert!(t.valkey.listed().is_empty());
        all_keys(&mut t);
        assert_eq!(t.valkey.listed().len(), n);
    }
}

/// A reconnect to the same connection keeps the group in use; another
/// connection starts on its own first group.
#[test]
fn a_reconnect_keeps_the_group_and_another_connection_starts_on_its_first() {
    let mut one = strs(&names("a:", 3));
    one.extend(strs(&names("b:", 3)));
    let mut two = strs(&names("m:", 2));
    two.extend(strs(&names("n:", 2)));
    let f1 = rt().block_on(fake::serve_with(one, Duration::ZERO));
    let f2 = rt().block_on(fake::serve_with(two, Duration::ZERO));
    let mut t = over(f1.port);
    let store = ConnStore::new(Arc::new(crate::mock::MemStore::default()));
    store
        .save(
            &ValkeyConn::from_url(
                "two",
                &format!("redis://127.0.0.1:{}", f2.port),
                ConnAuth::Manual,
            )
            .unwrap(),
        )
        .unwrap();
    t.set_conn_store(store);
    settle(&mut t);
    assert_eq!(t.valkey.pattern, "a:*");

    // Pick b:, then Enter on the connection in use again.
    let row = |t: &CloudTab, start: &str| {
        t.valkey
            .base
            .left
            .rows
            .iter()
            .position(|r| r.trim_start().starts_with(start))
            .unwrap_or_else(|| panic!("{start}: {:?}", t.valkey.base.left.rows))
    };
    t.valkey.base.focus = Focus::Left;
    let i = row(&t, "b:");
    t.valkey.base.left.select_row(i);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(t.valkey.pattern, "b:*");
    t.valkey.base.focus = Focus::Left;
    let i = row(&t, "@ profile");
    t.valkey.base.left.select_row(i);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(t.valkey.pattern, "b:*", "the same connection keeps b:");
    assert_eq!(t.valkey.listed(), names("b:", 3));
    assert_eq!(left_ns(&t).as_deref(), Some("b:"));
    assert_eq!(scans(&f1.log(), "*"), 2, "one sample per connect");

    // Another connection: its first group, not b:.
    t.valkey.base.focus = Focus::Left;
    let i = row(&t, "two");
    t.valkey.base.left.select_row(i);
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert!(t.status_text().contains("valkey:two"));
    assert_eq!(t.valkey.pattern, "m:*");
    assert_eq!(t.valkey.listed(), names("m:", 2));
    assert_eq!(scans(&f2.log(), "*"), 1);
}

/// Over the fake cluster (a seed and two primaries, 15 keys each: two
/// pages a node): the connect selects the first group and the sample is
/// one `SCAN` on one primary - at most one per primary, none on the
/// seed; the group's listing then covers both primaries.
#[test]
fn a_cluster_connect_samples_once_and_lists_the_first_group_on_every_primary() {
    let base = halves();
    let on = |n: usize, prefix: &str, count: usize| -> Vec<String> {
        (0..)
            .map(|i| format!("{prefix}{i:02}"))
            .filter(|k| owner(&base, key_slot(k.as_bytes())) == n)
            .take(count)
            .collect()
    };
    let mut groups = Vec::new();
    let mut spaces = Vec::new();
    for n in [1, 2] {
        let a = on(n, "a:", 6);
        let mut k = strs(&a);
        k.extend(strs(&on(n, "b:", 6)));
        k.extend(strs(&on(n, "solo", 3)));
        groups.extend(a);
        spaces.push(k);
    }
    groups.sort();
    let c = rt().block_on(cluster_fake::serve(
        spaces,
        State {
            published: base.clone(),
            actual: base.clone(),
            ..State::default()
        },
    ));
    let mocks = Mocks::sample();
    let b = Backends {
        kv: Arc::new(RealValkey::default()),
        ..mocks.backends()
    };
    let env = CloudEnv::new("dev", vec![("VALKEY_URL".into(), c.url(""))], vec![]);
    let mut t = tab_over(b, env);
    settle(&mut t);

    let all = |n: usize| scans(&c.log(n), "*");
    assert_eq!(all(0), 0, "never the seed: {:?}", c.log(0));
    assert!(all(1) <= 1 && all(2) <= 1, "{:?} {:?}", c.log(1), c.log(2));
    assert_eq!(all(1) + all(2), 1, "one sample page in all");
    assert_eq!(t.valkey.pattern, "a:*");
    assert_eq!(left_ns(&t).as_deref(), Some("a:"));
    assert!(
        scans(&c.log(1), "a:*") >= 1 && scans(&c.log(2), "a:*") >= 1,
        "the group's listing walks both primaries"
    );
    assert_eq!(t.valkey.listed(), groups);
    let s = screen(&mut t);
    assert!(s.contains("keys  match a:*  12"), "{s}");
}
