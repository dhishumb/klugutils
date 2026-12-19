//! An app's output never holds issei's memory hostage: a line is kept
//! up to 64 KiB (marked when cut, its secret masked where issei masks),
//! and a reader that stops reading a headless `launch --json` costs a
//! bounded queue - the lines that did not fit are counted and said,
//! and every event that is not a line still comes, in order.

use crate::common::*;

/// The marker `launch::child::truncated` ends a cut line with.
const CUT: &str = "… [truncated: ";

/// A line of over a MiB: the `output` event carries its first 64 KiB
/// and the marker; the `fail` event's tail shows it with the password,
/// cut in its middle by the cap, masked up to the marker.
#[test]
fn a_very_long_line_is_cut_at_64_kib_with_its_secret_still_masked() {
    let h = Home::new("long-line");
    let _acme = Acme::with(&h, Behaves::Serves, Behaves::LongLine);
    let mut l = h.launch(&["acme", "--json"]);
    l.wait_type("down");
    assert_eq!(l.wait(), Some(1));
    let events = l.events();
    let long = events
        .iter()
        .filter(|e| e["type"] == "output" && e["app"] == "worker")
        .filter_map(|e| e["line"].as_str())
        .find(|l| l.starts_with("xxxx"))
        .expect("the long line's output event");
    assert!(
        long.len() <= 64 * 1024 + 64,
        "the line is {} bytes: not cut at 64 KiB",
        long.len()
    );
    assert!(
        long.contains(CUT) && long.ends_with(" more bytes]"),
        "{}",
        &long[long.len() - 80..]
    );
    // The fail event's tail: the cut secret masked up to the marker.
    let fail = events
        .iter()
        .find(|e| e["type"] == "fail" && e["app"] == "worker")
        .expect("worker's fail event");
    let tail: Vec<&str> = fail["tail"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    let cut = tail
        .iter()
        .find(|l| l.starts_with("xxxx"))
        .expect("the long line in the tail");
    let at = cut.find(CUT).unwrap();
    assert!(
        cut[..at].ends_with("********"),
        "{}",
        &cut[at.saturating_sub(40)..]
    );
    assert!(!cut.contains(&PASSWORD[..4]), "a piece of the password");
    assert_eq!(tail.last(), Some(&"worker: that was long, giving up"));
    drop(l);
    h.finish();
}

/// A `launch --json` reader that stops reading while an app prints half
/// a million lines: issei's memory stays bounded; once the reader reads
/// again, every event that is not a line is there in order, and the
/// lines that are missing are counted in the worker's own output.
#[test]
fn a_flood_with_a_stalled_json_reader_stays_bounded_and_keeps_every_event() {
    let h = Home::new("flood");
    let _acme = Acme::with(&h, Behaves::Serves, Behaves::Floods);
    let mut l = h.launch_stalled(&["acme", "--json"]);
    let flooded = h.path("flooded");
    assert!(
        poll_until(START, || flooded.exists()),
        "the worker never finished its flood\nstderr:\n{}",
        l.stderr()
    );
    // What issei holds once the whole flood was read from the worker.
    let mut most = 0;
    poll_until(ms(500), || {
        most = most.max(l.rss_kib());
        false
    });
    eprintln!("issei held at most {most} KiB while its reader was stalled");
    assert!(
        most < 80 * 1024,
        "issei held {most} KiB while its reader was stalled"
    );
    l.resume();
    l.wait_type("all_up");
    l.term();
    l.wait_type("down");
    let out = l.stdout_events();
    // Every line of the worker either arrived or is counted.
    let (mut lines, mut dropped) = (0usize, 0usize);
    for e in out
        .iter()
        .filter(|e| e["type"] == "output" && e["app"] == "worker")
    {
        let line = e["line"].as_str().unwrap();
        match line
            .strip_prefix("issei: ")
            .and_then(|r| r.split_once(" line"))
            .and_then(|(n, _)| n.parse::<usize>().ok())
        {
            Some(n) => dropped += n,
            None => lines += 1,
        }
    }
    assert!(
        dropped > 0,
        "the reader stalled: lines must have been dropped"
    );
    // The flood, then `serving` and `issei fake listen`'s two lines.
    assert_eq!(
        lines + dropped,
        FLOOD + 3,
        "{lines} shown, {dropped} counted"
    );
    // Every event that is not a line, in order.
    let kinds: Vec<String> = out
        .iter()
        .filter(|e| e["type"] != "output")
        .map(|e| match e["app"].as_str() {
            Some(a) => format!("{} {a}", e["type"].as_str().unwrap()),
            None => e["type"].as_str().unwrap().to_string(),
        })
        .collect();
    let at = |k: &str| {
        kinds
            .iter()
            .position(|x| x == k)
            .unwrap_or_else(|| panic!("no {k}: {kinds:?}"))
    };
    for app in ["api", "worker"] {
        assert!(at("planned") < at(&format!("env {app}")), "{kinds:?}");
        assert!(at(&format!("env {app}")) < at(&format!("spawned {app}")));
        assert!(at(&format!("spawned {app}")) < at(&format!("up {app}")));
        assert!(at(&format!("up {app}")) < at("all_up"));
    }
    assert!(at("all_up") < at("stopping") && at("stopping") < at("teardown"));
    assert_eq!(kinds.last().map(String::as_str), Some("down"), "{kinds:?}");
    // The events file has the same events in the same order.
    let file: Vec<String> = l
        .events()
        .iter()
        .filter(|e| e["type"] != "output")
        .map(|e| match e["app"].as_str() {
            Some(a) => format!("{} {a}", e["type"].as_str().unwrap()),
            None => e["type"].as_str().unwrap().to_string(),
        })
        .collect();
    assert_eq!(file, kinds);
    groups_gone(&l.spawned());
    drop(l);
    h.finish();
}
