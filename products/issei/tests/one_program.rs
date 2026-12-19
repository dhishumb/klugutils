//! One program is one app (6.0.0). A store from before 6.0.0 may hold
//! an app made from a VS Code launch config that runs the same program
//! as an app found in the project's folder (the work layout: the app in
//! its own folder, a root launch.json running `-m debugpy` itself). Its
//! first open folds that twin into the folder app, keeping a copy of
//! the store first; `issei app fold` lists (`--dry-run`) and does the
//! same any time. A debug launch of a Python app whose venv has no
//! debugpy, and that cannot fetch it, is refused before anything starts.

use std::path::{Path, PathBuf};

use issei::{
    db::Db,
    detect::vscode,
    model::{App, AppKind, AppRole, EnvName, EnvVar, Mode, Profile, Project},
};
use serde_json::Value;

const ISSEI: &str = env!("CARGO_BIN_EXE_issei");

/// A root launch.json debugging `adaptcli/server.py` through its own
/// debugpy (the shape seen at work).
const LAUNCH_JSON: &str = r#"{
  "version": "0.2.0",
  "configurations": [
    {
      "name": "debug-server-py",
      "type": "debugpy",
      "request": "launch",
      "module": "debugpy",
      "args": ["--listen", "5678", "--wait-for-client", "adaptcli/server.py", "--port", "8500"],
      "env": {"FROM_CONFIG": "1"}
    }
  ]
}
"#;

struct World {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

/// The project `work`: the folder app `adaptcli` and, as issei 5.0
/// stored it, the launch config's own app `debug-server-py` (its
/// doubled debugpy included), a profile of the user's naming the twin,
/// and env values on both.
fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let root = path.join("work");
    std::fs::create_dir_all(root.join("adaptcli")).unwrap();
    std::fs::create_dir_all(root.join(".vscode")).unwrap();
    std::fs::write(root.join("adaptcli/server.py"), "print('hi')\n").unwrap();
    std::fs::write(root.join(".vscode/launch.json"), LAUNCH_JSON).unwrap();
    let home = path.join("store");

    let mut web = App::new("adaptcli", "adaptcli", AppKind::Python);
    web.role = AppRole::Task;
    web.run = s(&["uv", "run", "python", "server.py"]);
    web.port_key = Some("PORT".into());
    let (cands, notes) = vscode::read(&root, &[]);
    assert!(notes.is_empty(), "{notes:?}");
    let c = cands.iter().find(|c| c.name == "debug-server-py").unwrap();
    let mut twin = c.to_app();
    // What 5.0 stored: `python -m debugpy --listen … adaptcli/server.py`
    // as run, debugpy again around it as debug.
    let (run, debug) = c.legacy.clone().expect("a debugpy wrapper");
    twin.run = run;
    twin.debug = debug;
    twin.role = AppRole::Service;
    twin.default_port = Some(8500);
    let mut p = Project {
        id: None,
        slug: "work".into(),
        name: "work".into(),
        root: root.clone(),
        apps: vec![web, twin],
        added_at: String::new(),
    };
    let db = Db::open(&home).unwrap();
    db.insert_project(&mut p).unwrap();
    let p = db.get_project("work").unwrap().unwrap();
    let id = |app: &str| p.apps.iter().find(|a| a.app_id == app).unwrap().id.unwrap();
    db.env_upsert(id("adaptcli"), EnvName::Local, &EnvVar::new("PORT", ""))
        .unwrap();
    db.env_upsert(id("adaptcli"), EnvName::Local, &EnvVar::new("OWN", "kept"))
        .unwrap();
    db.env_upsert(
        id("debug-server-py"),
        EnvName::Local,
        &EnvVar::new("PORT", "8500"),
    )
    .unwrap();
    db.env_upsert(
        id("debug-server-py"),
        EnvName::Local,
        &EnvVar::new("OWN", "theirs"),
    )
    .unwrap();
    db.env_upsert(
        id("debug-server-py"),
        EnvName::Local,
        &EnvVar::new("FROM_CONFIG", "1"),
    )
    .unwrap();
    let mut mine = Profile {
        id: None,
        name: "mine".into(),
        env: EnvName::Local,
        db_env: None,
        mode: Mode::Debug,
        apps: vec![("work".into(), "debug-server-py".into())],
        created_at: String::new(),
        default: false,
    };
    db.save_profile(&mut mine).unwrap();
    World {
        _tmp: tmp,
        home,
        root,
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn issei(home: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(ISSEI)
        .args(args)
        .env("ISSEI_HOME", home)
        .output()
        .unwrap()
}

/// What a fold must leave: one app, the user's settings kept, the twin's
/// debug setup taken (one debugpy), profiles naming the app.
fn folded(db: &Db) {
    let p = db.get_project("work").unwrap().unwrap();
    let ids: Vec<&str> = p.apps.iter().map(|a| a.app_id.as_str()).collect();
    assert_eq!(ids, ["adaptcli"], "one program, one app");
    let a = &p.apps[0];
    assert_eq!(a.debug_from.as_deref(), Some("debug-server-py"));
    assert_eq!(
        a.run,
        s(&["uv", "run", "python", "server.py"]),
        "its own run"
    );
    assert_eq!(
        a.debug.iter().filter(|t| *t == "debugpy").count(),
        1,
        "debugpy once: {:?}",
        a.debug
    );
    assert!(
        a.debug.iter().any(|t| t == "server.py")
            && !a.debug.iter().any(|t| t == "adaptcli/server.py"),
        "re-rooted to the app's folder: {:?}",
        a.debug
    );
    assert_eq!(
        a.debug,
        s(&[
            "python",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:{debug_port}",
            "server.py",
            "--port",
            "8500"
        ]),
        "issei's own port; waiting is --debug-wait's"
    );
    assert_eq!(a.role, AppRole::Service, "a service wins");
    assert_eq!(a.default_port, Some(8500), "the twin's port fills a gap");
    let id = a.id.unwrap();
    let get = |k: &str| db.env_get(id, EnvName::Local, k).unwrap().map(|v| v.value);
    assert_eq!(get("PORT").as_deref(), Some("8500"), "a blank filled");
    assert_eq!(
        get("OWN").as_deref(),
        Some("kept"),
        "the app's own value wins"
    );
    assert_eq!(
        get("FROM_CONFIG").as_deref(),
        Some("1"),
        "the twin's own key comes along"
    );
    let mine = db.get_profile("mine").unwrap().unwrap();
    assert_eq!(mine.apps, [("work".to_string(), "adaptcli".to_string())]);
    assert!(
        db.get_profile("debug-server-py").unwrap().is_none(),
        "the twin's one-app profile goes"
    );
    assert!(db.get_profile("adaptcli").unwrap().is_some());
}

#[test]
fn app_fold_lists_on_a_dry_run_then_folds_keeping_a_copy() {
    let w = world();
    let launch_json = std::fs::read(w.root.join(".vscode/launch.json")).unwrap();

    let out = issei(&w.home, &["app", "fold", "--all", "--dry-run", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["applied"], false);
    assert_eq!(v["backup"], Value::Null);
    assert_eq!(
        v["folds"],
        serde_json::json!([{
            "project": "work", "from": "debug-server-py", "into": "adaptcli",
            "config": "debug-server-py", "takes_debug": true
        }])
    );
    let text = issei(&w.home, &["app", "fold", "work", "--dry-run"]);
    let text = String::from_utf8_lossy(&text.stdout).to_string();
    assert!(
        text.contains("debug-server-py") && text.contains("adaptcli"),
        "{text}"
    );
    // Nothing changed.
    let apps = Db::open(&w.home)
        .unwrap()
        .get_project("work")
        .unwrap()
        .unwrap()
        .apps
        .len();
    assert_eq!(apps, 2);

    let out = issei(&w.home, &["app", "fold", "work", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["applied"], true);
    let backup = PathBuf::from(v["backup"].as_str().expect("a copy kept"));
    assert!(backup.is_file(), "{}", backup.display());
    folded(&Db::open(&w.home).unwrap());

    // Again: nothing left to fold.
    let out = issei(&w.home, &["app", "fold", "--all"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("nothing to fold"));
    // The project folder is read only.
    assert_eq!(
        std::fs::read(w.root.join(".vscode/launch.json")).unwrap(),
        launch_json
    );
    assert!(!w.root.join("adaptcli/.env").exists() && !w.root.join(".env").exists());
}

#[test]
fn a_v15_store_folds_its_twins_once_on_its_first_open() {
    let w = world();
    {
        let db = Db::open(&w.home).unwrap();
        db.conn()
            .execute_batch("ALTER TABLE apps DROP COLUMN native_debug; ALTER TABLE apps DROP COLUMN debug_from; PRAGMA user_version = 15;")
            .unwrap();
    }
    let db = Db::open(&w.home).unwrap();
    assert_eq!(db.schema_version().unwrap(), issei::db::SCHEMA_VERSION);
    folded(&db);
    let copy = w
        .home
        .join(format!("issei.db.pre-{}", env!("CARGO_PKG_VERSION")));
    assert!(copy.is_file(), "the v15 store is kept: {}", copy.display());
    drop(db);
    // Once: a second open changes nothing, and the CLI sees one app.
    let out = issei(&w.home, &["list", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let apps = v[0]["apps"].as_array().unwrap();
    assert_eq!(apps.len(), 1, "{v}");
    assert_eq!(apps[0]["debug_from"], "debug-server-py");
    assert_eq!(
        v[0]["envs"],
        serde_json::json!(["local", "dev", "qa", "prod"])
    );
}

#[test]
fn a_fold_by_hand_names_both_apps() {
    let w = world();
    let out = issei(
        &w.home,
        &[
            "app", "fold", "work", "--from", "nope", "--into", "adaptcli",
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("nope"));
    let out = issei(
        &w.home,
        &[
            "app",
            "fold",
            "work",
            "--from",
            "debug-server-py",
            "--into",
            "adaptcli",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    folded(&Db::open(&w.home).unwrap());
    // --from without a project: a usage error.
    let out = issei(&w.home, &["app", "fold", "--from", "a", "--into", "b"]);
    assert_eq!(out.status.code(), Some(2));
}

/// A venv without debugpy, a command that cannot fetch it: refused
/// before anything starts, with the fix; the last line says why.
#[test]
fn a_debug_launch_without_debugpy_is_refused_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let root = path.join("svc");
    std::fs::create_dir_all(root.join(".venv/bin")).unwrap();
    std::fs::write(root.join(".venv/bin/python"), "").unwrap();
    std::fs::write(root.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    std::fs::write(root.join("server.py"), "").unwrap();
    let home = path.join("store");
    let mut a = App::new("svc", ".", AppKind::Python);
    a.run = s(&["python", "server.py"]);
    a.default_port = Some(8599);
    a.port_key = Some("PORT".into());
    let mut p = Project {
        id: None,
        slug: "svc".into(),
        name: "svc".into(),
        root: root.clone(),
        apps: vec![a],
        added_at: String::new(),
    };
    Db::open(&home).unwrap().insert_project(&mut p).unwrap();
    let events = path.join("events.jsonl");
    let out = std::process::Command::new(ISSEI)
        .args(["launch", "svc", "--mode", "debug", "--force", "--events"])
        .arg(&events)
        .env("ISSEI_HOME", &home)
        .env("HOME", &path)
        .env_remove("UV_PROJECT_ENVIRONMENT")
        .env_remove("VIRTUAL_ENV")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err.trim_end().lines().last().unwrap_or_default();
    assert!(
        last.starts_with("issei: pre-flight failed: svc: ")
            && last.contains("debugpy is not in the venv"),
        "{err}"
    );
    let lines: Vec<Value> = std::fs::read_to_string(&events)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert!(
        lines.iter().any(|e| e["type"] == "fail"
            && e["reason"]
                .as_str()
                .unwrap_or("")
                .contains("uv add --dev debugpy")),
        "{lines:?}"
    );
    assert_eq!(lines.last().unwrap()["type"], "down");
    assert!(
        !lines.iter().any(|e| e["type"] == "spawned"),
        "nothing started"
    );
    assert!(!root.join(".env").exists());
}
