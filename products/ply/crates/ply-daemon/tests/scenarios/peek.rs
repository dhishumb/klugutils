//! The peek (`⌘g p`): another tab's pane looked at, and sent one line,
//! from the tab you are in. The stand-in window sends what the window's
//! peek sends: `ClientMsg::Peek` for the pane it shows, `SendInputTo`
//! for the line.

use crate::common::*;
use crate::window::Window;
use ply_protocol::{ClientMsg, Mark, PaneId};

/// Two tabs, both synchronized. The pane peeked at in the other tab has
/// a mark that stays while the window is in the background and goes once
/// it has the keyboard with the peek up; a line sent from the peek reaches
/// that pane alone, not the pane beside it in its synchronized tab nor
/// the one in front; and the front tab, its focus and every pane's size
/// are as they were.
#[test]
fn a_peek_clears_the_mark_and_its_line_reaches_that_pane_only() {
    let p = Ply::started("peek");
    let echoer = p.script(
        "echoer",
        "while read x; do printf 'PLYgot-%s\\n' \"$x\"; done",
    );
    // Rings once its cue appears, then echoes as the others do.
    let asker = p.script(
        "asker",
        "while [ ! -e \"$1\" ]; do sleep 0.05; done\nprintf '\\a\\033]2;asked\\007'\n\
         while read x; do printf 'PLYgot-%s\\n' \"$x\"; done",
    );
    let front = p.run("s", &["--new"], &[&echoer]);
    let asking = p.run("s", &[], &[&asker, &p.arg("cue")]);
    let beside = p.run(
        "s",
        &["--split", "right", "--at", &asking.to_string()],
        &[&echoer],
    );
    let w = Window::attach(&p, "s", 120, 30);
    w.wait("two tabs", REACT, |h| {
        let t = h.tabs();
        (t.len() == 2 && t[1].contains(&asking) && t[1].contains(&beside)).then_some(())
    });
    // Both tabs synchronized, the first in front.
    for tab in [1, 0] {
        w.send(&ClientMsg::FocusWindow { index: tab });
        w.send(&ClientMsg::ToggleSync);
    }
    w.sync();
    w.wait("the first tab in front", REACT, |h| {
        (h.front() == Some((0, front))).then_some(())
    });
    let sizes = w.heard(|h| h.sizes.clone());

    // In the background, the other tab's pane asks.
    w.focus(false);
    p.touch("cue");
    let marked = |h: &crate::window::Heard| {
        h.marks
            .iter()
            .any(|m| m.pane == PaneId(asking) && m.mark == Mark::Attention)
    };
    w.wait("the asking pane's mark", REACT, |h| marked(h).then_some(()));

    // Peeked at by a window in the background: nobody is looking.
    w.send(&ClientMsg::Peek {
        pane: Some(PaneId(asking)),
    });
    w.sync();
    w.sync();
    assert!(w.heard(marked), "a background window's peek cleared it");

    // The window comes forward with the peek up: seen.
    w.focus(true);
    w.wait("the mark cleared by the peek", REACT, |h| {
        (!marked(h)).then_some(())
    });

    // The line, to the peeked pane alone.
    w.send(&ClientMsg::SendInputTo {
        session: "s".into(),
        pane: Some(PaneId(asking)),
        bytes: b"hello\r".to_vec(),
    });
    w.wait_text(asking, "PLYgot-hello");
    // Sent after it to the other two: once they show it, the line would
    // have arrived there too.
    for pane in [front, beside] {
        w.send(&ClientMsg::SendInputTo {
            session: "s".into(),
            pane: Some(PaneId(pane)),
            bytes: b"after\r".to_vec(),
        });
        w.wait_text(pane, "PLYgot-after");
    }
    for pane in [front, beside] {
        let text = w.heard(|h| h.text(pane));
        assert!(
            !text.contains("hello"),
            "the peek's line reached pane {pane}: {text:?}"
        );
    }
    w.heard(|h| {
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        assert_eq!(h.front(), Some((0, front)), "the front tab moved");
        assert_eq!(h.sizes, sizes, "a pane was resized");
    });

    w.send(&ClientMsg::Peek { pane: None });
    drop(w);
    p.finish();
}
