//! Views driven headlessly: keys in, store and frames out.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::EnvName,
    tui::{
        EventBus, KeyOutcome, Theme, UiEvent, View,
        msg::{Msg, PromptId},
        views::{env_grid::EnvGridView, project_detail::ProjectView, settings::SettingsView},
        workspace::{Shared, Workspace},
    },
};
use ratatui::{Terminal, backend::TestBackend};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn type_str(v: &mut dyn View<Msg>, s: &str) {
    for c in s.chars() {
        v.on_key(key(c));
    }
}

/// A workspace with node-single onboarded and selected.
fn workspace() -> (tempfile::TempDir, Shared) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let draft = detect::scan(&fixture("node-single"), &Config::default()).unwrap();
    issei::onboard::onboard(&db, draft).unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    (dir, ws)
}

fn frame(view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Pull every `App(Msg)` off the bus and feed it to the view.
fn pump(bus: &EventBus<Msg>, view: &mut dyn View<Msg>) {
    while let Some(ev) = bus.try_recv() {
        if let UiEvent::App(m) = ev {
            view.on_msg(&m);
        }
    }
}

#[test]
fn env_grid_masks_secrets_and_edits_cells() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("PORT"), "{text}");
    assert!(text.contains("3000"));
    assert!(text.contains("API_KEY"));
    assert!(text.contains("·"), "blank API_KEY shown as a dot");

    // Move to API_KEY (row 2), dev column, type a value, save.
    v.on_key(key('j'));
    v.on_key(key('j'));
    v.on_key(key('l'));
    v.on_key(key('i'));
    assert!(v.captures_input());
    type_str(&mut v, "sk-123");
    v.on_key(code(KeyCode::Enter));
    assert!(!v.captures_input());
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    let got = ws
        .borrow()
        .db
        .env_get(app_id, EnvName::Dev, "API_KEY")
        .unwrap()
        .unwrap();
    assert_eq!(got.value, "sk-123");
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("••••"), "masked: {text}");
    assert!(!text.contains("sk-123"));
    v.on_key(key('*'));
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("sk-123"), "revealed: {text}");

    // Yank it, paste into qa.
    v.on_key(key('y'));
    v.on_key(key('l'));
    v.on_key(key('p'));
    assert_eq!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Qa, "API_KEY")
            .unwrap()
            .unwrap()
            .value,
        "sk-123"
    );
}

#[test]
fn env_grid_new_key_copy_column_and_delete() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();

    // `n` opens a prompt; we answer it through the bus like the overlay would.
    assert!(matches!(v.on_key(key('n')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::NewKey, Some("NEW_KEY".into())));
    for env in EnvName::ALL {
        assert!(
            ws.borrow()
                .db
                .env_get(app_id, env, "NEW_KEY")
                .unwrap()
                .is_some(),
            "{env}"
        );
    }
    // Invalid key is refused.
    v.on_msg(&Msg::Prompt(PromptId::NewKey, Some("1bad".into())));
    assert!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Local, "1bad")
            .unwrap()
            .is_none()
    );

    // Copy the local column to prod.
    ws.borrow()
        .db
        .env_set_value(app_id, EnvName::Local, "NEW_KEY", "L")
        .unwrap();
    v.on_msg(&Msg::Reload);
    v.on_key(key('1'));
    assert!(matches!(v.on_key(key('c')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::CopyColumnTo, Some("prod".into())));
    assert_eq!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Prod, "NEW_KEY")
            .unwrap()
            .unwrap()
            .value,
        "L"
    );

    // Delete it everywhere.
    v.on_msg(&Msg::Reload);
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("NEW_KEY"));
    v.on_msg(&Msg::Confirm(
        issei::tui::msg::ConfirmId::DeleteKey("NEW_KEY".into()),
        true,
    ));
    assert!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Local, "NEW_KEY")
            .unwrap()
            .is_none()
    );
    ws.borrow_mut().notice = None; // the notice itself names the key
    let text = frame(&mut v, 100, 12);
    assert!(!text.contains("NEW_KEY"));
}

#[test]
fn env_grid_set_across_chain() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    assert!(matches!(v.on_key(key('S')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(
        PromptId::SetAcrossKey,
        Some("API_BASE_URL".into()),
    ));
    assert!(v.take_overlay().is_some(), "value prompt opened");
    v.on_msg(&Msg::Prompt(
        PromptId::SetAcrossValue {
            key: "API_BASE_URL".into(),
        },
        Some("https://x".into()),
    ));
    assert!(v.take_overlay().is_some(), "env prompt opened");
    v.on_msg(&Msg::Prompt(
        PromptId::SetAcrossEnv {
            key: "API_BASE_URL".into(),
            value: "https://x".into(),
        },
        Some("qa".into()),
    ));
    assert!(v.take_overlay().is_some(), "picker opened");
    v.on_msg(&Msg::Picked(
        issei::tui::msg::PickId::SetAcrossTargets {
            key: "API_BASE_URL".into(),
            value: "https://x".into(),
            env: EnvName::Qa,
            app_row_ids: vec![app_id],
        },
        Some(vec![0]),
    ));
    assert_eq!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Qa, "API_BASE_URL")
            .unwrap()
            .unwrap()
            .value,
        "https://x"
    );
    assert!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Dev, "API_BASE_URL")
            .unwrap()
            .is_none()
    );
}

#[test]
fn env_grid_external_editor_round_trip() {
    let (_d, ws) = workspace();
    {
        let mut w = ws.borrow_mut();
        w.cfg.editor.command = "sh".into();
        w.cfg.editor.args = vec!["-c".into(), "echo NEW=1 >> \"$0\"".into(), "{file}".into()];
    }
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    let out = v.on_key(key('E'));
    let KeyOutcome::Suspend(job) = out else {
        panic!("expected a suspend job");
    };
    let msg = job();
    v.on_msg(&msg);
    assert_eq!(
        ws.borrow()
            .db
            .env_get(app_id, EnvName::Local, "NEW")
            .unwrap()
            .unwrap()
            .value,
        "1"
    );
    // The scratch file is gone.
    let tmp = ws.borrow().tmp_dir().unwrap();
    assert!(std::fs::read_dir(tmp).unwrap().next().is_none());
}

#[test]
fn settings_edit_persists() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = SettingsView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 120, 24);
    assert!(text.contains("editor command"));
    // First field is text: Enter opens a prompt.
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Overlay(_)
    ));
    v.on_msg(&Msg::Prompt(PromptId::Setting(0), Some("nvim".into())));
    assert_eq!(ws.borrow().cfg.editor.command, "nvim");
    let db_cfg = Config::load(&ws.borrow().db).unwrap();
    assert_eq!(db_cfg.editor.command, "nvim");
    // "mask secrets" is a bool: toggles in place.
    for _ in 0..14 {
        v.on_key(key('j'));
    }
    let before = ws.borrow().cfg.mask_secrets;
    v.on_key(key('e'));
    assert_ne!(ws.borrow().cfg.mask_secrets, before);
    pump(&bus, &mut v);
}

#[test]
fn project_view_edits_fields() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = ProjectView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 120, 30);
    assert!(text.contains("npm run dev"), "{text}");
    // Toggle role and enabled.
    v.on_key(key('v'));
    assert_eq!(ws.borrow().app().unwrap().role, issei::model::AppRole::Task);
    v.on_key(key('x'));
    assert!(!ws.borrow().app().unwrap().enabled);
    // Edit the run field (index 9) through the prompt.
    for _ in 0..9 {
        v.on_key(key('J'));
    }
    assert!(matches!(v.on_key(key('e')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(
        PromptId::AppField(9),
        Some("pnpm dev --port \"3 1\"".into()),
    ));
    assert_eq!(
        ws.borrow().app().unwrap().run,
        vec!["pnpm", "dev", "--port", "3 1"]
    );
    // A bad port is refused and reported.
    v.on_msg(&Msg::Prompt(PromptId::AppField(8), Some("notaport".into())));
    assert_eq!(ws.borrow().app().unwrap().default_port, Some(3000));
    assert!(ws.borrow().notice.as_deref().unwrap().starts_with("error:"));
    // Enter goes to the env grid.
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(2)
    ));
}

#[test]
fn dashboard_applies_run_events_and_guards_quit() {
    use issei::launch::{AppSummary, RunEvent, RunState, Stream};
    use issei::tui::views::dashboard::DashboardView;
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = DashboardView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("nothing running"), "{text}");
    assert!(v.quit_guard().is_none());

    ws.borrow_mut().run = Some(RunState::new(
        "node-single".into(),
        EnvName::Local,
        issei::model::Mode::Run,
        100,
    ));
    v.on_msg(&Msg::Run(RunEvent::Planned {
        apps: vec![AppSummary {
            app_id: "web".into(),
            kind: issei::model::AppKind::Node,
            role: issei::model::AppRole::Service,
            port: Some(3000),
            debug_port: Some(9229),
            argv: vec!["npm".into(), "run".into(), "dev".into()],
        }],
    }));
    v.on_msg(&Msg::Run(RunEvent::Spawned {
        app_id: "web".into(),
        pid: 42,
    }));
    v.on_msg(&Msg::Run(RunEvent::Output {
        app_id: "web".into(),
        stream: Stream::Stdout,
        line: "server listening".into(),
    }));
    v.on_msg(&Msg::Run(RunEvent::Ready {
        app_id: "web".into(),
    }));
    v.on_msg(&Msg::Run(RunEvent::AllReady));
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("web"), "{text}");
    assert!(text.contains("pid 42"), "{text}");
    assert!(text.contains("server listening"), "{text}");
    assert!(text.contains("all up"), "{text}");
    assert!(v.quit_guard().unwrap().contains("Stop 1"));
    v.on_key(key('c'));
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("127.0.0.1:9229")
    );

    v.on_msg(&Msg::Run(RunEvent::Teardown {
        reason: "stopped".into(),
        culprits: vec![],
    }));
    v.on_msg(&Msg::Run(RunEvent::Stopped {
        restored: 1,
        errors: vec![],
    }));
    assert!(v.quit_guard().is_none());
    // `x` with nothing active does nothing; `R` without an engine reports it.
    assert!(matches!(v.on_key(key('x')), KeyOutcome::Consumed));
    ws.borrow_mut().last_plan = None;
    v.on_key(key('R'));
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("nothing to relaunch")
    );
}

#[test]
fn launch_view_preflights_a_plan() {
    use issei::tui::views::launch::LaunchView;
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = LaunchView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 120, 20);
    assert!(text.contains("[x] web"), "{text}");
    // Pre-flight: `npm` may or may not exist on this machine; either way a
    // plan line appears.
    v.on_key(code(KeyCode::Enter));
    let text = frame(&mut v, 120, 20);
    assert!(text.contains("plan: 1 app(s), local run"), "{text}");
    // No engine in tests: starting reports that rather than panicking.
    v.on_key(key('!'));
    let n = ws.borrow().notice.clone().unwrap_or_default();
    assert!(
        n.contains("engine") || n.contains("pre-flight has errors"),
        "{n}"
    );
    // Mode cycles and env digits work.
    v.on_key(key('m'));
    v.on_key(key('3'));
    let text = frame(&mut v, 120, 20);
    assert!(text.contains("debug"), "{text}");
    assert!(text.contains("[3 qa]"), "{text}");
}
