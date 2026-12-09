//! `E` on a gitops project's Env tab with no editor at all (the setting
//! empty, `$VISUAL` and `$EDITOR` unset): one status line, nothing
//! written, nothing run. A test binary of its own because it clears the
//! process's `VISUAL` / `EDITOR`, which no other test may race.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    projenv::{self, Answers, Target},
    tui::{
        EventBus, KeyOutcome, Theme, View,
        msg::Msg,
        views::{env_grid::EnvGridView, store_env::NO_EDITOR},
        workspace::Workspace,
    },
};
use ratatui::{Terminal, backend::TestBackend};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else {
            std::fs::copy(&p, &dest).unwrap();
        }
    }
}

#[test]
fn e_with_no_editor_anywhere_says_so_in_one_line() {
    // SAFETY: the only test in this binary; nothing else reads the
    // environment concurrently.
    unsafe {
        std::env::remove_var("VISUAL");
        std::env::remove_var("EDITOR");
    }
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let repo = path.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), "WIDGET_API_TOKEN=fake-token-1\n").unwrap();
    let gitops = path.join("gitops/widget-api");
    copy_dir(&fixture("gitops/widget-api"), &gitops);
    let db = Db::open(&path.join("store")).unwrap();
    let cfg = Config::default();
    let draft = detect::scan(&repo, &cfg).unwrap();
    projenv::onboard(
        &db,
        &cfg,
        Target::New(draft),
        Answers {
            gitops: Some(gitops),
            ..Answers::default()
        },
    )
    .unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    {
        let mut w = ws.borrow_mut();
        w.reload().unwrap();
        let i = w
            .projects
            .iter()
            .position(|p| p.slug == "widget-api")
            .unwrap();
        w.select_project(i);
        w.cfg.editor.command = String::new();
    }
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    let mut term = Terminal::new(TestBackend::new(200, 30)).unwrap();
    term.draw(|f| v.render(f, f.area(), &Theme::default()))
        .unwrap();
    let out = v.on_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE));
    assert!(matches!(out, KeyOutcome::Consumed), "nothing run");
    let notice = ws.borrow().notice.clone().unwrap_or_default();
    assert_eq!(notice, format!("error: {NO_EDITOR}"));
    let tmp_dir = ws.borrow().tmp_dir().unwrap();
    assert!(
        std::fs::read_dir(tmp_dir).unwrap().next().is_none(),
        "no file written"
    );

    // The classic grid (a project without gitops): `E` and `A` say the
    // same line and run nothing (4.2.0: they used to export the file and
    // then fail on an empty command).
    let classic = path.join("plain-api");
    copy_dir(&fixture("node-single"), &classic);
    {
        let mut w = ws.borrow_mut();
        let draft = detect::scan(&classic, &cfg).unwrap();
        issei::onboard::onboard(&w.db, draft).unwrap();
        w.reload().unwrap();
        let i = w.projects.iter().position(|p| p.root == classic).unwrap();
        w.select_project(i);
        w.notice = None;
    }
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    term.draw(|f| v.render(f, f.area(), &Theme::default()))
        .unwrap();
    for k in ['E', 'A'] {
        ws.borrow_mut().notice = None;
        let out = v.on_key(KeyEvent::new(KeyCode::Char(k), KeyModifiers::NONE));
        assert!(matches!(out, KeyOutcome::Consumed), "{k}: nothing run");
        let notice = ws.borrow().notice.clone().unwrap_or_default();
        assert_eq!(notice, format!("error: {NO_EDITOR}"), "{k}");
    }
    let tmp_dir = ws.borrow().tmp_dir().unwrap();
    assert!(
        std::fs::read_dir(tmp_dir).unwrap().next().is_none(),
        "no file written by the classic grid either"
    );
}
