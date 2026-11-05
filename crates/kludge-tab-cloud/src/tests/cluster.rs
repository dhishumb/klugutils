//! Plan `valkey-cluster.md` test 11: the Cloud tab over the real client
//! and the loopback fake cluster (a seed and two primaries; the
//! published map stale for one key, so its first read is `MOVED`). The
//! key list holds both primaries' keys, the key owned by the second
//! shard opens typed without `MOVED` anywhere on screen, and `R`, the
//! watch, the value search and the export all work across the shards.

use super::*;
use crate::valkey::RealValkey;
use crate::valkey::cluster::key_slot;
use crate::valkey::cluster_fake::{self, State, halves, moving, names_on};
use crate::valkey::fake::{Keys, Val};

fn selected(t: &CloudTab) -> Option<String> {
    t.valkey.copy_row(Focus::Middle)
}

/// Every place a redirect could leak to: the screen and the status.
fn no_redirect(t: &mut CloudTab) -> String {
    let s = screen(t);
    let status = t.status_text();
    for bad in ["MOVED", "ASK ", "redirect"] {
        assert!(
            !s.contains(bad) && !status.contains(bad),
            "{bad}:\n{s}\n{status}"
        );
    }
    s
}

#[test]
fn the_tab_opens_a_second_shard_key_and_everything_works() {
    let base = halves();
    let ones = names_on(&base, 1, "app:", 4);
    let order = names_on(&base, 2, "orders:", 1).remove(0);
    // The stale key: published on node 1, really on node 2.
    let late = names_on(&base, 1, "late:", 1).remove(0);
    let real = moving(&base, key_slot(late.as_bytes()), 2);
    let mut n1 = Keys::new();
    for (i, k) in ones.iter().enumerate() {
        n1.insert(k.clone(), (Val::Str(format!(r#"{{"n":{i}}}"#)), -1));
    }
    let mut n2 = Keys::new();
    n2.insert(
        order.clone(),
        (
            Val::Hash(vec![
                ("sku".into(), "kb-42".into()),
                ("qty".into(), "3".into()),
            ]),
            600,
        ),
    );
    n2.insert(late.clone(), (Val::Str("needle-on-shard-two".into()), -1));
    let c = rt().block_on(cluster_fake::serve(
        vec![n1, n2],
        State {
            published: base.clone(),
            then: Some(real.clone()),
            actual: real,
            ..State::default()
        },
    ));
    let dir = std::env::temp_dir().join(format!("kludge-cloud-cluster-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mocks = Mocks::sample();
    let b = Backends {
        kv: Arc::new(RealValkey::default()),
        ..mocks.backends()
    };
    let env = CloudEnv::new("dev", vec![("VALKEY_URL".into(), c.url(""))], vec![]);
    let ctx = SessionCtx::new(dir.clone(), "sh".into());
    let clip = Arc::new(Mutex::new(String::new()));
    let mut t = CloudTab::with_parts(None, rt(), &ctx, b.clone(), Box::new(MemClip(clip)));
    t.install_for_tests(b, env);
    settle(&mut t);
    all_keys(&mut t);
    let _ = screen(&mut t);
    settle(&mut t);

    // Both primaries listed, with their badges.
    let listed = t.valkey.listed();
    for k in ones.iter().chain([&order, &late]) {
        assert!(listed.contains(k), "{k} in {listed:?}");
    }
    assert_eq!(listed.len(), ones.len() + 2);
    let s = no_redirect(&mut t);
    assert!(s.contains(&format!("hash {order}  ttl 600s")), "{s}");
    assert!(s.contains(&format!("str  {late}  no ttl")), "{s}");

    // Open the second shard's hash: typed, no MOVED.
    let go = |t: &mut CloudTab, key: &str| {
        let at = t.valkey.listed().iter().position(|k| k == key).unwrap();
        press(t, KeyCode::Char('g'));
        press(t, KeyCode::Char('g'));
        for _ in 0..at {
            press(t, KeyCode::Char('j'));
        }
        assert_eq!(selected(t).as_deref(), Some(key));
        press(t, KeyCode::Enter);
        settle(t);
    };
    go(&mut t, &order);
    let s = no_redirect(&mut t);
    assert!(
        s.contains("hash  ttl 600s") && s.contains("field | value") && s.contains("sku   | kb-42"),
        "{s}"
    );
    // The stale key: MOVED behind the scenes, its value on screen.
    press(&mut t, KeyCode::Char('['));
    go(&mut t, &late);
    let s = no_redirect(&mut t);
    assert!(s.contains("needle-on-shard-two"), "{s}");

    // `R` in the keys: listed again across the shards, the value kept.
    press(&mut t, KeyCode::Char('['));
    let scans = |n: usize| c.log(n).iter().filter(|l| l.starts_with("SCAN")).count();
    let before = (scans(1), scans(2));
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert!(scans(1) > before.0 && scans(2) > before.1, "both primaries");
    assert_eq!(selected(&t).as_deref(), Some(late.as_str()));
    assert!(no_redirect(&mut t).contains("needle-on-shard-two"));

    // The watch: a tick lists both shards again and re-reads the value.
    press(&mut t, KeyCode::Char('w'));
    assert!(t.valkey_watching());
    let before = (scans(1), scans(2));
    t.valkey_watch_due_now();
    t.poll();
    settle(&mut t);
    assert!(scans(1) > before.0 && scans(2) > before.1);
    assert!(no_redirect(&mut t).contains("needle-on-shard-two"));
    press(&mut t, KeyCode::Char('w'));

    // The value search reads every key on its own shard.
    press(&mut t, KeyCode::Char('?'));
    typ(&mut t, "needle\n");
    settle(&mut t);
    let s = no_redirect(&mut t);
    assert!(s.contains("?needle: 1 hit"), "{s}");
    press(&mut t, KeyCode::Esc);

    // The export: every listed key with its value, both shards.
    press(&mut t, KeyCode::Char('s'));
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    let text = std::fs::read_to_string(dir.join("valkey-keys.json")).unwrap();
    let keys: serde_json::Value = serde_json::from_str(&text).unwrap();
    let keys = keys.as_array().unwrap();
    assert_eq!(keys.len(), ones.len() + 2, "{text}");
    let o = keys.iter().find(|k| k["key"] == order.as_str()).unwrap();
    assert_eq!(
        (&o["type"], &o["value"]["sku"]),
        (&json!("hash"), &json!("kb-42"))
    );
    let l = keys.iter().find(|k| k["key"] == late.as_str()).unwrap();
    assert_eq!(l["value"], json!("needle-on-shard-two"));
    // Node 1 never served the key it lost twice: the map followed.
    let lost = c
        .log(1)
        .iter()
        .filter(|l| l.ends_with(&format!(" {late}")))
        .count();
    assert_eq!(lost, 2, "the first badges only: {:?}", c.log(1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cluster whose topology the user may not read (`CLUSTER SLOTS`
/// refused with `NOPERM`): the tab lists the one node it reaches and the
/// status line says so; the view says it once per connection, not on
/// every page or re-read.
#[test]
fn an_unreadable_topology_lists_one_node_and_says_so_once() {
    use crate::views::View;
    use crate::views::valkey::ValkeyView;
    let base = halves();
    let two = names_on(&base, 2, "x:", 1);
    let c = rt().block_on(cluster_fake::serve(
        vec![Keys::new(), {
            let mut k = Keys::new();
            k.insert(two[0].clone(), (Val::Str("far".into()), -1));
            k
        }],
        State {
            actual: base,
            slots_error: Some(
                "NOPERM User app has no permissions to run the 'cluster|slots' command".into(),
            ),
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
    let note = "cluster topology not readable (NOPERM): listing one node only";
    assert!(t.status_text().contains(note), "{}", t.status_text());
    let s = screen_at(&mut t, 160, 30);
    assert!(s.contains(note), "{s}");
    let s = screen(&mut t);
    assert!(
        s.contains(crate::views::valkey::ONE_NODE),
        "the keys' footer:\n{s}"
    );

    // Once: a second page / a re-read with the same note is quiet.
    let page = |append: bool| Outcome::KvScan {
        pattern: "*".into(),
        page: crate::valkey::ScanPage {
            cursor: crate::valkey::ScanCursor::START,
            keys: vec!["a".into()],
            note: Some(note.into()),
        },
        append,
    };
    let mut v = ValkeyView::default();
    v.pattern = "*".into();
    v.ns = "*".into();
    assert!(matches!(v.merge(page(false)), crate::views::Act::Note(n) if n == note));
    assert!(matches!(v.merge(page(true)), crate::views::Act::None));
    assert!(matches!(v.merge(page(false)), crate::views::Act::None));
}
