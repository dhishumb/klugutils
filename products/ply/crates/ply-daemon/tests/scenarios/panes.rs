//! A pane `ply run` started, through its life: focused again, closed,
//! its program ending with and without `--keep`.

use crate::common::*;
use crate::window::Window;
use ply_protocol::{ClientMsg, PaneId};

/// `ply close-pane` closes a pane the way closing a terminal does: SIGHUP
/// to its foreground job as well as its own process (2.7.0), so a program
/// that tidies up on hangup gets to, even under `ply run --keep`'s
/// wrapper, which makes it a job of its own. `--session` and `--title`
/// that don't match refuse and signal nothing.
#[test]
fn close_pane_hangs_up_the_job_and_checks_what_it_closes() {
    let p = Ply::started("close_pane");
    let tidy = p.script(
        "tidy",
        "trap 'echo tidied > \"$1\"; exit 0' HUP\necho > \"$1.ready\"\nwhile :; do sleep 1; done\n",
    );
    let done = p.arg("tidied");
    let id = p.run(
        "c",
        &["--new", "--keep", "--title", "tidy"],
        &[&tidy, &done],
    );
    let id = id.to_string();
    wait_for("the program's trap set", REACT, || {
        p.path("tidied.ready").exists()
    });

    let e = p.refused(&["close-pane", &id, "--session", "other"]);
    assert!(
        e.contains(&format!("pane {id} is in session c, not other")),
        "{e}"
    );
    let e = p.refused(&["close-pane", &id, "--title", "web"]);
    assert!(e.contains("is named \"tidy\", not \"web\""), "{e}");
    let e = p.refused(&["close-pane", "999"]);
    assert!(e.contains("no such pane: 999"), "{e}");
    assert!(
        !p.path("tidied").exists(),
        "a refused close signalled the pane"
    );

    p.ok(&["close-pane", &id, "--session", "c", "--title", "tidy"]);
    // Within the 5 s grace before SIGKILL: the hangup itself did it.
    wait_for("the program tidied up on SIGHUP", secs(4), || {
        p.read("tidied").contains("tidied")
    });
    wait_for("the pane gone", REACT, || {
        pane(&p.ls(), id.parse().unwrap()).is_none()
    });
    p.finish();
}

/// `ply focus-pane` takes the window on the pane's session to it: the
/// pane's tab active, the pane focused, the window raised; `--json` says
/// where. A label that doesn't match changes nothing.
#[test]
fn focus_pane_takes_the_window_back_to_a_running_pane() {
    let p = Ply::started("focus_pane");
    let waiter = p.waiter();
    let go = p.arg("go");
    let first = p.run("f", &["--new", "--title", "first"], &[&waiter, &go]);
    let second = p.run("f", &[], &[&waiter, &go]);
    let w = Window::attach(&p, "f", 100, 30);
    w.wait("the window on the second tab", REACT, |h| {
        (h.front() == Some((1, second))).then_some(())
    });
    let raised = w.heard(|h| h.raised);

    let e = p.refused(&[
        "focus-pane",
        &first.to_string(),
        "--no-window",
        "--title",
        "web",
    ]);
    assert!(e.contains("is named \"first\", not \"web\""), "{e}");
    let v = p.json(&[
        "focus-pane",
        &first.to_string(),
        "--no-window",
        "--session",
        "f",
        "--json",
    ]);
    assert_eq!(
        v,
        serde_json::json!({"session": "f", "pane": first, "tab": 0})
    );
    w.wait("the window on the first tab", REACT, |h| {
        (h.front() == Some((0, first))).then_some(())
    });
    w.wait("the window raised", REACT, |h| {
        (h.raised > raised).then_some(())
    });
    drop(w);
    p.touch("go");
    p.finish();
}

/// The tab a `ply run` opened goes back to the tab the window was on when
/// it closes (3.29.0), not to the one that slides into its place: a
/// window on tab 0 of 3 is taken to the run's tab 3, and is on tab 0
/// again when the command ends. While it is focused, its session's
/// `focused_at` in `ply ls --json` is set (0 before any focus).
#[test]
fn a_run_tab_that_ends_goes_back_to_the_tab_the_window_was_on() {
    let p = Ply::started("go_back");
    let waiter = p.waiter();
    let never = p.arg("never");
    let a = p.run("work", &["--new"], &[&waiter, &never]);
    p.run("work", &[], &[&waiter, &never]);
    let c = p.run("work", &[], &[&waiter, &never]);
    let w = Window::attach(&p, "work", 100, 30);
    w.wait("on the last tab", REACT, |h| {
        (h.front() == Some((2, c))).then_some(())
    });
    assert_eq!(session(&p.ls(), "work").unwrap()["focused_at"], 0);
    w.focus(true);
    let at = session(&p.ls(), "work").unwrap()["focused_at"]
        .as_u64()
        .unwrap();
    assert!(at > 0, "focused_at still 0 with the window focused");

    p.ok(&["focus-pane", &a.to_string(), "--no-window"]);
    w.wait("on tab 0", REACT, |h| {
        (h.front() == Some((0, a))).then_some(())
    });

    let run = p.run("work", &[], &[&waiter, &p.arg("go")]);
    w.wait("on the run's tab", REACT, |h| {
        (h.front() == Some((3, run))).then_some(())
    });
    p.touch("go");
    w.wait("back on tab 0, not tab 2", REACT, |h| {
        (h.tabs().len() == 3 && h.front().is_some_and(|f| f.1 != run)).then_some(())
    });
    assert_eq!(
        w.heard(|h| h.front()),
        Some((0, a)),
        "the window went elsewhere"
    );
    drop(w);
    p.finish();
}

/// `ply run --keep` holds the pane after the command exits, on its last
/// output and a `[... exited N — press any key to close]` line, and a key
/// closes it.
#[test]
fn keep_holds_the_pane_until_a_key() {
    let p = Ply::started("keep");
    let id = p.run(
        "k",
        &["--new", "--keep"],
        &["/bin/sh", "-c", "printf 'PLY%s\\n' OUT; exit 3"],
    );
    let w = Window::attach(&p, "k", 100, 30);
    w.wait_text(id, "PLYOUT");
    w.wait_text(id, "[sh exited 3 — press any key to close]");
    assert!(pane(&p.ls(), id).is_some(), "the pane went without a key");
    p.ok(&["send", "-n", "k", "x"]);
    w.wait("the session ended", REACT, |h| {
        h.deleted.contains(&"k".to_string()).then_some(())
    });
    drop(w);
    p.finish();
}

/// A session's only command ending ends the session (3.16.1): the window
/// on it is told (`SessionDeleted`, it closes) and `ply ls --json` no
/// longer lists it as running. Before, plyd kept the dead pane: the
/// window stayed open on nothing and `ply ls` listed the session.
#[test]
fn a_sessions_last_command_ending_ends_the_session() {
    let p = Ply::started("session_end");
    let waiter = p.waiter();
    p.run("gone", &["--new"], &[&waiter, &p.arg("go"), "4"]);
    let w = Window::attach(&p, "gone", 100, 30);
    p.touch("go");
    w.wait("the session ended", REACT, |h| {
        h.deleted.contains(&"gone".to_string()).then_some(())
    });
    let ls = p.ls();
    assert!(
        session(&ls, "gone").is_none_or(|s| s["live"] == false),
        "still running: {ls}"
    );
    drop(w);
    p.finish();
}

/// `ply delete` of a live session lets go of everything it held:
/// its programs end, a window on it is told (`SessionDeleted`, it closes)
/// and plyd closes every one of its terminals, even while that window is
/// still connected. Before, the session's supervisor waited forever for
/// the last pane to leave, holding the session and with it that pane's
/// pty master and its whole scrollback: one per delete, for plyd's life.
/// Another session's terminals are untouched.
#[test]
fn deleting_a_live_session_closes_all_of_its_terminals() {
    let p = Ply::started("delete_frees");
    let linger = p.linger();
    p.run("kept", &["--new"], &[&linger]);
    let plyd = p.daemon_pid();
    let base = pty_masters(plyd);
    assert!(base > 0, "the kept session's pane holds no pty master?");

    let first = p.run("gone", &["--new"], &[&linger]);
    let second = p.run("gone", &["--split", "right"], &[&linger]);
    p.run("gone", &[], &[&linger]);
    let w = Window::attach(&p, "gone", 100, 30);
    w.wait("both splits in the front tab", REACT, |h| {
        h.tabs()
            .iter()
            .any(|t| t.contains(&first) && t.contains(&second))
            .then_some(())
    });
    let with_gone = pty_masters(plyd);
    assert!(
        with_gone > base,
        "gone's three panes: {with_gone} masters vs {base}"
    );

    p.ok(&["delete", "gone"]);
    // The window is still connected: what plyd frees must not wait for it.
    let freed = poll_until(REACT, || pty_masters(plyd) == base);
    assert!(
        freed,
        "plyd still holds {} pty masters after the delete, {base} before the session",
        pty_masters(plyd)
    );
    w.wait("the session deleted", REACT, |h| {
        h.deleted.contains(&"gone".to_string()).then_some(())
    });
    let ls = p.ls();
    assert!(session(&ls, "gone").is_none(), "{ls}");
    assert!(
        session(&ls, "kept").is_some_and(|s| s["live"] == true),
        "{ls}"
    );
    drop(w);
    p.finish();
}

/// A tab with synchronized input types into every pane, but a mouse or
/// focus report belongs to the one pane that asked for it (3.29.2): a
/// shell beside a mouse-reporting program printed every mouse move as
/// text (`[<35;120;40M`) while sync was on. `SendInput` reaches both
/// panes; `SendReport` reaches only its own.
#[test]
fn a_report_reaches_its_own_pane_only_in_a_synchronized_tab() {
    let p = Ply::started("sync_report");
    let echoer = p.script("echoer", "while read x; do printf 'GOT%s\\n' \"$x\"; done");
    let first = p.run("s", &["--new"], &[&echoer]);
    let second = p.run("s", &["--split", "right"], &[&echoer]);
    let w = Window::attach(&p, "s", 120, 30);
    w.wait("both panes in the front tab", REACT, |h| {
        h.tabs()
            .iter()
            .any(|t| t.contains(&first) && t.contains(&second))
            .then_some(())
    });
    w.send(&ClientMsg::ToggleSync);
    w.sync();

    let typed = |bytes: &str| ClientMsg::SendInput {
        pane: PaneId(first),
        bytes: bytes.as_bytes().to_vec(),
    };
    w.send(&typed("one\r"));
    w.wait_text(first, "GOTone");
    w.wait_text(second, "GOTone");

    w.send(&ClientMsg::SendReport {
        pane: PaneId(first),
        bytes: b"two\r".to_vec(),
    });
    w.wait_text(first, "GOTtwo");
    // Typed after the report: once the second pane shows it, the report
    // would have arrived there too.
    w.send(&typed("three\r"));
    w.wait_text(first, "GOTthree");
    w.wait_text(second, "GOTthree");
    let other = w.heard(|h| h.text(second));
    assert!(
        !other.contains("two"),
        "the report reached the other pane: {other:?}"
    );

    drop(w);
    p.finish();
}
