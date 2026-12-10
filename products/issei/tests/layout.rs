//! The project-first layout (`issei --projects`, `layout = projects`)
//! next to the classic one: which one opens, the classic tabs as they
//! were, the projects / profiles / running screens driven through the
//! real app (`App::handle` / `App::step`, as the loop drives it).

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::{Config, Layout},
    db::Db,
    detect,
    model::{App as StoredApp, AppKind, AppRole, EnvName, Mode, Profile, Project},
    projenv::{self, Answers, Target},
    tui::{
        App, EventBus, Theme, UiEvent, View,
        app::Ticker,
        engine::Engine,
        host,
        msg::Msg,
        views::{PROFILES, PROJECTS, RUNNING, launch::LaunchView, projects::ProjectsView},
        workspace::{Shared, Workspace},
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

fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 30000 + (std::process::id() % 200) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
}

/// The app as `issei` builds it, over a store in a temp dir.
struct Harness {
    _dir: tempfile::TempDir,
    app: App<Msg>,
    ws: Shared,
    ticker: Ticker,
}

impl Harness {
    /// `fill` stores what the test needs before the workspace opens.
    fn new(flag: Option<Layout>, fill: impl FnOnce(&Db, &Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let db = Db::open(&path.join("store")).unwrap();
        fill(&db, &path);
        let ws = Workspace::with_db(db).unwrap().shared();
        let bus: EventBus<Msg> = EventBus::new();
        let tx = bus.sender();
        let mut app = App::new(bus, Theme::default());
        let layout = host::layout_for(flag, &ws.borrow().cfg);
        host::push_layout(&mut app, &ws, &tx, layout);
        Self {
            _dir: dir,
            app,
            ws,
            ticker: Ticker::new(Duration::from_millis(250), Instant::now()),
        }
    }

    /// A launch engine, as `run_tui` starts it.
    fn with_engine(self) -> Self {
        {
            let mut w = self.ws.borrow_mut();
            let root = w.db.root().to_path_buf();
            w.engine = Some(Engine::start(self.app.sender(), root).unwrap());
        }
        self
    }

    fn key(&mut self, c: char) {
        self.code(KeyCode::Char(c));
    }

    fn code(&mut self, c: KeyCode) {
        self.app
            .handle(UiEvent::Key(KeyEvent::new(c, KeyModifiers::NONE)));
        self.step();
    }

    fn type_str(&mut self, s: &str) {
        for c in s.chars() {
            self.key(c);
        }
    }

    fn step(&mut self) {
        self.app.step(None, Instant::now(), &mut self.ticker);
    }

    /// Step the loop until `done` (or panic after 20 s).
    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            self.step();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = self.screen(120, 36);
        panic!("timed out waiting for {what}:\n{s}");
    }

    fn screen(&mut self, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| self.app.render(f)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn titles(&self) -> Vec<String> {
        (0..self.app.view_count())
            .map(|i| self.app.view(i).unwrap().title().to_string())
            .collect()
    }

    fn notice(&self) -> String {
        self.ws.borrow().notice.clone().unwrap_or_default()
    }

    fn select(&mut self, slug: &str) {
        let mut w = self.ws.borrow_mut();
        let i = w.projects.iter().position(|p| p.slug == slug).unwrap();
        w.select_project(i);
    }

    fn shutdown(&mut self) {
        if let Some(e) = self.ws.borrow_mut().engine.take() {
            e.shutdown(Duration::from_secs(10));
        }
    }
}

fn onboard(db: &Db, root: &Path) {
    let draft = detect::scan(root, &Config::default()).unwrap();
    issei::onboard::onboard(db, draft).unwrap();
}

/// The classic tabs, as they have always been.
const CLASSIC: [&str; 9] = [
    "apps", "env", "run", "story", "agent", "lint", "settings", "store", "logs",
];

#[test]
fn classic_opens_by_default_and_with_classic_and_projects_only_when_asked() {
    let mut cfg = Config::default();
    assert_eq!(cfg.layout, "classic");
    assert_eq!(host::layout_for(None, &cfg), Layout::Classic);
    assert_eq!(
        host::layout_for(Some(Layout::Projects), &cfg),
        Layout::Projects
    );
    cfg.layout = "projects".into();
    assert_eq!(host::layout_for(None, &cfg), Layout::Projects);
    // `--classic` wins over the setting.
    assert_eq!(
        host::layout_for(Some(Layout::Classic), &cfg),
        Layout::Classic
    );
    // Anything unreadable is the classic one.
    cfg.layout = "tiles".into();
    assert_eq!(host::layout_for(None, &cfg), Layout::Classic);

    // The setting is stored and read like any other.
    let h = Harness::new(None, |db, _| {
        let mut c = Config::load(db).unwrap();
        c.layout = "classic".into();
        c.save(db).unwrap();
    });
    assert_eq!(h.titles(), CLASSIC);
    let h = Harness::new(None, |db, _| {
        let mut c = Config::load(db).unwrap();
        c.layout = "projects".into();
        c.save(db).unwrap();
    });
    assert_eq!(
        h.titles(),
        [
            "projects",
            "profiles",
            "running (0)",
            "story",
            "agent",
            "lint",
            "settings",
            "store",
            "logs"
        ]
    );
    let h = Harness::new(Some(Layout::Classic), |db, _| {
        let mut c = Config::load(db).unwrap();
        c.layout = "projects".into();
        c.save(db).unwrap();
    });
    assert_eq!(h.titles(), CLASSIC);
}

/// The classic layout built through the new selection is the classic
/// app: every tab draws the same frame as `push_tabs` alone.
#[test]
fn the_classic_layout_renders_as_before_with_the_new_code_present() {
    let fill = |db: &Db, _: &Path| onboard(db, &fixture("node-single"));
    for flag in [None, Some(Layout::Classic)] {
        let mut new = Harness::new(flag, fill);
        // The same store, the old way.
        let mut old = {
            let bus: EventBus<Msg> = EventBus::new();
            let tx = bus.sender();
            let mut app = App::new(bus, Theme::default());
            host::push_tabs(&mut app, &new.ws, &tx);
            app
        };
        assert_eq!(new.titles(), CLASSIC);
        for i in 0..9usize {
            new.app.select(i);
            old.select(i);
            let a = new.screen(120, 36);
            let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
            term.draw(|f| old.render(f)).unwrap();
            let buf = term.backend().buffer();
            let b = (0..36u16)
                .map(|y| {
                    (0..120u16)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(a, b, "tab {i}");
            assert!(!a.contains("projects ("), "tab {i}:\n{a}");
        }
    }
}

#[test]
fn the_projects_layout_s_digits_reach_every_screen() {
    let mut h = Harness::new(Some(Layout::Projects), |db, _| {
        onboard(db, &fixture("node-single"))
    });
    for d in 1..=9u32 {
        h.key(char::from_digit(d, 10).unwrap());
        assert_eq!(h.app.active(), (d - 1) as usize);
    }
    h.key('1');
    let s = h.screen(120, 36);
    let bar = s.lines().next().unwrap();
    for t in [
        "projects",
        "profiles",
        "running (0)",
        "story",
        "lint",
        "logs",
    ] {
        assert!(bar.contains(t), "{bar}");
    }
    // On the page too: a digit is never taken.
    h.code(KeyCode::Enter);
    h.key('3');
    assert_eq!(h.app.active(), RUNNING);
    h.key('2');
    assert_eq!(h.app.active(), PROFILES);
    h.key('1');
    assert_eq!(h.app.active(), PROJECTS);
    println!("{}", h.screen(120, 36));
}

#[test]
fn two_hundred_projects_filter_as_you_type_without_blocking() {
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        for i in 0..200 {
            let slug = format!("proj-{i:03}");
            let mut a = StoredApp::new("svc", ".", AppKind::Custom);
            a.run = vec!["true".into()];
            let mut p = Project {
                id: None,
                slug: slug.clone(),
                name: slug.clone(),
                root: path.join(&slug),
                apps: vec![a],
                added_at: String::new(),
            };
            db.insert_project(&mut p).unwrap();
        }
    });
    let t = Instant::now();
    let s = h.screen(120, 36);
    assert!(s.contains("projects (200)"), "{s}");
    let first = t.elapsed();
    h.key('/');
    let mut worst = Duration::ZERO;
    for c in "proj-19".chars() {
        h.key(c);
        let t = Instant::now();
        let _ = h.screen(120, 36);
        worst = worst.max(t.elapsed());
    }
    h.code(KeyCode::Enter);
    let s = h.screen(120, 36);
    // proj-190 … proj-199: ten.
    let listed: Vec<&str> = s
        .lines()
        .filter_map(|l| l.split('│').nth(1))
        .filter(|c| c.trim_start().starts_with("proj-"))
        .collect();
    assert_eq!(listed.len(), 10, "{s}");
    assert!(s.contains("/proj-19"), "{s}");
    // The selection followed the filter onto a listed project.
    let sel = h.ws.borrow().project().unwrap().slug.clone();
    assert!(sel.contains("19"), "{sel}");
    assert!(
        first < Duration::from_secs(1) && worst < Duration::from_millis(500),
        "a frame took {first:?} / {worst:?}"
    );
    // Esc in the filter clears it.
    h.key('/');
    h.code(KeyCode::Esc);
    let s = h.screen(120, 36);
    assert!(s.contains("projects (200)"), "{s}");
}

/// vscode-mono with its folder app's run command set to `folder_run`
/// and the `Widget web` launch config (`node src/index.js` at the root)
/// imported as an app, as a store from before 6.0.0 has it (6.0.0's
/// onboarding makes a config running an app's program that app's debug
/// setup instead, and its first open folds such twins: this is the
/// shape the page still has to show when a twin is left).
fn vscode_project(db: &Db, path: &Path, folder_run: &[&str]) {
    let repo = path.join("vscode-mono");
    copy_dir(&fixture("vscode-mono"), &repo);
    let mut draft = detect::scan(&repo, &Config::default()).unwrap();
    for a in &mut draft.apps {
        a.run = folder_run.iter().map(|s| s.to_string()).collect();
        a.debug = Vec::new();
    }
    for c in &mut draft.vscode {
        c.debugs = None;
        c.checked = c.name == "Widget web";
    }
    issei::onboard::onboard(db, draft).unwrap();
}

/// A projects view over `ws`, drawn until its launch configs are read.
fn page_over(ws: &Shared, bus: &EventBus<Msg>) -> (ProjectsView, String) {
    let mut v = ProjectsView::new(ws.clone(), bus.sender());
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        v.poll();
        let s = draw(&mut v);
        if !s.contains("reading .vscode") {
            return (v, s);
        }
        assert!(Instant::now() < end, "{s}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn store_with(fill: impl FnOnce(&Db, &Path)) -> (tempfile::TempDir, Shared) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let db = Db::open(&path.join("store")).unwrap();
    fill(&db, &path);
    (dir, Workspace::with_db(db).unwrap().shared())
}

/// The app ids and the mode of the plan the page's last pre-flight
/// built.
fn planned(v: &ProjectsView) -> (Vec<String>, Mode) {
    let p = v.checked_plan().expect("a checked plan");
    (p.apps.iter().map(|a| a.app_id.clone()).collect(), p.mode)
}

/// `v` on an Apps row flips its role, service ↔ task, in the store
/// (both apps of a folder + launch.json row: one program); a task's row
/// says so. The classic Project view edits it as the `role` field.
#[test]
fn v_on_an_apps_row_flips_its_role() {
    let (_d, ws) = store_with(|db, path| vscode_project(db, path, &["node", "src/index.js"]));
    let bus: EventBus<Msg> = EventBus::new();
    let (mut v, _) = page_over(&ws, &bus);
    let roles = |ws: &Shared| {
        let w = ws.borrow();
        let p = w.db.get_project("vscode-mono").unwrap().unwrap();
        let folder = p.apps.iter().find(|a| a.name != "Widget web").unwrap().role;
        let config = p.apps.iter().find(|a| a.name == "Widget web").unwrap().role;
        (folder, config)
    };
    let (before, _) = roles(&ws);
    let flipped = match before {
        AppRole::Service => AppRole::Task,
        AppRole::Task => AppRole::Service,
    };
    v.on_key(KeyEvent::from(KeyCode::Enter)); // into the page
    v.on_key(KeyEvent::from(KeyCode::Char('j'))); // the app row
    v.on_key(KeyEvent::from(KeyCode::Char('v')));
    assert_eq!(roles(&ws), (flipped, flipped));
    let s = draw(&mut v);
    let row = s.lines().find(|l| l.contains("· stopped")).unwrap();
    // At the row's end (the test frame cuts its last character).
    assert_eq!(row.contains("[task"), flipped == AppRole::Task, "{s}");
    v.on_key(KeyEvent::from(KeyCode::Char('v')));
    assert_eq!(roles(&ws), (before, before));
    assert!(v.hints().iter().any(|(k, _)| *k == "v"), "{:?}", v.hints());
}

#[test]
fn a_folder_app_and_the_launch_config_running_it_are_one_row() {
    let (_d, ws) = store_with(|db, path| vscode_project(db, path, &["node", "src/index.js"]));
    let stored = ws.borrow().projects[0].apps.len();
    assert_eq!(stored, 2);
    let bus: EventBus<Msg> = EventBus::new();
    let (mut v, s) = page_over(&ws, &bus);
    println!("{s}");
    let rows: Vec<&str> = s.lines().filter(|l| l.contains("· stopped")).collect();
    assert_eq!(rows.len(), 1, "{s}");
    assert!(rows[0].contains("folder + launch.json: Widget web"), "{s}");
    assert!(s.contains("imported as"), "{s}");
    // Enter runs the folder's app, b debugs the config's (no engine:
    // the checked plan stays to look at).
    let (folder, config) = {
        let w = ws.borrow();
        let p = &w.projects[0];
        let f = p.apps.iter().find(|a| a.name != "Widget web").unwrap();
        let c = p.apps.iter().find(|a| a.name == "Widget web").unwrap();
        (f.app_id.clone(), c.app_id.clone())
    };
    v.on_key(KeyEvent::from(KeyCode::Enter)); // into the page
    v.on_key(KeyEvent::from(KeyCode::Char('j'))); // the app row
    v.on_key(KeyEvent::from(KeyCode::Char('b')));
    assert_eq!(planned(&v), (vec![config.clone()], Mode::Debug));
    assert!(!v.checked_plan().unwrap().apps[0].debug_wait);
    // `B`: the same, the app waiting for its debugger (`--debug-wait`).
    v.on_key(KeyEvent::from(KeyCode::Char('B')));
    assert_eq!(planned(&v), (vec![config.clone()], Mode::Debug));
    assert!(v.checked_plan().unwrap().apps[0].debug_wait);
    assert!(v.hints().iter().any(|(k, _)| *k == "B"), "{:?}", v.hints());
    v.on_key(KeyEvent::from(KeyCode::Char('b')));
    assert!(!v.checked_plan().unwrap().apps[0].debug_wait);
    v.on_key(KeyEvent::from(KeyCode::Enter));
    assert_eq!(planned(&v), (vec![folder], Mode::Run));
    // Presentation only: the store still holds both apps.
    let db_apps = ws
        .borrow()
        .db
        .get_project("vscode-mono")
        .unwrap()
        .unwrap()
        .apps
        .len();
    assert_eq!(db_apps, 2);
}

/// A folder app on :8101 and the launch config running the same program
/// on :8103 (the rehearsal's shape): one row, and the page says which
/// key uses which port; each key's plan has that port.
#[test]
fn a_merged_row_says_enter_runs_the_folder_s_port_and_b_the_config_s() {
    let (_d, ws) = store_with(|db, path| {
        vscode_project(db, path, &["node", "src/index.js"]);
        let p = db.get_project("vscode-mono").unwrap().unwrap();
        for mut a in p.apps {
            a.default_port = Some(if a.name == "Widget web" { 8103 } else { 8101 });
            db.update_app(&a).unwrap();
        }
    });
    ws.borrow_mut().reload().unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let (mut v, s) = page_over(&ws, &bus);
    let rows: Vec<&str> = s.lines().filter(|l| l.contains("· stopped")).collect();
    assert_eq!(rows.len(), 1, "{s}");
    assert!(rows[0].contains(":8101 b:8103"), "{s}");
    let (folder, config) = {
        let w = ws.borrow();
        let p = &w.projects[0];
        let f = p.apps.iter().find(|a| a.name != "Widget web").unwrap();
        let c = p.apps.iter().find(|a| a.name == "Widget web").unwrap();
        (f.app_id.clone(), c.app_id.clone())
    };
    let hint = format!("  {folder}: Enter runs :8101 (folder); b debugs :8103 via \"Widget web\"");
    assert!(s.lines().any(|l| l.ends_with(&hint[2..])), "{s}");
    v.on_key(KeyEvent::from(KeyCode::Enter)); // into the page
    v.on_key(KeyEvent::from(KeyCode::Char('j'))); // the app row
    v.on_key(KeyEvent::from(KeyCode::Char('b')));
    let p = v.checked_plan().unwrap();
    assert_eq!(
        (p.apps[0].app_id.as_str(), p.apps[0].port),
        (config.as_str(), Some(8103))
    );
    v.on_key(KeyEvent::from(KeyCode::Enter));
    let p = v.checked_plan().unwrap();
    assert_eq!(
        (p.apps[0].app_id.as_str(), p.apps[0].port),
        (folder.as_str(), Some(8101))
    );

    // The same port on both: one port, no `b` mark.
    {
        let w = ws.borrow();
        let p = w.db.get_project("vscode-mono").unwrap().unwrap();
        for mut a in p.apps {
            a.default_port = Some(8101);
            w.db.update_app(&a).unwrap();
        }
    }
    ws.borrow_mut().reload().unwrap();
    let (_v, s) = page_over(&ws, &bus);
    let row = s.lines().find(|l| l.contains("· stopped")).unwrap();
    assert!(row.contains(":8101 ") && !row.contains(" b:"), "{s}");
    let hint = format!("  {folder}: Enter runs :8101 (folder); b debugs :8101 via \"Widget web\"");
    assert!(s.lines().any(|l| l.ends_with(&hint[2..])), "{s}");
}

#[test]
fn a_launch_config_that_cannot_be_told_apart_is_its_own_labelled_row() {
    let (_d, ws) = store_with(|db, path| {
        vscode_project(db, path, &["npm", "run", "dev"]);
        // Another port too: a service on the config's port in the same
        // folder is the same program (6.0.0).
        let p = db.get_project("vscode-mono").unwrap().unwrap();
        for mut a in p.apps {
            if a.name != "Widget web" {
                a.default_port = Some(3001);
                db.update_app(&a).unwrap();
            }
        }
    });
    ws.borrow_mut().reload().unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let (_v, s) = page_over(&ws, &bus);
    let rows: Vec<&str> = s.lines().filter(|l| l.contains("· stopped")).collect();
    assert_eq!(rows.len(), 2, "{s}");
    assert!(rows[0].trim_end().ends_with("from folder"), "{s}");
    assert!(rows[1].contains("from launch.json: Widget web"), "{s}");
}

#[test]
fn run_and_debug_from_the_page_build_the_run_tab_s_plan() {
    let (_d, ws) = {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        onboard(&db, &fixture("node-single"));
        (dir, Workspace::with_db(db).unwrap().shared())
    };
    let bus: EventBus<Msg> = EventBus::new();
    for mode in [Mode::Run, Mode::Debug] {
        // The classic Run tab: the project's app is checked; Enter
        // pre-flights.
        let mut run = LaunchView::new(ws.clone(), bus.sender());
        draw(&mut run);
        if mode == Mode::Debug {
            run.on_key(KeyEvent::from(KeyCode::Char('g')));
            run.on_key(KeyEvent::from(KeyCode::Char('j')));
            run.on_key(KeyEvent::from(KeyCode::Char(' ')));
        }
        run.on_key(KeyEvent::from(KeyCode::Char('G')));
        run.on_key(KeyEvent::from(KeyCode::Enter));
        let classic = format!("{:?}", run.checked_plan().expect("a plan"));

        let mut page = ProjectsView::new(ws.clone(), bus.sender());
        draw(&mut page);
        page.on_key(KeyEvent::from(KeyCode::Enter));
        page.on_key(KeyEvent::from(KeyCode::Char('j')));
        page.on_key(KeyEvent::from(if mode == Mode::Debug {
            KeyCode::Char('b')
        } else {
            KeyCode::Enter
        }));
        let ours = format!("{:?}", page.checked_plan().expect("a plan"));
        assert_eq!(classic, ours, "{mode}");
    }
}

fn draw(v: &mut dyn View<Msg>) -> String {
    let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
    term.draw(|f| v.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    (0..36u16)
        .map(|y| {
            (0..120u16)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// widget-api onboarded with its gitops folder (dit, xq1, pac, prod).
fn gitops_project(db: &Db, path: &Path) {
    let repo = path.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), "WIDGET_API_TOKEN=fake-token-1\n").unwrap();
    let gitops = path.join("gitops/widget-api");
    copy_dir(&fixture("gitops/widget-api"), &gitops);
    let cfg = Config::default();
    let draft = detect::scan(&repo, &cfg).unwrap();
    projenv::onboard(
        db,
        &cfg,
        Target::New(draft),
        Answers {
            gitops: Some(gitops),
            ..Answers::default()
        },
    )
    .unwrap();
}

/// The env names in the order a line shows them.
fn envs_on(line: &str) -> Vec<String> {
    line.split_whitespace()
        .skip(1)
        .map(|w| w.trim_matches(|c| c == '[' || c == ']').to_string())
        .collect()
}

#[test]
fn the_page_and_the_profiles_screen_list_envs_local_dit_xq1_prod() {
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        gitops_project(db, path);
        let mut p = Profile {
            id: None,
            name: "api only".into(),
            env: EnvName::Dev,
            db_env: None,
            mode: Mode::Run,
            apps: Vec::new(),
            created_at: String::new(),
            default: false,
        };
        let proj = db.get_project("widget-api").unwrap().unwrap();
        p.apps = vec![("widget-api".into(), proj.apps[0].app_id.clone())];
        db.save_profile(&mut p).unwrap();
    });
    h.select("widget-api");
    let s = h.screen(120, 36);
    let line = s
        .lines()
        .find_map(|l| {
            l.split('│')
                .nth(2)
                .filter(|c| c.trim_start().starts_with("env "))
        })
        .unwrap_or_else(|| panic!("{s}"));
    assert_eq!(envs_on(line), ["local", "dit", "xq1", "pac", "prod"], "{s}");
    assert!(s.contains("missing for local"), "{s}");
    println!("{s}");

    h.key('2');
    let s = h.screen(120, 36);
    let line = s
        .lines()
        .find_map(|l| {
            l.split('│')
                .nth(2)
                .filter(|c| c.trim_start().starts_with("env "))
        })
        .unwrap_or_else(|| panic!("{s}"));
    assert_eq!(envs_on(line), ["local", "dit", "xq1", "pac", "prod"], "{s}");
    // The profile's stored env (dev) is the store's dit.
    assert!(line.contains("[dit]"), "{line}");
}

/// A project `slug` at `path/slug` with one service `svc` that listens
/// on `port` (`issei fake listen`), or runs `run` when given.
fn fake_project(db: &Db, path: &Path, slug: &str, port: u16, run: Option<Vec<String>>) {
    let repo = path.join(slug);
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join(".env"), "ORIGINAL=1\n").unwrap();
    let mut a = StoredApp::new("svc", ".", AppKind::Custom);
    a.role = AppRole::Service;
    a.default_port = Some(port);
    a.port_key = Some("PORT".into());
    a.run = run.unwrap_or_else(|| {
        vec![
            env!("CARGO_BIN_EXE_issei").to_string(),
            "fake".into(),
            "listen".into(),
            "{port}".into(),
        ]
    });
    let mut p = Project {
        id: None,
        slug: slug.into(),
        name: slug.into(),
        root: repo,
        apps: vec![a],
        added_at: String::new(),
    };
    db.insert_project(&mut p).unwrap();
}

fn port_open(port: u16) -> bool {
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

fn phase(h: &Harness) -> Option<issei::launch::Phase> {
    h.ws.borrow().run.as_ref().map(|r| r.phase.clone())
}

#[test]
fn a_profile_across_two_projects_starts_from_the_profiles_screen_and_stops_from_running() {
    let (pa, pb) = (free_port(), free_port());
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        fake_project(db, path, "alpha", pa, None);
        fake_project(db, path, "beta", pb, None);
        let mut p = Profile {
            id: None,
            name: "aaa both".into(),
            env: EnvName::Local,
            db_env: None,
            mode: Mode::Run,
            apps: vec![
                ("alpha".into(), "svc".into()),
                ("beta".into(), "svc".into()),
            ],
            created_at: String::new(),
            default: false,
        };
        db.save_profile(&mut p).unwrap();
    })
    .with_engine();
    h.key('2');
    let s = h.screen(120, 36);
    println!("{s}");
    assert!(s.contains("aaa both"), "{s}");
    assert!(s.contains("alpha") && s.contains("beta"), "{s}");
    h.code(KeyCode::Enter);
    assert_eq!(h.app.active(), RUNNING, "{}", h.notice());
    h.until("both apps up", |h| {
        phase(h) == Some(issei::launch::Phase::Ready)
    });
    assert!(port_open(pa) && port_open(pb));
    let s = h.screen(120, 36);
    println!("{s}");
    assert!(s.contains("running (2)"), "{s}");
    let rows: Vec<&str> = s.lines().filter(|l| l.contains("● up")).collect();
    assert_eq!(rows.len(), 2, "{s}");
    assert!(rows[0].contains("alpha") && rows[1].contains("beta"), "{s}");
    // The project page marks both running.
    h.key('1');
    let s = h.screen(120, 36);
    assert_eq!(s.lines().filter(|l| l.starts_with("│▶ ")).count(), 2, "{s}");
    // x on the running screen: the dashboard's stop, confirmed.
    h.key('3');
    h.key('x');
    h.code(KeyCode::Enter);
    h.until("the run stopped", |h| {
        phase(h) == Some(issei::launch::Phase::Stopped)
    });
    assert!(!port_open(pa) && !port_open(pb));
    let s = h.screen(120, 36);
    assert!(s.contains("running (0)"), "{s}");
    h.shutdown();
}

#[test]
fn profiles_are_made_renamed_and_deleted_on_the_profiles_screen() {
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        fake_project(db, path, "alpha", 1, None);
        fake_project(db, path, "beta", 2, None);
    });
    let home = h.ws.borrow().db.root().to_path_buf();
    let list = || -> serde_json::Value {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
            .args(["profile", "list", "--json"])
            .env("ISSEI_HOME", &home)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let before = list();
    let n0 = before.as_array().unwrap().len();
    h.key('2');
    // a: a name, then the apps (both checked).
    h.key('a');
    h.type_str("smoke");
    h.code(KeyCode::Enter);
    h.until("the app picker", |h| {
        h.screen(120, 36).contains("apps of `smoke`")
    });
    h.key(' ');
    h.key('j');
    h.key(' ');
    h.code(KeyCode::Enter);
    h.step();
    let v = list();
    let smoke = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "smoke")
        .unwrap_or_else(|| panic!("{v}"))
        .clone();
    let keys: std::collections::BTreeSet<&str> = smoke
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    assert_eq!(
        keys,
        ["apps", "created_at", "default", "env", "mode", "name"].into(),
        "{smoke}"
    );
    assert_eq!(
        smoke["apps"],
        serde_json::json!([{"project": "alpha", "app": "svc"}, {"project": "beta", "app": "svc"}])
    );
    assert_eq!(smoke["default"], false);
    // e: renamed (select it first: the list is in name order).
    let names: Vec<String> =
        h.ws.borrow()
            .db
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
    let at = names.iter().position(|n| n == "smoke").unwrap();
    h.key('g');
    for _ in 0..at {
        h.key('j');
    }
    h.key('e');
    for _ in 0.."smoke".len() {
        h.code(KeyCode::Backspace);
    }
    h.type_str("smoke-renamed");
    h.code(KeyCode::Enter);
    h.step();
    let v = list();
    let names: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"smoke-renamed") && !names.contains(&"smoke"),
        "{v}"
    );
    let renamed = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "smoke-renamed")
        .unwrap();
    assert_eq!(renamed["apps"], smoke["apps"]);
    // d: asks, then deletes.
    let s = h.screen(120, 36);
    assert!(s.contains("smoke-renamed"), "{s}");
    h.key('d');
    let s = h.screen(120, 36);
    assert!(s.contains("delete profile"), "{s}");
    h.key('y');
    h.step();
    let v = list();
    assert_eq!(v.as_array().unwrap().len(), n0, "{v}");
    assert!(!v.to_string().contains("smoke"), "{v}");
}

/// A Python app (by kind) that starts `issei fake listen`: what needs a
/// venv to be started from the TUI.
fn python_project(db: &Db, path: &Path, port: u16, venv: bool) {
    fake_project(db, path, "pyapp", port, None);
    let mut p = db.get_project("pyapp").unwrap().unwrap();
    p.apps[0].kind = AppKind::Python;
    db.update_app(&p.apps[0]).unwrap();
    if venv {
        let v = p.root.join(".venv/bin");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("python"), "").unwrap();
        std::fs::write(p.root.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    }
    p.apps.truncate(1);
}

#[test]
fn a_python_app_with_no_venv_is_refused_on_the_page_and_nothing_starts() {
    let port = free_port();
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        python_project(db, path, port, false)
    })
    .with_engine();
    h.code(KeyCode::Enter);
    h.key('j');
    h.code(KeyCode::Enter);
    let s = h.screen(120, 40);
    println!("{s}");
    assert!(h.notice().contains("svc is not started"), "{}", h.notice());
    assert!(s.contains("error python app: no venv found for svc"), "{s}");
    assert!(s.contains("uv sync"), "{s}");
    // Enter again: still refused, still nothing.
    h.code(KeyCode::Enter);
    h.step();
    assert!(h.ws.borrow().run.is_none());
    assert_eq!(h.app.active(), PROJECTS);
    assert!(!port_open(port));
    h.shutdown();
}

#[test]
fn a_python_app_with_a_venv_starts_from_the_page() {
    let port = free_port();
    let mut h = Harness::new(Some(Layout::Projects), |db, path| {
        python_project(db, path, port, true)
    })
    .with_engine();
    h.code(KeyCode::Enter);
    h.key('j');
    h.code(KeyCode::Enter);
    assert_eq!(h.app.active(), RUNNING, "{}", h.notice());
    h.until("the app up", |h| {
        phase(h) == Some(issei::launch::Phase::Ready)
    });
    assert!(port_open(port));
    h.key('x');
    h.code(KeyCode::Enter);
    h.until("stopped", |h| {
        phase(h) == Some(issei::launch::Phase::Stopped)
    });
    h.shutdown();
}

/// What a crashing app prints: a traceback that names its own secret.
const SECRET: &str = "fake-secret-4242";

fn crashing_project(db: &Db, path: &Path, port: u16) {
    let script = "echo 'starting worker'; \
                  echo 'Traceback (most recent call last):' >&2; \
                  echo '  File \"app.py\", line 3, in <module>' >&2; \
                  echo \"KeyError: bad token $API_TOKEN\" >&2; \
                  exit 1";
    fake_project(
        db,
        path,
        "crashy",
        port,
        Some(vec!["sh".into(), "-c".into(), script.into()]),
    );
    let p = db.get_project("crashy").unwrap().unwrap();
    let mut v = issei::model::EnvVar::new("API_TOKEN", SECRET);
    v.secret = true;
    db.env_upsert(p.apps[0].id.unwrap(), EnvName::Local, &v)
        .unwrap();
}

#[test]
fn a_failed_start_shows_the_app_s_own_last_lines_masked_in_both_layouts() {
    for layout in [Layout::Projects, Layout::Classic] {
        let port = free_port();
        let mut h =
            Harness::new(Some(layout), |db, path| crashing_project(db, path, port)).with_engine();
        match layout {
            Layout::Projects => {
                h.code(KeyCode::Enter);
                h.key('j');
                h.code(KeyCode::Enter);
                assert_eq!(h.app.active(), RUNNING, "{}", h.notice());
            }
            Layout::Classic => {
                // The Run tab: its picker, the app checked; Enter checks,
                // `!` starts.
                h.key('3');
                h.code(KeyCode::Tab);
                h.key('G');
                h.code(KeyCode::Enter);
                h.key('!');
            }
        }
        h.until("the failure", |h| {
            matches!(
                phase(h),
                Some(issei::launch::Phase::Failed(_) | issei::launch::Phase::Stopped)
            ) && h.ws.borrow().run.as_ref().is_some_and(|r| {
                r.apps
                    .iter()
                    .any(|a| matches!(a.status, issei::launch::AppStatus::Failed(_)))
            })
        });
        h.until("the teardown", |h| {
            h.ws.borrow().run.as_ref().is_some_and(|r| !r.is_active())
        });
        let s = h.screen(120, 36);
        println!("{layout:?}:\n{s}");
        assert!(s.contains("svc failed — its last output"), "{s}");
        assert!(s.contains("Traceback (most recent call last):"), "{s}");
        assert!(s.contains("  File \"app.py\", line 3, in <module>"), "{s}");
        assert!(s.contains("KeyError: bad token ********"), "{s}");
        assert!(!s.contains(SECRET), "{s}");
        h.shutdown();
    }
}

#[test]
fn the_layout_flags_are_for_the_tui_only() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
            .args(args)
            .env("ISSEI_HOME", home.path())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let out = run(&["--projects", "list"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("without a command"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = run(&["--projects", "--classic"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be used with"));
    // The setting, from the CLI: classic or projects, nothing else.
    let out = run(&["settings", "get", "layout"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "layout: classic"
    );
    assert!(
        run(&["settings", "set", "layout", "Projects"])
            .status
            .success()
    );
    let out = run(&["settings", "get", "layout"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "layout: projects"
    );
    let out = run(&["settings", "set", "layout", "tiles"]);
    assert!(!out.status.success());
}
