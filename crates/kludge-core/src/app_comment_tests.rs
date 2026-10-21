//! `gcc` / `3gcc` / `gc{motion}` typed through the shell with the Editor
//! in front: the keys reach the buffer (a digit is a count, not a tab
//! jump; `g` and `c` are taken by nothing on the way), and a file with no
//! known comment syntax says so on the screen.
use super::test_support::*;
use super::*;

fn screen(app: &mut App) -> String {
    let b = snapshot(app, 120, 40);
    (0..b.area.height)
        .map(|y| {
            let row: String = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
            row.trim_end().to_string() + "\n"
        })
        .collect()
}

/// A session with `name` (holding `text`) open in the Editor, in front.
fn app_with(name: &str, text: &str) -> (App, std::path::PathBuf) {
    // Canonical, so the modeline shows the name relative to the cwd and
    // its status has room.
    let dir = crate::search::test_dir(&format!("gc-{}", name.replace('.', "-")));
    let dir = std::fs::canonicalize(dir).unwrap();
    let file = dir.join(name);
    std::fs::write(&file, text).unwrap();
    let mut app = test_app(test_services(), dir.clone());
    let idx = *app.roles.get(&TabRole::Editor).expect("editor tab");
    app.tab_mut(idx).open_path(&file);
    app.activate(idx);
    let _ = screen(&mut app);
    (app, dir)
}

/// Type `s` the way the session loop delivers it: each key, then a poll
/// and a frame, as `App::run` does between events.
fn typed(app: &mut App, s: &str) {
    for c in s.chars() {
        let m = if c.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        press(app, KeyCode::Char(c), m);
        app.poll_async();
        let _ = screen(app);
    }
}

#[test]
fn gcc_and_a_counted_gcc_reach_the_buffer() {
    let src = "def f():\n    a = 1\n    b = 2\n\nx = 3\n";
    let (mut app, dir) = app_with("m.py", src);
    let ed = app.active;
    typed(&mut app, "gcc");
    let s = screen(&mut app);
    assert!(s.contains("# def f():"), "gcc:\n{s}");
    assert!(!s.contains("# a = 1"), "only one line:\n{s}");
    typed(&mut app, "gcc");
    let s = screen(&mut app);
    assert!(!s.contains("# def f():"), "gcc again uncomments:\n{s}");

    typed(&mut app, "3gcc");
    assert_eq!(app.active, ed, "the digit is a count, not a tab jump");
    let s = screen(&mut app);
    // The whitespace glyphs draw the indent as dots.
    assert!(s.contains("# def f():"), "3gcc:\n{s}");
    assert!(s.contains("#.....a = 1"), "3gcc:\n{s}");
    assert!(s.contains("#.....b = 2"), "3gcc:\n{s}");
    assert!(!s.contains("# x = 3"), "3gcc stops at three:\n{s}");

    typed(&mut app, "u");
    let s = screen(&mut app);
    assert!(!s.contains("# def f():"), "u undoes 3gcc in one step:\n{s}");
    typed(&mut app, "gcip");
    let s = screen(&mut app);
    assert!(s.contains("#.....b = 2"), "gcip:\n{s}");
    assert!(!s.contains("# x = 3"), "gcip stops at the blank line:\n{s}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unknown_file_says_why_on_the_screen() {
    let (mut app, dir) = app_with("foo.zzz", "a\n");
    typed(&mut app, "gcc");
    let s = screen(&mut app);
    assert!(s.contains("no comment syntax for foo.zzz"), "{s}");
    let _ = std::fs::remove_dir_all(dir);
}
