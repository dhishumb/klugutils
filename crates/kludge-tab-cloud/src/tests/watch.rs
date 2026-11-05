//! The Valkey view's `w` watch: a tick runs what `R` in the keys runs (the
//! SCAN, the open value read again in place), the cursor kept on its key
//! by name; nothing starts while a request is in flight; `w` / leaving
//! the view stops it; `0` refuses.
//! The clock is the test's: a tick is made due, never slept for.

use std::collections::BTreeMap;

use super::*;
use crate::mock::MockValue;
use crate::views::valkey::{ValkeyView, Watch};

fn scans(m: &Mocks) -> usize {
    calls(&m.kv.calls)
        .iter()
        .filter(|c| c.starts_with("SCAN "))
        .count()
}

fn selected(t: &CloudTab) -> Option<String> {
    t.valkey.copy_row(Focus::Middle)
}

fn str_key(keys: &mut BTreeMap<String, (MockValue, i64)>, k: &str, v: &str) {
    keys.insert(k.into(), (MockValue::Str(v.into()), -1));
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

/// `w` turns the watch on (title and status say so); a due tick runs one
/// SCAN, keeps the cursor on its key by name after the key set changed
/// and re-reads the open value in place (the detail's line kept); a key
/// gone leaves the cursor on the same row.
#[test]
fn a_watch_tick_rescans_keeps_the_key_and_rereads_the_value() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    all_keys(&mut t);
    // Keys: leaderboard, profile:1, queue:jobs, tags, user:1, user:2.
    for _ in 0..4 {
        press(&mut t, KeyCode::Char('j'));
    }
    assert_eq!(selected(&t).as_deref(), Some("user:1"));
    // The settled cursor opens its value (focus stays in the keys).
    until(&mut t, |t| {
        t.valkey
            .base
            .detail
            .as_ref()
            .is_some_and(|d| !d.loading && d.shown_text().contains("Ada"))
    });
    settle(&mut t);
    press(&mut t, KeyCode::Char('w'));
    assert!(t.valkey_watching());
    assert!(
        t.status_text().contains("watch: every 5s (w stops)"),
        "{}",
        t.status_text()
    );
    assert!(screen(&mut t).contains("watch 5s"), "the keys' title");
    // Into the detail, two lines down: the re-read keeps the place.
    press(&mut t, KeyCode::Char(']'));
    assert_eq!(t.focus(), Focus::Detail);
    press(&mut t, KeyCode::Char('j'));
    press(&mut t, KeyCode::Char('j'));
    assert_eq!(t.valkey.base.detail.as_ref().unwrap().view.cursor, 2);

    // The server changes: two keys before user:1, its value too.
    let mut live = mocks.kv.keys.clone();
    str_key(&mut live, "aaa:new", "1");
    str_key(&mut live, "aaa:two", "2");
    str_key(&mut live, "user:1", r#"{"name":"Bob","lang":"de"}"#);
    mocks.kv.set_live(live.clone());
    let before = scans(&mocks);
    let badge = |m: &Mocks| {
        calls(&m.kv.calls)
            .iter()
            .filter(|c| *c == "TYPE leaderboard")
            .count()
    };
    let badges = badge(&mocks);
    t.valkey_watch_due_now();
    t.poll();
    settle(&mut t);
    assert_eq!(scans(&mocks), before + 1, "{:?}", calls(&mocks.kv.calls));
    assert_eq!(badge(&mocks), badges + 1, "the screen's badges read again");
    assert!(t.valkey.listed().contains(&"aaa:new".to_string()));
    assert_eq!(selected(&t).as_deref(), Some("user:1"), "kept by name");
    let d = t.valkey.base.detail.as_ref().unwrap();
    assert!(d.shown_text().contains("Bob"), "{}", d.shown_text());
    assert_eq!(d.view.cursor, 2, "the detail's place stays");
    assert_eq!(t.focus(), Focus::Detail);
    assert!(t.valkey_watching(), "still on");

    // user:1 gone: the cursor stays on its row (user:2 now).
    live.remove("user:1");
    mocks.kv.set_live(live);
    t.valkey_watch_due_now();
    t.poll();
    settle(&mut t);
    assert_eq!(scans(&mocks), before + 2);
    assert_eq!(selected(&t).as_deref(), Some("user:2"), "the same row");
}

/// A due tick while the last one's SCAN is still in flight starts no
/// request (the tick is skipped); once it answers, nothing more runs
/// until the next tick.
#[test]
fn a_tick_while_a_request_is_in_flight_starts_none() {
    // The first listings (the connect's sample, its group, then `*`).
    let hold = Arc::new(tokio::sync::Semaphore::new(3));
    let mocks = Mocks {
        kv: Arc::new(MockKv {
            scan_hold: Some(hold.clone()),
            ..MockKv::sample()
        }),
        ..Mocks::sample()
    };
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    // The first listings have their permits.
    settle(&mut t);
    all_keys(&mut t);
    let n = scans(&mocks);
    press(&mut t, KeyCode::Char('w'));
    t.valkey_watch_due_now();
    t.poll();
    assert_eq!(t.in_flight(), 1, "the tick's SCAN");
    until(&mut t, |_| scans(&mocks) == n + 1);
    // The tick's re-badging of the screen (not held) comes and goes; the
    // SCAN stays held.
    until(&mut t, |t| {
        t.in_flight() == 1
            && calls(&mocks.kv.calls)
                .iter()
                .filter(|c| *c == "TYPE leaderboard")
                .count()
                == 2
    });
    // Held: another due tick starts nothing.
    t.valkey_watch_due_now();
    t.poll();
    assert_eq!(t.in_flight(), 1, "no second request");
    assert_eq!(scans(&mocks), n + 1);
    hold.add_permits(1);
    settle(&mut t);
    assert_eq!(scans(&mocks), n + 1, "the skipped tick is not made up");
    assert_eq!(t.in_flight(), 0);
}

/// `w` again stops the watch; leaving the view stops it too; a tick of
/// no watch does nothing.
#[test]
fn w_again_or_leaving_the_view_stops_the_watch() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    press(&mut t, KeyCode::Char('w'));
    assert!(t.valkey_watching());
    press(&mut t, KeyCode::Char('w'));
    assert!(!t.valkey_watching());
    assert!(t.status_text().contains("watch off"), "{}", t.status_text());
    assert!(!screen(&mut t).contains("watch 5s"));
    let n = scans(&mocks);
    t.valkey_watch_due_now();
    t.poll();
    settle(&mut t);
    assert_eq!(scans(&mocks), n, "no watch, no tick");
    // On, then S3 in front and back: off.
    press(&mut t, KeyCode::Char('w'));
    assert!(t.valkey_watching());
    switch(&mut t, '2');
    assert!(!t.valkey_watching(), "leaving the view stops it");
    settle(&mut t);
    switch(&mut t, '1');
    assert!(!t.valkey_watching());
    assert!(!screen(&mut t).contains("watch 5s"));
}

/// `[cloud] valkey_watch_secs = 0`: `w` refuses with a status line; a
/// running watch follows a new interval and stops when the config turns
/// it off.
#[test]
fn a_zero_interval_refuses_the_watch() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    let cfg = |secs: u64| {
        let mut c = kludge_config::Config::default();
        c.cloud.valkey_watch_secs = secs;
        Arc::new(c)
    };
    t.config_changed(&cfg(2));
    press(&mut t, KeyCode::Char('w'));
    assert!(t.status_text().contains("watch: every 2s (w stops)"));
    assert!(screen(&mut t).contains("watch 2s"));
    t.config_changed(&cfg(7));
    assert!(screen(&mut t).contains("watch 7s"), "follows the config");
    t.config_changed(&cfg(0));
    assert!(!t.valkey_watching(), "0 stops a running watch");
    press(&mut t, KeyCode::Char('w'));
    assert!(!t.valkey_watching());
    assert!(
        t.status_text()
            .contains("watch is off: [cloud] valkey_watch_secs = 0"),
        "{}",
        t.status_text()
    );
}

/// The tab is not polled while another tab is in front (it opts out of
/// background polls), and the tick lives in `poll` only: a long pause
/// owes one tick, not a backlog.
#[test]
fn a_pause_owes_one_tick() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    assert!(!t.polls_in_background());
    settle(&mut t);
    press(&mut t, KeyCode::Char('w'));
    let n = scans(&mocks);
    // Not polled (another tab in front): nothing runs, however overdue.
    if let Some(w) = t.valkey.watch.as_mut() {
        w.next = Instant::now() - Duration::from_secs(60);
    }
    assert_eq!(scans(&mocks), n);
    // In front again: one tick.
    t.poll();
    settle(&mut t);
    assert_eq!(scans(&mocks), n + 1);
    let next = t.valkey.watch.unwrap().next;
    assert!(next > Instant::now(), "the next tick is ahead");
}

/// `R` in the keys re-reads the open value too (in place), with the SCAN.
#[test]
fn r_in_the_keys_rereads_the_open_value() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    all_keys(&mut t);
    for _ in 0..4 {
        press(&mut t, KeyCode::Char('j'));
    }
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    assert!(
        t.valkey
            .base
            .detail
            .as_ref()
            .unwrap()
            .shown_text()
            .contains("Ada")
    );
    press(&mut t, KeyCode::Char('['));
    assert_eq!(t.focus(), Focus::Middle);
    let mut live = mocks.kv.keys.clone();
    str_key(&mut live, "user:1", r#"{"name":"Cy"}"#);
    mocks.kv.set_live(live);
    let n = scans(&mocks);
    press(&mut t, KeyCode::Char('R'));
    settle(&mut t);
    assert_eq!(scans(&mocks), n + 1);
    let d = t.valkey.base.detail.as_ref().unwrap();
    assert!(d.shown_text().contains("Cy"), "{}", d.shown_text());
    assert_eq!(selected(&t).as_deref(), Some("user:1"));
}

/// The view's tick on explicit instants: not before the interval, once
/// at it, skipped (and moved on) while a request is in flight, one owed
/// after a long pause.
#[test]
fn the_tick_follows_its_interval() {
    let mut v = ValkeyView::default();
    // `*  all keys` chosen (a fresh view lists nothing).
    v.pattern = "*".into();
    v.ns = "*".into();
    v.merge(Outcome::KvScan {
        pattern: "*".into(),
        page: crate::valkey::ScanPage {
            cursor: crate::valkey::ScanCursor::START,
            note: None,
            keys: vec!["a".into(), "b".into()],
        },
        append: false,
    });
    let t0 = Instant::now();
    let five = Duration::from_secs(5);
    assert_eq!(v.toggle_watch(five, t0), "watch: every 5s (w stops)");
    assert!(v.mid_title().contains("watch 5s"));
    assert!(v.watch_tick(t0 + Duration::from_secs(4)).is_empty());
    let jobs = v.watch_tick(t0 + five);
    assert!(
        matches!(&jobs[..], [Job::KvScan { cursor: crate::valkey::ScanCursor::START, append: false, pattern }] if pattern == "*"),
        "one SCAN (no value open)"
    );
    assert!(v.watch_tick(t0 + five).is_empty(), "once per tick");
    v.base.loading = 1;
    assert!(v.watch_tick(t0 + 2 * five).is_empty(), "in flight: skipped");
    assert_eq!(
        v.watch.map(|w| w.next),
        Some(t0 + 3 * five),
        "the skipped tick moves on"
    );
    v.base.loading = 0;
    let late = t0 + Duration::from_secs(600);
    assert_eq!(v.watch_tick(late).len(), 1, "one owed, not a backlog");
    assert_eq!(
        v.watch,
        Some(Watch {
            every: five,
            next: late + five
        })
    );
    assert_eq!(v.toggle_watch(five, late), "watch off");
    assert!(!v.mid_title().contains("watch"));
}

/// The tick runs `R`'s code: a `.`-filtered value is read again in place
/// (through v5.7.0 the tick skipped a filtered detail), and a value
/// search's hits follow their keys through the tick's SCAN (it used to
/// skip the SCAN while hits were shown).
#[test]
fn a_tick_rereads_a_filtered_value_and_keeps_the_hits() {
    let mocks = Mocks::sample();
    let (mut t, _) = tab(&mocks, configured_env("dev"));
    settle(&mut t);
    all_keys(&mut t);
    for _ in 0..4 {
        press(&mut t, KeyCode::Char('j'));
    }
    press(&mut t, KeyCode::Enter);
    settle(&mut t);
    typ(&mut t, ".name\n");
    let shown = |t: &CloudTab| t.valkey.base.detail.as_ref().unwrap().shown_text();
    until(&mut t, |t| shown(t) == "\"Ada\"");
    press(&mut t, KeyCode::Char('['));
    press(&mut t, KeyCode::Char('w'));
    assert!(t.valkey_watching());
    // A value search: the keys whose value holds "ada" (case folded).
    typ(&mut t, "?ada\n");
    settle(&mut t);
    let hits = t.valkey.listed();
    assert!(hits.contains(&"user:1".to_string()), "{hits:?}");
    let mut live = mocks.kv.keys.clone();
    str_key(&mut live, "user:1", r#"{"name":"Ada B","lang":"de"}"#);
    str_key(&mut live, "aaa:new", "no match");
    mocks.kv.set_live(live);
    let n = scans(&mocks);
    t.valkey_watch_due_now();
    t.poll();
    settle(&mut t);
    assert_eq!(scans(&mocks), n + 1, "the tick's SCAN with hits shown");
    assert_eq!(t.valkey.listed(), hits, "the hits, by key");
    until(&mut t, |t| shown(t) == "\"Ada B\"");
    assert!(t.valkey.base.detail.as_ref().is_some_and(|d| !d.loading));
}
