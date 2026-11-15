//! The Valkey namespace tree (plan `cloud-adapt-view.md` revision 2,
//! test 1): every `:` segment, counts from the keys seen, one-child
//! chains merged, `Enter` / `l` expands or lists, `h` collapses, `/`
//! searches every node; and the probe (`#[ignore]`).

use std::collections::{BTreeMap, HashSet};

use super::*;
use crate::mock::MockValue;
use crate::views::valkey::{TreeRow, add_to_tree, tree_rows};

fn nodes(keys: &[&str]) -> BTreeMap<String, crate::views::valkey::NsNode> {
    let mut n = BTreeMap::new();
    for k in keys {
        add_to_tree(&mut n, k);
    }
    n
}

fn shown(rows: &[TreeRow]) -> Vec<(String, usize, usize, bool)> {
    rows.iter()
        .map(|r| (r.label.clone(), r.depth, r.count, r.visible))
        .collect()
}

#[test]
fn the_tree_counts_every_segment() {
    let n = nodes(&["a:b:x", "a:b:y", "a:c:z", "q:w", "plain"]);
    let mut open = HashSet::new();
    let rows = tree_rows(&n, &open);
    assert_eq!(
        shown(&rows),
        [
            ("a:".to_string(), 0, 3, true),
            ("b:".to_string(), 1, 2, false),
            ("c:".to_string(), 1, 1, false),
            ("q:".to_string(), 0, 1, true),
        ]
    );
    assert_eq!(rows[0].children, 2);
    assert_eq!(rows[1].prefix, "a:b:");
    assert_eq!(rows[1].parent.as_deref(), Some("a:"));
    open.insert("a:".to_string());
    assert!(tree_rows(&n, &open).iter().all(|r| r.visible));

    // One-child chains are one row; keys of their own stop a merge.
    let n = nodes(&["x:y:z:1", "x:y:z:2", "m:n:1", "m:2"]);
    let rows = tree_rows(&n, &HashSet::new());
    assert_eq!(
        shown(&rows),
        [
            ("m:".to_string(), 0, 2, true),
            ("n:".to_string(), 1, 1, false),
            ("x:y:z:".to_string(), 0, 2, true),
        ]
    );
    // A merged run under a parent: `adaptv2:` with dev / rest, rest a
    // chain to `rest:v1:`.
    let n = nodes(&["adaptv2:dev:A", "adaptv2:dev:B", "adaptv2:rest:v1:C"]);
    let mut open = HashSet::new();
    open.insert("adaptv2:".to_string());
    let rows = tree_rows(&n, &open);
    assert_eq!(
        shown(&rows),
        [
            ("adaptv2:".to_string(), 0, 3, true),
            ("dev:".to_string(), 1, 2, true),
            ("rest:v1:".to_string(), 1, 1, true),
        ]
    );
    assert_eq!(rows[2].prefix, "adaptv2:rest:v1:");
}

fn kv(keys: &[&str]) -> Mocks {
    let mut m = MockKv::default();
    for k in keys {
        m.keys
            .insert(k.to_string(), (MockValue::Str("v".into()), -1));
    }
    Mocks {
        kv: Arc::new(m),
        s3: Arc::new(MockS3::sample()),
        ddb: Arc::new(crate::mock::MockDynamo::sample()),
        vault: Arc::default(),
        once: Arc::default(),
        lambda: Arc::new(crate::mock::MockLambda::sample()),
    }
}

fn left_to(t: &mut CloudTab, label: &str) {
    t.valkey.base.focus = Focus::Left;
    let i = t
        .valkey
        .base
        .left
        .rows
        .iter()
        .position(|r| {
            r.trim_start()
                .trim_start_matches(['+', '-'])
                .trim_start()
                .starts_with(label)
        })
        .unwrap_or_else(|| panic!("{label} not a row: {:?}", t.valkey.base.left.rows));
    t.valkey.base.left.select_row(i);
}

/// The tree in the tab: `a:` (3) expands to `b:` (2) and `c:` (1),
/// `q:w` is `q:`; selecting `a:b:` lists exactly its keys via `SCAN MATCH
/// a:b:*`; `h` collapses; `/` finds a hidden node.
#[test]
fn the_namespace_tree_in_the_valkey_view() {
    let mocks = kv(&["a:b:x", "a:b:y", "a:c:z", "q:w"]);
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    let s = screen(&mut t);
    assert!(s.contains("+ a:  3") && s.contains("  q:  1"), "{s}");
    assert!(!s.contains("b:  2"), "collapsed: {s}");
    left_to(&mut t, "a:");
    press(&mut t, KeyCode::Enter);
    assert_eq!(t.focus(), Focus::Left, "a node with children expands");
    let s = screen(&mut t);
    assert!(
        s.contains("- a:  3") && s.contains("  b:  2") && s.contains("  c:  1"),
        "{s}"
    );
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert_eq!(t.focus(), Focus::Middle);
    assert!(
        calls(&mocks.kv.calls).iter().any(|c| c == "SCAN 0 a:b:*"),
        "{:?}",
        calls(&mocks.kv.calls)
    );
    assert_eq!(t.valkey.listed(), ["a:b:x", "a:b:y"]);
    assert!(screen(&mut t).contains("keys  match a:b:*  2"));
    // `h` on b: collapses its parent and lands on it.
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('h'));
    let s = screen(&mut t);
    assert!(s.contains("+ a:  3") && !s.contains("b:  2"), "{s}");
    // The seen keys are all four still (the `*` row).
    assert!(s.contains("*  all keys  4"), "{s}");
    // `/` searches every node, collapsed or not.
    typ(&mut t, "/c:\n");
    let s = screen(&mut t);
    assert!(s.contains("c:  1"), "{s}");
    press(&mut t, KeyCode::Esc);
    let s = screen(&mut t);
    assert!(!s.contains("c:  1"), "collapsed again: {s}");
}

/// The plan's number: the tree over 10k keys builds (counted in and the
/// rows laid out) under 5 ms.
#[test]
#[ignore]
fn measure_namespace_tree() {
    let keys: Vec<String> = (0..10_000)
        .map(|i| match i % 4 {
            0 => format!("adaptv2:env{}:provider-{i:05}", i % 7),
            1 => format!("session:{i:05}:data"),
            2 => format!("cache:eu:{}:{i}", i % 13),
            _ => format!("flat-{i}"),
        })
        .collect();
    let mut times = Vec::new();
    for _ in 0..15 {
        let mut v = crate::views::valkey::ValkeyView::default();
        let t0 = Instant::now();
        v.add_keys_for_tests(&keys);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(v.tree().len() > 2500);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "TREE 10k keys: built median {:.2} ms max {:.2} ms",
        times[times.len() / 2],
        times[times.len() - 1]
    );
    // `R` over the same 10k listed: the re-read's merge (the keys pane's
    // rows, the tree following the listing - 1000 keys gone, 1000 new).
    use crate::views::View;
    let page = |keys: Vec<String>| Outcome::KvScan {
        pattern: "*".into(),
        page: crate::valkey::ScanPage {
            cursor: crate::valkey::ScanCursor::START,
            note: None,
            keys,
        },
        append: false,
    };
    let mut fresh: Vec<String> = keys.iter().skip(1000).cloned().collect();
    fresh.extend((0..1000).map(|i| format!("new:{i:04}")));
    fresh.sort();
    let mut times = Vec::new();
    for _ in 0..15 {
        let mut v = crate::views::valkey::ValkeyView::default();
        v.pattern = "*".into();
        v.ns = "*".into();
        let mut all = keys.clone();
        all.sort();
        v.merge(page(all));
        let _ = v.refresh(Focus::Middle);
        let t0 = Instant::now();
        v.merge(page(fresh.clone()));
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(v.listed().len(), 10_000);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "TREE 10k keys: R merge median {:.2} ms max {:.2} ms",
        times[times.len() / 2],
        times[times.len() - 1]
    );
}
