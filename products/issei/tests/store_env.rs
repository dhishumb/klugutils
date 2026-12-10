//! A project onboarded with gitops keeps its env in issei's store, the
//! source of truth: gitops is imported (onboarding, refresh), the
//! project's `.env` fills the lower envs (`local`, `dit`), every other
//! env shows the same secrets as `- needs value` placeholders, and every
//! value is edited in place: in the Env tab and with `issei env`.
//! Launches use exactly what the grid shows, and name missing secrets
//! before starting. No file in the project folder is created or changed
//! by any of it.
//!
//! Secret values in these fixtures start with `fake-`; nothing printed
//! or drawn while masked may show one.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    launch::plan,
    model::{EnvName, Mode, Project},
    projenv::{self, Answers, Origin, Target},
    storeenv,
    tui::{
        EventBus, KeyOutcome, Theme, View,
        msg::{ConfirmId, Msg, PromptId},
        views::env_grid::EnvGridView,
        workspace::{Shared, Workspace},
    },
};
use ratatui::{Terminal, backend::TestBackend};

const DOTENV: &str =
    "WIDGET_API_TOKEN=fake-token-1\nSHARED_DB_PASSWORD=fake-pw-1\nWIDGET_LOG_LEVEL=trace\n";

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

/// Every file under `dir`: its bytes and when it was changed.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn walk(d: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                let m = std::fs::metadata(&p).unwrap().modified().unwrap();
                out.insert(p.clone(), (std::fs::read(&p).unwrap(), m));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

/// A frame as text, trailing spaces cut.
fn frame(view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    let text = (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(dir) = std::env::var_os("ISSEI_PICTURES_DIR") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::fs::write(dir.join(format!("store-env-{n}.txt")), format!("{text}\n")).unwrap();
    }
    text
}

/// A frame that must not show a secret.
fn masked_frame(view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let text = frame(view, w, h);
    assert!(
        !text.contains("fake-"),
        "a secret value is on screen:\n{text}"
    );
    text
}

struct World {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    gitops: PathBuf,
    ws: Shared,
    before: BTreeMap<PathBuf, (Vec<u8>, SystemTime)>,
}

impl World {
    fn project(&self) -> Project {
        self.ws
            .borrow()
            .db
            .get_project("widget-api")
            .unwrap()
            .unwrap()
    }

    fn pid(&self) -> i64 {
        self.project().id.unwrap()
    }

    fn grid(&self) -> storeenv::Grid {
        let ws = self.ws.borrow();
        let p = self.project();
        storeenv::grid(&ws.db, &ws.cfg, &p, Some(&p.apps[0]))
    }

    /// The project folder is as it was before the test.
    fn untouched(&self) {
        assert_eq!(
            snapshot(&self.repo),
            self.before,
            "a file in the project folder was created or changed"
        );
    }
}

/// `widget-api` (node-single's app `web`, with a `.env`) onboarded from
/// a copy of the widget-api gitops fixture (dit, pac, prod, xq1).
fn world() -> World {
    world_with(DOTENV)
}

/// [`world`] with this `.env`.
fn world_with(dotenv: &str) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let repo = path.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), dotenv).unwrap();
    let gitops = path.join("gitops/widget-api");
    copy_dir(&fixture("gitops/widget-api"), &gitops);
    let before = snapshot(&repo);
    let db = Db::open(&path.join("store")).unwrap();
    let cfg = Config::default();
    let draft = detect::scan(&repo, &cfg).unwrap();
    // `onboard::onboard` seeds the app's own values from its sample and
    // `.env` in the store; nothing is written to the folder.
    projenv::onboard(
        &db,
        &cfg,
        Target::New(draft),
        Answers {
            gitops: Some(gitops.clone()),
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
    }
    World {
        _tmp: tmp,
        repo,
        gitops,
        ws,
        before,
    }
}

fn env_grid(w: &World) -> (EnvGridView, EventBus<Msg>) {
    let bus: EventBus<Msg> = EventBus::new();
    (EnvGridView::new(w.ws.clone(), bus.sender()), bus)
}

/// Put the grid's cursor on `key` in `env`.
fn go(v: &mut EnvGridView, g: &storeenv::Grid, key_name: &str, env: &str) {
    v.on_key(key('g'));
    for _ in 0..8 {
        v.on_key(key('h'));
    }
    for _ in 0..g.row(key_name).unwrap() {
        v.on_key(key('j'));
    }
    for _ in 0..g.col(env).unwrap() {
        v.on_key(key('l'));
    }
}

/// Type `text` into the cell under the cursor (its old value cleared).
fn type_cell(v: &mut EnvGridView, text: &str) {
    v.on_key(code(KeyCode::Enter));
    assert!(v.captures_input(), "editing");
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in text.chars() {
        v.on_key(key(c));
    }
    v.on_key(code(KeyCode::Enter));
    assert!(!v.captures_input());
}

fn launch_env(w: &World, env: EnvName, db_env: Option<&str>) -> plan::LaunchPlan {
    let ws = w.ws.borrow();
    let p = w.project();
    let none: &[String] = &[];
    plan::build_many_opts(
        &ws.db,
        &ws.cfg,
        &[(&p, none)],
        env,
        Mode::Run,
        &plan::Opts {
            db_env: db_env.map(String::from),
            ..Default::default()
        },
        &|_| true,
    )
    .unwrap()
}

/// The origin column of a drawn grid row: its last cell, the frame's
/// border cut.
fn origin_of(line: &str) -> String {
    let inner = line.trim_end().trim_end_matches('│').trim_end();
    inner
        .rsplit("  ")
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn cell<'a>(g: &'a storeenv::Grid, k: &str, env: &str) -> &'a storeenv::Cell {
    g.cell(g.row(k).unwrap(), g.col(env).unwrap()).unwrap()
}

#[test]
fn onboarding_fills_local_and_dit_from_the_env_file_and_shows_placeholders_elsewhere() {
    let w = world();
    let g = w.grid();
    // In the env order (4.1.0): local, dit, xq1, the rest, prod.
    assert_eq!(g.envs, ["local", "dit", "xq1", "pac", "prod"]);
    // The .env's secrets: values in local and dit, origin .env.
    for env in ["local", "dit"] {
        for k in ["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD"] {
            let c = cell(&g, k, env);
            assert!(c.value.is_some() && c.secret, "{k} {env}");
            assert_eq!(c.origin, Some(Origin::Dotenv), "{k} {env}");
            assert!(!c.needs_value);
        }
    }
    // Every higher env: the same keys, no value, a placeholder.
    for env in ["pac", "prod", "xq1"] {
        for k in ["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD"] {
            let c = cell(&g, k, env);
            assert!(c.value.is_none() && c.needs_value, "{k} {env}: {c:?}");
        }
    }
    // The sample's secret (API_KEY) has no value anywhere.
    for env in &g.envs {
        assert!(cell(&g, "API_KEY", env).needs_value, "{env}");
    }
    // Missing counts per env.
    let counts: Vec<(&str, usize, usize)> = g
        .missing
        .iter()
        .map(|m| (m.env.as_str(), m.missing, m.total))
        .collect();
    assert_eq!(
        counts,
        [
            ("local", 1, 3),
            ("dit", 1, 3),
            ("xq1", 3, 3),
            ("pac", 3, 3),
            ("prod", 3, 3)
        ]
    );
    assert_eq!(g.missing[2].line(), "3 of 3 secrets missing for xq1");
    // gitops values show their origin; local's come from dit.
    assert_eq!(cell(&g, "DB_HOST", "dit").origin, Some(Origin::Gitops));
    assert_eq!(cell(&g, "DB_HOST", "local").origin, Some(Origin::Derived));

    // On screen: masked, the placeholder, the origin, the counts, and
    // the keys people could not find.
    let (mut v, _bus) = env_grid(&w);
    let text = masked_frame(&mut v, 200, 30);
    assert!(text.contains("••••••••"), "{text}");
    assert!(text.contains("- needs value"), "{text}");
    assert!(text.contains("3 of 3 secrets missing for xq1"), "{text}");
    assert!(text.contains("* reveal · Enter edit"), "{text}");
    let row = |text: &str, k: &str| {
        text.lines()
            .find(|l| l.contains(&format!("{k} ")))
            .unwrap_or_else(|| panic!("no {k} row:\n{text}"))
            .to_string()
    };
    assert_eq!(origin_of(&row(&text, "WIDGET_API_TOKEN")), ".env", "{text}");
    assert!(row(&text, "API_KEY").contains("needs value"), "{text}");
    // `*` reveals (the mask secrets setting is on).
    v.on_key(key('*'));
    let text = frame(&mut v, 200, 30);
    assert!(
        row(&text, "WIDGET_API_TOKEN").contains("fake-token-1"),
        "{text}"
    );
    v.on_key(key('*'));
    masked_frame(&mut v, 200, 30);
    // With the setting off, nothing is masked to begin with.
    w.ws.borrow_mut().cfg.mask_secrets = false;
    let text = frame(&mut v, 200, 30);
    assert!(
        row(&text, "SHARED_DB_PASSWORD").contains("fake-pw-1"),
        "{text}"
    );
    w.untouched();
}

#[test]
fn filling_a_placeholder_stores_it_edited_and_the_launch_carries_it() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    let g = w.grid();
    go(&mut v, &g, "WIDGET_API_TOKEN", "xq1");
    type_cell(&mut v, "fake-xq1-token");
    let row =
        w.ws.borrow()
            .db
            .project_var(w.pid(), "xq1", "WIDGET_API_TOKEN")
            .unwrap()
            .unwrap();
    assert_eq!(
        (row.value.as_str(), row.origin.as_str(), row.secret),
        ("fake-xq1-token", "edited", true)
    );
    let g = w.grid();
    let c = cell(&g, "WIDGET_API_TOKEN", "xq1");
    assert_eq!(c.origin, Some(Origin::Edited));
    assert!(!c.needs_value);
    let xq1 = g.missing.iter().find(|m| m.env == "xq1").unwrap();
    assert_eq!((xq1.missing, xq1.total), (2, 3), "one fewer missing");
    // The launch writes it; nothing else moved.
    let plan = launch_env(&w, EnvName::Local, Some("xq1"));
    assert!(
        plan.apps[0]
            .env_text
            .contains("WIDGET_API_TOKEN=fake-xq1-token\n")
    );
    assert!(!plan.apps[0].env_text.contains("SHARED_DB_PASSWORD="));
    masked_frame(&mut v, 200, 30);
    w.untouched();
}

#[test]
fn editing_a_gitops_cell_changes_it_in_place_and_marks_it_edited() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    let g = w.grid();
    assert_eq!(cell(&g, "DB_HOST", "dit").origin, Some(Origin::Gitops));
    go(&mut v, &g, "DB_HOST", "dit");
    type_cell(&mut v, "db.mine.example.test");
    let row =
        w.ws.borrow()
            .db
            .project_var(w.pid(), "dit", "DB_HOST")
            .unwrap()
            .unwrap();
    assert_eq!(
        (row.value.as_str(), row.origin.as_str()),
        ("db.mine.example.test", "edited")
    );
    assert_eq!(
        row.gitops_value.as_deref(),
        Some("db.dit.example.test"),
        "what gitops gave is kept beside it"
    );
    let text = masked_frame(&mut v, 200, 30);
    let line = text.lines().find(|l| l.contains("DB_HOST ")).unwrap();
    assert_eq!(origin_of(line), "edited", "{line}");
    // dev launches use it, and local (worked out from dit) too.
    let dev = launch_env(&w, EnvName::Dev, None);
    assert!(
        dev.apps[0]
            .env_text
            .contains("DB_HOST=db.mine.example.test\n")
    );
    let local = launch_env(&w, EnvName::Local, None);
    assert!(
        local.apps[0]
            .env_text
            .contains("DB_HOST=db.mine.example.test\n")
    );
    // Typing gitops's value back makes it gitops's again.
    go(&mut v, &w.grid(), "DB_HOST", "dit");
    type_cell(&mut v, "db.dit.example.test");
    let g = w.grid();
    assert_eq!(cell(&g, "DB_HOST", "dit").origin, Some(Origin::Gitops));
    w.untouched();
}

#[test]
fn a_refresh_adds_updates_and_never_writes_over_an_edit() {
    let w = world();
    {
        let ws = w.ws.borrow();
        let p = w.project();
        storeenv::set(
            &ws.db,
            &ws.cfg,
            &p,
            Some(&p.apps[0]),
            "dit",
            "SHARED_TIMEOUT_MS",
            "7000",
            None,
        )
        .unwrap();
    }
    // gitops changes: a new key, an untouched value, the edited one.
    let dit = w.gitops.join("envs/dit/values.yaml");
    let text = std::fs::read_to_string(&dit)
        .unwrap()
        .replace(
            "https://widget.dit.example.test",
            "https://widget-v2.dit.example.test",
        )
        .replace("SHARED_TIMEOUT_MS: '5000'", "SHARED_TIMEOUT_MS: '6000'")
        .replace(
            "DB_HOST: db.dit.example.test",
            "DB_HOST: db.dit.example.test\n      WIDGET_NEW: added",
        );
    std::fs::write(&dit, text).unwrap();
    let (mut v, _bus) = env_grid(&w);
    v.on_msg(&Msg::Reload);
    masked_frame(&mut v, 200, 32);
    v.on_key(key('r'));
    let n = w.ws.borrow().notice.clone().unwrap_or_default();
    assert!(
        n.contains("read from gitops again: 1 added, 1 updated, 1 differs"),
        "{n}"
    );
    let g = w.grid();
    assert_eq!(
        cell(&g, "WIDGET_NEW", "dit").value.as_deref(),
        Some("added")
    );
    assert_eq!(
        cell(&g, "WIDGET_BASE_URL", "dit").value.as_deref(),
        Some("https://widget-v2.dit.example.test")
    );
    let edited = cell(&g, "SHARED_TIMEOUT_MS", "dit");
    assert_eq!(edited.value.as_deref(), Some("7000"), "the edit is kept");
    assert!(edited.gitops_differs);
    assert_eq!(edited.gitops_value.as_deref(), Some("6000"));
    // The row says so; `t` takes gitops's value and clears the mark.
    go(&mut v, &g, "SHARED_TIMEOUT_MS", "dit");
    let text = masked_frame(&mut v, 200, 32);
    let line = text
        .lines()
        .find(|l| l.contains("SHARED_TIMEOUT_MS "))
        .unwrap();
    assert!(line.contains("gitops differs"), "{line}");
    v.on_key(key('t'));
    let g = w.grid();
    let c = cell(&g, "SHARED_TIMEOUT_MS", "dit");
    assert_eq!(c.value.as_deref(), Some("6000"));
    assert_eq!(c.origin, Some(Origin::Gitops));
    assert!(!c.gitops_differs);
    // A second refresh with nothing new changes nothing.
    let p = w.project();
    let r = {
        let ws = w.ws.borrow();
        projenv::refresh(
            &ws.db,
            &ws.cfg,
            &p,
            &issei::gitops::remote::GhCli { bin: None },
        )
        .unwrap()
    };
    assert_eq!(r.imported.line(), "0 added, 0 updated, 0 differs");
    assert!(
        r.lines()
            .iter()
            .any(|l| l == "  gitops: 0 added, 0 updated, 0 differs")
    );
    w.untouched();
}

#[test]
fn add_delete_and_mark_secret_work_on_a_gitops_project() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    // `a`: a prompt, then the key blank in every env.
    assert!(matches!(v.on_key(key('a')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::StoreNewKey, Some("NEW_FLAG".into())));
    for env in ["local", "dit", "pac", "prod", "xq1"] {
        let r =
            w.ws.borrow()
                .db
                .project_var(w.pid(), env, "NEW_FLAG")
                .unwrap()
                .unwrap_or_else(|| panic!("no NEW_FLAG in {env}"));
        assert_eq!((r.value.as_str(), r.secret), ("", false));
    }
    let g = w.grid();
    assert!(!cell(&g, "NEW_FLAG", "xq1").needs_value, "not a secret");
    // `#`: secret now, so a placeholder wherever it is empty.
    go(&mut v, &g, "NEW_FLAG", "dit");
    v.on_key(key('#'));
    let g = w.grid();
    for env in &g.envs {
        let c = cell(&g, "NEW_FLAG", env);
        assert!(c.secret && c.needs_value, "{env}");
    }
    assert_eq!(g.missing[0].total, 4);
    v.on_key(key('#'));
    let g = w.grid();
    assert!(!cell(&g, "NEW_FLAG", "dit").secret);
    // `d`: asks, then the key is gone from every env.
    assert!(matches!(v.on_key(key('d')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Confirm(
        ConfirmId::StoreDeleteKey("NEW_FLAG".into()),
        true,
    ));
    assert!(w.grid().row("NEW_FLAG").is_none());
    // `d` on the sample's secret: no placeholder left behind either.
    v.on_msg(&Msg::Confirm(
        ConfirmId::StoreDeleteKey("API_KEY".into()),
        true,
    ));
    let g = w.grid();
    assert!(g.row("API_KEY").is_none());
    assert_eq!(g.missing[0].total, 2);
    // `c`: dit into xq1's empty values only.
    v.on_msg(&Msg::Prompt(
        PromptId::StoreCopyColumnTo { from: "dit".into() },
        Some("xq1".into()),
    ));
    let g = w.grid();
    assert_eq!(
        cell(&g, "WIDGET_API_TOKEN", "xq1").value.as_deref(),
        Some("fake-token-1"),
        "a placeholder filled when asked"
    );
    assert_eq!(
        cell(&g, "DB_HOST", "xq1").value.as_deref(),
        Some("db.xq1.example.test"),
        "a value xq1 has is kept"
    );
    masked_frame(&mut v, 200, 30);
    w.untouched();
}

#[test]
fn a_non_gitops_project_s_env_tab_is_the_classic_grid() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path()).unwrap();
    let draft = detect::scan(&fixture("node-single"), &Config::default()).unwrap();
    issei::onboard::onboard(&db, draft).unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = EnvGridView::new(ws.clone(), bus.sender());
    let text = frame(&mut v, 160, 20);
    assert!(!text.contains("env in the store"), "{text}");
    let header = text
        .lines()
        .find(|l| l.contains("key") && l.contains("local"))
        .unwrap_or_else(|| panic!("{text}"));
    for e in ["local", "dev", "qa", "prod"] {
        assert!(header.contains(e), "{header}");
    }
    assert!(!text.contains("- needs value"), "{text}");
    // Its keys are the classic ones: the per-app editor, as before.
    let hints: Vec<&str> = v.hints().iter().map(|(k, _)| *k).collect();
    for k in ["E", "A", "I", "S", "r"] {
        assert!(hints.contains(&k), "{hints:?}");
    }
    assert!(!hints.contains(&"t"), "{hints:?}");
}

/// `issei env set / show / unset` and `launch` against a scratch store.
#[test]
fn the_cli_edits_a_gitops_project_and_a_launch_names_missing_secrets() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let repo = tmp.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), DOTENV).unwrap();
    let before = snapshot(&repo);
    let issei = || {
        let mut c = assert_cmd::Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    let text = |out: &assert_cmd::assert::Assert| {
        let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
        assert!(!s.contains("fake-"), "a secret was printed: {s}");
        assert!(
            !String::from_utf8_lossy(&out.get_output().stderr).contains("fake-"),
            "a secret was printed on stderr"
        );
        s
    };
    issei()
        .args(["onboard"])
        .arg(&repo)
        .args(["--gitops"])
        .arg(fixture("gitops/widget-api"))
        .args(["--no-github"])
        .write_stdin("")
        .assert()
        .success();

    // set: the value on stdin; origin in --json (an added field).
    let out = issei()
        .args([
            "env",
            "set",
            "widget-api",
            "web",
            "xq1",
            "WIDGET_API_TOKEN",
            "--json",
        ])
        .write_stdin("fake-xq1-token\n")
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(
        v,
        serde_json::json!({"project": "widget-api", "app": "web", "env": "xq1",
            "key": "WIDGET_API_TOKEN", "action": "created", "secret": true,
            "origin": "edited"})
    );
    // `dev` names the dev env, as a launch maps it.
    let out = issei()
        .args([
            "env",
            "set",
            "widget-api",
            "web",
            "dev",
            "DB_HOST",
            "--json",
        ])
        .write_stdin("db.mine.example.test")
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(
        (&v["env"], &v["action"]),
        (&serde_json::json!("dit"), &serde_json::json!("set"))
    );

    // show: every field of the classic rows, then origin.
    let out = issei()
        .args([
            "env",
            "show",
            "widget-api",
            "--app",
            "web",
            "--env",
            "xq1",
            "--json",
        ])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&text(&out)).unwrap();
    let tok = rows
        .iter()
        .find(|r| r["key"] == "WIDGET_API_TOKEN")
        .unwrap();
    for f in ["app", "env", "key", "value", "secret", "masked", "origin"] {
        assert!(tok.get(f).is_some(), "no {f}: {tok}");
    }
    assert_eq!(tok["origin"], "edited");
    assert_eq!(
        (&tok["secret"], &tok["masked"]),
        (&serde_json::json!(true), &serde_json::json!(true))
    );
    assert_eq!(tok["env"], "xq1");
    let pw = rows
        .iter()
        .find(|r| r["key"] == "SHARED_DB_PASSWORD")
        .unwrap();
    assert_eq!(
        (&pw["value"], &pw["needs_value"]),
        (&serde_json::json!(""), &serde_json::json!(true))
    );
    let host = rows.iter().find(|r| r["key"] == "DB_HOST").unwrap();
    assert_eq!(host["origin"], "gitops");
    // --reveal shows it (checked, not printed).
    let out = issei()
        .args([
            "env",
            "show",
            "widget-api",
            "--env",
            "xq1",
            "--reveal",
            "--json",
        ])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert!(
        rows.iter()
            .any(|r| r["key"] == "WIDGET_API_TOKEN" && r["value"] == "fake-xq1-token")
    );
    // The .env's secrets, local and dit, origin .env.
    let out = issei()
        .args(["env", "show", "widget-api", "--env", "local", "--json"])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&text(&out)).unwrap();
    let local_pw = rows
        .iter()
        .find(|r| r["key"] == "SHARED_DB_PASSWORD")
        .unwrap();
    assert_eq!(local_pw["origin"], ".env");

    // A launch with missing secrets names them first: the existing
    // `fail` event, exit 1, nothing started.
    let events = home.path().join("events.jsonl");
    let out = issei()
        .args([
            "launch",
            "widget-api",
            "--db-env",
            "pac",
            "--json",
            "--events",
        ])
        .arg(&events)
        .write_stdin("")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    let stdout = text(&out);
    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let fail = lines
        .iter()
        .find(|e| e["type"] == "fail")
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(fail["app"], "web");
    assert!(
        fail["reason"]
            .as_str()
            .unwrap()
            .starts_with("secrets missing for pac: WIDGET_API_TOKEN, SHARED_DB_PASSWORD, API_KEY"),
        "{fail}"
    );
    assert!(!lines.iter().any(|e| e["type"] == "planned"), "{stdout}");
    let file = std::fs::read_to_string(&events).unwrap();
    assert!(
        file.lines().any(|l| l.contains("\"type\":\"fail\"")),
        "{file}"
    );
    assert_eq!(
        std::fs::metadata(&events).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // unset: gone, a placeholder again.
    let out = issei()
        .args([
            "env",
            "unset",
            "widget-api",
            "web",
            "xq1",
            "WIDGET_API_TOKEN",
            "--json",
        ])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(v["removed"], serde_json::json!(["WIDGET_API_TOKEN"]));
    let out = issei()
        .args(["env", "show", "widget-api", "--env", "xq1", "--json"])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&text(&out)).unwrap();
    let tok = rows
        .iter()
        .find(|r| r["key"] == "WIDGET_API_TOKEN")
        .unwrap();
    assert_eq!(tok["needs_value"], true);
    // An env the project does not have: a usage error, exit 2.
    let out = issei()
        .args(["env", "set", "widget-api", "web", "staging", "K"])
        .write_stdin("x")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    // Unset is all or nothing.
    let out = issei()
        .args([
            "env",
            "unset",
            "widget-api",
            "web",
            "dit",
            "DB_HOST",
            "NOPE",
        ])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));

    assert_eq!(snapshot(&repo), before, "the project folder is untouched");
}

// ---- mass edit, one env at a time (4.1.0) ----

/// The editor setting: `sh -c <script> <files> [more args]` (`$0` is
/// the env file).
fn set_editor(w: &World, script: String, more: &[&str]) {
    let mut ws = w.ws.borrow_mut();
    ws.cfg.editor.command = "sh".into();
    let mut args = vec!["-c".to_string(), script, "{files}".to_string()];
    args.extend(more.iter().map(|s| s.to_string()));
    ws.cfg.editor.args = args;
}

/// `E` on `env`: the suspend job run as the shell runs it, its message
/// fed back. The notice afterwards.
fn edit_in_editor(w: &World, v: &mut EnvGridView, env: &str) -> String {
    masked_frame(v, 200, 30);
    let g = w.grid();
    go(v, &g, &g.keys[0], env);
    let KeyOutcome::Suspend(job) = v.on_key(key('E')) else {
        panic!("E: expected a suspend job");
    };
    let msg = job();
    v.on_msg(&msg);
    w.ws.borrow().notice.clone().unwrap_or_default()
}

/// Issei's scratch folder for editor files is empty again.
fn tmp_empty(w: &World) {
    let tmp = w.ws.borrow().tmp_dir().unwrap();
    let left: Vec<_> = std::fs::read_dir(&tmp).unwrap().flatten().collect();
    assert!(left.is_empty(), "left in {}: {left:?}", tmp.display());
}

/// A sed edit of the file in place (same path), portable.
fn sed(exprs: &str) -> String {
    format!("sed {exprs} \"$0\" > \"$0.new\" && cat \"$0.new\" > \"$0\" && rm \"$0.new\"")
}

#[test]
fn e_lists_missing_secrets_empty_and_filling_two_stores_them_edited() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    let seen = w._tmp.path().join("seen.env");
    let mode = w._tmp.path().join("mode");
    set_editor(
        &w,
        format!(
            "cp \"$0\" '{}'; (stat -f %Lp \"$0\" 2>/dev/null || stat -c %a \"$0\") > '{}'; {}",
            seen.display(),
            mode.display(),
            sed(
                "-e 's/^WIDGET_API_TOKEN=$/WIDGET_API_TOKEN=fake-xq1-token/' -e 's/^SHARED_DB_PASSWORD=$/SHARED_DB_PASSWORD=fake-xq1-pw/'"
            )
        ),
        &[],
    );
    let before = w.grid();
    let xq1 = |g: &storeenv::Grid| g.missing.iter().find(|m| m.env == "xq1").unwrap().missing;
    assert_eq!(xq1(&before), 3);
    let notice = edit_in_editor(&w, &mut v, "xq1");
    // The file the editor saw: every missing secret an empty line under
    // the comment, the gitops values as they are, no secret value.
    let text = std::fs::read_to_string(&seen).unwrap();
    for k in ["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD", "API_KEY"] {
        assert!(
            text.contains(&format!("# missing secret\n{k}=\n")),
            "{k}:\n{text}"
        );
    }
    assert!(text.contains("DB_HOST=db.xq1.example.test\n"), "{text}");
    assert!(!text.contains("fake-"), "{text}");
    assert_eq!(std::fs::read_to_string(&mode).unwrap().trim(), "600");
    // Two filled: stored, origin edited, the missing count down by two.
    assert_eq!(
        notice,
        "saved xq1: 2 changed (2 secrets filled), 0 new, 0 removed; 1 of 3 secrets missing for xq1"
    );
    let g = w.grid();
    for (k, val) in [
        ("WIDGET_API_TOKEN", "fake-xq1-token"),
        ("SHARED_DB_PASSWORD", "fake-xq1-pw"),
    ] {
        let c = cell(&g, k, "xq1");
        assert_eq!(c.value.as_deref(), Some(val), "{k}");
        assert_eq!(c.origin, Some(Origin::Edited), "{k}");
        assert!(c.secret && !c.needs_value, "{k}");
    }
    assert_eq!(xq1(&g), 1);
    // Nothing else moved; the other envs keep their placeholders.
    assert!(cell(&g, "WIDGET_API_TOKEN", "pac").needs_value);
    assert_eq!(cell(&g, "DB_HOST", "xq1").origin, Some(Origin::Gitops));
    masked_frame(&mut v, 200, 30);
    tmp_empty(&w);
    w.untouched();
}

#[test]
fn e_launches_the_configured_editor_with_its_args_and_the_file_stays_in_issei_s_folder() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    let rec = w._tmp.path().join("argv");
    // The setting's args: {files}, a literal, {root}.
    set_editor(
        &w,
        format!("printf '%s\\n' \"$0\" \"$@\" > '{}'", rec.display()),
        &["--wait", "{root}"],
    );
    let notice = edit_in_editor(&w, &mut v, "dit");
    let argv: Vec<String> = std::fs::read_to_string(&rec)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let tmp = w.ws.borrow().tmp_dir().unwrap();
    assert_eq!(argv.len(), 3, "{argv:?}");
    assert!(
        Path::new(&argv[0]).starts_with(&tmp),
        "the file is in issei's own folder: {argv:?}"
    );
    assert!(argv[0].ends_with(".dit.store.env"), "{argv:?}");
    assert_eq!(argv[1], "--wait");
    // {root} is the project root as an argument; nothing is written there.
    assert_eq!(Path::new(&argv[2]), w.repo.as_path());
    assert_eq!(
        notice,
        "saved dit: nothing changed; 1 of 3 secrets missing for dit"
    );
    tmp_empty(&w);
    w.untouched();
}

#[test]
fn an_editor_that_exits_non_zero_cancels_and_the_file_is_removed() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    // As `kludge <file>` after `:cq`: the file was changed, exit 1.
    set_editor(
        &w,
        format!(
            "{}; exit 1",
            sed("-e 's/^WIDGET_API_TOKEN=$/WIDGET_API_TOKEN=fake-cancelled/'")
        ),
        &[],
    );
    let notice = edit_in_editor(&w, &mut v, "xq1");
    assert!(
        notice.starts_with("error: editor: sh exited with")
            && notice.ends_with("(nothing changed)"),
        "{notice}"
    );
    assert!(!notice.contains("fake-"), "{notice}");
    assert!(cell(&w.grid(), "WIDGET_API_TOKEN", "xq1").needs_value);
    tmp_empty(&w);
    w.untouched();
}

#[test]
fn a_file_that_does_not_parse_changes_nothing_and_names_the_line() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    set_editor(
        &w,
        format!(
            "{}; printf 'fake-not-a-pair\\n' >> \"$0\"",
            sed(
                "-e 's/^WIDGET_API_TOKEN=$/WIDGET_API_TOKEN=fake-x/' -e 's/^DB_HOST=.*/DB_HOST=changed/'"
            )
        ),
        &[],
    );
    let before = w.grid();
    let notice = edit_in_editor(&w, &mut v, "xq1");
    assert!(
        notice.starts_with("error: nothing changed: line ") && notice.ends_with(": not KEY=value"),
        "{notice}"
    );
    assert!(!notice.contains("fake-"), "{notice}");
    assert_eq!(w.grid(), before, "nothing applied");
    tmp_empty(&w);
}

#[test]
fn a_removed_line_removes_the_value_and_a_removed_secret_is_a_placeholder_again() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    let g = w.grid();
    assert_eq!(
        cell(&g, "SHARED_DB_PASSWORD", "dit").origin,
        Some(Origin::Dotenv)
    );
    assert_eq!(cell(&g, "DB_HOST", "dit").origin, Some(Origin::Gitops));
    set_editor(
        &w,
        sed("-e '/^SHARED_DB_PASSWORD=/d' -e '/^DB_HOST=/d'"),
        &[],
    );
    let notice = edit_in_editor(&w, &mut v, "dit");
    assert_eq!(
        notice,
        "saved dit: 0 changed, 0 new, 2 removed; 2 of 3 secrets missing for dit"
    );
    let g = w.grid();
    let pw = cell(&g, "SHARED_DB_PASSWORD", "dit");
    assert!(pw.value.is_none() && pw.needs_value && pw.secret, "{pw:?}");
    // The gitops value is blanked, origin edited: a refresh keeps it.
    let host = cell(&g, "DB_HOST", "dit");
    assert_eq!(
        (host.value.as_deref(), host.origin),
        (None, Some(Origin::Edited))
    );
    // The secret left masked in the file (********) kept its value.
    assert_eq!(
        cell(&g, "WIDGET_API_TOKEN", "dit").value.as_deref(),
        Some("fake-token-1")
    );
    let p = w.project();
    {
        let ws = w.ws.borrow();
        projenv::refresh(
            &ws.db,
            &ws.cfg,
            &p,
            &issei::gitops::remote::GhCli { bin: None },
        )
        .unwrap();
    }
    assert_eq!(
        cell(&w.grid(), "DB_HOST", "dit").value,
        None,
        "still removed"
    );
    // The launch carries neither.
    let plan = launch_env(&w, EnvName::Dev, None);
    assert!(!plan.apps[0].env_text.contains("DB_HOST="));
    assert!(!plan.apps[0].env_text.contains("SHARED_DB_PASSWORD="));
    tmp_empty(&w);
    w.untouched();
}

#[test]
fn the_text_core_applies_an_edit_without_any_editor() {
    use issei::storeenv::text::{self, Mode};
    let w = world();
    let ws = w.ws.borrow();
    let p = w.project();
    let app = Some(&p.apps[0]);
    let base = text::export(&ws.db, &ws.cfg, &p, app, "xq1", true).unwrap();
    assert!(!base.contains("fake-"));
    let edited = base
        .replace("API_KEY=\n", "API_KEY=fake-k\n")
        .replace("DB_HOST=db.xq1.example.test\n", "")
        + "BRAND_NEW=1\n";
    let a = text::apply(
        &ws.db,
        &ws.cfg,
        &p,
        app,
        "xq1",
        &edited,
        Mode::Edit { base: &base },
    )
    .unwrap();
    assert_eq!(
        (a.changed, a.filled, a.added, a.removed),
        (1, 1, 1, 1),
        "{}",
        a.line()
    );
    let g = w.grid();
    assert_eq!(cell(&g, "API_KEY", "xq1").value.as_deref(), Some("fake-k"));
    assert_eq!(cell(&g, "BRAND_NEW", "xq1").value.as_deref(), Some("1"));
    assert_eq!(cell(&g, "DB_HOST", "xq1").value, None);
    // Applied again on the new state: nothing changes.
    let again = text::export(&ws.db, &ws.cfg, &p, app, "xq1", true).unwrap();
    let a = text::apply(
        &ws.db,
        &ws.cfg,
        &p,
        app,
        "xq1",
        &again,
        Mode::Edit { base: &again },
    )
    .unwrap();
    assert_eq!(
        a.line(),
        "xq1: nothing changed; 2 of 3 secrets missing for xq1"
    );
    // Unmasked, the file holds the secret's value as the grid shows it
    // after `*`.
    let open = text::export(&ws.db, &ws.cfg, &p, app, "xq1", false).unwrap();
    assert!(open.contains("API_KEY=fake-k\n"));
    drop(ws);
    w.untouched();
}

/// The file `I` and `issei import` read in the tests below.
const IMPORT: &str = "WIDGET_API_TOKEN=fake-imp-1\nDB_HOST=db.imported.example.test\nNEW_SETTING=1\nSHARED_DB_PASSWORD=\n";
const IMPORTED: &str =
    "xq1: 2 changed (1 secret filled), 1 new, 0 removed; 2 of 3 secrets missing for xq1";

#[test]
fn i_merges_a_file_into_the_env_under_the_cursor() {
    use issei::tui::msg::FilePickId;
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    let g = w.grid();
    go(&mut v, &g, "DB_HOST", "xq1");
    let KeyOutcome::Overlay(_) = v.on_key(key('I')) else {
        panic!("I: expected the file picker");
    };
    let file = w._tmp.path().join("secrets.env");
    std::fs::write(&file, IMPORT).unwrap();
    v.on_msg(&Msg::FilePicked(FilePickId::StoreImport, file));
    let notice = w.ws.borrow().notice.clone().unwrap_or_default();
    assert_eq!(notice, format!("imported into {IMPORTED}"));
    let g = w.grid();
    assert_eq!(
        cell(&g, "WIDGET_API_TOKEN", "xq1").origin,
        Some(Origin::Edited)
    );
    assert_eq!(
        cell(&g, "DB_HOST", "xq1").value.as_deref(),
        Some("db.imported.example.test")
    );
    // A blank never clears, a key not in the file is left alone.
    assert!(cell(&g, "SHARED_DB_PASSWORD", "xq1").needs_value);
    assert!(cell(&g, "WIDGET_HOST", "xq1").value.is_some());
    masked_frame(&mut v, 200, 30);
    w.untouched();
}

#[test]
fn the_cli_import_applies_a_file_to_a_gitops_env_the_same_way() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let repo = tmp.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), DOTENV).unwrap();
    let before = snapshot(&repo);
    let issei = || {
        let mut c = assert_cmd::Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    let no_secret = |out: &assert_cmd::assert::Assert| {
        let o = out.get_output();
        let s = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(!s.contains("fake-"), "a secret was printed: {s}");
        assert!(!String::from_utf8_lossy(&o.stderr).contains("fake-"));
        s
    };
    issei()
        .args(["onboard"])
        .arg(&repo)
        .args(["--gitops"])
        .arg(fixture("gitops/widget-api"))
        .args(["--no-github"])
        .write_stdin("")
        .assert()
        .success();
    let file = tmp.join("secrets.env");
    std::fs::write(&file, IMPORT).unwrap();
    let out = issei()
        .args(["import", "widget-api", "web", "--env", "xq1"])
        .arg(&file)
        .assert()
        .success();
    assert_eq!(no_secret(&out).trim(), format!("widget-api/web {IMPORTED}"));
    // The value went in (checked, not printed).
    let out = issei()
        .args([
            "env",
            "show",
            "widget-api",
            "--env",
            "xq1",
            "--reveal",
            "--json",
        ])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert!(rows.iter().any(|r| r["key"] == "WIDGET_API_TOKEN"
        && r["value"] == "fake-imp-1"
        && r["origin"] == "edited"));
    // From stdin; a bad line: exit 1, the line named, nothing changed.
    let out = issei()
        .args(["import", "widget-api", "web", "--env", "xq1", "-"])
        .write_stdin("API_KEY=fake-k\nfake-oops\n")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    no_secret(&out);
    let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
    assert!(
        err.contains("nothing changed: line 2: not KEY=value"),
        "{err}"
    );
    let out = issei()
        .args(["env", "show", "widget-api", "--env", "xq1", "--json"])
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let k = rows.iter().find(|r| r["key"] == "API_KEY").unwrap();
    assert_eq!(k["needs_value"], true, "API_KEY was not stored");
    // An env the project does not have: a usage error, exit 2.
    let out = issei()
        .args(["import", "widget-api", "web", "--env", "staging"])
        .arg(&file)
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    assert_eq!(snapshot(&repo), before, "the project folder is untouched");
}

#[test]
fn s_sets_one_key_in_one_env_across_apps() {
    use issei::tui::msg::PickId;
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    let KeyOutcome::Overlay(_) = v.on_key(key('S')) else {
        panic!("S: expected the key prompt");
    };
    let key_name = "WIDGET_API_TOKEN".to_string();
    v.on_msg(&Msg::Prompt(
        PromptId::StoreSetAcrossKey,
        Some(key_name.clone()),
    ));
    assert!(v.take_overlay().is_some(), "the value prompt");
    v.on_msg(&Msg::Prompt(
        PromptId::StoreSetAcrossValue {
            key: key_name.clone(),
        },
        Some("fake-across".into()),
    ));
    assert!(v.take_overlay().is_some(), "the env prompt");
    v.on_msg(&Msg::Prompt(
        PromptId::StoreSetAcrossEnv {
            key: key_name.clone(),
            value: "fake-across".into(),
        },
        Some("xq1".into()),
    ));
    assert!(v.take_overlay().is_some(), "the apps picker");
    let p = w.project();
    let target = (p.id.unwrap(), p.apps[0].id.unwrap());
    let pick = |env: &str| {
        Msg::Picked(
            PickId::StoreSetAcross {
                key: key_name.clone(),
                value: "fake-across".into(),
                env: env.into(),
                targets: vec![target],
            },
            Some(vec![0]),
        )
    };
    v.on_msg(&pick("xq1"));
    let notice = w.ws.borrow().notice.clone().unwrap_or_default();
    assert_eq!(
        notice,
        "set WIDGET_API_TOKEN in 1 place(s): widget-api (xq1)"
    );
    let g = w.grid();
    assert_eq!(
        cell(&g, "WIDGET_API_TOKEN", "xq1").value.as_deref(),
        Some("fake-across")
    );
    assert!(
        cell(&g, "WIDGET_API_TOKEN", "pac").needs_value,
        "one env only"
    );
    // An env the project does not have: skipped, said.
    v.on_msg(&pick("staging"));
    let notice = w.ws.borrow().notice.clone().unwrap_or_default();
    assert!(
        notice.starts_with(
            "set WIDGET_API_TOKEN in 0 place(s); skipped: `widget-api` has no `staging`"
        ),
        "{notice}"
    );
    masked_frame(&mut v, 200, 30);
    w.untouched();
}

#[test]
fn the_store_env_tab_lists_the_mass_edit_keys_and_no_all_envs_file() {
    let w = world();
    let (mut v, _bus) = env_grid(&w);
    let text = masked_frame(&mut v, 220, 30);
    assert!(
        text.contains("E env in editor · I import · S set across apps"),
        "{text}"
    );
    let hints: Vec<&str> = v.hints().iter().map(|(k, _)| *k).collect();
    for k in ["E", "I", "S"] {
        assert!(hints.contains(&k), "{hints:?}");
    }
    assert!(!hints.contains(&"A"), "one env at a time: {hints:?}");
    let KeyOutcome::Consumed = v.on_key(key('A')) else {
        panic!("A is not a suspend here");
    };
    tmp_empty(&w);
}

// ---- env order (4.1.0) ----

#[test]
fn the_grid_lists_envs_local_dit_xq1_then_the_rest_then_prod() {
    let w = world();
    // Stored as prod, xq1, pac (one the order does not name), dit.
    {
        let ws = w.ws.borrow();
        ws.db
            .conn()
            .execute(
                "UPDATE project_envs SET position = CASE env
                     WHEN 'prod' THEN 0 WHEN 'xq1' THEN 1 WHEN 'pac' THEN 2 WHEN 'dit' THEN 3 END
                 WHERE project_id = ?1",
                [w.pid()],
            )
            .unwrap();
    }
    assert_eq!(w.grid().envs, ["local", "dit", "xq1", "pac", "prod"]);
    // On screen, in that order.
    let (mut v, _bus) = env_grid(&w);
    let text = masked_frame(&mut v, 200, 30);
    let header = text
        .lines()
        .find(|l| l.contains("origin ("))
        .unwrap_or_else(|| panic!("{text}"));
    let at = |e: &str| {
        header
            .find(&format!(" {e} "))
            .unwrap_or_else(|| panic!("{e}: {header}"))
    };
    assert!(
        at("dit") < at("xq1") && at("xq1") < at("pac") && at("pac") < at("prod"),
        "{header}"
    );
    // `env show --json` lists them in the same order (5.0.0; before, it
    // kept the store's own order).
    let ws = w.ws.borrow();
    let p = w.project();
    let rows = storeenv::rows(&ws.db, &ws.cfg, &p, None, None, false).unwrap();
    let mut seen: Vec<&str> = Vec::new();
    for r in &rows {
        if !seen.contains(&r.env.as_str()) {
            seen.push(&r.env);
        }
    }
    assert_eq!(seen, ["local", "dit", "xq1", "pac", "prod"]);
    // And the command itself.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["env", "show", "widget-api", "--json"])
        .env("ISSEI_HOME", ws.db.root())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    let mut seen: Vec<String> = Vec::new();
    for r in &rows {
        let e = r["env"].as_str().unwrap().to_string();
        if !seen.contains(&e) {
            seen.push(e);
        }
    }
    assert_eq!(seen, ["local", "dit", "xq1", "pac", "prod"]);
}

#[test]
fn a_start_sweeps_only_stale_editor_files_from_the_store_s_tmp() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let t = root.join("tmp");
    std::fs::create_dir_all(t.join("dir.store.env")).unwrap();
    for f in [
        "a.store.env",
        "widget-api-1234.store.env",
        "keep.env",
        "notes.txt",
    ] {
        std::fs::write(t.join(f), "SECRET=x\n").unwrap();
    }
    std::fs::write(root.join("outside.store.env"), "SECRET=x\n").unwrap();
    assert_eq!(issei::tui::views::store_env::sweep_stale(root), 2);
    let mut left: Vec<String> = std::fs::read_dir(&t)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    // A folder named like one, other files and anything outside `tmp/`
    // stay.
    assert_eq!(left, ["dir.store.env", "keep.env", "notes.txt"]);
    assert!(root.join("outside.store.env").exists());
    // No `tmp/` at all: nothing to do, no error.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(issei::tui::views::store_env::sweep_stale(empty.path()), 0);
}

#[test]
fn the_env_order_setting_overrides_the_default() {
    let w = world();
    let f = issei::tui::views::settings::field("gitops-env-order").unwrap();
    {
        let mut ws = w.ws.borrow_mut();
        assert_eq!((f.get)(&ws.cfg), "local, dit, xq1, prod");
        (f.set)(&mut ws.cfg, "xq1, pac, local, dit, prod").unwrap();
    }
    assert_eq!(w.grid().envs, ["xq1", "pac", "local", "dit", "prod"]);
    // A shorter list: the rest before prod, by name.
    (f.set)(&mut w.ws.borrow_mut().cfg, "prod").unwrap();
    assert_eq!(w.grid().envs, ["dit", "local", "pac", "xq1", "prod"]);
    // Emptied: the default again.
    (f.set)(&mut w.ws.borrow_mut().cfg, " ").unwrap();
    assert_eq!(w.grid().envs, ["local", "dit", "xq1", "pac", "prod"]);
}

// --- Which keys are secrets (5.0.0) -------------------------------------
//
// A key only the project's `.env` has is a secret only when its name (or
// a URL with a password as its value) says so; any other is a plain
// value of `local` / `dit`, with no value and nothing missing elsewhere.
// The owner flips a key either way (`#`, `issei env mark`), and that mark
// survives a refresh and onboarding again.

const PORT_DOTENV: &str = "PORT=3999\nAPI_TOKEN=fake-api-token\n";

impl World {
    fn refresh(&self) {
        let ws = self.ws.borrow();
        projenv::refresh(
            &ws.db,
            &ws.cfg,
            &self.project(),
            &issei::gitops::remote::GhCli { bin: None },
        )
        .unwrap();
    }

    fn onboard_again(&self) {
        let ws = self.ws.borrow();
        projenv::onboard(
            &ws.db,
            &ws.cfg,
            Target::Stored(self.project()),
            Answers {
                gitops: Some(self.gitops.clone()),
                ..Answers::default()
            },
        )
        .unwrap();
    }

    /// The pre-flight warnings of a launch in store env `env`.
    fn warnings(&self, env: &str) -> Vec<String> {
        launch_env(self, EnvName::Local, Some(env)).apps[0]
            .warnings
            .clone()
    }

    /// One env as the mass edit (`E`) writes it, masked.
    fn mass_edit(&self, env: &str) -> String {
        let ws = self.ws.borrow();
        let p = self.project();
        storeenv::text::export(&ws.db, &ws.cfg, &p, Some(&p.apps[0]), env, true).unwrap()
    }
}

const HIGHER: [&str; 3] = ["xq1", "pac", "prod"];

/// PORT as a plain `.env` value: in local and dit, shown; nowhere a
/// placeholder; no launch names it.
fn port_is_plain(w: &World) {
    let g = w.grid();
    for env in ["local", "dit"] {
        let c = cell(&g, "PORT", env);
        assert_eq!(c.value.as_deref(), Some("3999"), "{env}");
        assert!(!c.secret && !c.needs_value, "{env}: {c:?}");
        assert_eq!(c.origin, Some(Origin::Dotenv), "{env}");
        assert!(w.mass_edit(env).contains("\nPORT=3999\n"), "{env}");
    }
    for env in HIGHER {
        let c = cell(&g, "PORT", env);
        assert_eq!(c.value, None, "{env}");
        assert!(
            !c.secret && !c.needs_value,
            "{env}: an ordinary key with no value"
        );
        assert!(
            !w.mass_edit(env).lines().any(|l| l.starts_with("PORT=")),
            "{env}"
        );
    }
    for env in g.envs.clone() {
        let warn = w.warnings(&env).join("\n");
        assert!(!warn.contains("PORT"), "{env}: {warn}");
    }
}

/// PORT as a secret: masked, a placeholder where empty, named by a
/// launch there.
fn port_is_secret(w: &World) {
    let g = w.grid();
    for env in ["local", "dit"] {
        let c = cell(&g, "PORT", env);
        assert_eq!(c.value.as_deref(), Some("3999"), "the value never changes");
        assert!(c.secret && !c.needs_value, "{env}: {c:?}");
        let text = w.mass_edit(env);
        assert!(text.contains("\nPORT=********\n"), "{env}: {text}");
        assert!(!text.contains("3999"), "{env}: {text}");
        assert!(!w.warnings(env).join("\n").contains("PORT"), "{env}");
    }
    for env in HIGHER {
        let c = cell(&g, "PORT", env);
        assert!(
            c.secret && c.needs_value && c.value.is_none(),
            "{env}: {c:?}"
        );
        let text = w.mass_edit(env);
        assert!(
            text.contains("# missing secret\n") && text.contains("\nPORT=\n"),
            "{env}: {text}"
        );
        let warn = w.warnings(env).join("\n");
        assert!(
            warn.contains(&format!("secrets missing for {env}:")),
            "{env}: {warn}"
        );
        assert!(warn.contains("PORT"), "{env}: {warn}");
    }
}

#[test]
fn a_dotenv_only_port_is_plain_and_a_token_is_a_secret() {
    let w = world_with(PORT_DOTENV);
    port_is_plain(&w);
    // API_TOKEN: a secret by name, placeholders as before.
    let g = w.grid();
    for env in ["local", "dit"] {
        let c = cell(&g, "API_TOKEN", env);
        assert!(c.secret && c.value.is_some() && !c.needs_value, "{env}");
    }
    for env in HIGHER {
        let c = cell(&g, "API_TOKEN", env);
        assert!(c.secret && c.needs_value, "{env}");
        assert!(w.warnings(env).join("\n").contains("API_TOKEN"), "{env}");
    }
    // `env show` lists PORT where it has a value only.
    let ws = w.ws.borrow();
    let rows = storeenv::rows(&ws.db, &ws.cfg, &w.project(), None, None, false).unwrap();
    let port: Vec<(&str, bool, bool)> = rows
        .iter()
        .filter(|r| r.key == "PORT")
        .map(|r| (r.env.as_str(), r.masked, r.needs_value))
        .collect();
    assert_eq!(port, [("local", false, false), ("dit", false, false)]);
    drop(ws);
    let mut v = env_grid(&w).0;
    let text = masked_frame(&mut v, 200, 30);
    assert!(text.contains("3999"), "a plain value is shown:\n{text}");
    w.untouched();
}

#[test]
fn the_owner_flips_port_to_secret_and_back_and_a_refresh_keeps_it() {
    let w = world_with(PORT_DOTENV);
    let (mut v, _bus) = env_grid(&w);
    masked_frame(&mut v, 200, 30);
    go(&mut v, &w.grid(), "PORT", "dit");
    v.on_key(key('#'));
    assert_eq!(
        w.ws.borrow().notice.clone().unwrap_or_default(),
        "PORT is secret now: masked, a placeholder where empty"
    );
    port_is_secret(&w);
    let text = masked_frame(&mut v, 200, 30);
    assert!(!text.contains("3999"), "masked now:\n{text}");
    // Neither a refresh nor onboarding again undoes the owner's mark.
    w.refresh();
    port_is_secret(&w);
    w.onboard_again();
    port_is_secret(&w);
    // And back.
    let (mut v, _bus) = env_grid(&w);
    go(&mut v, &w.grid(), "PORT", "dit");
    v.on_key(key('#'));
    assert_eq!(
        w.ws.borrow().notice.clone().unwrap_or_default(),
        "PORT is not secret: shown"
    );
    port_is_plain(&w);
    w.refresh();
    w.onboard_again();
    port_is_plain(&w);
    w.untouched();
}

#[test]
fn an_owner_s_plain_mark_on_a_name_matched_key_survives_a_refresh() {
    let w = world_with(PORT_DOTENV);
    {
        let ws = w.ws.borrow();
        storeenv::mark(&ws.db, &w.project(), "API_TOKEN", false).unwrap();
    }
    let check = |w: &World| {
        let g = w.grid();
        for env in g.envs.clone() {
            let c = cell(&g, "API_TOKEN", &env);
            assert!(!c.secret && !c.needs_value, "{env}: {c:?}");
            assert!(!w.warnings(&env).join("\n").contains("API_TOKEN"), "{env}");
        }
    };
    check(&w);
    w.refresh();
    check(&w);
    w.onboard_again();
    check(&w);
}

#[test]
fn a_secret_mark_outlives_the_key_s_values_and_comes_back_with_them() {
    let w = world_with(PORT_DOTENV);
    {
        let ws = w.ws.borrow();
        let p = w.project();
        storeenv::mark(&ws.db, &p, "PORT", true).unwrap();
        // Every value gone: the mark alone keeps PORT a secret to fill.
        for env in ["local", "dit"] {
            storeenv::unset(&ws.db, &ws.cfg, &p, env, &["PORT".to_string()])
                .unwrap()
                .unwrap();
        }
    }
    let g = w.grid();
    for env in g.envs.clone() {
        let c = cell(&g, "PORT", &env);
        assert!(c.secret && c.needs_value, "{env}: {c:?}");
    }
    // Onboarding again brings the `.env`'s value back, as the owner's
    // secret, not as the name rule's plain value.
    w.onboard_again();
    port_is_secret(&w);
}

#[test]
fn issei_env_mark_flips_a_key_and_never_prints_a_value() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let repo = tmp.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), PORT_DOTENV).unwrap();
    let before = snapshot(&repo);
    let issei = || {
        let mut c = assert_cmd::Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .args(["onboard"])
        .arg(&repo)
        .args(["--gitops"])
        .arg(fixture("gitops/widget-api"))
        .args(["--no-github"])
        .write_stdin("")
        .assert()
        .success();
    let show = |env: &str| -> Vec<serde_json::Value> {
        let out = issei()
            .args(["env", "show", "widget-api", "--env", env, "--json"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    };
    let port = |rows: &[serde_json::Value]| {
        rows.iter()
            .find(|r| r["key"] == "PORT")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    assert_eq!(port(&show("dit"))["value"], "3999");
    assert_eq!(
        port(&show("xq1")),
        serde_json::Value::Null,
        "no row: nothing missing"
    );
    let clean = |out: &assert_cmd::assert::Assert| {
        let o = out.get_output();
        let s = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(
            !s.contains("3999") && !s.contains("fake-"),
            "a value was printed: {s}"
        );
        assert!(!String::from_utf8_lossy(&o.stderr).contains("3999"));
        s
    };
    let out = issei()
        .args(["env", "mark", "widget-api", "PORT", "--secret", "--json"])
        .assert()
        .success();
    let j: serde_json::Value = serde_json::from_str(&clean(&out)).unwrap();
    assert_eq!(
        j,
        serde_json::json!({"project": "widget-api", "key": "PORT", "secret": true, "values": 2})
    );
    let dit = port(&show("dit"));
    assert_eq!(dit["masked"], true);
    assert_eq!(dit["value"], "********");
    assert_eq!(port(&show("xq1"))["needs_value"], true);
    let out = issei()
        .args(["env", "mark", "widget-api", "PORT", "--plain"])
        .assert()
        .success();
    assert_eq!(
        clean(&out).trim(),
        "widget-api PORT: plain in every env (shown; never a missing secret)"
    );
    assert_eq!(port(&show("dit"))["value"], "3999");
    assert_eq!(port(&show("xq1")), serde_json::Value::Null);
    // Neither flag: a usage error; a key the project does not have: 1.
    let out = issei()
        .args(["env", "mark", "widget-api", "PORT"])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    let out = issei()
        .args(["env", "mark", "widget-api", "NOPE_KEY", "--secret"])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr).contains("has no key `NOPE_KEY`"),
        "{:?}",
        out.get_output()
    );
    assert_eq!(snapshot(&repo), before, "the project folder is untouched");
}

// ---- the store view's two panes end on one row (5.0.0) ----

/// The row of the lowest `└` in column `x` of `view` drawn at `w`×`h`
/// (a pane's bottom-left corner).
fn bottom_at(view: &mut dyn View<Msg>, x: u16, w: u16, h: u16) -> Option<u16> {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    (0..h).rev().find(|&y| buf[(x, y)].symbol() == "└")
}

/// Both panes' bottom borders, the list's (column 0) and the store
/// view's (column `right`), on the same row; that row.
fn same_bottoms(view: &mut dyn View<Msg>, right: u16, what: &str) -> u16 {
    let (w, h) = (150, 34);
    let left = bottom_at(view, 0, w, h);
    let r = bottom_at(view, right, w, h);
    assert!(left.is_some(), "{what}: no left pane border");
    assert_eq!(left, r, "{what}: the panes' bottom borders differ");
    left.unwrap()
}

/// `E` through `view`, its suspend job run as the shell runs it.
fn mass_edit_through(view: &mut dyn View<Msg>) {
    let KeyOutcome::Suspend(job) = view.on_key(key('E')) else {
        panic!("E: expected a suspend job");
    };
    let msg = job();
    view.on_msg(&msg);
}

/// After `E` returned to the store view the right pane's border was one
/// row above the left's: the view draws the summary in its own bottom
/// row, and the pane beside it did not leave that row (the project-first
/// page also took a second row for it). Both layouts, before an edit,
/// with the summary line after it, and without it once it is gone.
#[test]
fn the_store_view_s_panes_end_on_one_row_before_and_after_a_mass_edit() {
    use issei::tui::views::{projects::ProjectsView, sidebar::ProjectTab};
    let w = world();
    set_editor(&w, sed("-e 's/^\\(WIDGET_LOG_LEVEL=\\).*/\\1warn/'"), &[]);
    let notice = |w: &World| w.ws.borrow().notice.clone();

    // Classic: the projects sidebar (26 wide) beside the Env tab.
    let bus: EventBus<Msg> = EventBus::new();
    let inner = Box::new(EnvGridView::new(w.ws.clone(), bus.sender()));
    let mut tab = ProjectTab::new(w.ws.clone(), bus.sender(), inner, true);
    w.ws.borrow_mut().side.focus = false;
    w.ws.borrow_mut().notice = None;
    let before = same_bottoms(&mut tab, 26, "classic, before E");
    // dit: the grid's second env column.
    tab.on_key(key('g'));
    tab.on_key(key('l'));
    tab.on_key(key('l'));
    mass_edit_through(&mut tab);
    assert!(notice(&w).is_some_and(|n| !n.is_empty()), "E said nothing");
    let with = same_bottoms(&mut tab, 26, "classic, after E with its summary");
    assert_eq!(with, before - 1, "the summary takes the bottom row");
    w.ws.borrow_mut().notice = None;
    assert_eq!(
        same_bottoms(&mut tab, 26, "classic, after E, no summary"),
        before
    );

    // Project-first: the projects list (30 wide) beside the page's env.
    let mut page = ProjectsView::new(w.ws.clone(), bus.sender());
    page.on_key(code(KeyCode::Enter)); // into the page
    page.on_key(key('j')); // the app row
    page.on_key(key('e')); // its env, on the page
    let before = same_bottoms(&mut page, 30, "projects, before E");
    page.on_key(key('g'));
    page.on_key(key('l'));
    page.on_key(key('l'));
    mass_edit_through(&mut page);
    assert!(notice(&w).is_some_and(|n| !n.is_empty()), "E said nothing");
    let with = same_bottoms(&mut page, 30, "projects, after E with its summary");
    assert_eq!(with, before - 1);
    w.ws.borrow_mut().notice = None;
    assert_eq!(
        same_bottoms(&mut page, 30, "projects, after E, no summary"),
        before
    );
    w.untouched();
}

// ---- keys secret only by the pre-5.0 rule (5.0.0) ----
//
// A store made before 5.0.0 flagged every `.env` key gitops lacks a
// secret, and 5.0.0 keeps stored flags. Such a key (flagged, no owner's
// mark, in no gitops env, name and every value plain by the rule) is
// named where the owner looks (a refused launch, the Env tab, a refresh)
// and made plain only when the owner asks: `issei env relax`, or `R` and
// a yes. Never a value in any of it.

/// PORT, FEATURE_X, CACHE_URL: plain by name and value (the candidates).
/// API_TOKEN: a secret by name. QUEUE_URL: a URL with a password.
/// OWNER_FLAG: marked secret by the owner. DB_HOST (below): gitops's.
const OLD_DOTENV: &str = "PORT=3999\nFEATURE_X=on\nCACHE_URL=redis://cache.example.test:6379\nAPI_TOKEN=fake-api-token\nQUEUE_URL=amqp://mq:fake-queue-pw@mq.example.test/\nOWNER_FLAG=fake-owner\n";
const OLD_KEYS: [&str; 6] = [
    "PORT",
    "FEATURE_X",
    "CACHE_URL",
    "API_TOKEN",
    "QUEUE_URL",
    "OWNER_FLAG",
];
const CANDIDATES: [&str; 3] = ["PORT", "FEATURE_X", "CACHE_URL"];

/// What a store made before 5.0.0 holds: every `.env` key gitops lacks
/// flagged secret (as 4.0.0 stored them), the owner's secret mark on
/// OWNER_FLAG, and a gitops key (DB_HOST) flagged secret too.
fn mark_the_old_way(db: &Db, pid: i64) {
    for k in OLD_KEYS {
        assert!(db.set_project_secret(pid, k, true).unwrap() > 0, "{k}");
    }
    db.mark_project_key(pid, "OWNER_FLAG", true).unwrap();
    assert!(db.set_project_secret(pid, "DB_HOST", true).unwrap() > 0);
}

fn old_world() -> World {
    let w = world_with(OLD_DOTENV);
    mark_the_old_way(&w.ws.borrow().db, w.pid());
    w
}

fn names(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|k| k.to_string()).collect()
}

impl World {
    fn candidates(&self) -> Vec<String> {
        projenv::old_rule_secrets(&self.ws.borrow().db, self.pid()).unwrap()
    }

    /// The pre-flight of a launch in store env `env`: (level, text).
    fn preflight(&self, env: &str) -> Vec<(String, String)> {
        let plan = launch_env(self, EnvName::Local, Some(env));
        issei::launch::preflight::check(&plan, &|_| true)
            .into_iter()
            .map(|f| (f.level.as_str().to_string(), f.text))
            .collect()
    }
}

/// No value of [`OLD_DOTENV`] in `text`.
fn no_old_value(text: &str) {
    for v in [
        "3999",
        "fake-",
        "cache.example.test",
        "mq.example.test",
        "FEATURE_X=on",
    ] {
        assert!(!text.contains(v), "a value ({v}) is shown:\n{text}");
    }
}

#[test]
fn the_old_rule_s_secrets_are_exactly_the_flagged_plain_keys_gitops_lacks() {
    let w = old_world();
    assert_eq!(w.candidates(), names(&CANDIDATES));
    // Everything else stays as it was: secret.
    let g = w.grid();
    for k in OLD_KEYS.iter().chain(["DB_HOST"].iter()) {
        assert!(cell(&g, k, "dit").secret, "{k}");
    }
    assert_eq!(g.old_rule, names(&CANDIDATES));
    // A store 5.0.0 made has none.
    let fresh = world_with(OLD_DOTENV);
    assert!(fresh.candidates().is_empty());
    // Nothing is relaxed by reading: a refresh and onboarding again keep
    // the flags (and the candidates).
    w.refresh();
    w.onboard_again();
    assert_eq!(w.candidates(), names(&CANDIDATES));
    assert!(cell(&w.grid(), "PORT", "dit").secret);
}

#[test]
fn a_refused_launch_names_the_old_rule_s_keys_after_the_missing_line() {
    let w = old_world();
    let lines = w.preflight("prod");
    let at = lines
        .iter()
        .position(|(l, t)| l == "warn" && t.starts_with("secrets missing for prod: "))
        .unwrap_or_else(|| panic!("{lines:?}"));
    for k in CANDIDATES
        .iter()
        .chain(["API_TOKEN", "QUEUE_URL", "OWNER_FLAG"].iter())
    {
        assert!(lines[at].1.contains(k), "{k}: {}", lines[at].1);
    }
    assert_eq!(
        lines[at + 1],
        (
            "info".to_string(),
            "3 of these are secret only by the pre-5.0 rule (PORT, FEATURE_X, CACHE_URL): issei env relax widget-api makes them plain".to_string()
        ),
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|(_, t)| t.contains("pre-5.0")).count(),
        1,
        "one line: {lines:?}"
    );
    // The `fail` reason is the missing line alone, as before.
    let warnings = w.warnings("prod");
    assert!(
        !warnings.iter().any(|t| t.contains("pre-5.0")),
        "{warnings:?}"
    );
    no_old_value(&format!("{lines:?}"));
    // An env where nothing the old rule made is missing: no such line.
    let dit = w.preflight("dit");
    assert!(!dit.iter().any(|(_, t)| t.contains("pre-5.0")), "{dit:?}");
}

#[test]
fn a_refresh_counts_by_the_stored_flags_and_names_the_old_rule_s_keys() {
    let w = old_world();
    let refresh = |w: &World| {
        let ws = w.ws.borrow();
        projenv::refresh(
            &ws.db,
            &ws.cfg,
            &w.project(),
            &issei::gitops::remote::GhCli { bin: None },
        )
        .unwrap()
    };
    let report = refresh(&w);
    let text = report.lines().join("\n");
    // Six keys not in gitops, every one of them secret in the store.
    assert!(
        text.contains("6 key(s) not in gitops (6 secret, 0 plain)"),
        "{text}"
    );
    assert!(
        text.contains("\n  3 keys are secret only by the pre-5.0 rule (PORT, FEATURE_X, CACHE_URL): issei env relax widget-api makes them plain"),
        "{text}"
    );
    assert_eq!(report.old_rule, names(&CANDIDATES));
    no_old_value(&text);
    // Relaxed: the count follows the store, and no such line.
    storeenv::relax(&w.ws.borrow().db, &w.project(), None).unwrap();
    let text = refresh(&w).lines().join("\n");
    assert!(
        text.contains("6 key(s) not in gitops (3 secret, 3 plain)"),
        "{text}"
    );
    assert!(!text.contains("pre-5.0"), "{text}");
}

#[test]
fn relaxing_makes_them_plain_for_good_and_a_secret_mark_puts_one_back() {
    let w = old_world();
    let done = storeenv::relax(&w.ws.borrow().db, &w.project(), None).unwrap();
    assert_eq!(done, names(&CANDIDATES));
    assert!(w.candidates().is_empty());
    let check = |w: &World| {
        let g = w.grid();
        for k in CANDIDATES {
            for env in g.envs.clone() {
                let c = cell(&g, k, &env);
                assert!(!c.secret && !c.needs_value, "{k} {env}: {c:?}");
            }
        }
        for k in ["API_TOKEN", "QUEUE_URL", "OWNER_FLAG"] {
            assert!(cell(&g, k, "prod").needs_value, "{k}");
        }
        // The higher-env launch is refused for the real secrets only.
        let warn = w.warnings("prod").join("\n");
        assert!(warn.contains("secrets missing for prod: "), "{warn}");
        for k in CANDIDATES {
            assert!(!warn.contains(k), "{k}: {warn}");
        }
        for k in ["API_TOKEN", "QUEUE_URL", "OWNER_FLAG"] {
            assert!(warn.contains(k), "{k}: {warn}");
        }
        assert!(
            !w.preflight("prod")
                .iter()
                .any(|(_, t)| t.contains("pre-5.0"))
        );
    };
    check(&w);
    // The owner's choice: a refresh and onboarding again keep it.
    w.refresh();
    check(&w);
    w.onboard_again();
    check(&w);
    // `issei env mark … --secret` puts one back, and it is the owner's
    // secret now, not a candidate.
    storeenv::mark(&w.ws.borrow().db, &w.project(), "PORT", true).unwrap();
    assert!(w.warnings("prod").join("\n").contains("PORT"));
    assert!(w.candidates().is_empty());
    w.untouched();
}

#[test]
fn the_env_tab_names_the_old_rule_s_keys_and_r_relaxes_them_after_a_yes() {
    let w = old_world();
    let (mut v, bus) = env_grid(&w);
    let notice = "3 keys are secret only by the pre-5.0 rule (PORT, FEATURE_X, CACHE_URL): R makes them plain";
    let text = masked_frame(&mut v, 200, 30);
    assert!(text.contains(notice), "{text}");
    no_old_value(&text);
    let hints: Vec<&str> = v.hints().iter().map(|(k, _)| *k).collect();
    assert!(hints.contains(&"R"), "{hints:?}");
    // R asks, naming the keys; n changes nothing.
    let ask = |v: &mut EnvGridView| -> Box<dyn View<Msg>> {
        match v.on_key(key('R')) {
            KeyOutcome::Overlay(o) => o,
            _ => panic!("R: expected a confirm"),
        }
    };
    let answer = |v: &mut EnvGridView, o: &mut Box<dyn View<Msg>>, c: char| {
        o.on_key(key(c));
        while let Some(ev) = bus.try_recv() {
            if let issei::tui::UiEvent::App(m) = ev {
                v.on_msg(&m);
            }
        }
    };
    let mut o = ask(&mut v);
    let dialog = frame(&mut *o, 160, 30);
    for k in CANDIDATES {
        assert!(dialog.contains(k), "{k}:\n{dialog}");
    }
    no_old_value(&dialog);
    answer(&mut v, &mut o, 'n');
    assert_eq!(w.candidates(), names(&CANDIDATES));
    assert!(cell(&w.grid(), "PORT", "dit").secret);
    assert!(masked_frame(&mut v, 200, 30).contains(notice));
    // y: plain, said, and the notice gone.
    let mut o = ask(&mut v);
    answer(&mut v, &mut o, 'y');
    assert!(w.candidates().is_empty());
    assert_eq!(
        w.ws.borrow().notice.clone().unwrap_or_default(),
        "plain now in every env: PORT, FEATURE_X, CACHE_URL (# makes one a secret again)"
    );
    let text = frame(&mut v, 200, 30);
    assert!(!text.contains("pre-5.0"), "{text}");
    assert!(text.contains("3999"), "PORT is shown now:\n{text}");
    // Nothing left: R says so and asks nothing.
    assert!(matches!(v.on_key(key('R')), KeyOutcome::Consumed));
    w.untouched();
    // The project-first layout's page hosts the same view.
    let w = old_world();
    let mut page = issei::tui::views::projects::ProjectsView::new(w.ws.clone(), bus.sender());
    page.on_key(code(KeyCode::Enter));
    page.on_key(key('j'));
    page.on_key(key('e'));
    let text = masked_frame(&mut page, 220, 34);
    assert!(text.contains(notice), "{text}");
    assert!(matches!(page.on_key(key('R')), KeyOutcome::Overlay(_)));
    w.untouched();
}

/// `issei env relax` on a store made the old way, by the real binary.
#[test]
fn issei_env_relax_lists_applies_and_never_prints_a_value() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let repo = tmp.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(repo.join(".env"), OLD_DOTENV).unwrap();
    let before = snapshot(&repo);
    let issei = || {
        let mut c = assert_cmd::Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    let clean = |out: &assert_cmd::assert::Assert| {
        let o = out.get_output();
        let s = String::from_utf8_lossy(&o.stdout).to_string();
        no_old_value(&s);
        no_old_value(&String::from_utf8_lossy(&o.stderr));
        s
    };
    issei()
        .args(["onboard"])
        .arg(&repo)
        .args(["--gitops"])
        .arg(fixture("gitops/widget-api"))
        .args(["--no-github"])
        .write_stdin("")
        .assert()
        .success();
    let pid_in = |db: &Db| db.get_project("widget-api").unwrap().unwrap().id.unwrap();
    {
        let db = Db::open(home.path()).unwrap();
        mark_the_old_way(&db, pid_in(&db));
    }
    let candidates = || {
        let db = Db::open(home.path()).unwrap();
        projenv::old_rule_secrets(&db, pid_in(&db)).unwrap()
    };
    // --dry-run: listed, nothing changed.
    let out = issei()
        .args(["env", "relax", "widget-api", "--dry-run"])
        .assert()
        .success();
    assert_eq!(
        clean(&out).trim(),
        "widget-api: 3 keys are secret only by the old rule: PORT, FEATURE_X, CACHE_URL (issei env relax widget-api makes them plain)"
    );
    let out = issei()
        .args(["env", "relax", "--all", "--dry-run", "--json"])
        .assert()
        .success();
    let j: serde_json::Value = serde_json::from_str(&clean(&out)).unwrap();
    assert_eq!(
        j,
        serde_json::json!([{"project": "widget-api",
            "keys": ["PORT", "FEATURE_X", "CACHE_URL"], "applied": false}])
    );
    assert_eq!(candidates(), names(&CANDIDATES));
    // A launch in prod is refused; the line after the missing one names
    // the old rule's keys and the command; the `fail` event's reason is
    // the missing line, as before.
    let out = issei()
        .args(["launch", "widget-api", "--db-env", "prod"])
        .write_stdin("")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    let text = clean(&out);
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("secrets missing for prod: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(lines[at].starts_with("warn"), "{text}");
    assert!(lines[at + 1].starts_with("info"), "{text}");
    assert!(
        lines[at + 1].ends_with("3 of these are secret only by the pre-5.0 rule (PORT, FEATURE_X, CACHE_URL): issei env relax widget-api makes them plain"),
        "{text}"
    );
    let out = issei()
        .args(["launch", "widget-api", "--db-env", "prod", "--json"])
        .write_stdin("")
        .assert()
        .failure();
    let events: Vec<serde_json::Value> = clean(&out)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let reason = |e: &serde_json::Value| e["reason"].as_str().unwrap_or_default().to_string();
    let fail = events
        .iter()
        .find(|e| e["type"] == "fail" && reason(e).starts_with("secrets missing for prod: "))
        .unwrap_or_else(|| panic!("{events:?}"));
    assert!(
        reason(fail).ends_with("--force starts without them)"),
        "{fail}"
    );
    assert!(
        events
            .iter()
            .all(|e| e["type"] != "fail" || !reason(e).contains("pre-5.0")),
        "no fail for the info line: {events:?}"
    );
    // Applied: the owner's marks.
    let out = issei()
        .args(["env", "relax", "widget-api"])
        .assert()
        .success();
    assert_eq!(
        clean(&out).trim(),
        "widget-api: 3 keys were secret only by the old rule and are plain now: PORT, FEATURE_X, CACHE_URL (issei env mark widget-api KEY --secret puts one back)"
    );
    assert!(candidates().is_empty());
    let out = issei()
        .args(["env", "relax", "widget-api", "--json"])
        .assert()
        .success();
    let j: serde_json::Value = serde_json::from_str(&clean(&out)).unwrap();
    assert_eq!(
        j,
        serde_json::json!([{"project": "widget-api", "keys": [], "applied": false}])
    );
    let out = issei().args(["env", "relax", "--all"]).assert().success();
    assert_eq!(clean(&out).trim(), "widget-api: nothing to relax");
    // The launch now misses the real secrets only.
    let out = issei()
        .args(["launch", "widget-api", "--db-env", "prod"])
        .write_stdin("")
        .assert()
        .failure();
    let text = clean(&out);
    let missing = text
        .lines()
        .find(|l| l.contains("secrets missing for prod: "))
        .unwrap_or_else(|| panic!("{text}"));
    for k in CANDIDATES {
        assert!(!missing.contains(k), "{k}: {missing}");
    }
    assert!(!text.contains("pre-5.0"), "{text}");
    // A refresh keeps them plain; a secret mark puts one back for good.
    let out = issei().args(["refresh", "widget-api"]).assert().success();
    assert!(!clean(&out).contains("pre-5.0"));
    assert!(candidates().is_empty());
    issei()
        .args(["env", "mark", "widget-api", "PORT", "--secret"])
        .assert()
        .success();
    let out = issei()
        .args(["env", "relax", "widget-api", "--dry-run"])
        .assert()
        .success();
    assert_eq!(clean(&out).trim(), "widget-api: nothing to relax");
    // An unknown project: exit 1; none named: a usage error.
    let out = issei().args(["env", "relax", "nope"]).assert().failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    let out = issei().args(["env", "relax"]).assert().failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    assert_eq!(snapshot(&repo), before, "the project folder is untouched");
}

/// The classic run tab (3) cycles a gitops project's real envs, says
/// them, launches with the one shown, and a profile keeps it by name.
#[test]
fn the_classic_picker_cycles_the_real_envs_and_launches_with_the_one_shown() {
    use issei::tui::views::launch::LaunchView;
    let w = world();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = LaunchView::new(w.ws.clone(), bus.sender());
    let text = masked_frame(&mut v, 160, 24);
    assert!(
        text.contains("env   local   Space cycles local → dit → xq1 → pac → prod"),
        "{text}"
    );
    // g: the env row; Space twice: xq1.
    v.on_key(key('g'));
    v.on_key(key(' '));
    v.on_key(key(' '));
    let text = masked_frame(&mut v, 160, 24);
    assert!(text.contains("env   xq1 "), "{text}");
    // Enter on the app (on the env row it is the next env).
    v.on_key(key('G'));
    v.on_key(code(KeyCode::Enter));
    let plan = v
        .checked_plan()
        .unwrap_or_else(|| panic!("{:?}", w.ws.borrow().notice));
    let a = &plan.apps[0];
    assert!(
        a.env_text.contains("WIDGET_HOST=widget.xq1.example.test\n"),
        "xq1's values, not dev's"
    );
    assert!(a.env_source.as_deref().unwrap_or_default().contains("xq1"));
    // p saves the set with the env by its name; loading it brings it back.
    assert!(matches!(v.on_key(key('p')), KeyOutcome::Overlay(_)));
    v.on_msg(&Msg::Prompt(PromptId::ProfileName, Some("on-xq1".into())));
    let p = w.ws.borrow().db.get_profile("on-xq1").unwrap().unwrap();
    assert_eq!(p.env_name(), "xq1");
    let text = masked_frame(&mut v, 160, 24);
    assert!(text.contains("on-xq1"), "{text}");
    assert!(text.contains("xq1    run    1 app(s)"), "{text}");
    // Back to local by hand (xq1 → pac → prod → local), then the
    // profile's row: xq1 again.
    v.on_key(key('g'));
    v.on_key(key(' '));
    v.on_key(key(' '));
    v.on_key(key(' '));
    let text = masked_frame(&mut v, 160, 24);
    assert!(text.contains("env   local "), "{text}");
    v.on_key(key('j'));
    v.on_key(key('j'));
    v.on_key(key(' '));
    let text = masked_frame(&mut v, 160, 24);
    assert!(text.contains("env   xq1 "), "{text}");
    w.untouched();
}

/// `list --json` gives each project its `envs`; `launch --env` takes a
/// real name and refuses one the project does not have; `profile save
/// --env xq1` stores it by name.
#[test]
fn the_cli_takes_and_lists_the_real_env_names() {
    let w = world();
    // The app runs a program that is not there: pre-flight stops before
    // anything starts, after saying which env each app gets.
    {
        let ws = w.ws.borrow();
        let mut app = w.project().apps[0].clone();
        app.run = vec!["definitely-not-a-program-xyz".into()];
        ws.db.update_app(&app).unwrap();
    }
    let home = w.ws.borrow().db.root().to_path_buf();
    let issei = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
            .args(args)
            .env("ISSEI_HOME", &home)
            .output()
            .unwrap()
    };
    let out = issei(&["list", "--json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let p = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["slug"] == "widget-api")
        .unwrap();
    assert_eq!(
        p["envs"],
        serde_json::json!(["local", "dit", "xq1", "pac", "prod"])
    );
    assert!(p["apps"][0].get("debug_from").is_some(), "{p}");

    let out = issei(&["launch", "widget-api", "--env", "xq1", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let events: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "preflight" && e["text"].as_str().unwrap_or("").contains("xq1")),
        "{events:?}"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.trim_end()
            .lines()
            .last()
            .unwrap()
            .contains("pre-flight failed: web: `definitely-not-a-program-xyz` not found"),
        "the last line is why: {err}"
    );

    let out = issei(&["launch", "widget-api", "--env", "nope"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--env: no env `nope` for widget-api (its envs: local, dit, xq1, pac, prod)"),
        "{err}"
    );

    let out = issei(&["profile", "save", "x", "widget-api", "--env", "xq1"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = issei(&["profile", "list", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let x = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "x")
        .unwrap();
    assert_eq!(x["env"], "xq1");
    w.untouched();
}
