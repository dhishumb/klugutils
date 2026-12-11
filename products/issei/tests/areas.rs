//! The one layout's four areas (projects, run, env, stories) and the
//! plumbing tabs, driven through the real app as `issei` builds it
//! (`host::push_tabs`, `App::handle` / `App::step`) over a work-shaped
//! fixture store: two gitops-onboarded projects with the envs local /
//! dit / xq1 / prod sharing keys (one common value, one that differs,
//! one secret), a classic project, two run profiles, a debug setup
//! folded from launch.json, and a story.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    model::{App as StoredApp, AppKind, AppRole, EnvName, Mode, Profile, Project, Story},
    projenv::{self, Answers, Target},
    tui::{
        App, EventBus, Theme, UiEvent, View,
        app::Ticker,
        host,
        msg::Msg,
        views::{ENV, PROJECTS, RUN, SETTINGS, STORIES, TABS},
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

/// The secret's value (`<this>-<env>`, the same in both projects: a
/// common secret), never on a screen until `*`.
const SECRET: &str = "fake-db-pass";

/// A gitops folder for `name` under `root`: a base values file and the
/// envs dit / xq1 / prod, each with a common key (`SHARED_AUTH_URL`), one
/// whose value differs by project (`SHARED_TIMEOUT_MS`), a secret
/// (`DB_PASSWORD`) and one of its own.
fn gitops_folder(root: &Path, name: &str, timeout: &str, secret: &str) -> PathBuf {
    let dir = root.join("gitops").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("values.yaml"),
        "# invented\napp:\n  image: registry.example.test/x\n",
    )
    .unwrap();
    for env in ["dit", "xq1", "prod"] {
        let d = dir.join("envs").join(env);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("values.yaml"),
            format!(
                "app:\n  environmentVars:\n    SHARED_AUTH_URL: https://auth.{env}.example.test\n    SHARED_TIMEOUT_MS: '{timeout}'\n    DB_PASSWORD: {secret}-{env}\n    {}_HOST: {name}.{env}.example.test\n",
                name.replace('-', "_").to_uppercase()
            ),
        )
        .unwrap();
    }
    dir
}

/// A node project `name` (node-single's files) with a launch config that
/// runs its program, onboarded with its gitops folder: the config is
/// folded into the app as its debug setup.
fn gitops_project(db: &Db, path: &Path, name: &str, timeout: &str, secret: &str) {
    let repo = path.join(name);
    copy_dir(&fixture("node-single"), &repo);
    std::fs::create_dir_all(repo.join(".vscode")).unwrap();
    std::fs::write(
        repo.join(".vscode/launch.json"),
        format!(
            r#"{{"version":"0.2.0","configurations":[
              {{"name":"{name} debug","type":"node","request":"launch","program":"${{workspaceFolder}}/src/index.js"}},
              {{"name":"Attach {name}","type":"node","request":"attach","port":9229}}]}}"#
        ),
    )
    .unwrap();
    let gitops = gitops_folder(path, name, timeout, secret);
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

/// A classic project (no onboarding): one custom service.
fn classic_project(db: &Db, path: &Path) {
    let repo = path.join("legacy-tool");
    std::fs::create_dir_all(&repo).unwrap();
    let mut a = StoredApp::new("svc", ".", AppKind::Custom);
    a.role = AppRole::Service;
    a.default_port = Some(8400);
    a.run = vec!["true".into()];
    let mut p = Project {
        id: None,
        slug: "legacy-tool".into(),
        name: "legacy-tool".into(),
        root: repo,
        apps: vec![a],
        added_at: String::new(),
    };
    db.insert_project(&mut p).unwrap();
}

fn profile(db: &Db, name: &str, env: &str, apps: &[(&str, &str)]) {
    let mut p = Profile {
        id: None,
        name: name.into(),
        env: EnvName::Local,
        db_env: None,
        mode: Mode::Run,
        apps: apps
            .iter()
            .map(|(s, a)| (s.to_string(), a.to_string()))
            .collect(),
        created_at: String::new(),
        default: false,
    };
    p.set_env_name(env);
    db.save_profile(&mut p).unwrap();
}

/// The whole fixture store.
fn fill(db: &Db, path: &Path) {
    gitops_project(db, path, "orders-api", "5000", SECRET);
    gitops_project(db, path, "billing-api", "3000", SECRET);
    // A gitops value is plain until its owner marks it (`#`).
    for slug in ["orders-api", "billing-api"] {
        let p = db.get_project(slug).unwrap().unwrap();
        issei::storeenv::mark(db, &p, "DB_PASSWORD", true).unwrap();
    }
    classic_project(db, path);
    let app_of = |slug: &str| {
        db.get_project(slug).unwrap().unwrap().apps[0]
            .app_id
            .clone()
    };
    let (orders, billing) = (app_of("orders-api"), app_of("billing-api"));
    profile(
        db,
        "orders + billing",
        "dit",
        &[("orders-api", &orders), ("billing-api", &billing)],
    );
    profile(db, "billing only", "local", &[("billing-api", &billing)]);
    let mut s = Story::new("PAY-101");
    s.summary = "Retry failed card captures".into();
    s.description = "Captures that time out should be retried twice.".into();
    db.insert_story(&mut s).unwrap();
}

/// The app as `issei` builds it, over a store in a temp dir.
struct Harness {
    _dir: tempfile::TempDir,
    app: App<Msg>,
    ws: Shared,
    ticker: Ticker,
}

impl Harness {
    fn new(fill: impl FnOnce(&Db, &Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let db = Db::open(&path.join("store")).unwrap();
        fill(&db, &path);
        let ws = Workspace::with_db(db).unwrap().shared();
        let bus: EventBus<Msg> = EventBus::new();
        let tx = bus.sender();
        let mut app = App::new(bus, Theme::default());
        host::push_tabs(&mut app, &ws, &tx);
        let mut h = Self {
            _dir: dir,
            app,
            ws,
            ticker: Ticker::new(Duration::from_millis(250), Instant::now()),
        };
        h.settle();
        h
    }

    fn fixture() -> Self {
        Self::new(fill)
    }

    fn key(&mut self, c: char) {
        self.code(KeyCode::Char(c));
    }

    fn code(&mut self, c: KeyCode) {
        self.app
            .handle(UiEvent::Key(KeyEvent::new(c, KeyModifiers::NONE)));
        self.step();
    }

    fn step(&mut self) {
        self.app.step(None, Instant::now(), &mut self.ticker);
    }

    /// Step and draw until the launch configs are read (a thread) and
    /// nothing says "reading".
    fn settle(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.step();
            let mut reading = false;
            for t in [PROJECTS, RUN] {
                let at = self.app.active();
                self.app.select(t);
                reading |= self.screen(120, 40).contains("reading .vscode");
                self.app.select(at);
            }
            if !reading {
                return;
            }
            assert!(Instant::now() < end, "launch configs never read");
            std::thread::sleep(Duration::from_millis(10));
        }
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

    fn notice(&self) -> String {
        self.ws.borrow().notice.clone().unwrap_or_default()
    }

    /// Select `slug` and wait for its launch configs.
    fn select(&mut self, slug: &str) {
        {
            let mut w = self.ws.borrow_mut();
            let i = w.projects.iter().position(|p| p.slug == slug).unwrap();
            w.select_project(i);
        }
        self.settle();
    }

    fn view(&self) -> &dyn View<Msg> {
        self.app.view(self.app.active()).unwrap()
    }

    /// The text of each screen row holding a cell drawn with the
    /// selection background (the one cursor).
    fn selected_rows(&mut self, w: u16, h: u16) -> Vec<String> {
        let sel = Theme::default().selection;
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| self.app.render(f)).unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .filter(|&y| (0..w).any(|x| buf[(x, y)].bg == sel))
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }
}

/// Where the renders for the report go (`ISSEI_RENDER_DIR`, when set).
fn dump(name: &str, s: &str) {
    if let Ok(dir) = std::env::var("ISSEI_RENDER_DIR") {
        std::fs::write(Path::new(&dir).join(name), s).unwrap();
    }
}

const TITLES: [&str; 7] = [
    "projects", "run", "env", "stories", "settings", "store", "logs",
];

/// Every tab drawn at 120×40 and 80×24 (and the master face): the tab
/// bar keeps every digit and title at 80 columns, each area has its
/// legend line, and no secret value is on any of them.
#[test]
fn every_tab_renders_at_120x40_and_80x24() {
    let mut h = Harness::fixture();
    h.select("orders-api");
    for (w, ht) in [(120u16, 40u16), (80, 24)] {
        for (t, name) in TITLES.iter().enumerate() {
            h.app.select(t);
            let s = h.screen(w, ht);
            dump(&format!("tab{}-{w}x{ht}.txt", t + 1), &s);
            let bar = s.lines().next().unwrap();
            for (i, title) in TITLES.iter().enumerate() {
                assert!(bar.contains(&format!("{} {title}", i + 1)), "{bar}");
            }
            if t < SETTINGS {
                let legend = s.lines().nth(1).unwrap();
                assert!(legend.starts_with(&format!(" {}", name)), "{s}");
                assert!(!legend.contains("? all keys"), "{w}: {legend}");
                let bar = s.lines().last().unwrap();
                assert!(bar.trim_end().ends_with("? keys"), "{w}: {bar}");
            }
            assert!(!s.contains(SECRET), "{s}");
        }
        h.app.select(ENV);
        h.key('m');
        let s = h.screen(w, ht);
        dump(&format!("master-{w}x{ht}.txt"), &s);
        // Every key whole and every env column there; a long value
        // ends in `…`, never cut at a border.
        let row = s
            .lines()
            .find(|l| l.starts_with("│BILLING_API_HOST "))
            .unwrap_or_else(|| panic!("{s}"));
        assert!(row.contains("billing-ap"), "{row}");
        assert!(
            row.matches('…').count() >= 3,
            "each env's value at {w}: {row}"
        );
        for e in ["dit", "xq1", "prod", "used by"] {
            assert!(s.lines().nth(3).unwrap().contains(e), "{s}");
        }
        assert!(!s.contains(SECRET), "{s}");
        h.key('m');
    }
}

#[test]
fn the_projects_page_has_its_apps_debug_setups_gitops_and_env() {
    let mut h = Harness::fixture();
    h.select("orders-api");
    let s = h.screen(120, 40);
    let page: Vec<&str> = s
        .lines()
        .filter_map(|l| l.rsplit_once("│ ").map(|(_, r)| r))
        .collect();
    for head in ["Apps", "Debug setups", "Gitops", "Env"] {
        assert!(page.iter().any(|l| l.starts_with(head)), "{head}:\n{s}");
    }
    // The launch config folded into the app as its debug setup, and the
    // attach-only one that cannot run.
    assert!(s.contains("debugs via \"orders-api debug\""), "{s}");
    assert!(
        s.lines()
            .any(|l| l.contains("orders-api debug") && l.contains("debug setup of web")),
        "{s}"
    );
    assert!(
        s.lines()
            .any(|l| l.contains("Attach orders-api") && l.contains("cannot run")),
        "{s}"
    );
    assert!(s.contains("gitops/orders-api"), "{s}");
    assert!(s.contains("4 keys · 1 secret"), "{s}");
    // Enter on the Env line (the last row): the env tab, this project.
    h.code(KeyCode::Enter);
    h.key('G');
    h.code(KeyCode::Enter);
    assert_eq!(h.app.active(), ENV);
    assert_eq!(h.ws.borrow().project().unwrap().slug, "orders-api");
    let s = h.screen(120, 40);
    assert!(s.contains("orders-api / web"), "{s}");
    // The classic project: not onboarded, said, no gitops.
    h.key('1');
    h.select("legacy-tool");
    let s = h.screen(120, 40);
    assert!(s.contains("no gitops folder"), "{s}");
}

/// 7.1.0: a project whose root has a Makefile says how many targets it
/// has on its page (read with the launch configs, on their thread); one
/// with none says nothing about make. Nothing runs from here.
#[test]
fn the_projects_page_counts_a_root_makefiles_targets() {
    let mut h = Harness::new(|db, path| {
        fill(db, path);
        // The temp copy of the repo, never the fixture.
        std::fs::write(
            path.join("orders-api/Makefile"),
            ".PHONY: test\ninstall: ## deps\n\tnpm ci\ntest: install\n\t@echo \"port: 1\"\nrun:\n",
        )
        .unwrap();
        std::fs::create_dir_all(path.join("legacy-tool")).unwrap();
        std::fs::write(path.join("legacy-tool/makefile"), "only:\n").unwrap();
    });
    h.select("orders-api");
    let s = h.screen(120, 40);
    assert!(s.contains("make: 3 targets (Makefile)"), "{s}");
    h.select("legacy-tool");
    let s = h.screen(120, 40);
    assert!(s.contains("make: 1 target (makefile)"), "{s}");
    h.select("billing-api");
    let s = h.screen(120, 40);
    assert!(!s.contains("make:"), "{s}");
}

#[test]
fn the_run_tab_has_profiles_apps_and_the_running_set() {
    use issei::launch::{AppSummary, RunEvent, RunState};
    let mut h = Harness::fixture();
    h.select("orders-api");
    h.key('2');
    let s = h.screen(120, 40);
    assert!(s.contains("profiles (2)"), "{s}");
    assert!(
        s.lines().any(|l| l.starts_with("│ billing only")) && s.contains("orders + billing"),
        "{s}"
    );
    assert!(s.contains("┌ apps of orders-api"), "{s}");
    assert!(s.contains("nothing running"), "{s}");
    // A run, as the engine reports it: a row in the running set.
    h.ws.borrow_mut().run = Some(RunState::new(
        "orders-api".into(),
        EnvName::Local,
        Mode::Run,
        100,
    ));
    h.app.handle(UiEvent::App(Msg::Run(RunEvent::Planned {
        apps: vec![AppSummary {
            app_id: "web".into(),
            kind: AppKind::Node,
            role: AppRole::Service,
            port: Some(3000),
            debug_port: None,
            argv: vec!["node".into()],
            venv: None,
            mode: Mode::Run,
            adapter: None,
        }],
    })));
    h.step();
    let s = h.screen(120, 40);
    assert!(!s.contains("nothing running"), "{s}");
    assert!(s.lines().any(|l| l.starts_with("│web ")), "{s}");
    assert!(h.view().quit_guard().is_some());
}

/// Space cycles the project's real envs; Enter / `b` start with one key
/// (no engine here: the plan is built and the start is tried at once).
#[test]
fn the_run_tab_s_apps_cycle_real_envs_and_start_with_one_key() {
    let mut h = Harness::fixture();
    h.select("orders-api");
    h.key('2');
    h.code(KeyCode::Tab); // the Apps section
    let title = |h: &mut Harness| {
        h.screen(120, 40)
            .lines()
            .find(|l| l.starts_with("┌ apps of orders-api"))
            .unwrap()
            .to_string()
    };
    assert!(
        title(&mut h).contains("env [local] dit  xq1  prod"),
        "{}",
        title(&mut h)
    );
    for want in ["dit", "xq1", "prod", "local"] {
        h.key(' ');
        assert!(
            title(&mut h).contains(&format!("[{want}]")),
            "{}",
            title(&mut h)
        );
    }
    h.key(' ');
    h.code(KeyCode::Enter);
    assert!(h.notice().contains("engine"), "{}", h.notice());
    h.key('b');
    assert!(h.notice().contains("engine"), "{}", h.notice());
    assert_eq!(h.app.active(), RUN);
}

fn port_open(port: u16) -> bool {
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    l.local_addr().unwrap().port()
}

/// Issei's own warning (`.env.local` beside `.env`) is said as a line
/// and the app starts on the first Enter: no second key.
#[test]
fn a_warning_is_a_line_and_the_app_starts_on_the_first_enter() {
    let port = free_port();
    let mut h = Harness::new(|db, path| {
        let repo = path.join("warned");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join(".env"), "ORIGINAL=1\n").unwrap();
        std::fs::write(repo.join(".env.local"), "LOCAL=1\n").unwrap();
        let mut a = StoredApp::new("svc", ".", AppKind::Custom);
        a.role = AppRole::Service;
        a.default_port = Some(port);
        a.port_key = Some("PORT".into());
        a.run = vec![
            env!("CARGO_BIN_EXE_issei").to_string(),
            "fake".into(),
            "listen".into(),
            "{port}".into(),
        ];
        let mut p = Project {
            id: None,
            slug: "warned".into(),
            name: "warned".into(),
            root: repo,
            apps: vec![a],
            added_at: String::new(),
        };
        db.insert_project(&mut p).unwrap();
    });
    {
        let mut w = h.ws.borrow_mut();
        let root = w.db.root().to_path_buf();
        w.engine = Some(issei::tui::engine::Engine::start(h.app.sender(), root).unwrap());
    }
    h.key('2');
    h.code(KeyCode::Tab);
    h.code(KeyCode::Enter);
    assert!(h.ws.borrow().run.is_some(), "{}", h.notice());
    assert!(
        h.notice().contains("warning:") && h.notice().contains(".env.local"),
        "{}",
        h.notice()
    );
    let s = h.screen(120, 40);
    assert!(
        s.lines()
            .any(|l| l.contains("warn ") && l.contains(".env.local exists next to .env")),
        "{s}"
    );
    let end = Instant::now() + Duration::from_secs(20);
    while !port_open(port) {
        h.step();
        assert!(Instant::now() < end, "never up");
        std::thread::sleep(Duration::from_millis(20));
    }
    // x stops it (the keyboard is on the running set now), confirmed.
    h.key('x');
    h.code(KeyCode::Enter);
    let end = Instant::now() + Duration::from_secs(20);
    while h.ws.borrow().run.as_ref().is_some_and(|r| r.is_active()) {
        h.step();
        assert!(Instant::now() < end, "never stopped");
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(e) = h.ws.borrow_mut().engine.take() {
        e.shutdown(Duration::from_secs(10));
    }
    assert!(!port_open(port));
}

#[test]
fn the_env_tab_shows_the_master_face_and_lint_on_keys() {
    let mut h = Harness::fixture();
    h.key('3');
    let s = h.screen(120, 40);
    assert!(s.lines().nth(1).unwrap().contains("lint "), "{s}");
    h.key('m');
    let s = h.screen(120, 40);
    assert!(s.contains("master env —"), "{s}");
    let row = |s: &str, key: &str| {
        s.lines()
            .find(|l| l.starts_with(&format!("│{key} ")))
            .unwrap_or_else(|| panic!("{key}:\n{s}"))
            .to_string()
    };
    // Common: the value shown; differs: how many; secret: masked.
    let common = row(&s, "SHARED_AUTH_URL");
    assert!(
        common.contains("common") && common.contains("https://auth.dit.… "),
        "{common}"
    );
    assert!(common.contains("billing-api, orders-api"), "{common}");
    let differs = row(&s, "SHARED_TIMEOUT_MS");
    assert!(
        differs.contains("differs") && differs.contains("≠ 2 values"),
        "{differs}"
    );
    let secret = row(&s, "DB_PASSWORD");
    assert!(
        secret.contains("secret") && secret.contains("********"),
        "{secret}"
    );
    assert!(!s.contains(SECRET), "{s}");
    // `*` shows it; again masks it.
    h.key('*');
    let s = h.screen(120, 40);
    assert!(row(&s, "DB_PASSWORD").contains("fake-db-pass-dit"), "{s}");
    h.key('*');
    assert!(!h.screen(120, 40).contains(SECRET));
    // `m` again: the project face. `!`: lint, its list; `!` back.
    h.key('m');
    assert!(!h.screen(120, 40).contains("master env —"));
    h.key('!');
    let s = h.screen(120, 40);
    assert!(s.contains(" lint — "), "{s}");
    h.key('!');
    let s = h.screen(120, 40);
    assert!(!s.contains(" lint — "), "{s}");
}

/// Enter on a master key lists each project's value; Enter on one opens
/// the project face on that cell (project, env and key); secrets masked
/// in both until `*`.
#[test]
fn master_enter_lists_the_values_and_enter_lands_on_the_cell() {
    let mut h = Harness::fixture();
    h.select("billing-api");
    h.key('3');
    h.key('m');
    // Down to DB_PASSWORD (keys in name order: BILLING_API_HOST first).
    h.key('j');
    let sel = h.selected_rows(120, 40);
    assert!(sel.iter().any(|l| l.contains("DB_PASSWORD")), "{sel:?}");
    h.code(KeyCode::Enter);
    let s = h.screen(120, 40);
    assert!(s.contains("DB_PASSWORD — each project's value (6)"), "{s}");
    assert!(!s.contains(SECRET), "{s}");
    h.key('*');
    let s = h.screen(120, 40);
    assert!(s.contains("fake-db-pass-xq1"), "{s}");
    h.key('*');
    // dit/billing, dit/orders, xq1/billing, xq1/orders: the fourth.
    for _ in 0..3 {
        h.key('j');
    }
    let sel = h.selected_rows(120, 40);
    assert!(
        sel.iter()
            .any(|l| l.contains("xq1") && l.contains("orders-api")),
        "{sel:?}"
    );
    h.code(KeyCode::Enter);
    assert_eq!(h.app.active(), ENV);
    assert_eq!(h.ws.borrow().project().unwrap().slug, "orders-api");
    let s = h.screen(120, 40);
    assert!(s.contains("orders-api / web"), "{s}");
    assert!(s.contains("origin (xq1)"), "the xq1 column: {s}");
    let sel = h.selected_rows(120, 40);
    assert!(
        sel.iter().any(|l| l.contains("DB_PASSWORD")),
        "the DB_PASSWORD row: {sel:?}\n{s}"
    );
    assert!(!s.contains(SECRET), "{s}");
}

/// Digits 1-7 reach every tab from every view and every overlay-free
/// state the keys below reach; `[` and `]` step; no view takes a digit.
#[test]
fn digits_reach_every_tab_from_every_state_and_brackets_step() {
    let mut h = Harness::fixture();
    // Key sequences into the states each tab has (none opens a popup
    // or a text field; a step that does is undone with Esc).
    let states: Vec<Vec<KeyCode>> = vec![
        vec![],
        vec![KeyCode::Enter],
        vec![KeyCode::Char('l')],
        vec![KeyCode::Enter, KeyCode::Char('j')],
        vec![KeyCode::Enter, KeyCode::Enter],
        vec![KeyCode::Tab],
        vec![KeyCode::Tab, KeyCode::Tab],
        vec![KeyCode::Char('m')],
        vec![KeyCode::Char('m'), KeyCode::Enter],
        vec![KeyCode::Char('!')],
        vec![KeyCode::Char('h')],
    ];
    let mut checked = 0;
    for t in 0..TABS {
        for st in &states {
            for d in 1..=TABS {
                h.app.select(t);
                // Back to the area's first state: a fresh harness is too
                // slow per case; Esc and h walk back out.
                for k in st {
                    h.code(*k);
                }
                while h.app.overlay_count() > 0 {
                    h.code(KeyCode::Esc);
                }
                if h.view().captures_input() {
                    h.code(KeyCode::Esc);
                }
                if h.view().captures_input() {
                    continue;
                }
                let from = h.app.active();
                h.key(char::from_digit(d as u32, 10).unwrap());
                assert_eq!(
                    h.app.active(),
                    d - 1,
                    "digit {d} from tab {} after {st:?}",
                    from + 1
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 400, "{checked}");
    // `]` and `[` step, wrapping.
    h.app.select(0);
    for want in [1, 2, 3, 4, 5, 6, 0] {
        h.key(']');
        assert_eq!(h.app.active(), want);
    }
    h.key('[');
    assert_eq!(h.app.active(), 6);
    // 8 and 9 are no tab: nothing moves.
    h.key('8');
    assert_eq!(h.app.active(), 6);
}

/// Tab switches the stories tab's Work and Agent panes; the story's `s`
/// hands over to the Agent pane in this tab.
#[test]
fn tab_switches_the_story_panes() {
    let mut h = Harness::fixture();
    h.key('4');
    let s = h.screen(120, 40);
    assert!(s.contains("PAY-101"), "{s}");
    assert!(s.contains("description"), "Work pane: {s}");
    h.code(KeyCode::Tab);
    let s = h.screen(120, 40);
    assert!(!s.contains("┌ description"), "Agent pane: {s}");
    let legend = s.lines().nth(1).unwrap().to_string();
    assert!(legend.contains("agent"), "{legend}");
    let tab = h.view().keys().row("Tab");
    assert!(tab.is_some_and(|r| r.full.contains("agent")), "{tab:?}");
    h.code(KeyCode::Tab);
    let s = h.screen(120, 40);
    assert!(s.contains("description"), "Work pane again: {s}");
    assert_eq!(h.app.active(), STORIES);
}
