//! An app that fails while starting: shown as failed, in its own words
//! with its secret masked, and the launch stops the others - issei
//! brings a set of apps up "together or not at all" (README), so that
//! is the design, not a side effect.

use crate::common::*;

/// Reported in 6.0.0: a failed CLI launch did not say, last, which app
/// failed and why. Now the last stderr line is `issei: <app> failed, so
/// the launch stopped: <reason>`, the `fail` event carries the app's
/// last lines with its secret masked (5.0.0), and the app that was
/// fine is stopped with its files put back.
#[test]
fn a_failing_app_is_named_last_and_the_launch_stops_the_others() {
    let h = Home::new("fail-cli");
    let acme = Acme::with(&h, Behaves::Serves, Behaves::Fails);
    let before = acme.files();
    let mut l = h.launch(&["acme"]);
    let down = l.wait_type("down");
    assert_eq!(l.wait(), Some(1));
    assert_eq!(down["restored"], 2);

    let err = l.stderr();
    assert_eq!(
        err.trim_end().lines().last(),
        Some("issei: worker failed, so the launch stopped: service exited (code 3)"),
        "stderr:\n{err}"
    );
    let events = l.events();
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
    assert_eq!(
        tail,
        [
            "worker: connecting to db.dit.example.test as app:********",
            "worker: refused, giving up"
        ]
    );
    // The app that was fine is stopped, by issei (a teardown naming the
    // culprit), and nothing of the run is left.
    let teardown = events.iter().find(|e| e["type"] == "teardown").unwrap();
    assert_eq!(teardown["culprits"], serde_json::json!(["worker"]));
    groups_gone(&l.spawned());
    assert_eq!(acme.files(), before);
    drop(l);
    h.finish();
}

/// An app that dies after every app is up (killed from outside) is
/// reported as failed by name, and the launch - a set that runs
/// together - stops the rest and puts their files back.
#[test]
fn an_app_that_dies_after_all_are_up_is_named_and_the_set_is_stopped() {
    let h = Home::new("fail-later");
    let acme = Acme::new(&h);
    let before = acme.files();
    let mut l = h.launch(&["acme"]);
    l.wait_type("all_up");
    let spawned = l.spawned();
    let worker = spawned.iter().find(|(a, _)| a == "worker").unwrap().1;
    procs::signal_group(worker, klug_scenario::libc::SIGKILL);
    let fail = l.wait_event("worker's fail", |e| {
        e["type"] == "fail" && e["app"] == "worker"
    });
    assert!(
        fail["reason"].as_str().unwrap_or("").contains("exited"),
        "{fail}"
    );
    l.wait_type("down");
    assert_eq!(l.wait(), Some(1));
    groups_gone(&spawned);
    assert_eq!(acme.files(), before);
    assert!(
        l.stderr()
            .contains("issei: worker failed, so the launch stopped"),
        "{}",
        l.stderr()
    );
    drop(l);
    h.finish();
}

/// Reported in 5.0.0: a failed start in the TUI showed only issei's
/// one-line reason. It shows the app's own last lines under it, its
/// secret values masked - on every frame, not only the last.
#[test]
fn a_failed_start_in_the_tui_shows_the_app_s_own_lines_with_the_secret_masked() {
    let h = Home::new("fail-tui");
    let acme = Acme::with(&h, Behaves::Serves, Behaves::Fails);
    let before = acme.files();
    let t = h.tui(36, 120);
    t.watch(PASSWORD);
    wait_ready(&t);
    t.keys(&["2"]);
    t.wait_text("apps of acme", REACT);
    t.keys(&[TAB]);
    t.wait_text("Enter run", REACT);
    t.keys(&[DOWN, ENTER]);
    t.wait_text("refused, giving up", REACT);
    t.wait_text("as app:********", REACT);
    // The exit is its own event after the lines: a frame may show the
    // lines before it.
    t.wait_text("service exited (code 3)", REACT);
    assert!(!t.seen(PASSWORD), "the password was drawn");
    t.keys(&["q"]);
    let mut t = t;
    assert_eq!(t.wait_exit(REACT), Some(0), "{}", t.failure("quit"));
    assert_eq!(acme.files(), before);
    drop(t);
    h.finish();
}
