//! Which notices plyd sends a window, and which it holds back. Nothing
//! here reaches the desktop: a `Notice` is a message to the stand-in
//! window, which only keeps it.

use crate::common::*;
use crate::window::Window;
use ply_protocol::{Mark, NoticeKind, PaneId};

/// `bin/bell <cue>...`: for each cue file in turn, wait for it, ring the
/// bell and then set the pane's title to `rang-<n>` - `ply ls --json`
/// shows the title once plyd has read past the bell.
fn bell(p: &Ply) -> String {
    p.script(
        "bell",
        "n=0\nfor f in \"$@\"; do\n  while [ ! -e \"$f\" ]; do sleep 0.05; done\n  n=$((n+1))\n  \
         printf '\\a\\033]2;rang-%s\\007' \"$n\"\ndone\nwhile :; do sleep 1; done\n",
    )
}

/// Wait until plyd has read pane `id`'s `n`th bell.
#[track_caller]
fn rang(p: &Ply, id: u64, n: u32) {
    let want = format!("rang-{n}");
    wait_for(&format!("pane {id}'s bell {n} read by plyd"), REACT, || {
        pane(&p.ls(), id).is_some_and(|(_, _, info)| info["title"] == want.as_str())
    });
}

/// A program asking for attention in the pane a focused window shows
/// gets nothing - no notice, no mark: the user is looking at it. The same
/// in a session the window is not on is a notice for that window, and a
/// mark; and once the window loses the keyboard, its own pane's next bell
/// is one too.
#[test]
fn a_bell_in_the_pane_a_focused_window_shows_is_held_back() {
    let p = Ply::started("held_back");
    let bell = bell(&p);
    let here = p.run("here", &["--new"], &[&bell, &p.arg("h1"), &p.arg("h2")]);
    let away = p.run("away", &["--new"], &[&bell, &p.arg("a1")]);
    let w = Window::attach(&p, "here", 100, 30);
    w.focus(true);

    p.touch("h1");
    rang(&p, here, 1);
    p.touch("a1");
    let n = w.wait("away's notice", REACT, |h| {
        h.notices.iter().find(|n| n.pane == PaneId(away)).cloned()
    });
    assert_eq!(n.session, "away");
    assert_eq!(
        n.kind,
        NoticeKind::Attention {
            title: String::new(),
            body: String::new()
        }
    );
    w.wait("away's mark", REACT, |h| {
        h.marks
            .iter()
            .any(|m| m.pane == PaneId(away) && m.mark == Mark::Attention)
            .then_some(())
    });
    w.heard(|h| {
        assert_eq!(h.notices_for(here), 0, "the pane in front: {:?}", h.notices);
        assert!(
            !h.marks.iter().any(|m| m.pane == PaneId(here)),
            "{:?}",
            h.marks
        );
    });

    // Ply in the background: the pane it shows is not being looked at.
    w.focus(false);
    p.touch("h2");
    w.wait("here's notice, unfocused", REACT, |h| {
        (h.notices_for(here) == 1).then_some(())
    });
    drop(w);
    p.finish();
}

/// A bell while no window is open marks the pane and must leave its next
/// notice free (3.26.0): the first bell after a window opens goes up.
/// Before, the bell with nobody to show it to started the pane's 10 s
/// clock anyway, and the one the window should have shown was dropped.
#[test]
fn a_bell_with_no_window_open_leaves_the_next_notice_free() {
    let p = Ply::started("no_window_bell");
    let bell = bell(&p);
    let away = p.run("away", &["--new"], &[&bell, &p.arg("a1"), &p.arg("a2")]);
    p.touch("a1");
    rang(&p, away, 1);

    let w = Window::attach(&p, "here", 100, 30);
    w.focus(true);
    w.wait("the mark made with no window open", REACT, |h| {
        h.marks
            .iter()
            .any(|m| m.pane == PaneId(away) && m.mark == Mark::Attention)
            .then_some(())
    });
    assert_eq!(
        w.heard(|h| h.notices.len()),
        0,
        "a notice from before it opened"
    );
    p.touch("a2");
    w.wait("the first bell after the window opened", REACT, |h| {
        (h.notices_for(away) == 1).then_some(())
    });
    drop(w);
    p.finish();
}
