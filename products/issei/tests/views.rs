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
        msg::{FilePickId, Msg, PromptId},
        views::{
            agent::AgentView, env_grid::EnvGridView, project_detail::ProjectView,
            settings::SettingsView, stories::StoryTab, story::StoryView,
        },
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
    v.on_key(key('*'));

    // Editing a masked secret keeps it masked; after `*` it shows.
    v.on_key(key('i'));
    let text = frame(&mut v, 100, 12);
    assert!(!text.contains("sk-123"), "masked while editing: {text}");
    v.on_key(code(KeyCode::Esc));
    v.on_key(key('*'));
    v.on_key(key('i'));
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("sk-123"), "revealed while editing: {text}");
    v.on_key(code(KeyCode::Esc));
    v.on_key(key('*'));

    // `#` unmarks it: shown in the clear in every env, and stored so.
    v.on_key(key('#'));
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("sk-123"), "unmarked: {text}");
    assert!(
        !ws.borrow()
            .db
            .env_get(app_id, EnvName::Dev, "API_KEY")
            .unwrap()
            .unwrap()
            .secret
    );
    v.on_key(key('#'));
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("••••"), "marked again: {text}");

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
fn env_grid_imports_a_picked_file_into_the_current_env() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    let file = _d.path().join("from-vault.env");
    std::fs::write(&file, "API_KEY=sk-qa\nFEATURE=on\n").unwrap();

    // Column qa, `I` opens the file browser in the app's directory.
    v.on_key(key('l'));
    v.on_key(key('l'));
    let KeyOutcome::Overlay(mut picker) = v.on_key(key('I')) else {
        panic!("expected the file picker");
    };
    let text = frame(picker.as_mut(), 120, 24);
    assert!(text.contains("import into qa"), "{text}");
    assert!(text.contains(".env.example"), "{text}");
    assert!(text.contains("package.json"), "{text}");
    // `p` hands the typed path over; answered through the bus.
    assert!(matches!(picker.on_key(key('p')), KeyOutcome::Close));
    let mut seeded = None;
    while let Some(ev) = bus.try_recv() {
        if let UiEvent::App(m @ Msg::AskFile(..)) = ev {
            seeded = Some(m);
        }
    }
    assert!(v.on_msg(&seeded.expect("an AskFile message")));
    assert!(v.take_overlay().is_some(), "the path prompt");
    v.on_msg(&Msg::Prompt(
        PromptId::ImportEnvPath(EnvName::Qa),
        Some(file.display().to_string()),
    ));
    let get = |env: EnvName, k: &str| {
        ws.borrow()
            .db
            .env_get(app_id, env, k)
            .unwrap()
            .map(|x| x.value)
    };
    assert_eq!(get(EnvName::Qa, "API_KEY").as_deref(), Some("sk-qa"));
    assert_eq!(get(EnvName::Qa, "FEATURE").as_deref(), Some("on"));
    assert_eq!(get(EnvName::Dev, "FEATURE"), None, "only qa was touched");
    let text = frame(&mut v, 100, 12);
    assert!(text.contains("FEATURE"), "{text}");
    assert!(text.contains("imported into qa"), "{text}");

    // A picked file goes the same way.
    std::fs::write(&file, "FEATURE=off\n").unwrap();
    v.on_msg(&Msg::FilePicked(
        FilePickId::ImportEnv(EnvName::Qa),
        file.clone(),
    ));
    assert_eq!(get(EnvName::Qa, "FEATURE").as_deref(), Some("off"));
}

#[test]
fn env_grid_new_key_copy_column_and_delete() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();

    // `a` opens a prompt; we answer it through the bus like the overlay would.
    assert!(matches!(v.on_key(key('a')), KeyOutcome::Overlay(_)));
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
    v.on_key(key('h'));
    v.on_key(key('h'));
    v.on_key(key('h'));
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
fn env_grid_all_four_envs_open_as_one_sectioned_file() {
    let (d, ws) = workspace();
    let seen = d.path().join("seen.env");
    let set_editor = |script: String| {
        let mut w = ws.borrow_mut();
        w.cfg.editor.command = "sh".into();
        w.cfg.editor.args = vec!["-c".into(), script, "{files}".into()];
    };
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    frame(&mut v, 100, 12);
    let app_id = ws.borrow().app().unwrap().id.unwrap();
    let get = |env: EnvName, k: &str| {
        ws.borrow()
            .db
            .env_get(app_id, env, k)
            .unwrap()
            .map(|v| v.value)
    };
    let tmp = ws.borrow().tmp_dir().unwrap();

    // One file: copied aside as the editor saw it, then qa rewritten.
    set_editor(format!(
        "[ $# -eq 0 ] || exit 3; cp \"$0\" '{}'; printf '# top\\n[qa]\\nPORT=4000\\n' > \"$0\"",
        seen.display()
    ));
    let KeyOutcome::Suspend(job) = v.on_key(key('A')) else {
        panic!("expected a suspend job");
    };
    let msg = job();
    v.on_msg(&msg);
    let text = std::fs::read_to_string(&seen).unwrap();
    assert!(text.starts_with("# issei: node-single / web"), "{text}");
    let headers: Vec<&str> = text.lines().filter(|l| l.starts_with('[')).collect();
    assert_eq!(headers, ["[local]", "[dev]", "[qa]", "[prod]"], "{text}");
    assert!(text.contains("PORT=3000"), "{text}");
    let notice = ws.borrow().notice.clone().unwrap();
    assert!(notice.starts_with("imported qa: +0 ~1 -"), "{notice}");
    assert_eq!(get(EnvName::Qa, "PORT").as_deref(), Some("4000"));
    assert_eq!(get(EnvName::Qa, "NODE_ENV"), None, "qa mirrors its section");
    assert_eq!(get(EnvName::Dev, "PORT").as_deref(), Some("3000"));
    assert_eq!(
        get(EnvName::Dev, "NODE_ENV").as_deref(),
        Some("development")
    );
    assert!(std::fs::read_dir(&tmp).unwrap().next().is_none());

    // An unknown section: nothing imported, the reason said, file gone.
    set_editor("printf '[local]\\nPORT=1\\n[staging]\\nPORT=2\\n' > \"$0\"".into());
    let KeyOutcome::Suspend(job) = v.on_key(key('A')) else {
        panic!("expected a suspend job");
    };
    let msg = job();
    v.on_msg(&msg);
    let notice = ws.borrow().notice.clone().unwrap();
    assert!(
        notice.contains("nothing imported") && notice.contains("[staging]"),
        "{notice}"
    );
    assert_eq!(get(EnvName::Local, "PORT").as_deref(), Some("3000"));
    assert!(std::fs::read_dir(&tmp).unwrap().next().is_none());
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
    assert!(text.contains("web  node service  on"), "{text}");
    // The debugger fields are the last group of the same list.
    assert!(text.contains("debugger"), "{text}");
    assert!(text.contains("debug kind"), "{text}");
    // Space flips enabled from anywhere; Enter on the role row flips it.
    v.on_key(key(' '));
    assert!(!ws.borrow().app().unwrap().enabled);
    for _ in 0..3 {
        v.on_key(key('j'));
    }
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Consumed
    ));
    assert_eq!(ws.borrow().app().unwrap().role, issei::model::AppRole::Task);
    // h leaves for the sidebar; l has nothing further to enter.
    assert!(matches!(v.on_key(key('h')), KeyOutcome::Pass));
    assert!(matches!(v.on_key(key('l')), KeyOutcome::Consumed));
    // Enter on the run field (index 9) edits it through the prompt.
    for _ in 0..6 {
        v.on_key(key('j'));
    }
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Overlay(_)
    ));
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
            venv: None,
            mode: issei::model::Mode::Debug,
            adapter: Some(issei::model::DebugKind::Node),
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
    v.on_key(key('r'));
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("nothing to relaunch")
    );
}

/// Feed the view messages off the bus until one matches (or 10 s pass).
fn pump_until(bus: &EventBus<Msg>, view: &mut dyn View<Msg>, done: impl Fn(&Msg) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        while let Some(ev) = bus.try_recv() {
            if let UiEvent::App(m) = ev {
                view.on_msg(&m);
                if done(&m) {
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for a message");
}

#[test]
fn dashboard_copies_and_saves_the_shown_log() {
    use issei::launch::{AppSummary, RunEvent, RunState, Stream};
    use issei::tui::views::dashboard::DashboardView;
    use std::os::unix::fs::PermissionsExt;
    let (d, ws) = workspace();
    // A pbcopy that writes what it is given beside it.
    let bin = d.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let clip = d.path().join("clip.txt");
    let fake = bin.join("pbcopy");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\ncat > '{}.tmp' && mv '{0}.tmp' '{0}'\n",
            clip.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = DashboardView::new(ws.clone(), bus.sender()).search_path(&bin);

    ws.borrow_mut().run = Some(RunState::new(
        "node-single".into(),
        EnvName::Local,
        issei::model::Mode::Run,
        100,
    ));
    let summary = |id: &str| AppSummary {
        app_id: id.into(),
        kind: issei::model::AppKind::Node,
        role: issei::model::AppRole::Service,
        port: None,
        debug_port: None,
        argv: vec!["npm".into()],
        venv: None,
        mode: issei::model::Mode::Run,
        adapter: None,
    };
    v.on_msg(&Msg::Run(RunEvent::Planned {
        apps: vec![summary("web"), summary("worker")],
    }));
    for (app, line) in [
        ("web", "GET / 200"),
        ("worker", "job 1"),
        ("web", "GET /x 404"),
    ] {
        v.on_msg(&Msg::Run(RunEvent::Output {
            app_id: app.into(),
            stream: Stream::Stdout,
            line: line.into(),
        }));
    }
    // The keys are in the pane's title before going in.
    let text = frame(&mut v, 120, 12);
    assert!(text.contains("l to scroll · y copy · w save"), "{text}");

    // `y` from the app list: the selected app's log, filter applied.
    v.on_key(key('/'));
    type_str(&mut v, "GET");
    v.on_key(code(KeyCode::Enter));
    v.on_key(key('y'));
    pump_until(&bus, &mut v, |m| matches!(m, Msg::LogExported(_)));
    #[cfg(not(target_os = "linux"))]
    {
        assert_eq!(
            ws.borrow().notice.as_deref(),
            Some("copied 2 line(s) to the clipboard")
        );
        assert_eq!(
            std::fs::read_to_string(&clip).unwrap(),
            "GET / 200\nGET /x 404\n"
        );
    }
    #[cfg(target_os = "linux")]
    {
        let _ = &clip;
        let notice = ws.borrow().notice.clone().unwrap();
        assert_copied_on_x11(&notice, 2, "GET / 200\nGET /x 404\n");
    }

    // `w` on the merged log: a 0600 file under the store's logs dir.
    v.on_key(key('/'));
    v.on_key(code(KeyCode::Esc));
    v.on_key(key('a'));
    v.on_key(key('w'));
    pump_until(&bus, &mut v, |m| matches!(m, Msg::LogExported(_)));
    let notice = ws.borrow().notice.clone().unwrap();
    let path = notice
        .strip_prefix("saved 3 line(s) to ")
        .unwrap_or_else(|| panic!("{notice}"));
    let path = Path::new(path);
    assert_eq!(path.parent().unwrap(), d.path().join("logs/saved"));
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        name.starts_with("node-single-all-") && name.ends_with(".log"),
        "{name}"
    );
    let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "web: GET / 200\nworker: job 1\nweb: GET /x 404\n"
    );

    // Without pbcopy on the path, `y` says so (macOS; Linux needs no
    // program).
    #[cfg(not(target_os = "linux"))]
    {
        let mut v = DashboardView::new(ws.clone(), bus.sender()).search_path(d.path());
        v.on_key(key('y'));
        pump_until(&bus, &mut v, |m| matches!(m, Msg::LogExported(_)));
        let notice = ws.borrow().notice.clone().unwrap();
        assert!(notice.contains("pbcopy is not on PATH"), "{notice}");
    }
}

/// Linux: `y` went to the X11 clipboard through arboard. With an X
/// server (`DISPLAY`: a scratch Xvfb in the Linux runs) another client
/// reads it back (`xclip`, when installed); with none the copy fails
/// with one line naming `w`. Both are checked; neither is skipped
/// silently.
#[cfg(target_os = "linux")]
fn assert_copied_on_x11(notice: &str, n: usize, want: &str) {
    if std::env::var_os("DISPLAY").is_none() {
        assert!(
            notice.contains("no clipboard here") && notice.contains("w saves the log to a file"),
            "{notice}"
        );
        eprintln!("X11 read-back not run: no DISPLAY (run under Xvfb to check it)");
        return;
    }
    assert_eq!(notice, format!("copied {n} line(s) to the clipboard"));
    let read = std::process::Command::new("xclip")
        .args(["-o", "-selection", "clipboard"])
        .output();
    match read {
        Ok(out) => {
            assert!(out.status.success(), "xclip: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), want);
        }
        Err(e) => eprintln!("X11 read-back not run: no xclip ({e})"),
    }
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
    // The env and mode rows sit on top: Space cycles them; digits
    // stay the tab keys.
    v.on_key(key('g'));
    v.on_key(key(' '));
    v.on_key(key(' '));
    v.on_key(key('j'));
    v.on_key(code(KeyCode::Enter));
    assert!(matches!(v.on_key(key('3')), KeyOutcome::Pass));
    let text = frame(&mut v, 120, 20);
    assert!(text.contains("env   qa"), "{text}");
    assert!(text.contains("mode  debug"), "{text}");
}

mod browse {
    use super::*;
    use issei::tui::views::browse::BrowseView;
    use std::time::{Duration, Instant};

    /// Pump the bus into the view until `done` holds or 5 s pass.
    fn wait_for(bus: &EventBus<Msg>, view: &mut dyn View<Msg>, done: impl Fn(&Msg) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            while let Some(ev) = bus.try_recv() {
                if let UiEvent::App(m) = ev {
                    let hit = done(&m);
                    view.on_msg(&m);
                    if hit {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for the bus");
    }

    #[test]
    fn lists_directories_with_tags_and_store_state() {
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture(""));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("node-single/"), "{text}");
        assert!(text.contains("rust-ws/"), "{text}");
        assert!(text.contains("✓ node-single"), "{text}");
        assert!(text.contains("pick a repo"), "{text}");

        // Filter narrows the list; Enter keeps the filter.
        v.on_key(key('/'));
        type_str(&mut v, "rust");
        v.on_key(code(KeyCode::Enter));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("rust-ws/"), "{text}");
        assert!(!text.contains("node-single/"), "{text}");

        // Enter onboards the selected repo through the Projects view's
        // message and closes; the directory is remembered.
        let out = v.on_key(code(KeyCode::Enter));
        assert!(matches!(out, KeyOutcome::Close));
        let mut posted = None;
        while let Some(ev) = bus.try_recv() {
            if let UiEvent::App(Msg::Prompt(PromptId::AddProjectPath, Some(p))) = ev {
                posted = Some(p);
            }
        }
        let posted = posted.expect("an AddProjectPath message");
        assert!(posted.ends_with("rust-ws"), "{posted}");
        let remembered = ws.borrow().cfg.browse_dir.clone();
        assert!(remembered.ends_with("fixtures"), "{remembered}");
        let saved = Config::load(&ws.borrow().db).unwrap();
        assert_eq!(saved.browse_dir, remembered);
    }

    #[test]
    fn enter_and_parent_walk_the_tree_and_a_stored_root_is_refused() {
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture(""));
        // Down to mixed-mono (entries are the fixture folders, sorted;
        // counted, so a new fixture does not move the cursor).
        let mut dirs: Vec<String> = std::fs::read_dir(fixture(""))
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        dirs.sort();
        let at = dirs.iter().position(|d| d == "mixed-mono").unwrap();
        for _ in 0..at {
            v.on_key(key('j'));
        }
        v.on_key(key('l'));
        let text = frame(&mut v, 200, 24);
        assert!(text.contains("backend/"), "{text}");
        assert!(text.contains("frontend/"), "{text}");
        assert!(text.contains("mixed-mono"), "{text}");
        // `.` adds the directory itself.
        let out = v.on_key(key('.'));
        assert!(matches!(out, KeyOutcome::Close));
        let mut posted = None;
        while let Some(ev) = bus.try_recv() {
            if let UiEvent::App(Msg::Prompt(PromptId::AddProjectPath, Some(p))) = ev {
                posted = Some(p);
            }
        }
        assert!(posted.unwrap().ends_with("mixed-mono"));

        // Back up lands on the directory we came from.
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture("mixed-mono"));
        v.on_key(key('h'));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("rust-ws/"), "{text}");
        // The cursor sits on mixed-mono: Enter would add it, not locust.
        v.on_key(key('k'));
        v.on_key(key('k'));
        v.on_key(key('j'));
        // node-single is stored: Enter is refused with a message.
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture(""));
        v.on_key(key('/'));
        type_str(&mut v, "node-single");
        v.on_key(code(KeyCode::Enter));
        let out = v.on_key(code(KeyCode::Enter));
        assert!(matches!(out, KeyOutcome::Consumed));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("already stored"), "{text}");
    }

    #[test]
    fn s_lists_every_repo_under_the_tree() {
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture(""));
        v.on_key(key('s'));
        wait_for(&bus, &mut v, |m| matches!(m, Msg::Repos(..)));
        let text = frame(&mut v, 120, 30);
        assert!(text.contains("repos under here"), "{text}");
        // mixed-mono has no .git and no root manifest, so its apps
        // are listed one by one; a real monorepo stops at its .git.
        assert!(text.contains("mixed-mono/backend/"), "{text}");
        assert!(text.contains("py-django/"), "{text}");
        assert!(text.contains("✓ node-single"), "{text}");
        // `s` again, or `h`, returns to the plain listing.
        v.on_key(key('h'));
        let text = frame(&mut v, 120, 30);
        assert!(text.contains("pick a repo"), "{text}");
    }

    #[test]
    fn dot_dot_row_goes_up_and_question_mark_lists_the_keys() {
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture("mixed-mono"));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("../"), "{text}");
        assert!(text.contains("h up"), "{text}");
        // The cursor starts below `..`: Enter there would add backend,
        // not go up. `g` then Enter on `..` goes up.
        v.on_key(key('g'));
        let out = v.on_key(code(KeyCode::Enter));
        assert!(matches!(out, KeyOutcome::Consumed));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("rust-ws/"), "{text}");
        assert!(text.contains("mixed-mono/"), "{text}");
        // `?` opens the key list even though the browser captures input.
        let out = v.on_key(key('?'));
        let KeyOutcome::Overlay(mut help) = out else {
            panic!("expected a help overlay");
        };
        let text = frame(help.as_mut(), 120, 24);
        assert!(text.contains("enter / up"), "{text}");
        assert!(text.contains("home"), "{text}");
    }

    #[test]
    fn p_hands_over_to_the_typed_path_prompt() {
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = BrowseView::at(ws.clone(), bus.sender(), &fixture(""));
        let out = v.on_key(key('p'));
        assert!(matches!(out, KeyOutcome::Close));
        let mut seeded = None;
        while let Some(ev) = bus.try_recv() {
            if let UiEvent::App(Msg::AskPath(s)) = ev {
                seeded = Some(s);
            }
        }
        assert!(seeded.unwrap().ends_with("fixtures/"));
    }
}

mod layout {
    use super::*;
    use issei::tui::{
        msg::ConfirmId,
        views::{project_detail::ProjectView, run::RunTab, sidebar::ProjectTab},
    };

    /// node-single plus rust-ws onboarded; the Apps tab wrapped as the
    /// primary project tab.
    fn two_projects() -> (tempfile::TempDir, Shared, EventBus<Msg>, ProjectTab) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        for f in ["node-single", "rust-ws"] {
            let draft = detect::scan(&fixture(f), &Config::default()).unwrap();
            issei::onboard::onboard(&db, draft).unwrap();
        }
        let ws = Workspace::with_db(db).unwrap().shared();
        let bus: EventBus<Msg> = EventBus::new();
        let inner = Box::new(ProjectView::new(ws.clone(), bus.sender()));
        let tab = ProjectTab::new(ws.clone(), bus.sender(), inner, true);
        (dir, ws, bus, tab)
    }

    #[test]
    fn writes_from_another_connection_reach_the_views_on_the_tick() {
        let (d, ws, bus, mut tab) = two_projects();
        let reloads = |bus: &EventBus<Msg>| {
            let mut n = 0;
            while let Some(ev) = bus.try_recv() {
                n += matches!(ev, UiEvent::App(Msg::Reload)) as usize;
            }
            n
        };
        // rust-ws selected, on its second app.
        ws.borrow_mut().select_project(1);
        ws.borrow_mut().select_app(1);
        let (slug, app) = {
            let w = ws.borrow();
            (
                w.project().unwrap().slug.clone(),
                w.app().unwrap().app_id.clone(),
            )
        };
        assert_eq!(slug, "rust-ws");
        // Nothing changed: a tick posts nothing.
        tab.on_tick();
        assert_eq!(reloads(&bus), 0);
        // The CLI, say: another connection adds a project that sorts
        // first, and a story.
        let other = Db::open(d.path()).unwrap();
        let draft = detect::scan(&fixture("mixed-mono"), &Config::default()).unwrap();
        issei::onboard::onboard(&other, draft).unwrap();
        other
            .insert_story(&mut issei::model::Story::new("DEMO-1"))
            .unwrap();
        // Within a second of the last look the store is not asked.
        tab.on_tick();
        assert_eq!(reloads(&bus), 0);
        std::thread::sleep(issei::tui::workspace::WATCH_EVERY);
        tab.on_tick();
        assert_eq!(reloads(&bus), 1, "one Reload for every view");
        {
            let w = ws.borrow();
            assert_eq!(w.projects.len(), 3);
            assert!(w.stories.iter().any(|s| s.key == "DEMO-1"));
            // The same project and app, though their index moved.
            assert_eq!(w.project().unwrap().slug, slug);
            assert_eq!(w.app().unwrap().app_id, app);
        }
        // A write the views do not show (a token, a run journal) moves
        // the version but reloads nothing.
        let mut at = std::time::Instant::now();
        let mut next = || {
            at += std::time::Duration::from_secs(2);
            at
        };
        other
            .conn()
            .execute(
                "INSERT INTO tokens (key, value, expires_at, fetched_at) VALUES ('k', 'v', 0, 0)",
                [],
            )
            .unwrap();
        assert!(!ws.borrow_mut().poll_store(next()));
        // Removed elsewhere: gone here, the selection still on rust-ws.
        other.delete_project("mixed-mono").unwrap();
        assert!(ws.borrow_mut().poll_store(next()));
        assert_eq!(ws.borrow().projects.len(), 2);
        assert_eq!(ws.borrow().project().unwrap().slug, slug);
        assert_eq!(ws.borrow().app().unwrap().app_id, app);
    }

    #[test]
    fn sidebar_tree_moves_the_selection_and_shares_focus() {
        let (_d, ws, _bus, mut tab) = two_projects();
        let text = frame(&mut tab, 120, 24);
        assert!(text.contains("▸ node-single"), "{text}");
        assert!(text.contains("▸ rust-ws"), "{text}");
        assert!(!text.contains("    web"), "{text}");
        assert!(text.contains("a add  e alias  d del"), "{text}");
        assert!(text.contains("l apps"), "{text}");
        assert!(ws.borrow().side.focus);

        // The tree is folded: j is the next project, its first app shown.
        tab.on_key(key('j'));
        assert_eq!(ws.borrow().project().unwrap().slug, "rust-ws");
        assert!(!ws.borrow().side.on_app);
        let text = frame(&mut tab, 120, 24);
        assert!(text.contains("▸ rust-ws"), "{text}");
        assert!(text.contains("rust-ws — "), "{text}");
        // k: back to node-single.
        tab.on_key(key('k'));
        assert_eq!(ws.borrow().project().unwrap().slug, "node-single");
        // l unfolds its apps and lands on the first; j past the last app
        // is the next project, folded again.
        tab.on_key(key('l'));
        assert!(ws.borrow().side.on_app && ws.borrow().side.focus);
        assert_eq!(ws.borrow().app().unwrap().app_id, "web");
        let text = frame(&mut tab, 120, 24);
        assert!(text.contains("▾ node-single"), "{text}");
        tab.on_key(key('j'));
        assert_eq!(ws.borrow().project().unwrap().slug, "rust-ws");
        assert!(!ws.borrow().side.on_app);
        tab.on_key(key('k'));

        // Enter hands the keys to the content; h there (unused by the
        // Apps view) brings them back; Tab toggles too.
        tab.on_key(code(KeyCode::Enter));
        assert!(!ws.borrow().side.focus);
        let text = frame(&mut tab, 120, 24);
        assert!(text.contains("h: back to this list"), "{text}");
        assert!(tab.hints().iter().any(|(k, _)| *k == "h / Tab"));
        tab.on_key(key('h'));
        assert!(ws.borrow().side.focus);
        tab.on_key(code(KeyCode::Tab));
        assert!(!ws.borrow().side.focus);
        tab.on_key(code(KeyCode::Left));
        assert!(ws.borrow().side.focus);
        // On an app row, h folds back onto the project row.
        tab.on_key(key('l'));
        assert!(ws.borrow().side.on_app);
        tab.on_key(key('h'));
        assert!(!ws.borrow().side.on_app);
        assert!(ws.borrow().side.focus);

        // e renames the project (its alias everywhere).
        assert!(matches!(tab.on_key(key('e')), KeyOutcome::Overlay(_)));
        tab.on_msg(&Msg::Prompt(
            PromptId::ProjectAlias("node-single".into()),
            Some("Web App".into()),
        ));
        assert_eq!(ws.borrow().project().unwrap().slug, "web-app");
        tab.on_msg(&Msg::Prompt(
            PromptId::ProjectAlias("web-app".into()),
            Some("rust-ws".into()),
        ));
        assert!(ws.borrow().notice.as_deref().unwrap().contains("already"));
        tab.on_msg(&Msg::Prompt(
            PromptId::ProjectAlias("web-app".into()),
            Some("node-single".into()),
        ));
        assert_eq!(ws.borrow().project().unwrap().slug, "node-single");

        // d asks before removing; the confirmation removes.
        assert!(matches!(tab.on_key(key('d')), KeyOutcome::Overlay(_)));
        tab.on_msg(&Msg::Confirm(
            ConfirmId::DeleteProject("node-single".into()),
            true,
        ));
        assert_eq!(ws.borrow().projects.len(), 1);
        assert_eq!(ws.borrow().project().unwrap().slug, "rust-ws");
        // a opens the browser.
        assert!(matches!(tab.on_key(key('a')), KeyOutcome::Overlay(_)));
    }

    #[test]
    fn launch_picker_checks_apps_across_projects_into_one_plan() {
        use issei::tui::views::launch::LaunchView;
        let (_d, ws, bus, _tab) = two_projects();
        let mut v = LaunchView::new(ws.clone(), bus.sender());
        let text = frame(&mut v, 120, 24);
        // Every project is listed; only the selected one starts checked.
        assert!(text.contains("node-single"), "{text}");
        assert!(text.contains("rust-ws"), "{text}");
        assert!(text.contains("[x] web"), "{text}");
        assert!(text.contains("[ ] rust-ws"), "{text}");
        // Down to the rust-ws header; Space checks all of its apps.
        v.on_key(key('j'));
        v.on_key(key('j'));
        v.on_key(key(' '));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("[x] rust-ws"), "{text}");
        // Enter: one plan across both, ids prefixed by project.
        v.on_key(code(KeyCode::Enter));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("across 2 projects"), "{text}");
        assert!(text.contains("node-single/web"), "{text}");
        assert!(text.contains("rust-ws/"), "{text}");
        // The sidebar's project moves the cursor, not the selection.
        ws.borrow_mut().select_project(1);
        v.on_key(key(' '));
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("[ ] rust-ws"), "{text}");
        assert!(text.contains("[x] web"), "{text}");
        // h leaves for the sidebar.
        assert!(matches!(v.on_key(key('h')), KeyOutcome::Pass));
    }

    #[test]
    fn the_picker_s_set_keeps_the_order_apps_were_checked_in() {
        use issei::tui::views::launch::LaunchView;
        let (_d, ws, bus, _tab) = two_projects();
        let mut v = LaunchView::new(ws.clone(), bus.sender());
        frame(&mut v, 120, 24);
        // Uncheck all (a: all, a: none), check rust-ws's apps, then
        // web: web is last.
        v.on_key(key('a'));
        v.on_key(key('a'));
        v.on_key(key('j'));
        v.on_key(key('j'));
        v.on_key(key(' '));
        let rust_apps: Vec<String> = ws.borrow().projects[1]
            .apps
            .iter()
            .map(|a| a.app_id.clone())
            .collect();
        let n = rust_apps.len();
        v.on_key(key('k'));
        v.on_key(key(' '));
        // A set checked by hand starts all at once: no order numbers.
        let text = frame(&mut v, 120, 24);
        assert!(text.contains("  [x] web"), "{text}");
        assert!(!text.contains(" 1[x] "), "{text}");
        // p saves the order it was checked in; the saved profile is
        // loaded and starts in that order, so now it is numbered.
        assert!(matches!(v.on_key(key('p')), KeyOutcome::Overlay(_)));
        v.on_msg(&Msg::Prompt(PromptId::ProfileName, Some("ord".into())));
        let text = frame(&mut v, 120, 24);
        assert!(
            text.contains(&format!("{:>2}[x] web", n + 1)),
            "web is number {}: {text}",
            n + 1
        );
        assert!(text.contains(" 1[x] "), "{text}");
        let p = ws.borrow().db.get_profile("ord").unwrap().unwrap();
        let mut want: Vec<(String, String)> = rust_apps
            .iter()
            .map(|a| ("rust-ws".to_string(), a.clone()))
            .collect();
        want.push(("node-single".into(), "web".into()));
        assert_eq!(p.apps, want);
    }

    #[test]
    fn non_primary_tab_leaves_project_messages_alone() {
        let (_d, ws, bus, _tab) = two_projects();
        let inner = Box::new(ProjectView::new(ws.clone(), bus.sender()));
        let mut tab = ProjectTab::new(ws.clone(), bus.sender(), inner, false);
        tab.on_msg(&Msg::Confirm(
            ConfirmId::DeleteProject("node-single".into()),
            true,
        ));
        assert_eq!(ws.borrow().projects.len(), 2);
    }

    #[test]
    fn run_picker_in_debug_mode_writes_launch_json() {
        // A private copy of the fixture, so `w` writes nowhere shared.
        let repo = tempfile::tempdir().unwrap();
        let src = fixture("node-single");
        for e in std::fs::read_dir(&src).unwrap().flatten() {
            if e.path().is_file() {
                std::fs::copy(e.path(), repo.path().join(e.file_name())).unwrap();
            }
        }
        let store = tempfile::tempdir().unwrap();
        let db = Db::open(store.path()).unwrap();
        let draft = detect::scan(repo.path(), &Config::default()).unwrap();
        issei::onboard::onboard(&db, draft).unwrap();
        let ws = Workspace::with_db(db).unwrap().shared();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = RunTab::new(ws.clone(), bus.sender());
        let text = frame(&mut v, 130, 30);
        assert!(
            !text.contains("launch.json"),
            "run mode says nothing: {text}"
        );
        // g to the env row, j to mode, Space: run → debug; the panel
        // explains the attach entries and w writes them into the repo.
        v.on_key(key('g'));
        v.on_key(key('j'));
        v.on_key(key(' '));
        let text = frame(&mut v, 130, 30);
        assert!(text.contains("mode  debug"), "{text}");
        assert!(text.contains("launch.json"), "{text}");
        assert!(text.contains("w writes the attach entries"), "{text}");
        v.on_key(key('w'));
        let path = repo.path().join(".vscode/launch.json");
        assert!(path.exists(), "{:?}", ws.borrow().notice);
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["configurations"][0]["name"], "issei: web (local)");
        let slug = ws.borrow().project().unwrap().slug.clone();
        assert!(store.path().join(format!("launch/{slug}.json")).exists());
    }

    #[test]
    fn run_tab_shows_the_picker_then_the_dashboard() {
        use issei::launch::{RunEvent, RunState};
        let (_d, ws) = workspace();
        let bus: EventBus<Msg> = EventBus::new();
        let mut v = RunTab::new(ws.clone(), bus.sender());
        let text = frame(&mut v, 120, 20);
        assert!(text.contains("[x] web"), "{text}");
        assert!(text.contains("Enter runs pre-flight"), "{text}");

        // A run appears (as the engine would report it).
        ws.borrow_mut().run = Some(RunState::new(
            "node-single".into(),
            EnvName::Local,
            issei::model::Mode::Run,
            100,
        ));
        v.on_msg(&Msg::Run(RunEvent::Planned { apps: vec![] }));
        let text = frame(&mut v, 120, 20);
        assert!(!text.contains("Enter runs pre-flight"), "{text}");
        assert!(v.quit_guard().is_some());
        // n is refused while active; after the run ends it goes back.
        v.on_key(key('n'));
        let text = frame(&mut v, 120, 20);
        assert!(!text.contains("Enter runs pre-flight"), "{text}");
        v.on_msg(&Msg::Run(RunEvent::Stopped {
            restored: 0,
            errors: vec![],
        }));
        assert!(v.hints().iter().any(|(k, _)| *k == "n"));
        v.on_key(key('n'));
        let text = frame(&mut v, 120, 20);
        assert!(text.contains("Enter runs pre-flight"), "{text}");
        // Esc returns to the finished run.
        v.on_key(code(KeyCode::Esc));
        let text = frame(&mut v, 120, 20);
        assert!(!text.contains("Enter runs pre-flight"), "{text}");
    }
}

#[test]
fn story_tab_adds_a_story_picks_repos_and_the_agent_view_shows_the_session() {
    use issei::{
        model::{StoryState, TurnRole},
        tui::msg::{ConfirmId, PickId},
        work::{
            acp::{AgentEvent, PermOption},
            session::AgentState,
        },
    };
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut tab = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(StoryView::new(ws.clone(), bus.sender())),
        true,
    );
    let text = frame(&mut tab, 100, 24);
    assert!(text.contains("no stories"), "{text}");
    // `n` asks for a key; the answer stores a story and opens its text
    // for editing in the tab (no editor, nothing suspended). Esc with
    // nothing written leaves it empty.
    assert!(matches!(tab.on_key(key('n')), KeyOutcome::Overlay(_)));
    tab.on_msg(&Msg::Prompt(PromptId::NewStoryKey, Some("pay-1".into())));
    assert!(tab.take_suspend().is_none(), "no editor job");
    pump(&bus, &mut tab);
    assert!(tab.captures_input(), "the text field has the keyboard");
    tab.on_key(code(KeyCode::Esc));
    assert!(!tab.captures_input());
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("nothing written"),
        "{:?}",
        ws.borrow().notice
    );
    let story = ws.borrow().db.get_story("PAY-1").unwrap().unwrap();
    assert_eq!(story.state, StoryState::New);
    assert_eq!(
        ws.borrow().story().map(|s| s.key.clone()).as_deref(),
        Some("PAY-1")
    );
    // A bad reference is refused, a duplicate is selected.
    tab.on_msg(&Msg::Prompt(PromptId::StoryRef, Some("not a key".into())));
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("not a Jira key")
    );
    tab.on_msg(&Msg::Prompt(PromptId::StoryRef, Some("PAY-1".into())));
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("stored already")
    );

    // Content: `r` opens the repo picker; the pick is stored.
    ws.borrow_mut().wside.focus = false;
    assert!(matches!(tab.on_key(key('p')), KeyOutcome::Overlay(_)));
    let pid = ws.borrow().projects[0].id.unwrap();
    let sid = story.id.unwrap();
    tab.on_msg(&Msg::Picked(
        PickId::StoryRepos {
            story_id: sid,
            project_ids: vec![pid],
        },
        Some(vec![0]),
    ));
    pump(&bus, &mut tab);
    let story = ws.borrow().db.get_story("PAY-1").unwrap().unwrap();
    assert_eq!(story.repos.len(), 1);
    assert_eq!(story.repos[0].slug, "node-single");
    let text = frame(&mut tab, 100, 24);
    assert!(
        text.contains("PAY-1") && text.contains("node-single") && !text.contains("(b)"),
        "{text}"
    );
    // `s` with repos and no planning answers yet: the chat asks the
    // first question (no git, no branch).
    assert!(matches!(tab.on_key(key('s')), KeyOutcome::Goto(_)));
    assert_eq!(ws.borrow().agent.as_ref().unwrap().intake_q, Some(0));
    ws.borrow_mut().agent = None;

    // The agent view folds events in and shows them.
    let mut agent = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(AgentView::new(ws.clone(), bus.sender())),
        false,
    );
    ws.borrow_mut().wside.focus = false;
    let text = frame(&mut agent, 100, 24);
    assert!(text.contains("step 2 of 4"), "{text}");
    ws.borrow_mut().agent = Some(AgentState::new(sid, Vec::new()));
    for ev in [
        AgentEvent::Started {
            agent: "fake-acp".into(),
        },
        AgentEvent::Text("Hello there".into()),
        AgentEvent::ToolCall {
            id: "t1".into(),
            title: "Edit a.rs".into(),
            kind: "edit".into(),
            status: "pending".into(),
            locations: vec![],
        },
        AgentEvent::Permission {
            request: serde_json::json!(9),
            title: "Edit a.rs".into(),
            diffs: vec![],
            options: vec![PermOption {
                id: "ok".into(),
                name: "Allow".into(),
                kind: "allow_once".into(),
            }],
        },
    ] {
        agent.on_msg(&Msg::Work(issei::work::WorkEvent::Agent(ev)));
    }
    let text = frame(&mut agent, 100, 24);
    assert!(
        text.contains("fake-acp") && text.contains("Hello there"),
        "{text}"
    );
    assert!(text.contains("edit    Edit a.rs  [pending]"), "{text}");
    assert!(text.contains("y allow"), "{text}");
    agent.on_key(key('y'));
    assert!(ws.borrow().agent.as_ref().unwrap().pending.is_none());
    // Typing: `i` then text then Enter is refused without a handle, but
    // the input is kept.
    assert!(!agent.captures_input());
    agent.on_key(key('i'));
    assert!(agent.captures_input());
    type_str(&mut agent, "go");
    agent.on_key(code(KeyCode::Enter));
    assert!(
        ws.borrow().notice.as_deref().unwrap().contains("no agent"),
        "{:?}",
        ws.borrow().notice
    );
    agent.on_key(code(KeyCode::Esc));
    assert!(!agent.captures_input());
    agent.on_msg(&Msg::Work(issei::work::WorkEvent::Agent(
        AgentEvent::TurnDone {
            stop_reason: "end_turn".into(),
            input_tokens: Some(1),
            output_tokens: Some(2),
        },
    )));
    // The pick-up's opening line, its first question and the agent's
    // turn are stored.
    let turns = ws.borrow().db.list_turns(sid).unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].role, TurnRole::System);
    assert!(
        turns[0]
            .body
            .contains("a project name, a directory or a git URL"),
        "{}",
        turns[0].body
    );
    assert!(turns[1].body.contains("1 of 4"), "{}", turns[1].body);
    assert_eq!(turns[2].role, TurnRole::Agent);
    // Stop confirm, then delete the story through the sidebar.
    assert!(matches!(agent.on_key(key('x')), KeyOutcome::Overlay(_)));
    agent.on_msg(&Msg::Confirm(ConfirmId::StopAgent, true));
    assert!(!ws.borrow().agent.as_ref().unwrap().busy);
    tab.on_msg(&Msg::Confirm(ConfirmId::DeleteStory("PAY-1".into()), true));
    assert!(ws.borrow().db.get_story("PAY-1").unwrap().is_none());
    assert!(ws.borrow().agent.is_none(), "the session on it is dropped");
    pump(&bus, &mut tab);
}

#[test]
fn settings_mask_the_jira_token() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    ws.borrow_mut().cfg.work.jira_token = "sekrit-token".into();
    let mut v = SettingsView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 140, 50);
    assert!(text.contains("work: jira token"), "{text}");
    assert!(!text.contains("sekrit"), "{text}");
    assert!(text.contains("••••"), "{text}");
}

/// The settings table is grouped under headings; the cursor skips them
/// and the row under it is the one with the selection bar.
#[test]
fn settings_are_grouped_and_scroll_to_the_cursor() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = SettingsView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 160, 84);
    for h in [
        "  editor",
        "  debug ports",
        "  timeouts",
        "  env store",
        "  jira",
        "  story API",
        "  token endpoint",
        "  agent",
        "  branches and handover",
        "  kludge",
    ] {
        assert!(text.contains(h), "missing heading {h:?} in:\n{text}");
    }
    assert!(
        !text.contains("token: grant")
            && !text.contains("token: username")
            && !text.contains("token: password"),
        "{text}"
    );
    // Far down the list on a short screen: the row under the cursor is shown.
    for _ in 0..47 {
        v.on_key(code(KeyCode::Down));
    }
    let text = frame(&mut v, 160, 12);
    assert!(
        text.contains("work: agent")
            || text.contains("work: clone dir")
            || text.contains("work: coding standards"),
        "{text}"
    );
    assert!(
        !text.contains("editor command"),
        "scrolled past the top: {text}"
    );
}

/// Pair settings (the agent env, the token endpoint's extra fields) show
/// their keys and hide a secret value: kludge's agent env can carry a
/// token, and the table is on screen all the time.
#[test]
fn settings_show_pair_keys_and_hide_pair_secrets() {
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    {
        let mut w = ws.borrow_mut();
        w.cfg.work.agent_env = vec!["GH_TOKEN=ghp-real".into()];
        w.cfg.work.token_extra = "aud=x,client_secret=sh".into();
    }
    let mut v = SettingsView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 200, 70);
    assert!(!text.contains("ghp-real"), "{text}");
    assert!(!text.contains("=sh"), "{text}");
    assert!(text.contains("GH_TOKEN=***"), "{text}");
    assert!(text.contains("aud=x,client_secret=***"), "{text}");
}

/// The projects sidebar: letters act on the row under the cursor, and
/// only the pane with the keyboard shows a selection bar.
#[test]
fn sidebar_letters_follow_the_row_and_one_cursor_shows() {
    use issei::tui::views::sidebar::ProjectTab;
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    let mut tab = ProjectTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(ProjectView::new(ws.clone(), bus.sender())),
        true,
    );
    let theme = Theme::default();
    let selected = |tab: &mut ProjectTab| -> (usize, usize) {
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| tab.render(f, f.area(), &theme)).unwrap();
        let buf = term.backend().buffer();
        let (mut side, mut content) = (0, 0);
        for y in 0..24 {
            for x in 0..100u16 {
                if buf[(x, y)].bg == theme.selection {
                    if x < 26 { side += 1 } else { content += 1 }
                }
            }
        }
        (side, content)
    };
    // The list has the keyboard: a bar there, none in the fields.
    let (side, content) = selected(&mut tab);
    assert!(side > 0 && content == 0, "{side} {content}");
    // l unfolds onto the app row; Space turns it off and on without leaving.
    tab.on_key(key('l'));
    assert!(matches!(tab.on_key(key(' ')), KeyOutcome::Consumed));
    assert!(!ws.borrow().app().unwrap().enabled);
    tab.on_key(key(' '));
    assert!(ws.borrow().app().unwrap().enabled);
    // d on an app row explains instead of offering to remove the project.
    assert!(matches!(tab.on_key(key('d')), KeyOutcome::Consumed));
    assert!(ws.borrow().notice.as_deref().unwrap().contains("Space"));
    // e on an app row is the fields; the bar moves with the keyboard.
    assert!(matches!(tab.on_key(key('e')), KeyOutcome::Consumed));
    assert!(!ws.borrow().side.focus);
    let (side, content) = selected(&mut tab);
    assert!(side == 0 && content > 0, "{side} {content}");
    // h back, k to the project row: e is the alias prompt, Space flips all.
    tab.on_key(key('h'));
    tab.on_key(key('k'));
    assert!(ws.borrow().side.focus && !ws.borrow().side.on_app);
    assert!(matches!(tab.on_key(key('e')), KeyOutcome::Overlay(_)));
    tab.on_key(key(' '));
    assert!(!ws.borrow().app().unwrap().enabled);
    tab.on_key(key(' '));
    assert!(ws.borrow().app().unwrap().enabled);
}

#[test]
fn the_pickers_profiles_are_yours_not_the_one_app_defaults() {
    use issei::tui::views::launch::LaunchView;
    let (_d, ws) = workspace();
    // The store still makes one per app (`launch --profile web`, Pluck
    // and the profiles screen use it) ...
    let p = ws.borrow().db.get_profile("web").unwrap().unwrap();
    assert!(p.default);
    assert_eq!(p.apps, vec![("node-single".to_string(), "web".to_string())]);
    // ... but the classic picker lists only the ones you saved (6.0.0):
    // one row per app was a second copy of the app list.
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = LaunchView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 120, 30);
    assert!(!text.contains("app(s)"), "{text}");
    assert!(text.contains("[x] web"), "{text}");
}

/// A long app id ends in `…` with a gap after it, in the rows and in
/// the pre-flight findings; the legend is one line at the top.
#[test]
fn the_pickers_columns_have_gaps_and_long_ids_an_ellipsis() {
    use issei::{
        model::{App, AppKind, AppRole, Project},
        tui::views::launch::{LEGEND, LaunchView},
    };
    let (_d, ws) = workspace();
    let other = tempfile::tempdir().unwrap();
    {
        let w = ws.borrow();
        let mut a = App::new("an-app-id-far-longer-than-any-column", ".", AppKind::Custom);
        a.role = AppRole::Service;
        a.default_port = Some(3999);
        a.run = vec!["definitely-not-a-program-xyz".into()];
        let mut p = Project {
            id: None,
            slug: "long".into(),
            name: "long".into(),
            root: other.path().to_path_buf(),
            apps: vec![a],
            added_at: String::new(),
        };
        w.db.insert_project(&mut p).unwrap();
    }
    ws.borrow_mut().reload().unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = LaunchView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 160, 30);
    assert!(text.contains(LEGEND), "{text}");
    let row = text
        .lines()
        .find(|l| l.contains("an-app-id-far-longer"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(row.contains("an-app-id-far-longer-th…  custom "), "{row}");
    assert!(!row.contains("columncustom"), "{row}");
    // The short id lines up with it, with the same gap.
    let web = text.lines().find(|l| l.contains("[x] web ")).unwrap();
    assert!(
        web.contains(&format!("web{}  node ", " ".repeat(21))),
        "{web}"
    );
    // Pre-flight: the findings cut the id the same way. Space on the
    // `long` project row checks its app.
    v.on_key(key('g'));
    v.on_key(key('j'));
    v.on_key(key('j'));
    v.on_key(key(' '));
    v.on_key(code(KeyCode::Enter));
    let text = frame(&mut v, 160, 30);
    let finding = text
        .lines()
        .find(|l| l.contains("error ") && l.contains("an-app-id"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(finding.contains("long/an-app-id-far-long…  "), "{finding}");
}

#[test]
fn run_picker_saves_loads_and_deletes_profiles() {
    use issei::{
        model::EnvName,
        tui::{msg::ConfirmId, views::launch::LaunchView},
    };
    let (_d, ws) = workspace();
    // The app's default profile (its own test below) is out of the way
    // here, so the rows and counts are the saved ones.
    assert!(ws.borrow().db.delete_profile("web").unwrap());
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = LaunchView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 120, 30);
    assert!(text.contains("p saves the set as a profile"), "{text}");
    // p asks for a name; the checked set (node-single's enabled apps)
    // is saved under it with the env and mode on top.
    assert!(matches!(v.on_key(key('p')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::ProfileName, Some("dev".into())));
    let p = ws.borrow().db.get_profile("dev").unwrap().unwrap();
    assert!(
        p.apps
            .contains(&("node-single".to_string(), "web".to_string())),
        "{:?}",
        p.apps
    );
    assert_eq!(p.env, EnvName::Local);
    let text = frame(&mut v, 120, 30);
    assert!(text.contains("— profile dev"), "{text}");
    assert!(text.contains("local  run    1 app(s)"), "{text}");
    // Change the env, save again under the same name: replaced.
    v.on_key(key('g'));
    v.on_key(key(' '));
    assert!(matches!(v.on_key(key('p')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::ProfileName, Some("dev".into())));
    assert_eq!(
        ws.borrow().db.get_profile("dev").unwrap().unwrap().env,
        EnvName::Dev
    );
    assert_eq!(ws.borrow().db.list_profiles().unwrap().len(), 1);
    // Uncheck everything, then load the profile from its row: the apps
    // and env come back.
    v.on_key(key('a'));
    v.on_key(key('a'));
    let text = frame(&mut v, 120, 30);
    assert!(!text.contains("— profile dev"), "{text}");
    v.on_key(key('g'));
    v.on_key(key('j'));
    v.on_key(key('j'));
    v.on_key(key(' '));
    let text = frame(&mut v, 120, 30);
    assert!(
        text.contains("— profile dev") && text.contains("[x] web"),
        "{text}"
    );
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("profile dev: 1 app(s), dev run"),
        "{:?}",
        ws.borrow().notice
    );
    // d on the row asks, then deletes.
    assert!(matches!(v.on_key(key('d')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Confirm(ConfirmId::DeleteProfile("dev".into()), true));
    assert!(ws.borrow().db.list_profiles().unwrap().is_empty());
    let text = frame(&mut v, 120, 30);
    assert!(!text.contains("dev             "), "{text}");
}

/// `issei fake story` (its Jira half): the child, killed on drop, and
/// its base URL.
struct FakeJira(std::process::Child, String);

impl Drop for FakeJira {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fake_jira() -> FakeJira {
    use std::io::{BufRead, BufReader};
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["fake", "story", "--port", "0"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("fake server");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit(' ').next().unwrap().to_string();
    FakeJira(child, format!("http://127.0.0.1:{port}"))
}

fn is_mine(m: &Msg) -> bool {
    matches!(m, Msg::Work(issei::work::WorkEvent::Mine { .. }))
}

/// The stories sidebar lists your open Jira issues (`find @me`) under
/// the stored ones, asked on the engine when the tab first shows; Enter
/// on one adds it as `a` with its key does and selects it; `f` asks
/// again; a refused token is one dim line, never a dialog.
#[test]
fn story_tab_lists_your_open_jira_stories_and_enter_adds_one() {
    use issei::{
        model::Story,
        tui::{engine::Engine, workspace::MineState},
        work::WorkEvent,
    };
    let fake = fake_jira();
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    {
        let mut w = ws.borrow_mut();
        let root = w.db.root().to_path_buf();
        w.engine = Some(Engine::start(bus.sender(), root).unwrap());
        w.cfg.work.jira_url = fake.1.clone();
        w.cfg.work.jira_user = "fake-user".into();
        w.cfg.work.jira_token = "fake-jira-token".into();
        let mut s = Story::new("LOCAL-1");
        s.summary = "Stored first".into();
        w.db.insert_story(&mut s).unwrap();
        w.reload().unwrap();
    }
    let mut tab = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(StoryView::new(ws.clone(), bus.sender())),
        true,
    );
    // The first render asks; the stored story shows at once.
    let text = frame(&mut tab, 100, 24);
    assert_eq!(ws.borrow().mine.state, MineState::Loading);
    assert!(
        text.contains("LOCAL-1") && text.contains("asking Jira"),
        "{text}"
    );
    pump_until(&bus, &mut tab, is_mine);
    let text = frame(&mut tab, 100, 24);
    // Open ones only (PAY-2 is done), newest updated first.
    assert!(text.contains("your Jira"), "{text}");
    let (p4, p1) = (text.find("PAY-4").unwrap(), text.find("PAY-1").unwrap());
    assert!(p4 < p1 && !text.contains("PAY-2"), "{text}");
    assert!(text.contains("+ PAY-1        In Progr"), "{text}");
    assert_eq!(ws.borrow().story_rows(), 3);
    assert_eq!(ws.borrow().sel_story, 0, "the cursor stayed on LOCAL-1");

    // j onto PAY-4: no stored story; the pane says how to go on.
    tab.on_key(key('j'));
    assert!(ws.borrow().story().is_none());
    assert_eq!(ws.borrow().mine_selected().unwrap().key, "PAY-4");
    let text = frame(&mut tab, 100, 24);
    assert!(
        text.contains("Issue PAY-4 from the fake Jira") && text.contains("not added yet"),
        "{text}"
    );
    // Enter adds it (fetched like `a PAY-4`) and selects it; it leaves
    // the Jira group.
    tab.on_key(code(KeyCode::Enter));
    assert_eq!(
        ws.borrow().story().map(|s| s.key.clone()).as_deref(),
        Some("PAY-4")
    );
    pump_until(
        &bus,
        &mut tab,
        |m| matches!(m, Msg::Work(WorkEvent::Fetched { key, .. }) if key == "PAY-4"),
    );
    let s = ws.borrow().db.get_story("PAY-4").unwrap().unwrap();
    assert_eq!(s.summary, "Story PAY-4 from the fake Jira");
    let rows: Vec<String> = ws
        .borrow()
        .mine_rows()
        .iter()
        .map(|f| f.key.clone())
        .collect();
    assert_eq!(rows, ["PAY-1"]);
    assert_eq!(ws.borrow().story_rows(), 3);

    // A refused token: `f` asks again, one dim line, no dialog.
    ws.borrow_mut().cfg.work.jira_token = "wrong".into();
    ws.borrow_mut().wside.focus = true;
    tab.on_key(key('f'));
    pump_until(&bus, &mut tab, is_mine);
    assert!(matches!(ws.borrow().mine.state, MineState::Failed(_)));
    assert!(tab.take_overlay().is_none(), "never a dialog");
    let text = frame(&mut tab, 100, 24);
    assert!(
        text.contains("Jira: Jira refused") && !text.contains("PAY-1 "),
        "{text}"
    );
    // Fixed: `f` brings the rows back.
    ws.borrow_mut().cfg.work.jira_token = "fake-jira-token".into();
    tab.on_key(key('f'));
    pump_until(&bus, &mut tab, is_mine);
    assert_eq!(ws.borrow().mine.state, MineState::Ready);
    assert!(frame(&mut tab, 100, 24).contains("PAY-1"));
}

/// With only the story API set (no Jira token) the group never shows
/// and Jira is never asked; turning Jira on in Settings asks.
#[test]
fn story_tab_with_only_the_story_api_makes_no_jira_call() {
    use issei::tui::workspace::MineState;
    let (_d, ws) = workspace();
    let bus: EventBus<Msg> = EventBus::new();
    {
        let mut w = ws.borrow_mut();
        w.cfg.work.story_api_url = "http://127.0.0.1:9/story".into();
        w.cfg.work.jira_url = "http://127.0.0.1:9".into();
    }
    let mut tab = StoryTab::new(
        ws.clone(),
        bus.sender(),
        Box::new(StoryView::new(ws.clone(), bus.sender())),
        true,
    );
    let text = frame(&mut tab, 100, 24);
    assert_eq!(ws.borrow().mine.state, MineState::Off);
    assert!(
        text.contains("no stories") && !text.contains("your Jira"),
        "{text}"
    );
    assert!(bus.try_recv().is_none(), "nothing was asked");
    tab.on_key(key('f'));
    assert_eq!(ws.borrow().mine.state, MineState::Off);
    assert!(
        ws.borrow()
            .notice
            .as_deref()
            .unwrap()
            .contains("work: jira token"),
        "{:?}",
        ws.borrow().notice
    );
    // A token set since (Settings): the next render asks (no engine
    // here, so it stays Loading).
    ws.borrow_mut().cfg.work.jira_token = "t".into();
    frame(&mut tab, 100, 24);
    assert_eq!(ws.borrow().mine.state, MineState::Loading);
}
