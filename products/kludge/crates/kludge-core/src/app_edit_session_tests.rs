//! `kludge <file> ...` (an edit session, kludge as `$EDITOR`) through the
//! shell: `OpenFiles` opens the Editor on exactly those files, `:wq` on
//! one keeps the session, `:q` on the last ends it with 0, `:cq` with 1;
//! nothing is indexed, no auto-workspace is written and the `session/v1`
//! blob is left as it was.
use super::test_support::*;
use super::*;
use kludge_ipc::OpenFileTarget;
use std::collections::VecDeque;

const NONE: KeyModifiers = KeyModifiers::NONE;
const BLOB: &[u8] = br#"{"active_tab":3,"editor_project_root":"/somewhere/else"}"#;

struct NoTty;

impl Frontend for NoTty {
    fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
        Ok(())
    }
    fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
        Ok(None)
    }
    fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
        Ok(Default::default())
    }
}

/// A client that sent `OpenFiles` right after attaching and then types
/// `keys`, as `WireFrontend` delivers them: no key before the files are
/// taken. `finished` is a hang-catcher only.
struct EditClient {
    targets: Option<Vec<OpenFileTarget>>,
    keys: VecDeque<Event>,
    deadline: Instant,
}

impl Frontend for EditClient {
    fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
        Ok(())
    }
    fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
        if self.targets.is_some() {
            return Ok(None);
        }
        Ok(self.keys.pop_front())
    }
    fn run_op(&mut self, _: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
        Ok(Default::default())
    }
    fn take_open_files(&mut self) -> Option<Vec<OpenFileTarget>> {
        self.targets.take()
    }
    fn finished(&self) -> bool {
        Instant::now() > self.deadline
    }
}

/// A project (`.kludge` marker: a real root, no git worker) with two
/// files, a session over fresh services launched from it, and the
/// `session/v1` blob written first.
fn project(tag: &str) -> (App, std::path::PathBuf, Vec<std::path::PathBuf>) {
    let dir = std::fs::canonicalize(crate::search::test_dir(tag)).unwrap();
    std::fs::create_dir_all(dir.join(".kludge")).unwrap();
    let files: Vec<_> = ["a.txt", "b.txt"].iter().map(|n| dir.join(n)).collect();
    for f in &files {
        std::fs::write(f, "line one\nline two\n").unwrap();
    }
    let services = test_services();
    services.kv.put("session/v1", b"state", BLOB).unwrap();
    (test_app(services, dir.clone()), dir, files)
}

fn targets(files: &[std::path::PathBuf]) -> Vec<OpenFileTarget> {
    files
        .iter()
        .map(|p| OpenFileTarget {
            path: p.clone(),
            line: Some(2),
            col: Some(3),
        })
        .collect()
}

fn typed(text: &str) -> Vec<Event> {
    text.chars()
        .map(|c| {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            Event::Key(crossterm::event::KeyEvent::new(code, NONE))
        })
        .collect()
}

fn type_in(app: &mut App, text: &str) {
    for ev in typed(text) {
        app.handle_event(&ev);
    }
}

fn editor(app: &mut App) -> &mut EditorTab {
    let idx = app.roles[&TabRole::Editor];
    app.tab_mut(idx)
        .as_any_mut()
        .unwrap()
        .downcast_mut::<EditorTab>()
        .unwrap()
}

/// What an edit session must leave as it found: the blob byte-identical,
/// no auto-workspace for the files' root, no index run.
fn assert_left_alone(app: &App, root: &std::path::Path) {
    let kv = &app.services.kv;
    assert_eq!(
        kv.get("session/v1", b"state").unwrap().as_deref(),
        Some(BLOB)
    );
    let ws = format!(".proj{}", root.display());
    assert!(
        kv.get("editor/workspaces", ws.as_bytes())
            .unwrap()
            .is_none(),
        "no auto-workspace"
    );
    let chat = app.chat.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        !chat.transcript_contains("indexing project:"),
        "nothing indexed"
    );
}

#[test]
fn an_edit_session_opens_its_files_and_ends_on_the_last_close() {
    let (mut app, dir, files) = project("edit-session");
    // The session starts elsewhere: the files bring the Editor forward.
    let git = app.roles[&TabRole::Git];
    app.set_active(git);
    app.open_files(targets(&files));
    assert!(app.edit_session);
    assert_eq!(app.active, app.roles[&TabRole::Editor]);
    assert_eq!(
        app.open_buffers(),
        2,
        "the requested files, nothing restored"
    );
    assert_eq!(
        editor(&mut app).cursor(),
        Some((1, 2)),
        "the last one at 2:3"
    );
    app.perform_pending_actions(&mut NoTty).unwrap();

    // `:wq` on b.txt: one file of two left, the session stays.
    type_in(&mut app, "Ax\u{1b}:wq\n");
    while app.perform_pending_actions(&mut NoTty).unwrap() {}
    assert!(!app.quit, ":wq on one of two keeps the session");
    assert_eq!(
        std::fs::read_to_string(&files[1]).unwrap(),
        "line one\nline twox\n"
    );
    assert_eq!(app.open_buffers(), 1);

    // `:q` on the last: `EndSession { code: 0 }`, the loop's quit.
    type_in(&mut app, ":q\n");
    let ed = app.roles[&TabRole::Editor];
    let action = app.tab_mut(ed).take_pending_action();
    assert!(
        matches!(action, Some(TabAction::EndSession { code: 0 })),
        "the last close ends it"
    );
    app.perform_action(action.unwrap(), &mut NoTty).unwrap();
    assert!(app.quit);
    assert_eq!(app.exit_code(), 0);
    app.checkpoint_session();
    assert_left_alone(&app, &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `<leader> <leader> q` in an edit session is `:qa`: with an unsaved
/// file it is refused (the Editor's status line says so, no confirm,
/// nothing closes); once saved it closes every buffer and the session
/// ends with 0.
#[test]
fn leader_leader_q_in_an_edit_session_is_qa() {
    let (mut app, dir, files) = project("edit-quit");
    app.open_files(targets(&files));
    app.perform_pending_actions(&mut NoTty).unwrap();
    type_in(&mut app, "Ax\u{1b}  q");
    while app.perform_pending_actions(&mut NoTty).unwrap() {}
    assert!(!app.quit && !app.quit_confirm, "refused, no confirm");
    assert_eq!(app.open_buffers(), 2, "nothing closed");
    let buf = snapshot(&mut app, 120, 30);
    let screen: String = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
        .map(|(x, y)| buf[(x, y)].symbol().to_string())
        .collect();
    assert!(
        screen.contains("1 buffer has unsaved edits: :wqa writes, :qa! discards"),
        "the status line says why"
    );
    // Saved: the chord closes both and ends the session with 0.
    type_in(&mut app, ":w\n  q");
    while app.perform_pending_actions(&mut NoTty).unwrap() {}
    assert!(app.quit, "every buffer closed: the session ends");
    assert_eq!(app.exit_code(), 0);
    assert!(!app.quit_confirm);
    assert_eq!(app.open_buffers(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Through `App::run`, as a client would drive it: `OpenFiles`, then
/// `:cq` with an unsaved edit - the loop ends with code 1, nothing saved,
/// and the end-of-loop checkpoint writes nothing.
#[test]
fn cq_through_the_loop_ends_with_one() {
    let (mut app, dir, files) = project("edit-cq");
    let mut fe = EditClient {
        targets: Some(targets(&files)),
        keys: typed("Ax\u{1b}:cq\n").into(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    app.run(&mut fe).unwrap();
    assert!(app.quit, "ended by :cq, not the hang-catcher");
    assert_eq!(app.exit_code(), 1);
    for f in &files {
        assert_eq!(
            std::fs::read_to_string(f).unwrap(),
            "line one\nline two\n",
            "nothing saved"
        );
    }
    assert_eq!(app.open_buffers(), 0);
    assert_left_alone(&app, &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A normal session in the same project still asks for the index (not
/// run here: no index in a test) and keeps its auto-workspace: the edit
/// session's guards are its own.
#[test]
fn a_normal_session_still_indexes_and_saves_its_workspace() {
    let (mut app, dir, files) = project("edit-normal");
    let ed = app.roles[&TabRole::Editor];
    app.tab_mut(ed).open_path(&files[0]);
    app.activate(ed);
    let action = app.tab_mut(ed).take_pending_action();
    assert!(
        matches!(&action, Some(TabAction::IndexProject(r)) if *r == dir),
        "the project is indexed"
    );
    app.checkpoint_session();
    let ws = format!(".proj{}", dir.display());
    assert!(
        app.services
            .kv
            .get("editor/workspaces", ws.as_bytes())
            .unwrap()
            .is_some()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
