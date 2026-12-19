//! *Open editor on debug* and `C` with a fake `code`: a script that
//! records its argv and working folder, so no editor or window is ever
//! started. The editor opens on a project once every debugged app of
//! that project listens (`debug_ready`), once per project per run; a
//! terminal editor is not started under the TUI on its own; with no
//! editor at all the one no-editor line is said. A test binary of its
//! own because one test clears the process's `VISUAL` / `EDITOR`.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    db::Db,
    launch::{
        AppSummary, LaunchPlan, RunEvent, RunState,
        plan::{AppLaunch, ReadyCheck},
    },
    model::{AppKind, AppRole, DebugKind, EnvName, Mode},
    tui::{
        EventBus, KeyOutcome, UiEvent, View,
        msg::Msg,
        views::{dashboard::DashboardView, store_env::NO_EDITOR},
        workspace::{Shared, Workspace},
    },
};

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

/// A fake editor at `<dir>/bin/<name>`: each call appends one line,
/// its working folder then its arguments, tab-separated, to `calls`,
/// in one write (two editors run at once must not interleave).
fn fake_editor(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = dir.join("calls.txt");
    let fake = bin.join(name);
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nt=$(printf '\\t')\nline=\"$PWD\"\nfor a in \"$@\"; do line=\"$line$t$a\"; done\nprintf '%s\\n' \"$line\" >> '{}'\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    (fake, calls)
}

/// The calls recorded so far, waiting up to 5 s for `n` of them (the
/// editor runs detached), then 300 ms more for any extra one.
fn calls(path: &Path, n: usize) -> Vec<Vec<String>> {
    let read = || -> Vec<Vec<String>> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('\t').map(String::from).collect())
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while read().len() < n && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    read()
}

fn launch(slug: &str, id: &str, root: &Path, kind: DebugKind, port: u16) -> AppLaunch {
    AppLaunch {
        app_id: id.into(),
        project_slug: slug.into(),
        root: root.to_path_buf(),
        kind: AppKind::Custom,
        role: AppRole::Service,
        pre: None,
        argv: vec!["true".into()],
        cwd: root.to_path_buf(),
        env: Vec::new(),
        env_unset: Vec::new(),
        base: Default::default(),
        origins: Default::default(),
        venv: None,
        env_target: root.join(format!("{id}.env")),
        env_source: None,
        env_text: String::new(),
        env_policy: issei::model::EnvPolicy::Replace,
        env_kept: 0,
        port: None,
        debug_port: (kind != DebugKind::Lldb).then_some(port),
        ready: ReadyCheck::Exit0,
        debug_kind: kind,
        debug_program: None,
        warnings: Vec::new(),
        errors: Vec::new(),
        notes: Vec::new(),
        mode: Mode::Debug,
        debug_wait: false,
        secret_keys: Vec::new(),
        entry: None,
        native: None,
    }
}

struct Rig {
    _store: tempfile::TempDir,
    ws: Shared,
    bus: EventBus<Msg>,
    view: DashboardView,
}

/// A dashboard over a run of `apps` (all debugged), the editor set to
/// `command` with `args`.
fn rig(apps: Vec<AppLaunch>, command: &str, args: &[&str], terminal: bool) -> Rig {
    let store = tempfile::tempdir().unwrap();
    let db = Db::open(store.path()).unwrap();
    let mut w = Workspace::with_db(db).unwrap();
    w.cfg.editor.command = command.into();
    w.cfg.editor.args = args.iter().map(|s| s.to_string()).collect();
    w.cfg.editor.terminal = Some(terminal);
    w.cfg.editor.open_on_debug = true;
    w.run = Some(RunState::new("t".into(), EnvName::Local, Mode::Debug, 100));
    w.last_plan = Some(LaunchPlan {
        project_slug: "t".into(),
        project_id: None,
        root: apps[0].root.clone(),
        env: EnvName::Local,
        mode: Mode::Debug,
        apps: apps.clone(),
        ordered: false,
        db_env: None,
    });
    let ws = w.shared();
    let bus: EventBus<Msg> = EventBus::new();
    let mut view = DashboardView::new(ws.clone(), bus.sender());
    view.on_msg(&Msg::Run(RunEvent::Planned {
        apps: apps
            .iter()
            .map(|a| AppSummary {
                app_id: a.app_id.clone(),
                kind: a.kind,
                role: a.role,
                port: None,
                debug_port: a.debug_port,
                argv: a.argv.clone(),
                venv: None,
                mode: Mode::Debug,
                adapter: a.adapter(),
            })
            .collect(),
    }));
    Rig {
        _store: store,
        ws,
        bus,
        view,
    }
}

fn ready(r: &mut Rig, a: &AppLaunch, pid: u32) {
    r.view.on_msg(&Msg::Run(RunEvent::DebugReady {
        app_id: a.app_id.clone(),
        adapter: a.debug_kind,
        port: a.debug_port,
        pid,
        root: a.root.clone(),
        cwd: a.cwd.clone(),
        launch_json: None,
        config: format!("issei: {} (local)", a.app_id),
        entry: None,
        native: None,
    }));
}

fn notice(r: &Rig) -> String {
    r.ws.borrow().notice.clone().unwrap_or_default()
}

#[test]
fn a_gui_editor_opens_on_the_project_once_both_of_its_apps_listen() {
    let d = tempfile::tempdir().unwrap();
    let (code, log) = fake_editor(d.path(), "code");
    let root = d.path().join("shop");
    std::fs::create_dir_all(&root).unwrap();
    let api = launch("shop", "api", &root, DebugKind::Debugpy, 5678);
    let web = launch("shop", "web", &root, DebugKind::Node, 9229);
    // VS Code's own defaults: `--wait {files}`.
    let mut r = rig(
        vec![api.clone(), web.clone()],
        code.to_str().unwrap(),
        &["--wait", "{files}"],
        false,
    );
    // Spawned, launch.json written: nothing opens yet.
    r.view.on_msg(&Msg::Run(RunEvent::LaunchJsonWritten(
        root.join(".vscode/launch.json"),
    )));
    ready(&mut r, &api, 101);
    assert!(calls(&log, 1).is_empty(), "opened before web listens");
    ready(&mut r, &web, 102);
    let root_s = root.display().to_string();
    // One call: in the project folder, the folder as the argument, no
    // `--wait` (it runs detached; nothing would wait on it).
    let got = calls(&log, 1);
    assert_eq!(got.len(), 1, "{got:?}");
    let pwd = std::fs::canonicalize(&got[0][0]).unwrap();
    assert_eq!(pwd, std::fs::canonicalize(&root).unwrap());
    assert_eq!(got[0][1..], [root_s]);
    assert!(
        notice(&r).contains("C copies the attach config"),
        "{}",
        notice(&r)
    );
    // Again (a debugger that restarts): not a second window.
    ready(&mut r, &api, 101);
    assert_eq!(calls(&log, 2).len(), 1);
    let _ = &r.bus;
}

#[test]
fn two_projects_open_one_editor_each_on_its_own_folder() {
    let d = tempfile::tempdir().unwrap();
    let (code, log) = fake_editor(d.path(), "code");
    let (a_root, b_root) = (d.path().join("alpha"), d.path().join("beta"));
    std::fs::create_dir_all(&a_root).unwrap();
    std::fs::create_dir_all(&b_root).unwrap();
    let a = launch("alpha", "alpha/api", &a_root, DebugKind::Debugpy, 5678);
    let b = launch("beta", "beta/api", &b_root, DebugKind::Debugpy, 5679);
    // `{root}` in the args: used as given, `{files}` then adds nothing.
    let mut r = rig(
        vec![a.clone(), b.clone()],
        code.to_str().unwrap(),
        &["-n", "{root}", "{files}"],
        false,
    );
    ready(&mut r, &a, 201);
    ready(&mut r, &b, 202);
    let got = calls(&log, 2);
    assert_eq!(got.len(), 2, "{got:?}");
    let mut folders: Vec<Vec<String>> = got.iter().map(|c| c[1..].to_vec()).collect();
    folders.sort();
    assert_eq!(
        folders,
        [
            vec!["-n".to_string(), a_root.display().to_string()],
            vec!["-n".to_string(), b_root.display().to_string()],
        ]
    );
}

#[test]
fn a_terminal_editor_waits_for_o_and_o_opens_the_debugged_project() {
    let d = tempfile::tempdir().unwrap();
    let (nvim, log) = fake_editor(d.path(), "nvim");
    let root = d.path().join("shop");
    std::fs::create_dir_all(&root).unwrap();
    let api = launch("shop", "api", &root, DebugKind::Debugpy, 5678);
    let mut r = rig(
        vec![api.clone()],
        nvim.to_str().unwrap(),
        &["--wait", "{files}"],
        true,
    );
    ready(&mut r, &api, 301);
    // Not started under the TUI on its own.
    assert!(calls(&log, 1).is_empty());
    assert!(notice(&r).contains("press o to open"), "{}", notice(&r));
    // `o` suspends the TUI for it (a terminal editor keeps `--wait`).
    assert!(matches!(r.view.on_key(key('o')), KeyOutcome::Suspend(_)));
}

#[test]
fn open_on_debug_off_opens_nothing_and_no_editor_says_so_once() {
    let d = tempfile::tempdir().unwrap();
    let (code, log) = fake_editor(d.path(), "code");
    let root = d.path().join("shop");
    std::fs::create_dir_all(&root).unwrap();
    let api = launch("shop", "api", &root, DebugKind::Debugpy, 5678);

    let mut r = rig(vec![api.clone()], code.to_str().unwrap(), &[], false);
    r.ws.borrow_mut().cfg.editor.open_on_debug = false;
    ready(&mut r, &api, 401);
    assert!(calls(&log, 1).is_empty());

    // No editor at all: the setting empty, `$VISUAL` / `$EDITOR` unset.
    // SAFETY: this binary's only test that reads them; set before any
    // thread of it reads the environment.
    unsafe {
        std::env::remove_var("VISUAL");
        std::env::remove_var("EDITOR");
    }
    let mut r = rig(vec![api.clone()], "", &[], false);
    ready(&mut r, &api, 402);
    assert_eq!(notice(&r), NO_EDITOR);
    // `o` too: the same line, not an IO error.
    r.ws.borrow_mut().notice = None;
    assert!(matches!(r.view.on_key(key('o')), KeyOutcome::Consumed));
    assert_eq!(notice(&r), NO_EDITOR);
    assert!(calls(&log, 1).is_empty());
}

#[test]
fn c_copies_every_listening_app_s_attach_config() {
    let d = tempfile::tempdir().unwrap();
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
    let root = d.path().join("shop");
    let api_dir = root.join("services/api");
    std::fs::create_dir_all(&api_dir).unwrap();
    let mut api = launch("shop", "api", &root, DebugKind::Debugpy, 5678);
    api.cwd = api_dir.clone();
    let web = launch("shop", "web", &root, DebugKind::Node, 9229);
    let mut r = rig(vec![api.clone(), web.clone()], "", &[], false);
    r.ws.borrow_mut().cfg.editor.open_on_debug = false;
    r.view = DashboardView::new(r.ws.clone(), r.bus.sender()).search_path(&bin);

    // Nothing listens yet: says so, copies nothing.
    r.view.on_key(key('C'));
    assert!(
        notice(&r).contains("nothing to attach to"),
        "{}",
        notice(&r)
    );
    ready(&mut r, &api, 501);
    ready(&mut r, &web, 502);
    // The log has the one-line config of each.
    let logged =
        r.ws.borrow()
            .run
            .as_ref()
            .unwrap()
            .apps
            .iter()
            .flat_map(|a| a.logs.iter())
            .filter(|l| {
                l.text
                    .starts_with("attach config (VS Code launch.json, C copies it): {")
            })
            .count();
    assert_eq!(logged, 2);
    r.view.on_key(key('C'));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(UiEvent::App(m)) = r.bus.try_recv() {
            let done = matches!(m, Msg::LogExported(_));
            r.view.on_msg(&m);
            if done {
                break;
            }
        }
        assert!(Instant::now() < deadline, "no copy");
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(not(target_os = "linux"))]
    {
        assert!(
            notice(&r).starts_with("copied the attach config of 2 app(s)"),
            "{}",
            notice(&r)
        );
        let text = std::fs::read_to_string(&clip).unwrap();
        let v: serde_json::Value = serde_json::from_str(&format!("[{text}]")).unwrap();
        let api_s = api_dir.display().to_string();
        assert_eq!(v[0]["name"], "Attach api (issei)");
        assert_eq!(v[0]["connect"]["port"], 5678);
        assert_eq!(v[0]["pathMappings"][0]["localRoot"], api_s.as_str());
        assert_eq!(v[0]["pathMappings"][0]["remoteRoot"], api_s.as_str());
        assert_eq!(v[1]["type"], "node");
        assert_eq!(v[1]["port"], 9229);
        assert_eq!(v[1]["cwd"], root.display().to_string().as_str());
    }
}
