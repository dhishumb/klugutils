//! Undo and redo as vim has them: a new change ends the redo history
//! (the memory rule's undo pass, which also gave undo a byte budget).

use crate::common::*;

/// The editor is in `mode` and its line reads `line` exactly (`base` is
/// not `base one`): every step waits on state the step itself made, never
/// on a screen the step before already showed.
fn at(t: &Term, mode: &str, line: &str) {
    t.wait_until(&format!("{mode} on `{line}`"), REACT, |s| {
        let text = ["base one", "base two"]
            .into_iter()
            .find(|l| s.contains(l))
            .unwrap_or("base");
        s.contains(mode) && s.contains("base") && text == line
    });
}

/// `u`, then `i Esc` with no change, then `U` still redoes; but `u`, a
/// new edit, then `U` keeps the new edit. Before, `U` put the replaced
/// branch back (`base one` on disk instead of `base two`).
#[test]
fn a_new_change_ends_the_redo_history() {
    let s = started("redo");
    let f = s.write("home/note.txt", "base\n");
    let mut t = s.client(&[f.to_str().unwrap()], &s.path("home"), 24, 80);
    t.wait_text("base", START);
    t.keys(&["A"]);
    at(&t, "INSERT", "base");
    t.type_text(" one");
    t.keys(&[ESC]);
    at(&t, "NORMAL", "base one");
    // Undo, enter and leave insert without a change, redo: vim redoes.
    t.keys(&["u"]);
    at(&t, "NORMAL", "base");
    t.keys(&["i"]);
    at(&t, "INSERT", "base");
    t.keys(&[ESC]);
    at(&t, "NORMAL", "base");
    t.keys(&["U"]);
    at(&t, "NORMAL", "base one");
    // Undo, then a new change: the redo history ends with it.
    t.keys(&["u"]);
    at(&t, "NORMAL", "base");
    t.keys(&["A"]);
    at(&t, "INSERT", "base");
    t.type_text(" two");
    t.keys(&[ESC]);
    at(&t, "NORMAL", "base two");
    t.keys(&["U"]);
    t.type_text(":wq");
    t.keys(&[ENTER]);
    assert_eq!(
        t.wait_exit(REACT),
        Some(0),
        "{}",
        t.failure(":wq ends the edit session with 0")
    );
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "base two\n",
        "U after a new change must not bring the replaced text back"
    );
    drop(t);
    s.finish();
}
