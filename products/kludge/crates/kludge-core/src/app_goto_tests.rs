//! "gd does not open definitions" (5.13), through the shell: `g` then `d`
//! in a Python buffer with the Editor in front reaches the buffer's
//! definition request - the shell takes neither key (no tab jump, no
//! leader, no quit) - and the answer lands by `poll_async` alone, the
//! way `App::run` ticks. Whether pyright is installed or not the cursor
//! lands on the same spot: the server's answer, or (no server) the
//! buffer's own declaration.
use super::test_support::*;
use super::*;

fn editor(app: &mut App) -> &mut EditorTab {
    let i = app.roles[&TabRole::Editor];
    app.tab_mut(i)
        .as_any_mut()
        .and_then(|a| a.downcast_mut::<EditorTab>())
        .expect("the Editor tab")
}

#[test]
fn g_then_d_reaches_the_definition_request_through_the_shell() {
    let dir = crate::search::test_dir("goto-gd");
    let dir = std::fs::canonicalize(dir).unwrap();
    let file = dir.join("m.py");
    std::fs::write(&file, "def target():\n    pass\n\n\ntarget()").unwrap();
    let mut app = test_app(test_services(), dir.clone());
    let idx = *app.roles.get(&TabRole::Editor).expect("editor tab");
    app.tab_mut(idx).open_path(&file);
    app.activate(idx);
    let _ = snapshot(&mut app, 120, 40);
    let ed = app.active;
    press(&mut app, KeyCode::Char('G'), KeyModifiers::SHIFT);
    app.poll_async();
    assert_eq!(editor(&mut app).cursor(), Some((4, 0)));
    press(&mut app, KeyCode::Char('g'), KeyModifiers::NONE);
    app.poll_async();
    assert_eq!(app.active, ed, "`g` is the buffer's");
    press(&mut app, KeyCode::Char('d'), KeyModifiers::NONE);
    assert_eq!(app.active, ed, "`d` is the buffer's");
    // The request is out (or answered at once with no server); nothing
    // renders from here on - the answer must come through the poll.
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        app.poll_async();
        if editor(&mut app).cursor() == Some((0, 4)) {
            break;
        }
        assert!(
            Instant::now() < end,
            "gd never landed: cursor {:?}",
            editor(&mut app).cursor()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.active, ed, "still the Editor");
    assert!(!app.quit_confirm, "no quit prompt");
    let _ = std::fs::remove_dir_all(dir);
}
