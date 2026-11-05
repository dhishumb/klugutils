//! The key list's badges (one batch per screenful, cached) and the
//! debounced detail that supersedes an older answer, in the tab.

use super::*;
use crate::views::valkey::PREVIEW_DELAY;

/// The keys whose `TYPE` was read (a settled cursor's detail reads its
/// key's again: counted once).
fn types(m: &Mocks) -> usize {
    calls(&m.kv.calls)
        .iter()
        .filter(|c| c.starts_with("TYPE "))
        .collect::<std::collections::HashSet<_>>()
        .len()
}

fn type_calls(m: &Mocks) -> usize {
    calls(&m.kv.calls)
        .iter()
        .filter(|c| c.starts_with("TYPE "))
        .count()
}

/// The badges are one job per screenful: the first screen's rows, then
/// a page down's, nothing again on the way back up.
#[test]
fn badges_are_one_batch_per_screenful_and_cached() {
    let mocks = Mocks {
        kv: Arc::new(MockKv::with_n_keys(300)),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    screen(&mut t);
    settle(&mut t);
    // Before the first frame: a screenful of 50; that covers the 26 rows.
    let first = types(&mocks);
    assert_eq!(first, 50, "{:?}", calls(&mocks.kv.calls));
    assert!(screen(&mut t).contains("str "), "badges drawn");
    // A page down past the first 50: one more batch for the new rows.
    press(&mut t, KeyCode::PageDown);
    press(&mut t, KeyCode::PageDown);
    screen(&mut t);
    settle(&mut t);
    let second = types(&mocks);
    assert!(
        second > first && second - first <= 26,
        "{first} -> {second}"
    );
    // Back to the top: every row read already.
    press(&mut t, KeyCode::Char('g'));
    screen(&mut t);
    settle(&mut t);
    screen(&mut t);
    settle(&mut t);
    assert_eq!(types(&mocks), second, "scrolling back reads nothing");
    // `R` forgets them: the screen is read again.
    let n = type_calls(&mocks);
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    screen(&mut t);
    settle(&mut t);
    assert!(
        type_calls(&mocks) >= n + 26,
        "{n} -> {}",
        type_calls(&mocks)
    );
}

/// A cursor move opens the detail after the delay, the focus staying in
/// the list; a newer request drops the older answer.
#[test]
fn a_settled_cursor_opens_the_detail_and_a_newer_one_wins() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    all_keys(&mut t);
    let gets = |m: &Mocks| {
        calls(&m.kv.calls)
            .iter()
            .filter(|c| c.starts_with("TYPE user:1"))
            .count()
    };
    // Fast moves read nothing: only where the cursor settles.
    for _ in 0..4 {
        press(&mut t, KeyCode::Char('j'));
    }
    assert!(t.valkey.preview_pending());
    assert!(t.poll(), "busy while a detail is due");
    std::thread::sleep(PREVIEW_DELAY + Duration::from_millis(20));
    settle(&mut t);
    assert_eq!(t.focus(), Focus::Middle, "the focus stays in the list");
    let s = screen(&mut t);
    // Keys: leaderboard, profile:1, queue:jobs, tags, user:1, user:2.
    assert!(s.contains("{") && s.contains("\"name\": \"Ada\""), "{s}");
    // The badges read TYPE once for each row; the detail once more for
    // the settled key alone.
    assert_eq!(
        gets(&mocks),
        2,
        "only the settled key: {:?}",
        calls(&mocks.kv.calls)
    );
    assert_eq!(
        calls(&mocks.kv.calls)
            .iter()
            .filter(|c| c.starts_with("TYPE queue:jobs"))
            .count(),
        1,
        "a key passed over is not read"
    );

    // Supersede: two requests, the older answer arrives last.
    let old = t.valkey.request_detail("user:2".into(), false);
    let new = t.valkey.request_detail("profile:1".into(), false);
    let (Job::KvInspect { request: r_old, .. }, Job::KvInspect { request: r_new, .. }) =
        (&old, &new)
    else {
        panic!()
    };
    assert!(r_new > r_old);
    let typed = |key: &str| crate::valkey::Typed {
        key: key.into(),
        kind: "string".into(),
        ttl: -1,
        encoding: None,
        memory: None,
        len: None,
        shape: crate::valkey::Shape::Text("x".into()),
        next: None,
    };
    let doc = Arc::new(kludge_buffer::json_view::JsonDoc::plain(
        "new".into(),
        "txt",
    ));
    t.valkey.merge(Outcome::KvDetail {
        request: *r_new,
        typed: typed("profile:1"),
        doc: doc.clone(),
        table: None,
    });
    t.valkey.merge(Outcome::KvDetail {
        request: *r_old,
        typed: typed("user:2"),
        doc: Arc::new(kludge_buffer::json_view::JsonDoc::plain(
            "old".into(),
            "txt",
        )),
        table: None,
    });
    let d = t.valkey.base.detail.as_ref().unwrap();
    assert_eq!(d.title, "profile:1");
    assert_eq!(d.shown_text(), "new", "the older answer is dropped");
}

/// A detail request cancels the badge batches not started yet; their
/// keys are asked again once on screen.
#[test]
fn a_detail_request_cancels_the_pending_badges() {
    let mocks = Mocks {
        kv: Arc::new(MockKv::with_n_keys(100)),
        ..Mocks::sample()
    };
    let _ = mocks;
    let mut v = crate::views::valkey::ValkeyView::default();
    v.pattern = "*".into();
    v.ns = "*".into();
    v.merge(Outcome::KvScan {
        pattern: "*".into(),
        page: crate::valkey::ScanPage {
            cursor: crate::valkey::ScanCursor::START,
            note: None,
            keys: (0..100).map(|i| format!("key:{i:05}")).collect(),
        },
        append: false,
    });
    let jobs = v.wanted();
    let Some(Job::KvMeta { cancel, keys }) =
        jobs.into_iter().find(|j| matches!(j, Job::KvMeta { .. }))
    else {
        panic!("a badge batch")
    };
    assert_eq!(keys.len(), 50, "a first screenful");
    assert!(v.wanted().is_empty(), "asked once");
    assert!(!keys.is_empty());
    let _ = v.request_detail("key:00001".into(), false);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    // Its answer (skipped) un-asks the keys: the next poll asks again.
    v.merge(Outcome::KvMeta {
        meta: Vec::new(),
        skipped: keys.clone(),
    });
    let again = v.wanted();
    assert!(
        again
            .iter()
            .any(|j| matches!(j, Job::KvMeta { keys: k, .. } if *k == keys)),
        "asked again"
    );
}
