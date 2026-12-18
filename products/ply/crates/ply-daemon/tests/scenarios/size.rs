//! The size a program in a pane sees: what `stty size` says inside it,
//! against what the window was told.

use crate::common::*;
use crate::window::Window;

/// The Ply half of the "quarter-size" bug: a pane `ply run` started
/// before any window was open must take the window's size when one
/// attaches, and follow it when it is resized or split - the program
/// inside gets SIGWINCH and `stty size` says the size the window lays the
/// pane out at. A program that kept the size it started at draws into a
/// corner of its pane.
#[test]
fn a_pane_started_with_no_window_takes_the_windows_size() {
    let p = Ply::started("size");
    let winch = p.script(
        "winch",
        "out=\"$1\"\nreport() { stty size >> \"$out\"; }\ntrap report WINCH\nreport\n\
         while :; do sleep 1 & wait $!; done\n",
    );
    let sizes = p.arg("sizes");
    let id = p.run(
        "sz",
        &["--new", "--tab", "--tiling", "manual"],
        &[&winch, &sizes],
    );
    wait_for("the program's first size", REACT, || {
        !p.read("sizes").is_empty()
    });
    let last = || {
        p.read("sizes")
            .lines()
            .last()
            .unwrap_or_default()
            .to_string()
    };
    let first = last();

    // What the program sees must be what the window was told, each time.
    let follows = |w: &Window, what: &str| {
        let (rows, cols) = w.wait(what, REACT, |h| {
            h.sizes.get(&ply_protocol::PaneId(id)).copied()
        });
        let want = format!("{rows} {cols}");
        wait_for(&format!("{what}: the program to see {want}"), REACT, || {
            last() == want
        });
        (rows, cols)
    };

    let w = Window::attach(&p, "sz", 120, 40);
    assert_eq!(
        follows(&w, "the size on attach"),
        (40, 120),
        "started at {first}"
    );

    w.resize(100, 30);
    w.wait("the resize", REACT, |h| {
        (h.sizes.get(&ply_protocol::PaneId(id)) == Some(&(30, 100))).then_some(())
    });
    assert_eq!(follows(&w, "the size after a resize"), (30, 100));

    // A split beside it takes half: the program narrows too.
    let waiter = p.waiter();
    p.run("sz", &["--split", "right"], &[&waiter, &p.arg("go")]);
    w.wait("the split", REACT, |h| {
        h.sizes
            .get(&ply_protocol::PaneId(id))
            .is_some_and(|s| s.1 < 100)
            .then_some(())
    });
    let (rows, cols) = follows(&w, "the size after a split");
    assert!(rows == 30 && (48..=50).contains(&cols), "{rows}x{cols}");
    drop(w);
    p.touch("go");
    p.finish();
}
