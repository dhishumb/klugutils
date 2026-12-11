//! The work-shaped fixture store and the app over it, shared by the
//! tests that drive the real seven tabs (a copy of `tests/areas.rs`'s
//! harness, with [`Template`]: the store made once and copied per app).

#![allow(dead_code, unused_imports)]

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

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn copy_dir(from: &Path, to: &Path) {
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
pub const SECRET: &str = "fake-db-pass";

/// A gitops folder for `name` under `root`: a base values file and the
/// envs dit / xq1 / prod, each with a common key (`SHARED_AUTH_URL`), one
/// whose value differs by project (`SHARED_TIMEOUT_MS`), a secret
/// (`DB_PASSWORD`) and one of its own.
pub fn gitops_folder(root: &Path, name: &str, timeout: &str, secret: &str) -> PathBuf {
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
pub fn gitops_project(db: &Db, path: &Path, name: &str, timeout: &str, secret: &str) {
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
pub fn classic_project(db: &Db, path: &Path) {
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

pub fn profile(db: &Db, name: &str, env: &str, apps: &[(&str, &str)]) {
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
pub fn fill(db: &Db, path: &Path) {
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
pub struct Harness {
    pub _dir: tempfile::TempDir,
    pub app: App<Msg>,
    pub ws: Shared,
    pub ticker: Ticker,
}

impl Harness {
    pub fn new(fill: impl FnOnce(&Db, &Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let db = Db::open(&path.join("store")).unwrap();
        fill(&db, &path);
        Self::over(dir, db)
    }

    /// The app over `db`, whose temp dir is `dir`.
    pub fn over(dir: tempfile::TempDir, db: Db) -> Self {
        let ws = Workspace::with_db(db).unwrap().shared();
        {
            // No key a test presses opens an editor window or browses
            // the home folder: the editor is `true` in the foreground
            // (a suspend job, which `App::step` never runs) and the
            // folder picker starts in the temp dir.
            let mut w = ws.borrow_mut();
            w.cfg.editor.command = "/usr/bin/true".into();
            w.cfg.editor.args = Vec::new();
            w.cfg.editor.terminal = Some(true);
            w.cfg.editor.open_on_debug = false;
            w.cfg.browse_dir = dir.path().to_string_lossy().into_owned();
        }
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

    pub fn fixture() -> Self {
        Self::new(fill)
    }

    pub fn key(&mut self, c: char) {
        self.code(KeyCode::Char(c));
    }

    pub fn code(&mut self, c: KeyCode) {
        self.app
            .handle(UiEvent::Key(KeyEvent::new(c, KeyModifiers::NONE)));
        self.step();
    }

    pub fn step(&mut self) {
        self.app.step(None, Instant::now(), &mut self.ticker);
    }

    /// Step and draw until the launch configs are read (a thread) and
    /// nothing says "reading".
    pub fn settle(&mut self) {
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

    pub fn screen(&mut self, w: u16, h: u16) -> String {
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

    pub fn notice(&self) -> String {
        self.ws.borrow().notice.clone().unwrap_or_default()
    }

    /// Select `slug` and wait for its launch configs.
    pub fn select(&mut self, slug: &str) {
        {
            let mut w = self.ws.borrow_mut();
            let i = w.projects.iter().position(|p| p.slug == slug).unwrap();
            w.select_project(i);
        }
        self.settle();
    }

    pub fn view(&self) -> &dyn View<Msg> {
        self.app.view(self.app.active()).unwrap()
    }

    /// The text of each screen row holding a cell drawn with the
    /// selection background (the one cursor).
    pub fn selected_rows(&mut self, w: u16, h: u16) -> Vec<String> {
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

/// The fixture store, made once and copied for each [`Harness`] (making
/// it onboards three projects; a copy is a file copy).
pub struct Template {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Template {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let db = Db::open(&root.join("store")).unwrap();
        fill(&db, &root);
        drop(db);
        Self { _dir: dir, root }
    }

    /// Where the fixture's repos are (a harness's projects point here).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A fresh app over a copy of the store.
    pub fn harness(&self) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        copy_dir(&self.root.join("store"), &path.join("store"));
        let db = Db::open(&path.join("store")).unwrap();
        Harness::over(dir, db)
    }
}
