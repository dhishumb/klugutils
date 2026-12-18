//! Basic promises: an edit is saved, quitting gives the terminal back,
//! help opens and closes, two terminals share a file's text and a session
//! outlives its terminal.

use crate::common::*;
use std::time::Instant;

/// The id of the one detached session holding a buffer, from `kludge
/// --list` (asked again every 50 ms: the server notices a terminal gone
/// a moment after it goes).
fn detached_session(s: &Scratch) -> String {
    let deadline = Instant::now() + REACT;
    loop {
        let text = String::from_utf8_lossy(&s.kludge(&["--list"]).stdout).to_string();
        let row = text.lines().find(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            w.get(1) == Some(&"detached") && w.get(2) == Some(&"1")
        });
        if let Some(id) = row.and_then(|l| l.split_whitespace().next()) {
            return id.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "no detached session with one buffer in:\n{text}"
        );
        std::thread::sleep(ms(50));
    }
}

#[test]
fn an_edit_written_with_wq_is_on_disk_and_the_client_exits_0() {
    let s = started("save");
    let f = s.write("home/note.txt", "first line\n");
    let mut t = s.client(&[f.to_str().unwrap()], &s.path("home"), 24, 80);
    t.wait_text("first line", START);
    t.keys(&["i"]);
    t.type_text("hello ");
    t.keys(&[ESC]);
    t.wait_text("hello first line", REACT);
    t.type_text(":wq");
    t.keys(&[ENTER]);
    assert_eq!(
        t.wait_exit(REACT),
        Some(0),
        "{}",
        t.failure(":wq ends the edit session with 0")
    );
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello first line\n");
    drop(t);
    s.finish();
}

#[test]
fn quitting_gives_the_terminal_back_cooked_on_the_main_screen() {
    let s = started("quit");
    let f = s.write("home/note.txt", "first line\n");
    let mut t = s.client(&[f.to_str().unwrap()], &s.path("home"), 24, 80);
    t.wait_text("first line", START);
    assert!(
        t.shot().alternate_screen() && t.tty_modes().is_raw(),
        "{}",
        t.failure("raw, alternate screen")
    );
    t.type_text(":q");
    t.keys(&[ENTER]);
    assert_eq!(
        t.wait_exit(REACT),
        Some(0),
        "{}",
        t.failure(":q ends the edit session")
    );
    let modes = t.tty_modes();
    assert!(
        modes.echo && modes.canonical,
        "{}",
        t.failure("the tty back in cooked mode with echo")
    );
    assert!(
        !t.shot().alternate_screen(),
        "{}",
        t.failure("back on the main screen")
    );
    drop(t);
    s.finish();
}

#[test]
fn the_help_overlay_opens_and_closes() {
    let s = started("help");
    let t = s.client(&[], &s.path("home"), 30, 110);
    wait_ready(&t);
    t.keys(&[SPACE, "?"]);
    t.wait_text("keybindings", REACT);
    t.keys(&[ESC]);
    t.wait_until("the help closed", REACT, |s| {
        !s.contains("keybindings") && s.contains(READY)
    });
    drop(t);
    s.finish();
}

#[test]
fn a_second_terminal_sees_the_same_text_and_a_session_outlives_its_terminal() {
    let s = started("two-clients");
    let proj = project(&s);
    let f = proj.join("README.txt");
    let open = |t: &Term| {
        wait_ready(t);
        t.type_text(&format!(":e {}", f.display()));
        t.keys(&[ENTER]);
        t.wait_text("readme", REACT);
    };
    // A types without saving.
    let a = s.client(&[], &proj, 24, 80);
    open(&a);
    a.keys(&["i"]);
    a.type_text("unsaved ");
    a.keys(&[ESC]);
    a.wait_text("unsaved readme", REACT);
    // B, another terminal (its own session), opens the file: A's text.
    let b = s.client(&[], &proj, 24, 80);
    open(&b);
    b.wait_text("unsaved readme", REACT);
    drop(b);
    // B's session ended for good (A is still attached): the one left
    // detached below is A's.
    let deadline = Instant::now() + REACT;
    loop {
        let _ = s.kludge(&["--end-detached"]);
        let list = String::from_utf8_lossy(&s.kludge(&["--list"]).stdout).to_string();
        if list.lines().filter(|l| l.contains("attached")).count() == 1
            && !list.contains("detached")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "B's session did not end:\n{list}"
        );
        std::thread::sleep(ms(50));
    }
    // A's terminal goes; its session stays, and a new terminal attached
    // to it shows the buffer as A left it.
    drop(a);
    let id = detached_session(&s);
    let c = s.client(&["--attach", &id], &proj, 24, 80);
    c.wait_text("unsaved readme", START);
    drop(c);
    s.finish();
}
