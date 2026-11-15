//! `R` in the Valkey view refreshes exactly its pane's level and moves
//! nothing: the keys pane SCANs its pattern again (cursor by key name,
//! badges drawn until read again, the tree following the listing) and
//! re-reads the open value in place; the detail re-reads its value in
//! place (the `.` filter, the row filter, a zoomed row, a search
//! re-applied); the left pane re-reads the connections and the profile
//! and does the keys' level - with an `[aws]` connection in use too
//! (through v5.7.0 that re-read dropped it and reset the view). The mock's
//! data changes with `set_live`; every wait is on state, never the clock.

use std::collections::BTreeMap;

use super::*;
use crate::mock::{MemStore, MockValue};
use crate::views::valkey::KEY_GONE;
use kludge_storage::{EnvProfile, Section};

type Keys = BTreeMap<String, (MockValue, i64)>;

fn str_key(keys: &mut Keys, k: &str, v: &str) {
    keys.insert(k.into(), (MockValue::Str(v.into()), -1));
}

fn hash(fields: &[(&str, &str)]) -> (MockValue, i64) {
    (
        MockValue::Hash(
            fields
                .iter()
                .map(|(f, v)| (f.to_string(), v.to_string()))
                .collect(),
        ),
        -1,
    )
}

/// `app:user:00`..`29` (JSON), `app:user:hash`, `app:cfg:a` / `b`,
/// `app:flag` (so `app:` keeps its own row), `jobs:1`.
fn keyspace() -> Keys {
    let mut k = BTreeMap::new();
    for i in 0..30 {
        str_key(
            &mut k,
            &format!("app:user:{i:02}"),
            &format!(r#"{{"name":"u{i}","n":{i}}}"#),
        );
    }
    k.insert(
        "app:user:hash".into(),
        hash(&[("alpha", r#"{"v":1}"#), ("beta", "two"), ("gamma", "three")]),
    );
    str_key(&mut k, "app:cfg:a", "1");
    str_key(&mut k, "app:cfg:b", "2");
    str_key(&mut k, "app:flag", "on");
    str_key(&mut k, "jobs:1", "x");
    k
}

fn mocks() -> Mocks {
    Mocks {
        kv: Arc::new(MockKv {
            keys: keyspace(),
            ..MockKv::default()
        }),
        ..Mocks::sample()
    }
}

/// A tab over a real profile store (`dev`: static keys, `VALKEY_URL`,
/// plus `extra`) and the connection store: `R` in the left pane re-reads
/// both, as in the app.
fn store_tab(m: &Mocks, extra: &[(&str, &str)]) -> CloudTab {
    let kv = MemStore::handle();
    let mut p = EnvProfile::new("dev");
    let base = [
        ("AWS_REGION", "us-east-1"),
        ("AWS_ACCESS_KEY_ID", "AKIAMOCK"),
        ("AWS_SECRET_ACCESS_KEY", "mock-secret-do-not-show"),
        ("VALKEY_URL", "redis://mock.invalid:6379"),
    ];
    for (k, v) in base.into_iter().chain(extra.iter().copied()) {
        p.set(Section::Env, k, v);
    }
    EnvStore::new(kv.clone()).save(&p).unwrap();
    let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
    let mut t = CloudTab::with_parts(
        Some(EnvStore::new(kv.clone())),
        rt(),
        &ctx,
        m.backends(),
        Box::new(MemClip(Arc::new(Mutex::new(String::new())))),
    );
    t.set_conn_store(crate::connections::ConnStore::new(kv));
    t.profile_changed("dev");
    t
}

const AWS: &[(&str, &str)] = &[
    (
        "ELASTICACHE_CACHES",
        "orders=cache-1.x.cache.amazonaws.com:6379",
    ),
    ("VALKEY_USER", "app"),
];

fn scans(m: &Mocks) -> usize {
    calls(&m.kv.calls)
        .iter()
        .filter(|c| c.starts_with("SCAN "))
        .count()
}

fn live(m: &Mocks, edit: impl FnOnce(&mut Keys)) {
    let mut k =
        m.kv.live
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| m.kv.keys.clone());
    edit(&mut k);
    m.kv.set_live(k);
}

/// Poll until `what` holds (the deadline catches a hang only).
fn until(t: &mut CloudTab, what: impl Fn(&CloudTab) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !what(t) {
        t.poll();
        assert!(Instant::now() < deadline, "never happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Draw and settle until the badges of the screen are read.
fn settle_drawn(t: &mut CloudTab) {
    settle(t);
    let _ = screen(t);
    settle(t);
}

fn left_key(t: &CloudTab) -> Option<String> {
    t.valkey.copy_row(Focus::Left)
}

fn mid_key(t: &CloudTab) -> Option<String> {
    t.valkey.copy_row(Focus::Middle)
}

/// Put the left cursor on the row naming `name` (a node's prefix or a
/// connection).
fn left_to(t: &mut CloudTab, name: &str) {
    while t.focus() != Focus::Left {
        press(t, KeyCode::Char('['));
    }
    for i in 0..t.valkey.base.left.rows.len() {
        t.valkey.base.left.select_row(i);
        if left_key(t).as_deref() == Some(name) {
            return;
        }
    }
    panic!("no left row {name}: {:?}", t.valkey.base.left.rows);
}

/// The drawn tree row of `prefix`: its count.
fn node_count(t: &CloudTab, prefix: &str) -> Option<usize> {
    t.valkey
        .tree()
        .into_iter()
        .find(|r| r.prefix == prefix)
        .map(|r| r.count)
}

fn detail(t: &CloudTab) -> &crate::detail::Detail {
    t.valkey.base.detail.as_ref().expect("a detail")
}

/// The badge column of the middle rows on screen (`str ` for a string).
fn badged_rows(t: &CloudTab) -> usize {
    let p = &t.valkey.base.mid;
    p.shown
        .iter()
        .skip(p.top)
        .take(p.height.max(1))
        .filter(|&&i| p.rows[i].starts_with("str ") || p.rows[i].starts_with("hash"))
        .count()
}

/// Connected to an `[aws]` row (the profile's `ELASTICACHE_CACHES`), a
/// node expanded and its keys listed, a value open, the cursor back on
/// the node: `R` keeps the connection (no connect: the epoch stays),
/// the focus, the left cursor by name, the expansions, the pattern, the
/// keys' cursor and the open value - re-read in place - and runs one
/// SCAN; the tree's counts follow the fresh listing (a gone key leaves
/// it, added ones count).
#[test]
fn r_on_the_left_keeps_an_aws_connection_and_every_place() {
    let m = mocks();
    let mut t = store_tab(&m, AWS);
    settle_drawn(&mut t);
    left_to(&mut t, "aws:orders");
    press(&mut t, KeyCode::Enter);
    settle_drawn(&mut t);
    assert_eq!(t.valkey.connected.as_deref(), Some("aws:orders"));
    let epoch = t.valkey_epoch;
    // Expand app:, list app:user:, open user 05 (focus stays on the keys
    // after `[`), back on the node.
    left_to(&mut t, "app:");
    press(&mut t, KeyCode::Enter);
    left_to(&mut t, "app:user:");
    press(&mut t, KeyCode::Enter);
    settle_drawn(&mut t);
    assert_eq!(t.valkey.pattern, "app:user:*");
    for _ in 0..5 {
        press(&mut t, KeyCode::Char('j'));
    }
    press(&mut t, KeyCode::Enter);
    settle_drawn(&mut t);
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.focus(), Focus::Left);
    assert_eq!(left_key(&t).as_deref(), Some("app:user:"));
    assert_eq!(node_count(&t, "app:user:"), Some(31));
    let (expanded, _, open) = t.valkey.probe();
    assert_eq!(expanded, ["app:"]);
    assert_eq!(open.as_deref(), Some("app:user:05"));
    let before = (
        t.pane_state(Focus::Left),
        t.pane_state(Focus::Middle),
        mid_key(&t),
    );
    assert_eq!(before.2.as_deref(), Some("app:user:05"));
    assert_eq!(detail(&t).view.cursor, 1);

    // The server moves on: user 02 gone, two added, user 05's value new.
    live(&m, |k| {
        k.remove("app:user:02");
        str_key(k, "app:user:02b", "{}");
        str_key(k, "app:user:zz", "{}");
        str_key(k, "app:user:05", r#"{"name":"renamed","n":5}"#);
    });
    let n = scans(&m);
    press(&mut t, KeyCode::Char('R'));
    settle_drawn(&mut t);

    assert_eq!(scans(&m), n + 1, "one SCAN: {:?}", calls(&m.kv.calls));
    assert_eq!(t.valkey_epoch, epoch, "no connect");
    assert_eq!(t.valkey.connected.as_deref(), Some("aws:orders"));
    assert_eq!(t.focus(), Focus::Left);
    assert_eq!(left_key(&t).as_deref(), Some("app:user:"));
    assert_eq!(t.valkey.pattern, "app:user:*");
    assert_eq!(t.valkey.probe().0, ["app:"], "the expansions");
    assert_eq!(
        (
            t.pane_state(Focus::Left),
            t.pane_state(Focus::Middle),
            mid_key(&t)
        ),
        before,
        "the cursors"
    );
    assert!(t.valkey.listed().contains(&"app:user:zz".to_string()));
    assert!(!t.valkey.listed().contains(&"app:user:02".to_string()));
    assert_eq!(node_count(&t, "app:user:"), Some(32), "-1 +2");
    let d = detail(&t);
    assert!(d.shown_text().contains("renamed"), "{}", d.shown_text());
    assert_eq!(d.view.cursor, 1, "the value's place");
    assert!(screen(&mut t).contains("all keys  36"));
}

/// The left pane's re-read of the connections and the profile, when they
/// did not change, touches nothing else - with the profile's own
/// connection as with an `[aws]` one (`valkey_epoch` = connects).
#[test]
fn an_unchanged_connection_read_resets_nothing() {
    for extra in [&[][..], AWS] {
        let m = mocks();
        let mut t = store_tab(&m, extra);
        settle_drawn(&mut t);
        if !extra.is_empty() {
            left_to(&mut t, "aws:orders");
            press(&mut t, KeyCode::Enter);
            settle_drawn(&mut t);
        }
        let (epoch, conn) = (t.valkey_epoch, t.valkey.connected.clone());
        press(&mut t, KeyCode::Char(']'));
        press(&mut t, KeyCode::Char('j'));
        press(&mut t, KeyCode::Char('j'));
        left_to(&mut t, "jobs:");
        let n = scans(&m);
        press(&mut t, KeyCode::Char('R'));
        settle_drawn(&mut t);
        assert_eq!(t.valkey_epoch, epoch, "no connect ({extra:?})");
        assert_eq!(t.valkey.connected, conn);
        assert_eq!(scans(&m), n + 1);
        assert_eq!(left_key(&t).as_deref(), Some("jobs:"));
        assert_eq!(mid_key(&t).as_deref(), Some("app:flag"));
    }
}

/// A namespace emptied on the server: `R` on its node lists nothing, the
/// node leaves the tree, the cursor goes to its parent (not the first
/// connection) and the pattern stays.
#[test]
fn a_gone_namespace_leaves_the_tree_and_the_cursor_goes_up() {
    let m = mocks();
    let mut t = store_tab(&m, &[]);
    settle_drawn(&mut t);
    left_to(&mut t, "app:");
    press(&mut t, KeyCode::Enter);
    left_to(&mut t, "app:cfg:");
    press(&mut t, KeyCode::Enter);
    settle_drawn(&mut t);
    assert_eq!(t.valkey.listed(), ["app:cfg:a", "app:cfg:b"]);
    assert_eq!(node_count(&t, "app:"), Some(34));
    left_to(&mut t, "app:cfg:");
    live(&m, |k| {
        k.remove("app:cfg:a");
        k.remove("app:cfg:b");
    });
    press(&mut t, KeyCode::Char('R'));
    settle_drawn(&mut t);
    assert!(t.valkey.listed().is_empty());
    assert_eq!(node_count(&t, "app:cfg:"), None, "the node is gone");
    assert_eq!(node_count(&t, "app:"), Some(32));
    assert_eq!(t.focus(), Focus::Left);
    assert_eq!(left_key(&t).as_deref(), Some("app:"), "its parent");
    assert_eq!(t.valkey.pattern, "app:cfg:*");
    let s = screen(&mut t);
    assert!(s.contains("all keys  33"), "{s}");
    assert!(s.contains("(no keys match)"), "{s}");
}

/// The keys pane with a `/` filter, scrolled, badges read and a value
/// open: `R` keeps the filter, the pattern, the cursor (by key name) and
/// the scroll; the badges stay drawn until the new batch answers (never
/// blank after the SCAN merged); the open value is read again in place.
#[test]
fn r_in_the_keys_keeps_the_filter_scroll_badges_and_value() {
    let m = mocks();
    let mut t = store_tab(&m, &[]);
    settle_drawn(&mut t);
    all_keys(&mut t);
    assert_eq!(t.focus(), Focus::Middle);
    typ(&mut t, "/user\n");
    settle_drawn(&mut t);
    assert_eq!(t.valkey.pattern, "*user*");
    for _ in 0..28 {
        press(&mut t, KeyCode::Char('j'));
    }
    settle_drawn(&mut t);
    press(&mut t, KeyCode::Enter);
    settle_drawn(&mut t);
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.focus(), Focus::Middle);
    let before = (t.pane_state(Focus::Middle), mid_key(&t));
    let (cursor, top) = before.0.unwrap();
    assert!(top > 0, "scrolled: {cursor} {top}");
    assert_eq!(before.1.as_deref(), Some("app:user:28"));
    let badged = badged_rows(&t);
    assert!(badged > 10, "{badged}");

    live(&m, |k| {
        k.remove("app:user:02");
        str_key(k, "app:user:02b", "{}");
        str_key(k, "app:user:zz", "{}");
        str_key(k, "app:user:28", r#"{"name":"changed","n":28}"#);
    });
    let n = scans(&m);
    press(&mut t, KeyCode::Char('R'));
    // Right after the SCAN merged (before the badge batch answers): the
    // badges read before are still drawn.
    until(&mut t, |t| {
        t.valkey.listed().contains(&"app:user:zz".into())
    });
    assert_eq!(badged_rows(&t), badged, "no badge blanked");
    settle_drawn(&mut t);
    assert_eq!(scans(&m), n + 1);
    assert_eq!(t.focus(), Focus::Middle);
    assert_eq!(t.valkey.base.mid.filter, "user");
    assert_eq!(t.valkey.pattern, "*user*");
    assert_eq!((t.pane_state(Focus::Middle), mid_key(&t)), before);
    let d = detail(&t);
    assert!(d.shown_text().contains("changed"), "{}", d.shown_text());
    assert_eq!(d.view.cursor, 1);
    assert_eq!(badged_rows(&t), badged, "every row on screen read");
}

/// A value search's hits follow their keys through `R` (they were row
/// indexes): a gone hit leaves, the others stay shown.
#[test]
fn r_keeps_the_value_search_hits_by_key() {
    let m = mocks();
    let mut t = store_tab(&m, &[]);
    settle_drawn(&mut t);
    typ(&mut t, "?u1\n");
    settle_drawn(&mut t);
    let hits = t.valkey.listed();
    assert!(hits.len() > 5, "{hits:?}");
    assert!(hits.contains(&"app:user:10".to_string()));
    live(&m, |k| {
        k.remove("app:user:10");
        str_key(k, "aaa:first", "{}");
    });
    press(&mut t, KeyCode::Char('R'));
    settle_drawn(&mut t);
    let after = t.valkey.listed();
    let want: Vec<String> = hits.into_iter().filter(|k| k != "app:user:10").collect();
    assert_eq!(after, want);
    assert!(t.valkey.vsearch.is_some());
}

/// Open `key` from the keys (focus in the detail).
fn open(t: &mut CloudTab, key: &str) {
    while t.focus() != Focus::Middle {
        press(
            t,
            KeyCode::Char(if t.focus() == Focus::Left { ']' } else { '[' }),
        );
    }
    let i = t.valkey.listed().iter().position(|k| k == key).unwrap();
    press(t, KeyCode::Char('g'));
    for _ in 0..i {
        press(t, KeyCode::Char('j'));
    }
    assert_eq!(mid_key(t).as_deref(), Some(key));
    press(t, KeyCode::Enter);
    settle_drawn(t);
    assert_eq!(t.focus(), Focus::Detail);
}

/// `R` in the detail, then the answer: the old detail stays drawn (never
/// `loading`), one value read, no SCAN.
fn reread(t: &mut CloudTab, m: &Mocks) {
    let n = scans(m);
    press(t, KeyCode::Char('R'));
    assert!(!detail(t).loading, "never a loading detail");
    settle_drawn(t);
    assert_eq!(scans(m), n, "the detail's level: no SCAN");
    assert_eq!(t.focus(), Focus::Detail);
}

/// The detail with a `.` path filter: `R` shows the path of the new value,
/// the filter kept; a path gone keeps the filter and says so.
#[test]
fn r_in_the_detail_keeps_a_path_filter() {
    let m = mocks();
    let mut t = store_tab(&m, &[]);
    settle_drawn(&mut t);
    open(&mut t, "app:user:07");
    typ(&mut t, ".name\n");
    until(&mut t, |t| detail(t).shown_text() == "\"u7\"");
    live(&m, |k| {
        str_key(k, "app:user:07", r#"{"name":"seven","n":7}"#)
    });
    reread(&mut t, &m);
    until(&mut t, |t| detail(t).shown_text() == "\"seven\"");
    let s = screen(&mut t);
    assert!(s.contains("filter name"), "{s}");
    live(&m, |k| str_key(k, "app:user:07", r#"{"n":7}"#));
    reread(&mut t, &m);
    until(&mut t, |t| detail(t).shown_text().contains("no such path"));
    assert!(screen(&mut t).contains("filter name"), "still in force");
    live(&m, |k| str_key(k, "app:user:07", r#"{"name":"back"}"#));
    reread(&mut t, &m);
    until(&mut t, |t| detail(t).shown_text() == "\"back\"");
}

/// A hash table with a row filter and a `/` search, then a zoomed row:
/// `R` re-applies each on the new value; a zoomed row gone goes back to
/// the table with a note; a key gone says so in the title and the status.
#[test]
fn r_in_the_detail_keeps_the_row_filter_search_and_zoom() {
    let m = mocks();
    let mut t = store_tab(&m, &[]);
    settle_drawn(&mut t);
    open(&mut t, "app:user:hash");
    typ(&mut t, ".ta\n");
    assert_eq!(detail(&t).table_rows(), Some((1, 3)), "beta");
    typ(&mut t, "/two\n");
    let hits = |t: &CloudTab| detail(t).view.search.as_ref().map(|s| s.hits.len());
    assert_eq!(hits(&t), Some(1));
    live(&m, |k| {
        k.insert(
            "app:user:hash".into(),
            hash(&[
                ("alpha", r#"{"v":2}"#),
                ("beta", "two two"),
                ("delta", "four"),
                ("gamma", "three"),
            ]),
        );
    });
    reread(&mut t, &m);
    let d = detail(&t);
    assert_eq!(
        d.table_rows(),
        Some((2, 4)),
        "beta, delta: the filter on the new rows"
    );
    assert!(d.shown_text().contains("two two"));
    assert_eq!(hits(&t), Some(2), "the search found again");
    assert!(screen(&mut t).contains(".ta 2/4"));

    // Clear the filter and the search, zoom alpha.
    press(&mut t, KeyCode::Esc);
    press(&mut t, KeyCode::Esc);
    assert_eq!(detail(&t).table_rows(), Some((4, 4)));
    typ(&mut t, "gg2j\n");
    assert!(detail(&t).zoomed(), "{}", detail(&t).shown_text());
    assert!(detail(&t).shown_text().contains("2"));
    live(&m, |k| {
        k.insert(
            "app:user:hash".into(),
            hash(&[("alpha", r#"{"v":3}"#), ("gamma", "three")]),
        );
    });
    reread(&mut t, &m);
    let d = detail(&t);
    assert!(d.zoomed(), "the same row zoomed");
    assert!(d.shown_text().contains("3"), "{}", d.shown_text());
    assert!(screen(&mut t).contains("field alpha (Esc table)"));
    live(&m, |k| {
        k.insert("app:user:hash".into(), hash(&[("gamma", "three")]));
    });
    reread(&mut t, &m);
    assert!(!detail(&t).zoomed());
    assert_eq!(detail(&t).table_rows(), Some((1, 1)));
    assert!(
        t.status_text().contains("field alpha: gone from the value"),
        "{}",
        t.status_text()
    );

    live(&m, |k| {
        k.remove("app:user:hash");
    });
    reread(&mut t, &m);
    assert!(detail(&t).title.ends_with(KEY_GONE));
    assert!(
        t.status_text().contains("app:user:hash: (key gone)"),
        "{}",
        t.status_text()
    );
    assert!(screen(&mut t).contains("(key gone)"));
}
