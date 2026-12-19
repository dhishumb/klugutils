//! The binary end to end, against a temporary store.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use assert_cmd::Command;
use serde_json::json;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn import_merges_a_file_or_stdin_into_one_env() {
    let home = tempfile::tempdir().unwrap();
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    let file = home.path().join("dev.env");
    std::fs::write(&file, "API_KEY=sk-dev\nNEW=1\n").unwrap();
    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["import", "node-single", "web", "--env", "dev"])
        .arg(&file)
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("1 new key(s), 1 value(s) changed"), "{text}");
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["import", "node-single", "web", "--env", "prod", "-"])
        .write_stdin("API_KEY=sk-prod\n")
        .assert()
        .success();
    let db = issei::db::Db::open(home.path()).unwrap();
    let id = db.get_project("node-single").unwrap().unwrap().apps[0]
        .id
        .unwrap();
    let get =
        |env: issei::model::EnvName, k: &str| db.env_get(id, env, k).unwrap().map(|v| v.value);
    use issei::model::EnvName::*;
    assert_eq!(get(Dev, "API_KEY").as_deref(), Some("sk-dev"));
    assert_eq!(get(Dev, "NEW").as_deref(), Some("1"));
    assert_eq!(get(Prod, "API_KEY").as_deref(), Some("sk-prod"));
    assert_eq!(get(Prod, "NEW"), None);
    assert_eq!(get(Local, "API_KEY").as_deref(), Some(""));
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["import", "node-single", "nope", "--env", "dev"])
        .arg(&file)
        .assert()
        .failure();
}

#[test]
fn add_list_remove_round_trip() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::cargo_bin("issei").unwrap();
    cmd.env("ISSEI_HOME", home.path())
        .arg("add")
        .arg(fixture("mixed-mono"));
    let out = cmd.assert().success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("stored as `mixed-mono`"), "{text}");
    assert!(text.contains("backend"), "{text}");
    assert!(home.path().join("issei.db").exists());

    let db = issei::db::Db::open(home.path()).unwrap();
    let p = db.get_project("mixed-mono").unwrap().unwrap();
    assert_eq!(p.apps.len(), 3);
    let backend = p.apps.iter().find(|a| a.app_id == "backend").unwrap();
    let vars = db
        .env_list(backend.id.unwrap(), issei::model::EnvName::Prod)
        .unwrap();
    assert_eq!(vars.len(), 2);
    drop(db);

    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("list")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("mixed-mono"), "{text}");
    assert!(text.contains("frontend"), "{text}");

    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["remove", "mixed-mono"])
        .assert()
        .success();
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["remove", "mixed-mono"])
        .assert()
        .failure();
}

#[test]
fn alias_renames_a_project_everywhere() {
    let home = tempfile::tempdir().unwrap();
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["alias", "node-single", "Web App"])
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("node-single → web-app"), "{text}");
    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("list")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.lines().any(|l| l.starts_with("web-app")), "{text}");
    assert!(
        !text.lines().any(|l| l.starts_with("node-single")),
        "{text}"
    );
    // The old name is gone; an empty alias is refused.
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["alias", "node-single", "x"])
        .assert()
        .failure();
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["alias", "web-app", " "])
        .assert()
        .failure();
}

#[test]
fn add_dry_run_stores_nothing() {
    let home = tempfile::tempdir().unwrap();
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["add", "--dry-run"])
        .arg(fixture("node-single"))
        .assert()
        .success();
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.list_projects().unwrap().is_empty());
}

#[test]
fn version_prints() {
    Command::cargo_bin("issei")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicates::str::contains("issei "));
}

/// A copy of the node-single fixture (no git: a story needs none).
fn plain_fixture(dir: &Path) -> std::path::PathBuf {
    let repo = dir.join("payments-web");
    let src = fixture("node-single");
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let t = to.join(e.file_name());
            if e.path().is_dir() {
                copy(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), t).unwrap();
            }
        }
    }
    copy(&src, &repo);
    repo
}

#[test]
fn story_add_from_file_show_and_remove() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let repo = plain_fixture(work.path());
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei().arg("add").arg(&repo).assert().success();
    let text = work.path().join("story.txt");
    std::fs::write(
        &text,
        "# PAY-7\nAdd refunds to checkout\n\nAs a shopper I want my money back.\n",
    )
    .unwrap();
    // No Jira configured and no file: refused with the hint.
    issei()
        .args(["story", "add", "PAY-7"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("--from-file"));
    let out = issei()
        .args([
            "story",
            "add",
            "pay-7",
            "--repos",
            "payments-web",
            "--from-file",
        ])
        .arg(&text)
        .assert()
        .success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        s.contains("PAY-7: Add refunds to checkout (1 repo(s))"),
        "{s}"
    );
    issei()
        .args(["story", "add", "PAY-7", "--from-file"])
        .arg(&text)
        .assert()
        .failure();
    let out = issei().args(["story", "list"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        s.contains("PAY-7") && s.contains("new") && s.contains("payments-web"),
        "{s}"
    );

    // `story prep` is gone (issei makes no branches since 3.0).
    issei()
        .args(["story", "prep", "PAY-7"])
        .assert()
        .failure()
        .code(2);
    let out = issei().args(["story", "show", "PAY-7"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(s.contains("state: new"), "{s}");
    assert!(
        s.contains("repo: payments-web") && s.contains("(no branch)"),
        "{s}"
    );
    assert!(s.contains("As a shopper"), "{s}");
    let text2 = work.path().join("s2.txt");
    std::fs::write(&text2, "Second\n").unwrap();
    issei()
        .args([
            "story",
            "add",
            "PAY-8",
            "--repos",
            "payments-web",
            "--from-file",
        ])
        .arg(&text2)
        .assert()
        .success();
    issei()
        .args(["story", "remove", "PAY-8"])
        .assert()
        .success();
    issei()
        .args(["story", "remove", "PAY-8"])
        .assert()
        .failure();
}

#[test]
fn profiles_save_list_and_rm() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    let out = issei()
        .args([
            "profile",
            "save",
            "dev",
            "node-single",
            "--env",
            "qa",
            "--mode",
            "debug",
        ])
        .assert()
        .success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(s.contains("dev: 1 app(s), qa debug"), "{s}");
    let out = issei().args(["profile", "list"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(s.contains("dev") && s.contains("node-single/web"), "{s}");
    // An unknown app or project is refused; an unknown profile too.
    issei()
        .args(["profile", "save", "x", "node-single", "--apps", "nope"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("no app `nope`"));
    issei()
        .args(["launch", "--profile", "nope"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("no profile `nope`"));
    issei()
        .arg("launch")
        .assert()
        .failure()
        .stderr(predicates::str::contains("--profile"));
    let out = issei().args(["profile", "rm", "dev"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(s.contains("deleted dev"), "{s}");
    issei().args(["profile", "rm", "dev"]).assert().failure();
}

#[test]
fn doctor_reports_servers_acp_and_the_agent_setting() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("doctor")
        .assert()
        .success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    for want in [
        "local model servers",
        "aalpaca",
        "ollama",
        "acp command   copilot --acp",
        "kludge store",
        "work: agent   auto",
        "→ ",
    ] {
        assert!(s.contains(want), "missing {want:?} in:\n{s}");
    }
    // Without --apply nothing is written; the store exists now.
    assert!(home.path().join("issei.db").is_file());
}

fn json_of(out: &assert_cmd::assert::Assert) -> serde_json::Value {
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// 6.1.0: `list --json` gives each app's `sync` (what brings its
/// dependencies up to date, for Pluck's Sync dependencies row): `{tool,
/// argv, cwd, by}`, or null when its folder has none of the files. Issei
/// runs nothing and writes nothing.
#[test]
fn list_json_gives_each_apps_sync_command_or_null() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    for f in ["py-uv-fastapi", "node-single", "mixed-mono"] {
        issei().arg("add").arg(fixture(f)).assert().success();
    }
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let project = |slug: &str| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|p| p["slug"] == slug)
            .unwrap_or_else(|| panic!("{slug}: {v}"))
            .clone()
    };
    let app = |slug: &str, id: Option<&str>| {
        let p = project(slug);
        let apps = p["apps"].as_array().unwrap().clone();
        match id {
            Some(id) => apps.into_iter().find(|a| a["id"] == id).unwrap(),
            None => apps[0].clone(),
        }
    };
    let root = |slug: &str| project(slug)["root"].as_str().unwrap().to_string();
    let uv = &app("py-uv-fastapi", None)["sync"];
    let mut keys: Vec<&String> = uv.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["argv", "by", "cwd", "tool"], "{uv}");
    assert_eq!(
        uv,
        &serde_json::json!({"tool": "uv", "argv": ["uv", "sync"],
            "cwd": root("py-uv-fastapi"), "by": "uv.lock"})
    );
    assert_eq!(
        app("node-single", None)["sync"],
        serde_json::json!({"tool": "npm", "argv": ["npm", "install"],
            "cwd": root("node-single"), "by": "package-lock.json"})
    );
    let front = &app("mixed-mono", Some("frontend"))["sync"];
    assert_eq!(front["argv"], serde_json::json!(["npm", "install"]));
    assert_eq!(front["by"], "frontend/package.json");
    // A folder with none of the files: null, not a guess.
    assert!(app("mixed-mono", Some("locust"))["sync"].is_null(), "{v}");
}

/// 7.4.0: an app's *native debug* setting (`app set --native-debug
/// auto|on|off`, stored, a usage error for anything else) and what it
/// finds: `list --json` and `app set --json` give `native_debug` and
/// `native` (the pyo3 crate a maturin editable install in the app's
/// venv points at, or null), `app set` prints one line for it. Read
/// only: nothing is written into the project.
#[test]
fn native_debug_is_stored_and_list_json_names_the_rust_extension() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap().join("acme");
    let put = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    for app in ["api", "worker"] {
        put(
            &format!("{app}/pyproject.toml"),
            &format!(
                "[project]\nname = \"{app}\"\nversion = \"0.1.0\"\n\n[tool.issei]\nrun = [\"python\", \"serve.py\"]\n"
            ),
        );
        put(&format!("{app}/serve.py"), "print('hi')\n");
        put(&format!("{app}/.venv/pyvenv.cfg"), "home = /usr/bin\n");
        put(&format!("{app}/.venv/bin/python"), "");
        put(
            &format!("{app}/.venv/lib/python3.12/site-packages/idna-3.7.dist-info/RECORD"),
            "idna/__init__.py,,\n",
        );
    }
    // A sibling crate outside the apps' folders, installed into api's
    // venv by `maturin develop`.
    let krate = work.path().canonicalize().unwrap().join("nativedemo");
    std::fs::create_dir_all(&krate).unwrap();
    std::fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"nativedemo\"\n\n[dependencies]\npyo3 = \"0.22\"\n",
    )
    .unwrap();
    std::fs::write(
        krate.join("pyproject.toml"),
        "[build-system]\nbuild-backend = \"maturin\"\n",
    )
    .unwrap();
    let sp = "api/.venv/lib/python3.12/site-packages";
    put(
        &format!("{sp}/nativedemo-0.1.0.dist-info/direct_url.json"),
        &format!(
            "{{\"url\": \"file://{}\", \"dir_info\": {{\"editable\": true}}}}",
            krate.display()
        ),
    );
    put(
        &format!("{sp}/nativedemo-0.1.0.dist-info/RECORD"),
        "nativedemo/nativedemo.cpython-312-darwin.so,sha256=x,3\n",
    );
    put(
        &format!("{sp}/nativedemo/nativedemo.cpython-312-darwin.so"),
        "so!",
    );
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei().arg("add").arg(&root).assert().success();
    let before = std::process::Command::new("find")
        .arg(&root)
        .output()
        .unwrap()
        .stdout;
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let app = |v: &serde_json::Value, id: &str| {
        v[0]["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap_or_else(|| panic!("{id}: {v}"))
            .clone()
    };
    let module = root.join(format!("{sp}/nativedemo/nativedemo.cpython-312-darwin.so"));
    assert_eq!(app(&v, "api")["native_debug"], "auto");
    assert_eq!(
        app(&v, "api")["native"],
        json!({"crates": [krate], "modules": [module],
               "symbols": "unknown", "by": "venv"})
    );
    assert_eq!(app(&v, "worker")["native_debug"], "auto");
    assert!(app(&v, "worker")["native"].is_null(), "{v}");

    // The printed line.
    let text = |args: &[&str]| {
        String::from_utf8_lossy(&issei().args(args).assert().success().get_output().stdout)
            .to_string()
    };
    let out = text(&["app", "set", "acme", "api"]);
    assert!(
        out.lines().any(|l| l
            == format!(
                "acme/api: native debug auto: pyo3 crate at {}, symbols: unknown",
                krate.display()
            )),
        "{out}"
    );
    let out = text(&["app", "set", "acme", "worker"]);
    assert!(
        out.lines()
            .any(|l| l == "acme/worker: native debug auto: no Rust extension found"),
        "{out}"
    );

    // Stored: off, then on, round trip through the store.
    let off = json_of(
        &issei()
            .args([
                "app",
                "set",
                "acme",
                "api",
                "--native-debug",
                "off",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(off["native_debug"], "off");
    assert!(off["native"].is_null(), "{off}");
    assert!(
        text(&["app", "set", "acme", "api"])
            .lines()
            .any(|l| l == "acme/api: native debug off")
    );
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(app(&v, "api")["native_debug"], "off");
    assert!(app(&v, "api")["native"].is_null());
    let on = json_of(
        &issei()
            .args([
                "app",
                "set",
                "acme",
                "worker",
                "--native-debug",
                "on",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(on["native_debug"], "on");
    assert_eq!(
        on["native"],
        json!({"crates": [], "modules": [], "symbols": "unknown", "by": "setting"})
    );
    assert!(
        text(&["app", "set", "acme", "worker"]).lines().any(|l| l
            == "acme/worker: native debug on: no Rust extension found (a native debugger still attaches)")
    );
    issei()
        .args(["app", "set", "acme", "api", "--native-debug", "auto"])
        .assert()
        .success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(app(&v, "api")["native"]["by"], "venv");
    // Anything else: a usage error, nothing stored.
    let bad = issei()
        .args(["app", "set", "acme", "api", "--native-debug", "lldb"])
        .assert()
        .failure();
    assert_eq!(bad.get_output().status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad.get_output().stderr)
            .contains("--native-debug lldb: auto, on or off")
    );
    let after = std::process::Command::new("find")
        .arg(&root)
        .output()
        .unwrap()
        .stdout;
    assert_eq!(before, after, "nothing written into the project");
}

/// 7.1.0: `list --json` gives each project's root Makefile and its
/// targets (`make`: `{file, cwd, targets: [{name, desc, phony}]}`, read
/// statically, never by running make), or null when the root has none.
/// Nothing is written into the project.
#[test]
fn list_json_gives_each_projects_make_targets_or_null() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    // A temp copy of a fixture with a Makefile at its root.
    let repo = work.path().canonicalize().unwrap().join("py-uv-fastapi");
    std::fs::create_dir_all(&repo).unwrap();
    for e in std::fs::read_dir(fixture("py-uv-fastapi"))
        .unwrap()
        .flatten()
    {
        if e.path().is_file() {
            std::fs::copy(e.path(), repo.join(e.file_name())).unwrap();
        }
    }
    std::fs::write(
        repo.join("Makefile"),
        ".PHONY: install test\nPORT ?= 8000\n\ninstall: ## Install deps\n\tuv sync\n\n\
         test: install ## Run the tests\n\t@echo \"port: $(PORT)\"\n\n%.o: %.c\n\nrun:\n",
    )
    .unwrap();
    let before: Vec<_> = std::fs::read_dir(&repo)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    issei().arg("add").arg(&repo).assert().success();
    issei()
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let project = |slug: &str| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|p| p["slug"] == slug)
            .unwrap_or_else(|| panic!("{slug}: {v}"))
            .clone()
    };
    let p = project("py-uv-fastapi");
    let root = p["root"].as_str().unwrap().to_string();
    assert_eq!(
        p["make"],
        json!({
            "file": format!("{root}/Makefile"),
            "cwd": root,
            "targets": [
                {"name": "install", "desc": "Install deps", "phony": true},
                {"name": "test", "desc": "Run the tests", "phony": true},
                {"name": "run", "desc": null, "phony": false},
            ],
        })
    );
    assert!(project("node-single")["make"].is_null(), "{v}");
    let after: Vec<_> = std::fs::read_dir(&repo)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(before, after, "nothing written into the project");
}

#[test]
fn json_on_list_profile_story_lint_and_doctor() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .arg("add")
        .arg(fixture("mixed-mono"))
        .assert()
        .success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(v[0]["slug"], "mixed-mono");
    let apps = v[0]["apps"].as_array().unwrap();
    assert_eq!(apps.len(), 3);
    let backend = apps.iter().find(|a| a["id"] == "backend").unwrap();
    for field in [
        "name",
        "dir",
        "kind",
        "role",
        "enabled",
        "port_key",
        "default_port",
        "ports",
        "run",
        "test",
        "debug",
        "env_target",
    ] {
        assert!(backend.get(field).is_some(), "app.{field} in {backend}");
    }
    assert!(backend["ports"]["local"].is_number(), "{backend}");
    assert!(backend["run"].is_array());

    issei()
        .args(["profile", "save", "all", "mixed-mono"])
        .assert()
        .success();
    let v = json_of(
        &issei()
            .args(["profile", "list", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v[0]["name"], "all");
    assert_eq!(v[0]["env"], "local");
    assert_eq!(v[0]["mode"], "run");
    assert_eq!(v[0]["apps"][0]["project"], "mixed-mono");
    assert!(v[0]["apps"][0]["app"].is_string());
    assert_eq!(v[0]["default"], false, "a saved profile is the user's");
    // Each app's default profile is listed like any other, marked.
    let backend = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "backend")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(backend["default"], true);
    assert_eq!(backend["apps"][0]["project"], "mixed-mono");
    assert_eq!(backend["apps"][0]["app"], "backend");

    let text = home.path().join("s.txt");
    std::fs::write(&text, "Make it faster\n\nThe body.\n").unwrap();
    issei()
        .args([
            "story",
            "add",
            "PRRP-9",
            "--repos",
            "mixed-mono",
            "--from-file",
        ])
        .arg(&text)
        .assert()
        .success();
    let v = json_of(&issei().args(["story", "list", "--json"]).assert().success());
    assert_eq!(v[0]["key"], "PRRP-9");
    assert_eq!(v[0]["summary"], "Make it faster");
    assert_eq!(v[0]["state"], "new");
    assert_eq!(v[0]["repos"][0]["project"], "mixed-mono");
    assert!(v[0]["repos"][0]["branch"].is_null());
    assert!(v[0].get("description").is_none(), "list is the summary");
    let v = json_of(
        &issei()
            .args(["story", "show", "PRRP-9", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["description"], "The body.");
    assert_eq!(v["transcript_lines"], 0);
    assert!(v["notes"].is_string());

    // Lint: the JSON is printed whichever way it exits.
    let out = issei().args(["lint", "--json"]).assert();
    let v = json_of(&out);
    assert!(v["findings"].is_array());
    assert!(v["errors"].is_number());
    let code = out.get_output().status.code();
    assert_eq!(code, Some(if v["errors"] == 0 { 0 } else { 1 }), "{v}");
    if let Some(f) = v["findings"].as_array().unwrap().first() {
        for field in [
            "severity", "kind", "label", "project", "app", "env", "key", "detail",
        ] {
            assert!(f.get(field).is_some(), "finding.{field} in {f}");
        }
    }

    let v = json_of(&issei().args(["doctor", "--json"]).assert().success());
    assert!(v["servers"].is_array());
    assert_eq!(v["acp"]["command"][0], "copilot");
    assert_eq!(v["agent"], "auto");
    assert!(matches!(
        v["verdict"]["action"].as_str(),
        Some("keep" | "set")
    ));

    // An unknown verb or flag: exit 2, "unrecognized" on stderr.
    let out = issei().args(["nope"]).assert().failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("unrecognized"));
    let out = issei().args(["list", "--nope"]).assert().failure();
    assert_eq!(out.get_output().status.code(), Some(2));
}

#[test]
fn env_show_set_and_unset() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    issei()
        .args(["env", "set", "node-single", "web", "dev", "API_KEY"])
        .write_stdin("sk-dev\n")
        .assert()
        .success();
    // Masked by default, the flag and the mask both visible.
    let v = json_of(
        &issei()
            .args(["env", "show", "node-single", "--env", "dev", "--json"])
            .assert()
            .success(),
    );
    let row = v
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "API_KEY")
        .unwrap();
    assert_eq!(row["app"], "web");
    assert_eq!(row["env"], "dev");
    assert_eq!(row["secret"], true);
    assert_eq!(row["masked"], true);
    assert_eq!(row["value"], issei::cli_out::MASK);
    let v = json_of(
        &issei()
            .args([
                "env",
                "show",
                "node-single",
                "--app",
                "web",
                "--env",
                "dev",
                "--reveal",
                "--json",
            ])
            .assert()
            .success(),
    );
    let row = v
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == "API_KEY")
        .unwrap();
    assert_eq!(row["value"], "sk-dev");
    assert_eq!(row["masked"], false);
    // Text output masks too.
    let out = issei()
        .args(["env", "show", "node-single", "--env", "dev"])
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("API_KEY"), "{text}");
    assert!(!text.contains("sk-dev"), "{text}");

    // A new key is created; a trailing newline from echo is not part of
    // the value; --plain / --secret flip the flag.
    issei()
        .args([
            "env",
            "set",
            "node-single",
            "web",
            "dev",
            "NEW_KEY",
            "--secret",
        ])
        .write_stdin("v=1\n")
        .assert()
        .success();
    issei()
        .args([
            "env",
            "set",
            "node-single",
            "web",
            "dev",
            "API_KEY",
            "--plain",
        ])
        .write_stdin("sk-dev")
        .assert()
        .success();
    let db = issei::db::Db::open(home.path()).unwrap();
    let id = db.get_project("node-single").unwrap().unwrap().apps[0]
        .id
        .unwrap();
    use issei::model::EnvName::*;
    let new = db.env_get(id, Dev, "NEW_KEY").unwrap().unwrap();
    assert_eq!((new.value.as_str(), new.secret), ("v=1", true));
    assert!(!db.env_get(id, Dev, "API_KEY").unwrap().unwrap().secret);
    drop(db);

    // Unknown project / app: exit 1. A bad key or env: not accepted.
    for args in [
        ["env", "set", "nope", "web", "dev", "K"],
        ["env", "set", "node-single", "nope", "dev", "K"],
        ["env", "set", "node-single", "web", "dev", "9bad"],
    ] {
        let out = issei().args(args).write_stdin("x").assert().failure();
        assert_eq!(out.get_output().status.code(), Some(1), "{args:?}");
    }
    let out = issei()
        .args(["env", "set", "node-single", "web", "staging", "K"])
        .write_stdin("x")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));

    // Unset is all or nothing.
    let out = issei()
        .args([
            "env",
            "unset",
            "node-single",
            "web",
            "dev",
            "NEW_KEY",
            "NOPE",
        ])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("NOPE"));
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.env_get(id, Dev, "NEW_KEY").unwrap().is_some(), "kept");
    drop(db);
    issei()
        .args(["env", "unset", "node-single", "web", "dev", "NEW_KEY"])
        .assert()
        .success();
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.env_get(id, Dev, "NEW_KEY").unwrap().is_none());
    drop(db);

    // `--json` on set and unset: one object, the same facts as the line.
    let v = json_of(
        &issei()
            .args(["env", "set", "node-single", "web", "qa", "TOKEN", "--json"])
            .write_stdin("t1")
            .assert()
            .success(),
    );
    assert_eq!(
        v,
        serde_json::json!({
            "project": "node-single", "app": "web", "env": "qa",
            "key": "TOKEN", "action": "created", "secret": true
        })
    );
    let v = json_of(
        &issei()
            .args([
                "env",
                "set",
                "node-single",
                "web",
                "qa",
                "TOKEN",
                "--plain",
                "--json",
            ])
            .write_stdin("t2")
            .assert()
            .success(),
    );
    assert_eq!(v["action"], "set");
    assert_eq!(v["secret"], false);
    let v = json_of(
        &issei()
            .args([
                "env",
                "unset",
                "node-single",
                "web",
                "qa",
                "TOKEN",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(
        v,
        serde_json::json!({
            "project": "node-single", "app": "web", "env": "qa", "removed": ["TOKEN"]
        })
    );
}

/// `issei launch` without a terminal, stopped with SIGTERM the way a
/// launcher stops it: JSON events, the app's `.env` put back.
/// A store with one project whose one service is `issei fake listen`
/// on a free port, its repo holding `ORIGINAL=1` in `.env`.
/// A port for a test's service. Not `bind(0)`, and not a probe
/// listener either: macOS has no `SOCK_CLOEXEC`, so a socket is
/// briefly inheritable between `socket()` and `fcntl(FD_CLOEXEC)`, and
/// a child another test thread spawns in that moment keeps the bound
/// port for its lifetime, which made pre-flight say "already in use"
/// for a port nobody else had. So: a run of ports outside the
/// ephemeral range (macOS: 49152 and up), one per call, each checked
/// with a connect (refused = nothing listens; a leaked client socket
/// holds nothing).
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // A stride per process so parallel test binaries do not overlap.
    let base = 20000 + (std::process::id() % 200) as u16 * 50;
    loop {
        let port = base + NEXT.fetch_add(1, Ordering::SeqCst);
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
}

fn launch_fixture() -> (tempfile::TempDir, tempfile::TempDir, u16) {
    use issei::model::{App, AppKind, AppRole, Project};
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join(".env"), "ORIGINAL=1\n").unwrap();
    let port = free_port();
    let mut app = App::new("svc", ".", AppKind::Custom);
    app.role = AppRole::Service;
    app.default_port = Some(port);
    app.port_key = Some("PORT".into());
    app.run = vec![
        env!("CARGO_BIN_EXE_issei").to_string(),
        "fake".into(),
        "listen".into(),
        "{port}".into(),
    ];
    let mut p = Project {
        id: None,
        slug: "p".into(),
        name: "p".into(),
        root: repo.path().to_path_buf(),
        apps: vec![app],
        added_at: String::new(),
    };
    issei::db::Db::open(home.path())
        .unwrap()
        .insert_project(&mut p)
        .unwrap();
    (home, repo, port)
}

/// `issei launch p --force --json` on `home`, its stdout read by a
/// thread into `rx`, its stderr drained into `errs`. Setting `stop`
/// makes the thread drop the pipe (the reader going away, as a dead
/// launcher's would).
/// Like [`spawn_launch`], but issei is a child of a `sh` the test
/// can kill: what a launcher that dies leaves behind.
#[allow(clippy::type_complexity)]
fn spawn_launch_under_sh(
    home: &Path,
) -> (
    std::process::Child,
    std::sync::mpsc::Receiver<String>,
    std::sync::Arc<std::sync::Mutex<String>>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(format!(
        "'{}' launch p --force --json & wait",
        env!("CARGO_BIN_EXE_issei")
    ));
    spawn_launch_with(home, cmd)
}

#[allow(clippy::type_complexity)]
fn spawn_launch(
    home: &Path,
) -> (
    std::process::Child,
    std::sync::mpsc::Receiver<String>,
    std::sync::Arc<std::sync::Mutex<String>>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "p", "--force", "--json"]);
    spawn_launch_with(home, cmd)
}

#[allow(clippy::type_complexity)]
fn spawn_launch_with(
    home: &Path,
    mut cmd: std::process::Command,
) -> (
    std::process::Child,
    std::sync::mpsc::Receiver<String>,
    std::sync::Arc<std::sync::Mutex<String>>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    use std::{
        io::{BufRead, BufReader, Read},
        os::fd::AsFd,
        process::Stdio,
        sync::atomic::{AtomicBool, Ordering},
    };

    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let mut child = cmd
        .env("ISSEI_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if stop2.load(Ordering::SeqCst) {
                break; // drops stdout: the pipe's read end closes
            }
            let mut fds = [PollFd::new(stdout.as_fd(), PollFlags::POLLIN)];
            match poll(&mut fds, PollTimeout::from(100u8)) {
                Ok(0) => continue,
                Ok(_) => {}
                Err(_) => break,
            }
            let n = match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            while let Some(i) = buf.iter().position(|&b| b == b'\n') {
                let line = String::from_utf8_lossy(&buf[..i]).to_string();
                buf.drain(..=i);
                if tx.send(line).is_err() {
                    return;
                }
            }
        }
    });
    // Drained so issei never blocks on a full pipe; shown when the test
    // fails.
    let errs = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let errs2 = errs.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            errs2.lock().unwrap().push_str(&line);
            errs2.lock().unwrap().push('\n');
        }
    });
    (child, rx, errs, stop, reader)
}

/// Read events until `all_up`, within `deadline`.
fn wait_all_up(
    rx: &std::sync::mpsc::Receiver<String>,
    errs: &std::sync::Mutex<String>,
    deadline: Instant,
) -> Vec<serde_json::Value> {
    let mut seen: Vec<serde_json::Value> = Vec::new();
    while !seen.iter().any(|e| e["type"] == "all_up") {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = rx.recv_timeout(left).unwrap_or_else(|e| {
            panic!(
                "no all_up ({e}); got {seen:?}; stderr: {}",
                errs.lock().unwrap()
            )
        });
        seen.push(serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}")));
    }
    seen
}

fn wait_exit(
    child: &mut std::process::Child,
    deadline: Instant,
    why: &str,
) -> std::process::ExitStatus {
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "issei did not exit after {why}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn headless_launch_streams_json_and_sigterm_restores_env() {
    let (home, repo, port) = launch_fixture();
    let (mut child, rx, errs, _stop, _reader) = spawn_launch(home.path());
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = wait_all_up(&rx, &errs, deadline);
    let types: Vec<&str> = seen.iter().filter_map(|e| e["type"].as_str()).collect();
    assert!(types.contains(&"planned"), "{types:?}");
    assert!(types.contains(&"env"), "{types:?}");
    assert!(types.contains(&"spawned"), "{types:?}");
    assert!(types.contains(&"up"), "{types:?}");
    let written = std::fs::read_to_string(repo.path().join(".env")).unwrap();
    assert!(written.contains(&format!("PORT={port}")), "{written}");
    // While it runs, the run is owned by a live issei: `restore` leaves
    // it alone, and says so.
    let dry = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run", "--json"])
        .assert()
        .success();
    let v = json_of(&dry);
    assert_eq!(v["dry_run"], true, "{v}");
    assert_eq!(v["skipped"], 1, "{v}");
    assert_eq!(v["runs"][0]["action"], "skip", "{v}");
    assert_eq!(v["runs"][0]["owner"]["pid"], child.id(), "{v}");
    assert_eq!(v["runs"][0]["owner"]["alive"], true, "{v}");
    assert_eq!(v["runs"][0]["apps"][0]["running"], true, "{v}");
    let real = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("restore")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&real.get_output().stdout).to_string();
    assert_eq!(
        text.trim(),
        "restored 0 file(s), stopped 0 app(s), skipped 1 run(s) still running"
    );
    assert!(
        std::fs::read_to_string(repo.path().join(".env"))
            .unwrap()
            .contains("PORT="),
        "the live run's .env stays"
    );

    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = wait_exit(&mut child, deadline, "SIGTERM");
    while let Ok(line) = rx.recv_timeout(Duration::from_millis(500)) {
        seen.push(serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}")));
    }
    assert!(
        status.success(),
        "{status:?}: {seen:?}; stderr: {}",
        errs.lock().unwrap()
    );
    assert!(
        seen.iter()
            .any(|e| e["type"] == "stopping" && e["signal"] == "SIGTERM"),
        "{seen:?}"
    );
    let down = seen
        .iter()
        .find(|e| e["type"] == "down")
        .unwrap_or_else(|| panic!("no down: {seen:?}"));
    assert_eq!(down["restored"], 1, "{down}");
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".env")).unwrap(),
        "ORIGINAL=1\n"
    );
    // Nothing is left behind for `issei restore`.
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
}

#[test]
fn headless_launch_tears_down_when_its_reader_goes_away() {
    let (home, repo, _port) = launch_fixture();
    let (mut child, rx, errs, stop, reader) = spawn_launch(home.path());
    let deadline = Instant::now() + Duration::from_secs(60);
    wait_all_up(&rx, &errs, deadline);
    // The program that started issei stops reading and closes the pipe
    // (it died, say): issei must notice without a signal, stop the apps
    // and put the .env back.
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    reader.join().unwrap();
    drop(rx);
    let status = wait_exit(&mut child, deadline, "its stdout closed");
    assert!(
        status.success(),
        "{status:?}; stderr: {}",
        errs.lock().unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".env")).unwrap(),
        "ORIGINAL=1\n"
    );
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
}

/// `issei launch … > /dev/null` with no terminal: macOS's `poll` says
/// POLLNVAL for `/dev/null`, which is not a reader going away. The
/// launch keeps running until it is stopped.
#[test]
fn headless_launch_to_dev_null_keeps_running() {
    let (home, repo, _port) = launch_fixture();
    let events = home.path().join("events.jsonl");
    let null = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["launch", "p", "--force", "--json", "--events"])
        .arg(&events)
        .env("ISSEI_HOME", home.path())
        .stdin(std::process::Stdio::null())
        .stdout(null)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let read = || std::fs::read_to_string(&events).unwrap_or_default();
    while !read().contains("\"type\":\"all_up\"") {
        if let Some(s) = child.try_wait().unwrap() {
            panic!("issei exited ({s:?}) before all_up: {}", read());
        }
        assert!(Instant::now() < deadline, "no all_up: {}", read());
        std::thread::sleep(Duration::from_millis(50));
    }
    // Several of its half-second watch ticks.
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        child.try_wait().unwrap().is_none(),
        "stopped on its own: {}",
        read()
    );
    assert!(!read().contains("stdout closed"), "{}", read());
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = wait_exit(&mut child, deadline, "SIGTERM");
    assert!(status.success(), "{status:?}: {}", read());
    assert!(read().contains("\"signal\":\"SIGTERM\""), "{}", read());
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".env")).unwrap(),
        "ORIGINAL=1\n"
    );
}

#[test]
fn headless_launch_tears_down_when_its_parent_dies() {
    let (home, repo, _port) = launch_fixture();
    let (mut sh, rx, errs, _stop, _reader) = spawn_launch_under_sh(home.path());
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = wait_all_up(&rx, &errs, deadline);
    // The launcher is SIGKILLed: no signal reaches issei, its pipe stays
    // open (we still read it), only its parent changes. It must stop.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(sh.id() as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    let _ = sh.wait();
    while !seen.iter().any(|e| e["type"] == "down") {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = rx.recv_timeout(left).unwrap_or_else(|e| {
            panic!(
                "no down ({e}); got {seen:?}; stderr: {}",
                errs.lock().unwrap()
            )
        });
        seen.push(serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}")));
    }
    assert!(
        seen.iter()
            .any(|e| e["type"] == "stopping" && e["signal"] == "parent exited"),
        "{seen:?}"
    );
    // The pipe closing (EOF) is issei exiting.
    while rx.recv_timeout(Duration::from_secs(10)).is_ok() {}
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".env")).unwrap(),
        "ORIGINAL=1\n"
    );
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
}

#[test]
fn launch_env_policy_merges_the_project_s_own_env_file() {
    let (home, repo, port) = launch_fixture();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    // Stored per app; `list --json` shows the stored and the effective.
    let v = json_of(
        &issei()
            .args([
                "app",
                "set",
                "p",
                "svc",
                "--env-policy",
                "issei-wins",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(
        v,
        serde_json::json!({"project": "p", "app": "svc", "env_policy": "issei-wins",
                           "env_policy_effective": "issei-wins",
                           "venv": "auto", "venv_activate": false,
                           "run": [env!("CARGO_BIN_EXE_issei"), "fake", "listen", "{port}"],
                           "debug": [],
                           "native_debug": "auto", "native": null})
    );
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(v[0]["apps"][0]["env_policy"], "issei-wins", "{v}");
    assert_eq!(v[0]["apps"][0]["env_policy_effective"], "issei-wins", "{v}");
    let out = issei()
        .args(["app", "set", "p", "svc", "--env-policy", "bogus"])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2), "usage error");
    // The launch's flag wins over the app's: the project's keys stay,
    // issei fills the port.
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args([
        "launch",
        "p",
        "--force",
        "--json",
        "--env-policy",
        "project-wins",
    ]);
    let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = wait_all_up(&rx, &errs, deadline);
    let env = seen.iter().find(|e| e["type"] == "env").unwrap();
    assert_eq!(env["policy"], "project-wins", "{env}");
    assert_eq!(env["kept"], 1, "{env}");
    assert_eq!(env["backed_up"], true, "{env}");
    let written = std::fs::read_to_string(repo.path().join(".env")).unwrap();
    assert_eq!(written, format!("ORIGINAL=1\nPORT={port}\n"));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    wait_exit(&mut child, deadline, "SIGTERM");
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".env")).unwrap(),
        "ORIGINAL=1\n",
        "the original is back"
    );
    // Back to the setting.
    let v = json_of(
        &issei()
            .args([
                "app",
                "set",
                "p",
                "svc",
                "--env-policy",
                "inherit",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert!(v["env_policy"].is_null(), "{v}");
    assert_eq!(v["env_policy_effective"], "replace", "{v}");
}

#[test]
fn store_export_import_seal_and_recover_on_scratch_dirs() {
    use age::secrecy::ExposeSecret;
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    // A scratch recovery pair; the real recovery.pub is never read.
    let id = age::x25519::Identity::generate();
    let recipient = id.to_public().to_string();
    let pub_file = keys.path().join("recovery.pub");
    std::fs::write(&pub_file, format!("{recipient}\n")).unwrap();
    let issei = |home: &Path| {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home)
            .env("DHISHUMB_RECOVERY_PUB", &pub_file);
        c
    };
    // Data on the first "Mac"; opening the store seals the key (one
    // line on stderr, stdout stays one JSON value).
    let out = issei(a.path())
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr)
            .contains(&format!("recovery: key sealed to {recipient}")),
        "{out:?}"
    );
    let v = json_of(
        &issei(a.path())
            .args(["store", "seal", "--check", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(
        v,
        serde_json::json!({"recovery": "sealed", "recipient": recipient, "sealed_to": recipient,
                           "blob": a.path().join("db-key.age")})
    );
    let v = json_of(
        &issei(a.path())
            .args(["doctor", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["store"]["encrypted"], true, "{v}");
    assert_eq!(v["store"]["recovery"], "sealed", "{v}");
    assert_eq!(v["store"]["key"]["service"], "dev.dhishumb.issei", "{v}");
    assert!(
        v["store"]["key"]["account"]
            .as_str()
            .unwrap()
            .starts_with("db-key-"),
        "{v}"
    );
    let want = json_of(&issei(a.path()).args(["list", "--json"]).assert().success());
    // Export: the passphrase on stdin (not a terminal), one line.
    let file = keys.path().join("issei.export");
    let out = issei(a.path())
        .args(["store", "export", "--json"])
        .arg(&file)
        .write_stdin("short\n")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2), "{out:?}");
    assert!(!file.exists());
    let v = json_of(
        &issei(a.path())
            .args(["store", "export", "--json"])
            .arg(&file)
            .write_stdin("correct horse battery\n")
            .assert()
            .success(),
    );
    assert_eq!(v["file"], serde_json::json!(file));
    assert!(v["rows"].as_u64().unwrap() > 0, "{v}");
    // Import on the second "Mac": a wrong passphrase is refused (exit 1)
    // and nothing is made; the right one brings every row.
    let out = issei(b.path())
        .args(["store", "import", "--json"])
        .arg(&file)
        .write_stdin("wrong passphrase!\n")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr)
            .contains("store import: that passphrase does not open"),
        "{out:?}"
    );
    assert!(!b.path().join("issei.db").exists());
    let v = json_of(
        &issei(b.path())
            .args(["store", "import", "--json"])
            .arg(&file)
            .write_stdin("correct horse battery\n")
            .assert()
            .success(),
    );
    assert!(v["replaced"].is_null(), "{v}");
    assert_eq!(
        v["missing_roots"],
        serde_json::json!([]),
        "the fixture is here too"
    );
    let got = json_of(&issei(b.path()).args(["list", "--json"]).assert().success());
    assert_eq!(got, want);
    // A second import refuses, --replace keeps the old one aside.
    let out = issei(b.path())
        .args(["store", "import"])
        .arg(&file)
        .write_stdin("correct horse battery\n")
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr).contains("--replace"),
        "{out:?}"
    );
    let v = json_of(
        &issei(b.path())
            .args(["store", "import", "--replace", "--json"])
            .arg(&file)
            .write_stdin("correct horse battery\n")
            .assert()
            .success(),
    );
    assert!(
        v["replaced"]
            .as_str()
            .unwrap()
            .contains("issei.db.replaced-"),
        "{v}"
    );
    // Recover: a wrong secret, a non-secret, then the right one (which
    // finds the key already opens the store).
    let other = age::x25519::Identity::generate().to_string();
    let out = issei(a.path())
        .args(["store", "recover"])
        .write_stdin(format!("{}\n", other.expose_secret()))
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr)
            .contains("issei: store recover: that secret does not open db-key.age"),
        "{out:?}"
    );
    let out = issei(a.path())
        .args(["store", "recover"])
        .write_stdin("hunter2\n")
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));
    let v = json_of(
        &issei(a.path())
            .args(["store", "recover", "--json"])
            .write_stdin(format!("{}\n", id.to_string().expose_secret()))
            .assert()
            .success(),
    );
    assert_eq!(v["changed"], false, "{v}");
    assert!(v["account"].as_str().unwrap().starts_with("db-key-"), "{v}");
    // The store files are the user's alone.
    use std::os::unix::fs::PermissionsExt;
    for name in ["issei.db", "db-key.age", "db-key.age.recipient"] {
        let mode = std::fs::metadata(a.path().join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{name}");
    }
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn restore_reports_a_file_it_could_not_put_back_and_exits_1() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let target = work.path().join(".env");
    std::fs::write(&target, "ORIGINAL=1\n").unwrap();
    let b = issei::launch::envwrite::write_with_backup(&target, "RUN=1\n").unwrap();
    let db = issei::db::Db::open(home.path()).unwrap();
    let run = db
        .run_start(None, issei::model::EnvName::Local, issei::model::Mode::Run)
        .unwrap();
    db.run_add_backup(run, &b).unwrap();
    db.run_disown(run).unwrap();
    drop(db);
    // The backup vanished while issei's file is still in place. The dry
    // run says so already (exit 0: nothing failed yet).
    std::fs::remove_file(b.backup.as_ref().unwrap()).unwrap();
    let v = json_of(
        &assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args(["restore", "--dry-run", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(
        (
            v["restored"].as_u64(),
            v["lost"].as_u64(),
            v["resolved"].as_u64()
        ),
        (Some(0), Some(1), Some(0)),
        "{v}"
    );
    assert_eq!(v["errors"], serde_json::json!([]));
    let f = &v["runs"][0]["files"][0];
    assert_eq!(f["state"], "lost", "{v}");
    // Nothing has been tried yet: no outcome, no last error.
    assert_eq!(
        (f["outcome"].as_str(), f["error"].as_str()),
        (None, None),
        "{v}"
    );
    assert!(f["last_error"].is_null(), "{v}");
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--json"])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["restored"], 0, "{v}");
    assert_eq!(v["lost"], 1, "{v}");
    let errs = v["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1, "{v}");
    assert!(
        errs[0].as_str().unwrap().contains("the original is lost"),
        "{v}"
    );
    let f = &v["runs"][0]["files"][0];
    assert_eq!(f["outcome"], "lost", "{v}");
    assert!(
        f["error"]
            .as_str()
            .is_some_and(|e| e.contains("the original is lost")),
        "{v}"
    );
    // The next dry run remembers why, in JSON and in the plain lines.
    let v = json_of(
        &assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args(["restore", "--dry-run", "--json"])
            .assert()
            .success(),
    );
    let f = &v["runs"][0]["files"][0];
    assert!(
        f["last_error"]
            .as_str()
            .is_some_and(|e| e.contains("the original is lost")),
        "{v}"
    );
    assert!(f["outcome"].is_null(), "{v}");
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run"])
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains("1 LOST (backup gone), 0 of 0 app(s) still running; would restore\n  "),
        "{text}"
    );
    assert!(text.contains(": last restore failed: backup "), "{text}");
    assert!(
        text.ends_with(
            "would restore 0 file(s), stop 0 app(s), skip 0 run(s), 1 LOST (backup gone)\n"
        ),
        "{text}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "RUN=1\n");
    let db = issei::db::Db::open(home.path()).unwrap();
    assert_eq!(db.runs_open().unwrap().len(), 1, "the run stays open");
    drop(db);
    // Plain: the error on stderr, the line on stdout, exit 1.
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("restore")
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("the original is lost"));
    assert!(
        String::from_utf8_lossy(&out.get_output().stdout).contains("errors:"),
        "{out:?}"
    );
    // Fixed by hand: a dry run finds the file back already and drops the
    // stale reason; then the restore closes the run, and the file is
    // `resolved`, not `restored`.
    std::fs::write(&target, "ORIGINAL=1\n").unwrap();
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run", "--json"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["runs"][0]["files"][0]["state"], "resolved", "{v}");
    assert!(v["runs"][0]["files"][0]["last_error"].is_null(), "{v}");
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run"])
        .assert()
        .success();
    assert!(
        !String::from_utf8_lossy(&out.get_output().stdout).contains("last restore failed"),
        "{out:?}"
    );
    let v = json_of(
        &assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args(["restore", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(
        (
            v["restored"].as_u64(),
            v["resolved"].as_u64(),
            v["lost"].as_u64()
        ),
        (Some(0), Some(1), Some(0)),
        "{v}"
    );
    assert_eq!(v["runs"][0]["files"][0]["state"], "resolved", "{v}");
    assert_eq!(v["runs"][0]["files"][0]["outcome"], "resolved", "{v}");
    assert!(v["runs"][0]["files"][0]["error"].is_null(), "{v}");
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.runs_open().unwrap().is_empty());
}

#[test]
fn restore_dry_run_and_json_tell_a_crashed_run_from_a_live_one() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let target = work.path().join(".env");
    std::fs::write(&target, "ORIGINAL=1\n").unwrap();
    let b = issei::launch::envwrite::write_with_backup(&target, "RUN=1\n").unwrap();
    let db = issei::db::Db::open(home.path()).unwrap();
    let crashed = db
        .run_start(None, issei::model::EnvName::Local, issei::model::Mode::Run)
        .unwrap();
    db.run_add_backup(crashed, &b).unwrap();
    db.run_add_pid(
        crashed,
        &issei::db::OpenPid {
            app_id: "ghost".into(),
            pid: std::process::id(),
            program: "/usr/bin/node".into(),
        },
    )
    .unwrap();
    db.run_disown(crashed).unwrap();
    let live = db
        .run_start(None, issei::model::EnvName::Qa, issei::model::Mode::Test)
        .unwrap();
    db.run_add_backup(
        live,
        &issei::db::Backup {
            target: work.path().join("other/.env"),
            backup: None,
            written: None,
            last_error: None,
        },
    )
    .unwrap();
    drop(db);

    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run"])
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains(&format!("run {crashed} (started ")), "{text}");
    assert!(
        text.contains("1 .env file(s) to put back, 0 of 1 app(s) still running; would restore"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "issei {} is still running it; skipped",
            std::process::id()
        )),
        "{text}"
    );
    assert!(
        text.ends_with("would restore 1 file(s), stop 0 app(s), skip 1 run(s)\n"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "RUN=1\n",
        "dry run changed nothing"
    );

    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--dry-run", "--json"])
        .assert()
        .success();
    let v = json_of(&out);
    assert_eq!(v["dry_run"], true, "{v}");
    assert_eq!(
        (
            v["restored"].as_u64(),
            v["stopped"].as_u64(),
            v["skipped"].as_u64()
        ),
        (Some(1), Some(0), Some(1)),
        "{v}"
    );
    let runs = v["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["run"], crashed);
    assert_eq!(runs[0]["action"], "restore");
    assert!(runs[0]["owner"].is_null(), "disowned: {v}");
    assert_eq!(runs[0]["files"][0]["target"], target.display().to_string());
    assert_eq!(runs[0]["files"][0]["state"], "backup");
    assert_eq!(runs[0]["apps"][0]["app"], "ghost");
    assert_eq!(runs[0]["apps"][0]["running"], false, "a reused pid: {v}");
    assert_eq!(runs[1]["run"], live);
    assert_eq!(runs[1]["action"], "skip");
    assert_eq!(runs[1]["owner"]["alive"], true);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "RUN=1\n");

    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--json"])
        .assert()
        .success();
    let v = json_of(&out);
    assert_eq!(v["dry_run"], false, "{v}");
    assert_eq!(
        (
            v["restored"].as_u64(),
            v["stopped"].as_u64(),
            v["skipped"].as_u64()
        ),
        (Some(1), Some(0), Some(1)),
        "{v}"
    );
    assert_eq!(v["errors"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
    let db = issei::db::Db::open(home.path()).unwrap();
    let open = db.runs_open().unwrap();
    assert_eq!(open.len(), 1, "the live run stays open");
    assert_eq!(open[0].run_id, live);
    drop(db);
    // Nothing of ours is left: an empty report, exit 0.
    assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", tempfile::tempdir().unwrap().path())
        .args(["restore", "--json"])
        .assert()
        .success()
        .stdout(predicates::str::contains("\"runs\": []"));

    // `--run ID` (repeatable): only those runs, in the report and in
    // what is done; an id that is not open is an error before anything
    // is touched; the live run is still skipped when named.
    let db = issei::db::Db::open(home.path()).unwrap();
    let mut crashed_ids = Vec::new();
    for name in ["one", "two"] {
        let r = db
            .run_start(None, issei::model::EnvName::Local, issei::model::Mode::Run)
            .unwrap();
        let t = work.path().join(name).join(".env");
        db.run_add_backup(
            r,
            &issei::launch::envwrite::write_with_backup(&t, "X=1\n").unwrap(),
        )
        .unwrap();
        db.run_disown(r).unwrap();
        crashed_ids.push(r);
    }
    drop(db);
    let one = crashed_ids[0].to_string();
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--run", "999999", "--run", &one, "--json"])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.get_output().stderr).contains("no open run 999999"),
        "{out:?}"
    );
    assert!(work.path().join("one/.env").exists(), "nothing touched");
    let v = json_of(
        &assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args([
                "restore",
                "--dry-run",
                "--json",
                "--run",
                &one,
                "--run",
                &live.to_string(),
            ])
            .assert()
            .success(),
    );
    assert_eq!(v["runs"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(
        (v["restored"].as_u64(), v["skipped"].as_u64()),
        (Some(1), Some(1)),
        "{v}"
    );
    let v = json_of(
        &assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args([
                "restore",
                "--json",
                "--run",
                &one,
                "--run",
                &live.to_string(),
            ])
            .assert()
            .success(),
    );
    assert_eq!(
        (v["restored"].as_u64(), v["skipped"].as_u64()),
        (Some(1), Some(1)),
        "{v}"
    );
    // Reported in run order: the live run was started first.
    assert_eq!(v["runs"][0]["run"], live);
    assert_eq!(v["runs"][0]["action"], "skip");
    assert_eq!(v["runs"][1]["run"], crashed_ids[0]);
    assert_eq!(v["runs"][1]["action"], "restore");
    assert!(
        !work.path().join("one/.env").exists(),
        "restored (no original)"
    );
    assert!(
        work.path().join("two/.env").exists(),
        "not named: untouched"
    );
    let db = issei::db::Db::open(home.path()).unwrap();
    let open: Vec<i64> = db
        .runs_open()
        .unwrap()
        .into_iter()
        .map(|r| r.run_id)
        .collect();
    assert_eq!(open, vec![live, crashed_ids[1]]);
    drop(db);
    // Plain text with `--run`: the same line.
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["restore", "--run", &crashed_ids[1].to_string()])
        .assert()
        .success();
    assert_eq!(
        String::from_utf8_lossy(&out.get_output().stdout).trim(),
        "restored 1 file(s), stopped 0 app(s)"
    );
}

#[test]
fn store_check_is_a_dry_run_that_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    // No store yet: the key is made (the test key here), nothing else.
    let v = json_of(
        &issei()
            .args(["store", "check", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["exists"], false, "{v}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["key_readable"], true);
    assert_eq!(v["would_encrypt"], false);
    assert!(
        !home.path().join("issei.db").exists(),
        "the check made no store"
    );
    issei()
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    let out = issei().args(["store", "check"]).assert().success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("encrypted (SQLCipher), schema v"), "{text}");
    assert!(
        text.contains("key: readable by this build (dev.dhishumb.issei / db-key-"),
        "{text}"
    );
    assert!(
        text.contains("would: change nothing")
            && text.contains("in use by: nobody")
            && text.contains("ok: nothing stands in the way"),
        "{text}"
    );
    let v = json_of(
        &issei()
            .args(["store", "check", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["encrypted"], true, "{v}");
    assert_eq!(v["would_encrypt"], false);
    assert_eq!(v["would_migrate_schema"], false);
    assert_eq!(v["holders"], serde_json::json!([]));
    assert!(v["backup"].is_null() && v["reason"].is_null() && v["dry_run"].is_null());
    assert!(v["tables"].as_u64().unwrap() > 0);
    assert_eq!(v["schema"], v["schema_wanted"]);
}

#[test]
fn a_plain_doctor_json_never_deletes_the_rollback_copy_but_apply_does() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    // A copy left by an interrupted install (its content is not read).
    let rollback = home.path().join("issei.db.rollback-1x");
    std::fs::write(&rollback, b"SQLite format 3\0stand-in").unwrap();
    // A status query (stdout is a pipe here) reports it and keeps it.
    let v = json_of(&issei().args(["doctor", "--json"]).assert().success());
    assert_eq!(v["store"]["rollback"], serde_json::json!(rollback), "{v}");
    assert!(v["store"]["rollback_deleted"].is_null());
    assert!(rollback.exists(), "doctor --json deleted the rollback copy");
    let v = json_of(
        &issei()
            .args(["store", "check", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["rollback"], serde_json::json!(rollback));
    assert!(rollback.exists(), "store check deleted the rollback copy");
    // The post-check (--apply) deletes it and says so.
    let v = json_of(
        &issei()
            .args(["doctor", "--apply", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(
        v["store"]["rollback_deleted"],
        serde_json::json!(rollback),
        "{v}"
    );
    assert!(v["store"]["rollback"].is_null());
    assert!(!rollback.exists());
    let v = json_of(
        &issei()
            .args(["doctor", "--apply", "--json"])
            .assert()
            .success(),
    );
    assert!(
        v["store"]["rollback_deleted"].is_null(),
        "nothing left to delete"
    );
}

#[test]
fn kludge_is_read_through_its_cli_and_a_refusal_is_said_not_hidden() {
    let home = tempfile::tempdir().unwrap();
    let bin = assert_cmd::cargo::cargo_bin("issei");
    let fake = format!("{} fake kludge", bin.display());
    let repo = fixture("node-single");
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path())
            .env("ISSEI_KLUDGE_COMMAND", &fake)
            .env("ISSEI_FAKE_KLUDGE_ROOTS", &repo)
            .env("PATH", "/usr/bin:/bin");
        c
    };
    // doctor: the roots come from `kludge kg roots --json`.
    let v = json_of(&issei().args(["doctor", "--json"]).assert().success());
    assert_eq!(v["kludge"]["via"], "cli", "{v}");
    assert_eq!(v["kludge"]["repos"], 1);
    assert_eq!(v["kludge"]["command"], serde_json::json!(bin));
    assert!(v["kludge"]["error"].is_null());
    let out = issei().arg("doctor").assert().success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains("kludge        ") && text.contains("(1 repo(s) indexed; store "),
        "{text}"
    );
    // The one-time agents import reads `kludge config export config`;
    // only the agent fields are taken, the rest (a key) is never shown.
    let config = "[embeddings]\nprovider = \"openai_compat\"\napi_key = \"sk-fake-never-shown\"\n\n[[agents]]\nname = \"copilot\"\nkind = \"acp\"\ncommand = [\"copilot\", \"--acp\"]\n";
    let out = issei()
        .arg("kludge")
        .env("ISSEI_FAKE_KLUDGE_CONFIG", config)
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("copilot    acp"), "{text}");
    assert!(!text.contains("sk-fake"), "{text}");
    // kludge's own Keychain refusal: said in kludge's words, exit 0 for
    // doctor (kludge is optional), never a hang.
    let refusal = "kludge: this build cannot read the store key without a prompt (account db-key); run in a terminal: kludge db unlock";
    let v = json_of(
        &issei()
            .args(["doctor", "--json"])
            .env("ISSEI_FAKE_KLUDGE_FAIL", refusal)
            .assert()
            .success(),
    );
    assert_eq!(v["kludge"]["via"], "cli");
    assert!(v["kludge"]["repos"].is_null());
    assert_eq!(v["kludge"]["error"], refusal);
    let out = issei()
        .arg("doctor")
        .env("ISSEI_FAKE_KLUDGE_FAIL", refusal)
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains(&format!("(did not answer: {refusal})")),
        "{text}"
    );
    // No kludge at all, but an encrypted store: said, never opened.
    let enc = home.path().join("kludge.db");
    std::fs::write(&enc, [0xe5u8; 64]).unwrap();
    let out = issei()
        .arg("doctor")
        .env("ISSEI_KLUDGE_COMMAND", "issei-no-kludge-here")
        .env("KLUDGE_DB_PATH", &enc)
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains("is encrypted (kludge 7.x); read through kludge, which is not on PATH"),
        "{text}"
    );
}

/// A Python app runs in its venv (`.venv` from uv, or a pip-style
/// `venv`): the process sees `VIRTUAL_ENV`, the venv's `bin` first on
/// PATH and no `PYTHONHOME`, so `python` is the venv's. Without one,
/// pre-flight says so instead of an import error later.
#[test]
fn a_python_app_launches_in_its_venv_and_pre_flight_names_a_missing_one() {
    for (name, venv) in [("py-uv-venv", ".venv"), ("py-pip-venv", "venv")] {
        let home = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join(name);
        // A copy (the launch writes `.env` into it); `cp -R` keeps the
        // stand-in interpreter executable.
        assert!(
            std::process::Command::new("cp")
                .arg("-R")
                .arg(fixture(name))
                .arg(&repo)
                .status()
                .unwrap()
                .success()
        );
        // `add` stores the canonical root (a temp dir is a symlink away).
        let repo = repo.canonicalize().unwrap();
        let issei = || {
            let mut c = Command::cargo_bin("issei").unwrap();
            c.env("ISSEI_HOME", home.path());
            c
        };
        issei().arg("add").arg(&repo).assert().success();
        let v = json_of(&issei().args(["list", "--json"]).assert().success());
        let slug = v[0]["slug"].as_str().unwrap().to_string();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.args(["launch", &slug, "--json"]);
        let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
        let deadline = Instant::now() + Duration::from_secs(60);
        let seen = wait_all_up(&rx, &errs, deadline);
        assert!(
            !seen
                .iter()
                .any(|e| e["type"] == "preflight" && e["level"] != "info"),
            "no warning with a venv there: {seen:?}"
        );
        let info = seen
            .iter()
            .find(|e| e["type"] == "preflight" && e["level"] == "info")
            .unwrap_or_else(|| panic!("{seen:?}"));
        assert_eq!(
            info["text"],
            format!(
                "venv: {} (found in {})",
                repo.join(venv).display(),
                repo.display()
            ),
            "{info}"
        );
        let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
        let pv = &planned["apps"][0]["venv"];
        assert_eq!(
            pv["path"],
            repo.join(venv).display().to_string(),
            "{planned}"
        );
        assert_eq!(pv["source"], "found");
        assert_eq!(pv["found_in"], repo.display().to_string());
        assert_eq!(pv["via"], "env");
        let lines: Vec<&str> = seen
            .iter()
            .filter(|e| e["type"] == "output")
            .filter_map(|e| e["line"].as_str())
            .collect();
        let venv_dir = repo.join(venv);
        assert!(
            lines.contains(&format!("python={}", venv_dir.join("bin/python").display()).as_str()),
            "{name}: {lines:?}"
        );
        assert!(
            lines.contains(&format!("VIRTUAL_ENV={}", venv_dir.display()).as_str()),
            "{name}: {lines:?}"
        );
        assert!(lines.contains(&"PYTHONHOME=unset"), "{name}: {lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with(&format!("PATH={}:", venv_dir.join("bin").display()))),
            "{name}: {lines:?}"
        );
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        wait_exit(&mut child, deadline, "SIGTERM");
    }

    // No venv: one pre-flight error, nothing starts (5.0.0: its `uv
    // run` goes `--no-sync`, which would make an empty venv; `--force`
    // does not pass it).
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei()
        .arg("add")
        .arg(fixture("py-uv-fastapi"))
        .assert()
        .success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let slug = v[0]["slug"].as_str().unwrap().to_string();
    let out = issei().args(["launch", &slug, "--json"]).assert().failure();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let warn: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|e: &serde_json::Value| e["type"] == "preflight")
        .collect();
    assert_eq!(warn.len(), 1, "{text}");
    assert_eq!(warn[0]["level"], "error");
    assert!(
        warn[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("python app: no venv found"),
        "{}",
        warn[0]
    );
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("pre-flight failed"));
}

/// A uv workspace (an app and a custom package, one `.venv` at the
/// workspace root) whose project root sits below it: the workspace's
/// venv is found above the root (never past `$HOME`), and
/// `UV_PROJECT_ENVIRONMENT`, relative or absolute, names the one uv
/// uses. The plan's venv line keeps its shape.
#[test]
fn a_uv_workspace_venv_above_the_root_and_uv_project_environment_are_used() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("py-uv-workspace");
    assert!(
        std::process::Command::new("cp")
            .arg("-R")
            .arg(fixture("py-uv-workspace"))
            .arg(&ws)
            .status()
            .unwrap()
            .success()
    );
    let ws = ws.canonicalize().unwrap();
    let user_home = tmp.path().canonicalize().unwrap();
    let root = ws.join("apps/web");
    let abs = ws.join(".uv-env").display().to_string();
    for (uv_env, venv) in [
        (None, ".venv"),
        (Some(".uv-env"), ".uv-env"),
        (Some(abs.as_str()), ".uv-env"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let issei = || {
            let mut c = Command::cargo_bin("issei").unwrap();
            c.env("ISSEI_HOME", home.path());
            c
        };
        issei().arg("add").arg(&root).assert().success();
        let v = json_of(&issei().args(["list", "--json"]).assert().success());
        let slug = v[0]["slug"].as_str().unwrap().to_string();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.args(["launch", &slug, "--json"])
            .env("HOME", &user_home)
            .env("UV_PROJECT_ENVIRONMENT", uv_env.unwrap_or(""));
        let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
        let deadline = Instant::now() + Duration::from_secs(60);
        let seen = wait_all_up(&rx, &errs, deadline);
        let venv_dir = ws.join(venv);
        let info = seen
            .iter()
            .find(|e| e["type"] == "preflight" && e["level"] == "info")
            .unwrap_or_else(|| panic!("{uv_env:?}: {seen:?}"));
        assert_eq!(
            info["text"],
            format!("venv: {} (found in {})", venv_dir.display(), ws.display()),
            "{uv_env:?}"
        );
        assert!(
            !seen
                .iter()
                .any(|e| e["type"] == "preflight" && e["level"] != "info"),
            "{uv_env:?}: {seen:?}"
        );
        let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
        let pv = &planned["apps"][0]["venv"];
        assert_eq!(pv["path"], venv_dir.display().to_string(), "{planned}");
        assert_eq!(pv["source"], "found");
        assert_eq!(pv["found_in"], ws.display().to_string());
        assert!(
            seen.iter().any(|e| e["type"] == "output"
                && e["line"]
                    == format!("python={}", venv_dir.join("bin/python").display()).as_str()),
            "{uv_env:?}: {seen:?}"
        );
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        wait_exit(&mut child, deadline, "SIGTERM");
    }

    // $HOME below the workspace root: the look never goes past it, so
    // no venv, and pre-flight refuses the app (it does not start
    // through `uv run`: a pre-flight error since 5.0.0).
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei().arg("add").arg(&root).assert().success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let slug = v[0]["slug"].as_str().unwrap().to_string();
    let out = issei()
        .args(["launch", &slug, "--json"])
        .env("HOME", ws.join("apps"))
        .env("UV_PROJECT_ENVIRONMENT", "")
        .assert()
        .failure();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .any(|e| e["type"] == "preflight"
                && e["level"] == "error"
                && e["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("python app: no venv found")),
        "{text}"
    );
}

/// A venv with `bin/activate` but no `pyvenv.cfg` runs the command
/// through its script (whatever else it sets reaches the app); the
/// `app set --venv` / `--venv-activate` settings are stored, shown and
/// obeyed.
#[test]
fn an_activate_only_venv_runs_through_its_script_and_the_setting_is_stored() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("py-activate-venv");
    assert!(
        std::process::Command::new("cp")
            .arg("-R")
            .arg(fixture("py-activate-venv"))
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let repo = repo.canonicalize().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei().arg("add").arg(&repo).assert().success();
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let slug = v[0]["slug"].as_str().unwrap().to_string();
    assert_eq!(v[0]["apps"][0]["venv"], "auto", "{v}");
    assert_eq!(v[0]["apps"][0]["venv_activate"], false, "{v}");
    let launch = |extra: &[&str]| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.args(["launch", &slug, "--json"]).args(extra);
        let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
        let deadline = Instant::now() + Duration::from_secs(60);
        let seen = wait_all_up(&rx, &errs, deadline);
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        wait_exit(&mut child, deadline, "SIGTERM");
        seen
    };
    let lines_of = |seen: &[serde_json::Value]| -> Vec<String> {
        seen.iter()
            .filter(|e| e["type"] == "output")
            .filter_map(|e| e["line"].as_str().map(String::from))
            .collect()
    };
    let seen = launch(&[]);
    let lines = lines_of(&seen);
    let venv = repo.join("venv");
    assert!(
        lines.contains(&"PROBE_FROM_ACTIVATE=1".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&format!("VIRTUAL_ENV={}", venv.display())),
        "{lines:?}"
    );
    assert!(lines.contains(&"PYTHONHOME=unset".to_string()), "{lines:?}");
    let info = seen
        .iter()
        .find(|e| e["type"] == "preflight" && e["level"] == "info")
        .unwrap_or_else(|| panic!("{seen:?}"));
    assert_eq!(
        info["text"],
        format!(
            "venv: {} (found in {}), via bin/activate",
            venv.display(),
            repo.display()
        )
    );
    let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
    assert_eq!(planned["apps"][0]["venv"]["via"], "activate", "{planned}");

    // Off: no venv line, no venv in the plan (whether a `python` of the
    // machine's own then runs the probe, or pre-flight finds none, is
    // the machine's business: stop at the first of the two).
    let app = v[0]["apps"][0]["id"].as_str().unwrap().to_string();
    let out = json_of(
        &issei()
            .args(["app", "set", &slug, &app, "--venv", "off", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(out["venv"], "off", "{out}");
    let v2 = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(v2[0]["apps"][0]["venv"], "off", "{v2}");
    {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
        cmd.args(["launch", &slug, "--json", "--force"]);
        let (mut child, rx, _errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut seen: Vec<serde_json::Value> = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(line) = rx.recv_timeout(left) else {
                break;
            };
            let e: serde_json::Value = serde_json::from_str(&line).unwrap();
            let stop = e["type"] == "all_up"
                || e["type"] == "down"
                || (e["type"] == "preflight" && e["level"] == "error");
            seen.push(e);
            if stop {
                break;
            }
        }
        assert!(!seen.is_empty(), "no events");
        assert!(
            !seen
                .iter()
                .any(|e| e["type"] == "preflight" && e["level"] == "info"),
            "{seen:?}"
        );
        if let Some(planned) = seen.iter().find(|e| e["type"] == "planned") {
            assert!(planned["apps"][0]["venv"].is_null(), "{planned}");
        }
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
        wait_exit(&mut child, deadline, "SIGTERM");
    }
    // A path, with the script forced: stored, shown, obeyed.
    let out = json_of(
        &issei()
            .args([
                "app",
                "set",
                &slug,
                &app,
                "--venv",
                "venv",
                "--venv-activate",
                "on",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(out["venv"], "venv", "{out}");
    assert_eq!(out["venv_activate"], true, "{out}");
    let text = issei().args(["app", "set", &slug, &app]).assert().success();
    let text = String::from_utf8_lossy(&text.get_output().stdout).to_string();
    assert!(
        text.contains(&format!("{slug}/{app}: venv venv, via bin/activate")),
        "{text}"
    );
    let seen = launch(&[]);
    let info = seen
        .iter()
        .find(|e| e["type"] == "preflight" && e["level"] == "info")
        .unwrap_or_else(|| panic!("{seen:?}"));
    assert_eq!(
        info["text"],
        format!("venv: {} (set), via bin/activate", venv.display())
    );
    assert!(
        lines_of(&seen).contains(&"PROBE_FROM_ACTIVATE=1".to_string()),
        "{seen:?}"
    );
    // A path that is not a venv is a pre-flight error.
    issei()
        .args(["app", "set", &slug, &app, "--venv", "nowhere"])
        .assert()
        .success();
    let out = issei().args(["launch", &slug, "--json"]).assert().failure();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains("\"level\":\"error\"") && text.contains("is not a venv"),
        "{text}"
    );
}

/// The fake story server (`issei fake story`): its base URL, and the
/// child, killed on drop.
struct FakeStory {
    child: std::process::Child,
    url: String,
}

impl Drop for FakeStory {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fake_story() -> FakeStory {
    fake_story_with(&[])
}

fn fake_story_with(extra: &[&str]) -> FakeStory {
    use std::io::{BufRead, BufReader};
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .args(["fake", "story", "--port", "0"])
        .args(extra)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("fake server");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit(' ').next().unwrap().to_string();
    FakeStory {
        child,
        url: format!("http://127.0.0.1:{port}"),
    }
}

#[test]
fn token_and_settings_verbs_drive_the_work_half_without_showing_a_secret() {
    let home = tempfile::tempdir().unwrap();
    let fake = fake_story();
    let url = fake.url.clone();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    let text = |a: &assert_cmd::assert::Assert| -> String {
        String::from_utf8_lossy(&a.get_output().stdout).to_string()
    };
    // `expires in 1h 0m` becomes `59m` a second after the fetch.
    let norm = |s: String| -> String {
        let mut out = String::new();
        for line in s.lines() {
            match line.split_once("expires in ") {
                Some((head, _)) => {
                    out.push_str(head);
                    out.push_str("expires in T");
                }
                None => out.push_str(line),
            }
            out.push('\n');
        }
        out
    };
    let tokens_issued = || -> u64 {
        use std::io::{Read, Write};
        let mut c = std::net::TcpStream::connect(url.trim_start_matches("http://")).unwrap();
        write!(
            c,
            "GET /tokens HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut s = String::new();
        c.read_to_string(&mut s).unwrap();
        let body = s.rsplit("\r\n\r\n").next().unwrap();
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        v["tokens"].as_u64().unwrap()
    };

    // The first open makes the store (and says where its key is
    // sealed); after that every line on stderr is the verb's own.
    issei()
        .args(["settings", "get", "jira-url"])
        .assert()
        .success();
    // Nothing set: one line, exit 1.
    issei()
        .arg("token")
        .assert()
        .code(1)
        .stderr("issei: no token endpoint set (Settings › token: url)\n");

    // Settings by key; a secret on argv is refused (exit 2), `-` reads it.
    for (k, v) in [
        ("story-api-url", format!("{url}/story")),
        ("token-url", format!("{url}/oauth2/token")),
        ("token: client id", "fake-id".to_string()),
    ] {
        issei()
            .args(["settings", "set", k])
            .arg(&v)
            .assert()
            .success();
    }
    issei()
        .args(["settings", "set", "token-client-secret", "on-argv"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("is a secret: it comes on stdin"));
    issei()
        .args(["token", "set", "-"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("--jira"));
    issei()
        .args(["token", "set", "--client-secret", "wrong"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("never argv"));
    let out = issei()
        .args(["token", "set", "--client-secret", "-", "--json"])
        .write_stdin("fake-secret-value\n")
        .assert()
        .success();
    assert_eq!(
        json_of(&out),
        serde_json::json!({"setting": "client secret", "chars": 17})
    );
    let out = issei()
        .args(["settings", "get", "token-client-secret", "--json"])
        .assert()
        .success();
    let v = json_of(&out);
    assert_eq!(v["value"], "********", "{v}");
    assert_eq!(v["secret"], true);
    assert_eq!(v["label"], "token: client secret");
    let out = issei()
        .args(["settings", "get", "--json"])
        .assert()
        .success();
    let all = json_of(&out);
    let all = all.as_array().unwrap();
    assert!(all.iter().any(|f| f["key"] == "jira-url"), "{all:?}");
    let shown = serde_json::to_string(&all).unwrap();
    assert!(
        !shown.contains("fake-secret-value"),
        "the secret never shows"
    );
    issei()
        .args(["settings", "get", "nope"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains(
            "no setting `nope`; the keys are: ",
        ));
    issei()
        .args(["settings", "set", "jira-auth", "nonsense"])
        .assert()
        .code(1)
        .stderr("issei: jira-auth: basic or bearer\n");

    // The token: fetched once, then the store's; --refresh fetches.
    let out = issei().arg("token").assert().success();
    assert_eq!(text(&out), "token: fetched, expires in 1h 0m\n");
    let out = issei().arg("token").assert().success();
    assert_eq!(norm(text(&out)), "token: cached, expires in T\n");
    assert_eq!(tokens_issued(), 1);
    let out = issei().args(["token", "--json"]).assert().success();
    let v = json_of(&out);
    assert_eq!(v["source"], "cache");
    assert_eq!(v["endpoint_host"], url.trim_start_matches("http://"));
    assert!(v["expires_in"].as_i64().unwrap() > 3500, "{v}");
    assert!(v["expires_at"].as_i64().unwrap() > 0, "{v}");
    assert!(
        !out.get_output()
            .stdout
            .windows(10)
            .any(|w| w == b"fake-token")
    );
    let out = issei().args(["token", "--refresh"]).assert().success();
    assert_eq!(text(&out), "token: fetched, expires in 1h 0m\n");
    assert_eq!(tokens_issued(), 2);
    // --print: the bare token on stdout (a pipe here), the line on stderr.
    let out = issei().args(["token", "--print"]).assert().success();
    assert_eq!(text(&out), "fake-token\n");
    assert_eq!(
        norm(String::from_utf8_lossy(&out.get_output().stderr).to_string()),
        "token: cached, expires in T\n"
    );

    // token test: the API path, with and without a key.
    let out = issei().args(["token", "test"]).assert().success();
    assert_eq!(
        norm(text(&out)),
        format!(
            "source: the story API ({url})\ntoken: cached, expires in T\nstory: not called (give a KEY to fetch one)\n"
        )
    );
    let out = issei()
        .args(["token", "test", "PAY-9", "--json"])
        .assert()
        .success();
    let v = json_of(&out);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["source"], "api");
    assert_eq!(v["call"]["status"], 200);
    assert_eq!(v["call"]["path"], "/story");
    assert_eq!(v["found"]["key"], "PAY-9");
    assert_eq!(v["found"]["status"], "To Do");
    assert_eq!(v["token"]["source"], "cache");
    assert!(!text(&out).contains("from the fake API"), "no story text");
    let out = issei().args(["token", "test", "PAY-9"]).assert().success();
    assert_eq!(
        norm(text(&out)),
        format!(
            "source: the story API ({url})\ntoken: cached, expires in T\nPOST {host}/story → HTTP 200\nfound: PAY-9 (summary 29 chars, status To Do, type Story)\n",
            host = url.trim_start_matches("http://")
        )
    );

    // Clearing the cache drops the row; the next call fetches.
    let out = issei()
        .args(["token", "clear", "--cached"])
        .assert()
        .success();
    assert_eq!(text(&out), "cached tokens: 1 dropped\n");
    let out = issei().arg("token").assert().success();
    assert_eq!(text(&out), "token: fetched, expires in 1h 0m\n");

    // Jira directly: /myself without a key, the issue with one, 401 named.
    issei()
        .args(["settings", "set", "story-api-url", ""])
        .assert()
        .success();
    issei()
        .args(["settings", "set", "jira-url"])
        .arg(&url)
        .assert()
        .success();
    issei()
        .args(["settings", "set", "jira-user", "fake-user"])
        .assert()
        .success();
    let out = issei()
        .args(["token", "set", "--jira", "-"])
        .write_stdin("fake-jira-token")
        .assert()
        .success();
    assert_eq!(text(&out), "jira token: set (15 chars)\n");
    let out = issei().args(["token", "test"]).assert().success();
    assert_eq!(
        text(&out),
        format!(
            "source: Jira ({url})\ntoken: none needed (Jira takes work: jira token directly)\nGET {host}/rest/api/2/myself → HTTP 200\nfound: user Fake User\n",
            host = url.trim_start_matches("http://")
        )
    );
    let out = issei()
        .args(["token", "test", "PAY-3", "--json"])
        .assert()
        .success();
    let v = json_of(&out);
    assert_eq!(v["source"], "jira");
    assert_eq!(v["call"]["path"], "/rest/api/2/issue/PAY-3");
    assert_eq!(v["found"]["issue_type"], "Bug");
    assert_eq!(v["token"], serde_json::Value::Null);
    issei()
        .args(["settings", "set", "jira-auth", "bearer"])
        .assert()
        .success();
    let out = issei().args(["token", "test", "--json"]).assert().code(1);
    let v = json_of(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["call"]["status"], 401);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .starts_with("Jira refused the credentials"),
        "{v}"
    );
    issei()
        .args(["token", "test"])
        .assert()
        .code(1)
        .stderr(predicates::str::contains("Jira refused the credentials"))
        .stdout(predicates::str::contains("/rest/api/2/myself → HTTP 401"));

    // Clear everything: both secrets gone, said once each.
    let out = issei().args(["token", "clear"]).assert().success();
    assert_eq!(
        text(&out),
        "jira token: cleared\nclient secret: cleared\ncached tokens: 1 dropped\n"
    );
    let out = issei()
        .args(["token", "clear", "--json"])
        .assert()
        .success();
    assert_eq!(
        json_of(&out),
        serde_json::json!({"jira_token_cleared": false, "client_secret_cleared": false, "cached_dropped": 0})
    );
    issei()
        .args(["token", "test"])
        .assert()
        .code(1)
        .stderr("issei: no Jira token in Settings (work: jira token)\n");
}

/// A project `p` (in a temp repo) of `fake listen` services: `(id,
/// port, debug kind, after_ms)`; a debug-kind app gets the fake's
/// debugger port as its debug command.
fn debug_fixture(
    apps: &[(&str, u16, issei::model::DebugKind, u64)],
) -> (tempfile::TempDir, tempfile::TempDir) {
    use issei::model::{App, AppKind, AppRole, DebugKind, Project};
    let home = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_issei").to_string();
    let mut list = Vec::new();
    for (id, port, kind, after) in apps {
        let mut app = App::new(*id, ".", AppKind::Custom);
        app.role = AppRole::Service;
        app.default_port = Some(*port);
        app.env_target = format!("{id}.env").into();
        app.run = vec![
            bin.clone(),
            "fake".into(),
            "listen".into(),
            "{port}".into(),
            "--after".into(),
            after.to_string(),
        ];
        if *kind != DebugKind::None {
            app.debug_kind = *kind;
            app.debug = app.run.clone();
            app.debug
                .extend(["--debug-port".to_string(), "{debug_port}".to_string()]);
        }
        list.push(app);
    }
    let mut p = Project {
        id: None,
        slug: "p".into(),
        name: "p".into(),
        root: repo.path().to_path_buf(),
        apps: list,
        added_at: String::new(),
    };
    issei::db::Db::open(home.path())
        .unwrap()
        .insert_project(&mut p)
        .unwrap();
    (home, repo)
}

/// Read JSON lines from `path` until one has `type` == `until`; then
/// every line must be JSON (before that the file may still be the one
/// that was there, or have a line half written).
fn wait_file_for(path: &Path, until: &str, deadline: Instant) -> Vec<serde_json::Value> {
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let parsed: Vec<Result<serde_json::Value, _>> =
            text.lines().map(serde_json::from_str).collect();
        if parsed
            .iter()
            .any(|e| e.as_ref().is_ok_and(|e| e["type"] == until))
        {
            return text
                .lines()
                .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
                .collect();
        }
        assert!(
            Instant::now() < deadline,
            "no {until} in {}: {text}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `--debug-apps`: the named apps run in debug mode, the rest in run
/// mode, in one launch; `--events` writes the JSON lines to a 0600 file
/// while stdout keeps the text.
#[test]
fn debug_apps_mix_modes_in_one_launch_and_events_go_to_a_file() {
    use issei::model::DebugKind;
    use std::os::unix::fs::PermissionsExt;
    let (home, repo) = debug_fixture(&[
        ("svc", free_port(), DebugKind::None, 0),
        ("dbg", free_port(), DebugKind::Debugpy, 0),
    ]);
    let events = home.path().join("events.jsonl");
    // Already there, wider and full: truncated and narrowed.
    std::fs::write(&events, "old\n").unwrap();
    std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "p", "--debug-apps", "dbg", "--force", "--events"])
        .arg(&events);
    let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = wait_file_for(&events, "all_up", deadline);
    assert_eq!(
        std::fs::metadata(&events).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
    let apps = planned["apps"].as_array().unwrap();
    let svc = apps.iter().find(|a| a["app"] == "svc").unwrap();
    let dbg = apps.iter().find(|a| a["app"] == "dbg").unwrap();
    assert_eq!(
        (&svc["mode"], &svc["adapter"]),
        (&json!("run"), &json!(null))
    );
    assert_eq!(svc["debug_port"], json!(null));
    assert_eq!(
        (&dbg["mode"], &dbg["adapter"]),
        (&json!("debug"), &json!("debugpy"))
    );
    let dp = dbg["debug_port"].as_u64().expect("a debug port");
    assert!(
        dbg["argv"]
            .as_array()
            .unwrap()
            .contains(&json!(dp.to_string()))
    );
    let ready = seen
        .iter()
        .find(|e| e["type"] == "debug_ready")
        .unwrap_or_else(|| panic!("{seen:?}"));
    let lj = repo.path().join(".vscode/launch.json");
    assert_eq!(
        *ready,
        json!({"type": "debug_ready", "app": "dbg", "adapter": "debugpy",
               "port": dp, "pid": ready["pid"], "root": repo.path(),
               "cwd": repo.path(), "launch_json": lj,
               "config": "issei: dbg (local)"})
    );
    let spawned = seen
        .iter()
        .find(|e| e["type"] == "spawned" && e["app"] == "dbg")
        .unwrap();
    assert_eq!(ready["pid"], spawned["pid"]);
    let at = |t: &str| seen.iter().position(|e| e["type"] == t).unwrap();
    assert!(at("debug_ready") < at("all_up"));
    assert_eq!(
        seen.iter().filter(|e| e["type"] == "debug_ready").count(),
        1
    );
    // Only the debugged app is in launch.json.
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&lj).unwrap()).unwrap();
    assert_eq!(v["configurations"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["configurations"][0]["name"], "issei: dbg (local)");
    // stdout: the text, a line for the debugger among it.
    let mut text = Vec::new();
    while let Ok(l) = rx.recv_timeout(Duration::from_millis(300)) {
        text.push(l);
    }
    assert!(
        text.iter().any(|l| l
            == &format!(
                "issei: dbg: debugger listening on 127.0.0.1:{dp} (debugpy) (attach: \"issei: dbg (local)\" in {})",
                lj.display()
            )),
        "{text:?}; stderr: {}",
        errs.lock().unwrap()
    );
    assert!(
        !text.iter().any(|l| l.starts_with('{')),
        "no JSON on stdout without --json: {text:?}"
    );
    // Then the configuration to paste, absolute paths, one line.
    let cfg_line = text
        .iter()
        .find_map(|l| l.strip_prefix("  attach config (VS Code launch.json): "))
        .unwrap_or_else(|| panic!("{text:?}"));
    let pasted: serde_json::Value = serde_json::from_str(cfg_line).unwrap();
    let dir = repo.path().display().to_string();
    assert_eq!(
        pasted,
        json!({"name": "Attach dbg (issei)", "type": "debugpy", "request": "attach",
               "connect": {"host": "127.0.0.1", "port": dp},
               "pathMappings": [{"localRoot": dir, "remoteRoot": dir}],
               "justMyCode": false})
    );
    // `issei debug attach-config` while the run is up: the same entry.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .env("ISSEI_HOME", home.path())
        .args(["debug", "attach-config", "p", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        got,
        json!([{"app": "dbg", "adapter": "debugpy", "port": dp, "pid": ready["pid"],
                "cwd": repo.path(), "listening": true, "config": pasted,
                "vscode": null}])
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .env("ISSEI_HOME", home.path())
        .args(["debug", "attach-config", "p", "dbg"])
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.starts_with(&format!("dbg: debugpy on 127.0.0.1:{dp}\n")),
        "{shown}"
    );
    assert!(
        shown.contains("// paste into .vscode/launch.json \"configurations\""),
        "{shown}"
    );
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = wait_exit(&mut child, deadline, "SIGTERM");
    assert!(status.success(), "{status:?}; {}", errs.lock().unwrap());
    let all = wait_file_for(&events, "down", deadline);
    assert!(
        all.iter()
            .any(|e| e["type"] == "stopping" && e["signal"] == "SIGTERM")
    );
    assert!(
        !std::fs::read_to_string(&events)
            .unwrap()
            .lines()
            .any(|l| l == "old")
    );
    // The run is down: nothing to attach to, exit 1, one line.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_issei"))
        .env("ISSEI_HOME", home.path())
        .args(["debug", "attach-config", "p"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no debug run of `p` is up"), "{err}");
}

#[test]
fn debug_apps_names_known_apps_and_never_goes_with_debug_or_test_mode() {
    use issei::model::DebugKind;
    let (home, _repo) = debug_fixture(&[("svc", free_port(), DebugKind::Debugpy, 0)]);
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    for (args, says) in [
        (
            vec!["--debug-apps", "nope"],
            "--debug-apps: no app `nope` in this launch (its apps: svc)",
        ),
        (vec!["--debug-apps", "p/svc"], "no app `p/svc`"),
        (
            vec!["--debug-apps", "svc", "--mode", "debug"],
            "not with --mode debug",
        ),
        (
            vec!["--debug-apps", "svc", "--mode", "test"],
            "not with --mode debug",
        ),
    ] {
        let out = issei()
            .args(["launch", "p", "--force", "--json"])
            .args(&args)
            .assert()
            .failure();
        assert_eq!(out.get_output().status.code(), Some(2), "{args:?}");
        let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
        assert!(err.contains(says), "{args:?}: {err}");
        assert!(
            out.get_output().stdout.is_empty(),
            "nothing starts: {args:?}"
        );
    }
}

/// `app set --run/--debug` take one shell-style line each; `--json`
/// shows both, and a debugpy command sets the adapter of an app that
/// had none.
#[test]
fn app_set_takes_the_run_and_debug_commands() {
    let (home, _repo, _port) = launch_fixture();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    let v = json_of(
        &issei()
            .args([
                "app",
                "set",
                "p",
                "svc",
                "--run",
                "python \"my server.py\" --port {port}",
                "--debug",
                "python -m debugpy --listen 127.0.0.1:{debug_port} 'my server.py' --port {port}",
                "--json",
            ])
            .assert()
            .success(),
    );
    assert_eq!(
        v["run"],
        json!(["python", "my server.py", "--port", "{port}"])
    );
    assert_eq!(
        v["debug"],
        json!([
            "python",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:{debug_port}",
            "my server.py",
            "--port",
            "{port}"
        ])
    );
    let list = json_of(&issei().args(["list", "--json"]).assert().success());
    assert_eq!(list[0]["apps"][0]["debug_kind"], "debugpy", "{list}");
    assert_eq!(list[0]["apps"][0]["run"], v["run"]);
    // `''` clears the debug command; an empty run is a usage error.
    let v = json_of(
        &issei()
            .args(["app", "set", "p", "svc", "--debug", "", "--json"])
            .assert()
            .success(),
    );
    assert_eq!(v["debug"], json!([]));
    let out = issei()
        .args(["app", "set", "p", "svc", "--run", "  "])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(2));
}

/// At plan time: a Python app with no debug command gets one derived
/// from its run command (debugpy, a port, frozen modules off; the
/// venv's own debugpy, no uv); an app nothing can be derived from is a
/// pre-flight error, never a run without the debugger; `uv run` gets
/// `--no-sync`. The stored commands stay as they were.
#[test]
fn debug_commands_are_derived_and_rewritten_and_uv_never_syncs() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("py-uv-debugpy");
    assert!(
        std::process::Command::new("cp")
            .arg("-R")
            .arg(fixture("py-uv-debugpy"))
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let repo = repo.canonicalize().unwrap();
    // A stand-in `uv` in the venv's bin (first on the app's PATH): it
    // says how it was called.
    let uv = repo.join(".venv/bin/uv");
    std::fs::write(&uv, "#!/bin/sh\necho \"uv $*\"\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path());
        c
    };
    issei().arg("add").arg(&repo).assert().success();
    let slug = json_of(&issei().args(["list", "--json"]).assert().success())[0]["slug"]
        .as_str()
        .unwrap()
        .to_string();
    {
        use issei::model::{App, AppKind, AppRole};
        let db = issei::db::Db::open(home.path()).unwrap();
        let pid = db.get_project(&slug).unwrap().unwrap().id.unwrap();
        for (id, run) in [
            ("tool", vec!["python", "server.py"]),
            ("sync", vec!["uv", "run", "python", "x.py"]),
            ("plain", vec!["sh", "-c", "true"]),
        ] {
            let mut a = App::new(id, ".", AppKind::Custom);
            a.role = AppRole::Task;
            a.run = run.iter().map(|s| s.to_string()).collect();
            db.insert_app(pid, &mut a).unwrap();
        }
    }
    // Nothing to derive: a pre-flight error, exit 1, nothing started.
    let out = issei()
        .args([
            "launch",
            &slug,
            "--apps",
            "plain",
            "--debug-apps",
            "plain",
            "--json",
            "--force",
        ])
        .assert()
        .failure();
    assert_eq!(out.get_output().status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        lines.iter().any(|e| e["type"] == "preflight"
            && e["level"] == "error"
            && e["text"]
                == format!(
                    "no debug command for plain; set one: issei app set {slug} plain --debug '<cmd>'"
                )),
        "{stdout}"
    );
    assert!(!lines.iter().any(|e| e["type"] == "planned"), "{stdout}");
    // Derived: `python server.py` under the venv's debugpy; the other
    // app runs, through uv that never syncs.
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args([
        "launch",
        &slug,
        "--apps",
        "tool,sync",
        "--debug-apps",
        "tool",
        "--json",
    ]);
    let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = wait_all_up(&rx, &errs, deadline);
    assert!(
        !seen
            .iter()
            .any(|e| e["type"] == "preflight" && e["level"] != "info"),
        "{seen:?}"
    );
    let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
    let tool = &planned["apps"][0];
    let dp = tool["debug_port"]
        .as_u64()
        .expect("a port for a derived command");
    assert_eq!(
        (&tool["app"], &tool["mode"], &tool["adapter"]),
        (&json!("tool"), &json!("debug"), &json!("debugpy"))
    );
    assert_eq!(
        tool["argv"],
        json!([
            "python",
            "-Xfrozen_modules=off",
            "-m",
            "debugpy",
            "--listen",
            format!("127.0.0.1:{dp}"),
            "server.py"
        ])
    );
    let sync = &planned["apps"][1];
    assert_eq!(sync["mode"], "run");
    assert_eq!(
        sync["argv"],
        json!(["uv", "run", "--no-sync", "python", "x.py"])
    );
    assert!(
        seen.iter().any(|e| e["type"] == "output"
            && e["app"] == "sync"
            && e["line"] == "uv run --no-sync python x.py"),
        "{seen:?}"
    );
    // The stand-in python exits 0 at once: its debugger was never seen,
    // which is said, and the run goes on (a task that finished).
    assert!(
        seen.iter()
            .any(|e| e["type"] == "debug_fail" && e["app"] == "tool"),
        "{seen:?}"
    );
    assert!(!seen.iter().any(|e| e["type"] == "fail"), "{seen:?}");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    wait_exit(&mut child, deadline, "SIGTERM");
    // The store is untouched.
    let v = json_of(&issei().args(["list", "--json"]).assert().success());
    let apps = v[0]["apps"].as_array().unwrap();
    let get = |id: &str| apps.iter().find(|a| a["id"] == id).unwrap().clone();
    assert_eq!(get("tool")["debug"], json!([]));
    assert_eq!(get("sync")["run"], json!(["uv", "run", "python", "x.py"]));
}

/// A run profile starts in its order (not the project's), each app once
/// the one before it is up.
#[test]
fn a_profile_starts_in_its_order_each_app_after_the_one_before_is_up() {
    use issei::model::DebugKind;
    // The project lists `b` first; the profile says `a` then `b`, and
    // `a` takes a while to open its port.
    let (home, _repo) = debug_fixture(&[
        ("b", free_port(), DebugKind::None, 0),
        ("a", free_port(), DebugKind::None, 1200),
    ]);
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["profile", "save", "ord", "p", "--apps", "a,b"])
        .assert()
        .success();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "--profile", "ord", "--json", "--force"]);
    let (mut child, rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = wait_all_up(&rx, &errs, deadline);
    let planned = seen.iter().find(|e| e["type"] == "planned").unwrap();
    let order: Vec<&str> = planned["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["app"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["a", "b"]);
    let at = |t: &str, app: &str| {
        seen.iter()
            .position(|e| e["type"] == t && e["app"] == app)
            .unwrap_or_else(|| panic!("no {t} {app}: {seen:?}"))
    };
    assert!(at("up", "a") < at("spawned", "b"), "{seen:?}");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    wait_exit(&mut child, deadline, "SIGTERM");
}

/// `story find` against the fake Jira, as Server and as Cloud: keys in
/// any case, `@me`, `@user` (username, email, account id), open only
/// unless `--all`, `stored` set for a story the store has, and the exit
/// codes (3 no token / refused, 1 not found, 2 usage).
#[test]
fn story_find_looks_issues_up_by_key_and_assignee_without_storing() {
    for cloud in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let fake = if cloud {
            fake_story_with(&["--cloud"])
        } else {
            fake_story()
        };
        let url = fake.url.clone();
        let issei = || {
            let mut c = Command::cargo_bin("issei").unwrap();
            c.env("ISSEI_HOME", home.path());
            c
        };
        let keys = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|r| r["key"].as_str().unwrap().to_string())
                .collect()
        };
        // No Jira at all: exit 3, and nothing on stdout.
        issei()
            .args(["story", "find", "@me", "--json"])
            .assert()
            .code(3)
            .stdout("")
            .stderr(predicates::str::contains("no Jira URL"));
        issei()
            .args(["settings", "set", "jira-url"])
            .arg(&url)
            .assert()
            .success();
        issei()
            .args(["story", "find", "pay-1"])
            .assert()
            .code(3)
            .stderr(predicates::str::contains("no Jira token"));
        issei()
            .args(["settings", "set", "jira-user", "fake-user"])
            .assert()
            .success();
        issei()
            .args(["token", "set", "--jira", "-"])
            .write_stdin("fake-jira-token")
            .assert()
            .success();
        // Usage: not a key, an @ with nothing after it.
        for bad in ["2134", "@", "proj 21"] {
            issei().args(["story", "find", bad]).assert().code(2);
        }

        // A key in any case: one row, every field.
        let v = json_of(
            &issei()
                .args(["story", "find", "pr_x9-21", "--json"])
                .assert()
                .success(),
        );
        assert_eq!(
            v,
            serde_json::json!([{
                "key": "PR_X9-21",
                "summary": "Story PR_X9-21 from the fake Jira",
                "status": "In Progress",
                "type": "Bug",
                "assignee": "Fake User",
                "updated": "2026-11-10T09:00:00Z",
                "url": format!("{url}/browse/PR_X9-21"),
                "stored": false
            }])
        );
        issei()
            .args(["story", "find", "nope-1", "--json"])
            .assert()
            .code(1)
            .stdout("")
            .stderr(predicates::str::contains("no issue NOPE-1"));

        // @me: open issues, newest updated first; --all adds the done one.
        let v = json_of(
            &issei()
                .args(["story", "find", "@me", "--json"])
                .assert()
                .success(),
        );
        assert_eq!(keys(&v), ["PAY-4", "PAY-1"], "cloud={cloud}");
        let v = json_of(
            &issei()
                .args(["story", "find", "@me", "--all", "--json"])
                .assert()
                .success(),
        );
        assert_eq!(keys(&v), ["PAY-4", "PAY-2", "PAY-1"], "cloud={cloud}");

        // @user by name, by email, and (Cloud) by account id.
        let mut whos = vec!["@sam", "@SAM@example.com"];
        if cloud {
            whos.push("@712020:0e6c5b7a-sam");
        }
        for who in whos {
            let v = json_of(
                &issei()
                    .args(["story", "find", who, "--json"])
                    .assert()
                    .success(),
            );
            assert_eq!(keys(&v), ["PAY-3"], "{who} cloud={cloud}");
            assert_eq!(v[0]["assignee"], "Sam Lee");
            assert_eq!(v[0]["status"], "To Do");
        }
        // An unknown user is not found; Server says so in Jira's words.
        issei()
            .args(["story", "find", "@nobody", "--json"])
            .assert()
            .code(1)
            .stdout("");
        // Two users match a fragment and neither exactly: not found, named.
        if cloud {
            issei()
                .args(["story", "find", "@example.com"])
                .assert()
                .code(1)
                .stderr(predicates::str::contains("2 Jira users match"));
        }

        // A story in the store is `stored`; find stored nothing itself.
        issei()
            .args(["story", "add", "pay-1"])
            .assert()
            .success()
            .stdout(predicates::str::contains(
                "PAY-1: Story PAY-1 from the fake Jira",
            ));
        let v = json_of(
            &issei()
                .args(["story", "find", "@me", "--json"])
                .assert()
                .success(),
        );
        assert_eq!(v[0]["stored"], false);
        assert_eq!(v[1]["stored"], true);
        let v = json_of(&issei().args(["story", "list", "--json"]).assert().success());
        assert_eq!(keys(&v), ["PAY-1"]);
        let out = issei().args(["story", "find", "@me"]).assert().success();
        let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
        assert!(
            text.lines().nth(1).unwrap().starts_with("PAY-1 ")
                && text
                    .lines()
                    .nth(1)
                    .unwrap()
                    .ends_with("Fake User  (stored)"),
            "{text}"
        );

        // Refused credentials: exit 3.
        issei()
            .args(["token", "set", "--jira", "-"])
            .write_stdin("wrong")
            .assert()
            .success();
        issei()
            .args(["story", "find", "@me", "--json"])
            .assert()
            .code(3)
            .stderr(predicates::str::contains("Jira refused the credentials"));
    }
}

/// A copy of the `vscode-mono` fixture (a node app at the root and a
/// `.vscode/launch.json` of invented configs) under `dir/name`.
fn vscode_fixture(dir: &Path, name: &str) -> std::path::PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let t = to.join(e.file_name());
            if e.path().is_dir() {
                copy(&e.path(), &t);
            } else {
                std::fs::copy(e.path(), t).unwrap();
            }
        }
    }
    let repo = dir.join(name);
    copy(&fixture("vscode-mono"), &repo);
    repo
}

#[test]
fn onboard_vscode_chooses_launch_configs() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let onboard = |repo: &Path, extra: &[&str]| {
        let mut cmd = Command::cargo_bin("issei").unwrap();
        cmd.env("ISSEI_HOME", home.path())
            .arg("onboard")
            .arg(repo)
            .args(["--no-github", "--no-gitops"])
            .args(extra)
            .write_stdin("");
        cmd.assert()
    };
    let apps_of = |slug: &str| -> Vec<String> {
        let db = issei::db::Db::open(home.path()).unwrap();
        db.get_project(slug)
            .unwrap()
            .unwrap()
            .apps
            .into_iter()
            .map(|a| a.app_id)
            .collect()
    };

    // The default, as JSON: a stable `vscode` field, keys and no value.
    let repo = vscode_fixture(&tmp, "dflt");
    let before = std::fs::read(repo.join(".vscode/launch.json")).unwrap();
    let out = onboard(&repo, &["--json"]).success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(!text.contains("fake-"), "a value in the report: {text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let vs = v["vscode"].as_array().unwrap();
    assert_eq!(vs.len(), 5, "{text}");
    let row = |name: &str| vs.iter().find(|r| r["name"] == name).unwrap().clone();
    assert_eq!(
        row("Gadget worker"),
        json!({
            "name": "Gadget worker",
            "type": "debugpy",
            "file": ".vscode/launch.json",
            "dir": "worker",
            "command": "python run.py --port 8211",
            "app_id": "gadget-worker",
            "onboarded": true,
            "reason": null,
            "env_keys": ["GADGET_QUEUE", "GADGET_SECRET_KEY"],
        })
    );
    assert_eq!(row("Widget web")["onboarded"], false, "an app sits there");
    assert_eq!(
        row("Attach gadget")["reason"],
        "attach only, nothing to run"
    );
    assert_eq!(row("Attach gadget")["app_id"], serde_json::Value::Null);
    assert_eq!(
        apps_of("dflt"),
        vec!["widget-web", "gadget-worker", "sprocket-tool"]
    );
    assert_eq!(
        std::fs::read(repo.join(".vscode/launch.json")).unwrap(),
        before,
        "the launch.json is left as it was"
    );

    // all / none / names, in text.
    let repo = vscode_fixture(&tmp, "every");
    let out = onboard(&repo, &["--vscode", "all"]).success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        text.contains(
            "VS Code launch configs: 5 found in .vscode/launch.json, 2 onboarded as apps"
        ),
        "{text}"
    );
    // One program is one app (6.0.0): it runs widget-web's program.
    assert!(
        text.contains(
            "[x] Widget web (node) in .: node src/index.js  → widget-web's debug setup (the same program: one app)"
        ),
        "{text}"
    );
    assert!(
        text.contains(" -  Current file (debugpy): needs the open file (${file})"),
        "{text}"
    );
    assert_eq!(
        apps_of("every"),
        vec!["widget-web", "gadget-worker", "sprocket-tool"]
    );
    {
        let db = issei::db::Db::open(home.path()).unwrap();
        let p = db.get_project("every").unwrap().unwrap();
        let web = p.apps.iter().find(|a| a.app_id == "widget-web").unwrap();
        assert_eq!(web.debug_from.as_deref(), Some("Widget web"));
        assert_eq!(web.debug_kind, issei::model::DebugKind::Node);
        assert_eq!(web.run, ["npm", "run", "dev"], "its own run command kept");
    }
    let repo = vscode_fixture(&tmp, "nothing");
    onboard(&repo, &["--vscode", "none"]).success();
    assert_eq!(apps_of("nothing"), vec!["widget-web"]);
    let repo = vscode_fixture(&tmp, "named");
    onboard(&repo, &["--vscode", "sprocket tool, Widget web"]).success();
    assert_eq!(apps_of("named"), vec!["widget-web", "sprocket-tool"]);

    // A name not there, or one that cannot run: a usage error, nothing
    // stored.
    let repo = vscode_fixture(&tmp, "bad");
    onboard(&repo, &["--vscode", "Nope"])
        .code(2)
        .stderr(predicates::str::contains(
            "--vscode: no launch config `Nope` (found: Widget web, Gadget worker",
        ));
    onboard(&repo, &["--vscode", "Attach gadget"])
        .code(2)
        .stderr(predicates::str::contains(
            "`Attach gadget` cannot run: attach only, nothing to run",
        ));
    let db = issei::db::Db::open(home.path()).unwrap();
    assert!(db.get_project("bad").unwrap().is_none());
}

/// `add` asks nothing, so it lists the launch configs and takes none.
#[test]
fn add_lists_launch_configs_and_takes_none() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let repo = vscode_fixture(&tmp, "add");
    let out = Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .arg("add")
        .arg(&repo)
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("Gadget worker"), "{text}");
    assert!(text.contains("0 onboarded as apps"), "{text}");
    assert!(text.contains("--vscode"), "{text}");
    let db = issei::db::Db::open(home.path()).unwrap();
    let slug = db.list_projects().unwrap()[0].slug.clone();
    let apps: Vec<String> = db
        .get_project(&slug)
        .unwrap()
        .unwrap()
        .apps
        .into_iter()
        .map(|a| a.app_id)
        .collect();
    assert_eq!(apps, ["widget-web"]);
}

// ---------------------------------------------------------------------
// The contract the Pluck -> Ply -> Kludge debug chain holds Issei to
// (docs/plans/issei-env-edit-and-project-layout.md, "The contract"):
// the events file (mode 0600, JSON lines, `planned`, `debug_ready`,
// `debug_fail`, `fail`, `down` and their fields), and the fields Pluck
// reads from `list --json` and `profile list --json`. Where Pluck's own
// sources are in the tree (the monorepo), its hand-written fixtures and
// its parser's field names are read too, so a rename on either side
// fails here; a standalone clone checks the names written below.
// ---------------------------------------------------------------------

/// Pluck's source folder for its sources, when this clone has it.
fn pluck_sources() -> Option<std::path::PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pluck/src/sources");
    p.join("issei/parse.rs").is_file().then_some(p)
}

/// The field names of `pub struct <name> { … }` in Rust source (`pub
/// field:` lines, in order).
fn struct_fields(src: &str, name: &str) -> Vec<String> {
    let start = src
        .find(&format!("pub struct {name} {{"))
        .unwrap_or_else(|| panic!("no struct {name} in Pluck's parser"));
    let body = &src[start..];
    let end = body.find("\n}").unwrap();
    body[..end]
        .lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("pub ")?;
            let (field, _) = rest.split_once(':')?;
            (!field.contains(' ')).then(|| field.to_string())
        })
        .collect()
}

/// The keys of a JSON object.
fn keys_of(v: &serde_json::Value) -> std::collections::BTreeSet<String> {
    v.as_object()
        .unwrap_or_else(|| panic!("not an object: {v}"))
        .keys()
        .cloned()
        .collect()
}

type KeySet = std::collections::BTreeSet<String>;

/// Every key Pluck's hand-written `launch --events` fixtures
/// (`testdata/issei-*events*.jsonl`) give an event of `kind` (and, for
/// `planned`, its apps): what Pluck was written against.
fn pluck_fixture_keys(kind: &str) -> Option<(KeySet, KeySet)> {
    let dir = pluck_sources()?.join("testdata");
    let mut top = KeySet::new();
    let mut apps = KeySet::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with("issei-") && name.contains("events") && name.ends_with(".jsonl")) {
            continue;
        }
        for l in std::fs::read_to_string(e.path()).unwrap().lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
                continue;
            };
            if v["type"] != kind {
                continue;
            }
            top.extend(keys_of(&v));
            for a in v["apps"].as_array().into_iter().flatten() {
                apps.extend(keys_of(a));
            }
        }
    }
    Some((top, apps))
}

fn key_set(keys: &[&str]) -> KeySet {
    keys.iter().map(|s| s.to_string()).collect()
}

/// Give the store at `home` a debugpy port base of its own (a run of
/// [`free_port`]s no other test gets), so launches in tests running at
/// the same time never pick the same debug port.
fn own_debug_ports(home: &Path) {
    let base = free_port();
    for _ in 0..7 {
        free_port();
    }
    for (k, v) in [
        ("python-debug-port-base", base.to_string()),
        ("debug-port-span", "8".to_string()),
    ] {
        Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home)
            .args(["settings", "set", k, &v])
            .assert()
            .success();
    }
}

/// The events of one kind in `seen`.
fn of<'a>(seen: &'a [serde_json::Value], kind: &str) -> Vec<&'a serde_json::Value> {
    seen.iter().filter(|e| e["type"] == kind).collect()
}

#[test]
fn the_debug_chain_contract_events_and_list_fields_hold() {
    use issei::model::{AppRole, DebugKind};
    use std::os::unix::fs::PermissionsExt;

    // 1. A debug launch: `planned`, `debug_ready`, then `down`.
    let (home, repo) = debug_fixture(&[
        ("svc", free_port(), DebugKind::None, 0),
        ("dbg", free_port(), DebugKind::Debugpy, 0),
    ]);
    own_debug_ports(home.path());
    let events = home.path().join("events.jsonl");
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "p", "--debug-apps", "dbg", "--force", "--events"])
        .arg(&events);
    let (mut child, _rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    wait_file_for(&events, "all_up", deadline);
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = wait_exit(&mut child, deadline, "SIGTERM");
    assert!(status.success(), "{status:?}; {}", errs.lock().unwrap());
    let seen = wait_file_for(&events, "down", deadline);
    assert_eq!(
        std::fs::metadata(&events).unwrap().permissions().mode() & 0o777,
        0o600,
        "the events file is 0600"
    );
    for l in std::fs::read_to_string(&events).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(l).unwrap();
        assert!(v["type"].is_string(), "one JSON object with a type: {l}");
    }
    let planned = of(&seen, "planned");
    assert_eq!(planned.len(), 1);
    assert_eq!(keys_of(planned[0]), key_set(&["type", "apps"]));
    for a in planned[0]["apps"].as_array().unwrap() {
        assert_eq!(
            keys_of(a),
            key_set(&[
                "app",
                "kind",
                "role",
                "port",
                "debug_port",
                "argv",
                "venv",
                "mode",
                "adapter"
            ])
        );
        assert!(a["app"].is_string() && a["mode"].is_string());
        assert!(a["adapter"].is_null() || a["adapter"].is_string());
    }
    let dbg = planned[0]["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["app"] == "dbg")
        .unwrap();
    assert_eq!(
        (&dbg["mode"], &dbg["adapter"]),
        (&json!("debug"), &json!("debugpy"))
    );
    let ready = of(&seen, "debug_ready");
    assert_eq!(ready.len(), 1, "{seen:?}");
    // 6.0.0: `entry` (the program's file) is added only when known.
    let mut ready_keys = keys_of(ready[0]);
    if ready_keys.remove("entry") {
        assert!(ready[0]["entry"].is_string(), "{}", ready[0]);
    }
    assert_eq!(
        ready_keys,
        key_set(&[
            "type",
            "app",
            "adapter",
            "port",
            "pid",
            "root",
            "cwd",
            "launch_json",
            "config"
        ])
    );
    assert_eq!(ready[0]["app"], "dbg");
    assert!(
        ["debugpy", "node"].contains(&ready[0]["adapter"].as_str().unwrap()),
        "an adapter name Kludge knows"
    );
    assert!(ready[0]["port"].is_u64());
    assert_eq!(ready[0]["cwd"], json!(repo.path()));
    let down = of(&seen, "down");
    assert_eq!(down.len(), 1);
    assert_eq!(keys_of(down[0]), key_set(&["type", "restored", "errors"]));

    // 2. A failing launch: a debugged task that ends before its
    // debugger is seen (`debug_fail`), a service that exits (`fail`).
    let bin = env!("CARGO_BIN_EXE_issei").to_string();
    let (home2, _repo2) = debug_fixture(&[
        ("job", free_port(), DebugKind::Debugpy, 0),
        ("bad", free_port(), DebugKind::None, 0),
    ]);
    own_debug_ports(home2.path());
    {
        let db = issei::db::Db::open(home2.path()).unwrap();
        let mut p = db.get_project("p").unwrap().unwrap();
        for a in &mut p.apps {
            if a.app_id == "job" {
                a.role = AppRole::Task;
                a.debug = vec![bin.clone(), "fake".into(), "exit".into(), "0".into()];
            } else {
                a.run = vec![
                    bin.clone(),
                    "fake".into(),
                    "exit".into(),
                    "3".into(),
                    "--after".into(),
                    "1500".into(),
                ];
            }
            db.update_app(a).unwrap();
        }
    }
    let events2 = home2.path().join("events.jsonl");
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "p", "--debug-apps", "job", "--force", "--events"])
        .arg(&events2);
    let (mut child, _rx, errs, _stop, _reader) = spawn_launch_with(home2.path(), cmd);
    let seen2 = wait_file_for(&events2, "down", Instant::now() + Duration::from_secs(60));
    let status = wait_exit(
        &mut child,
        Instant::now() + Duration::from_secs(30),
        "a fail",
    );
    assert_eq!(status.code(), Some(1), "{}", errs.lock().unwrap());
    let dfail = of(&seen2, "debug_fail");
    assert_eq!(dfail.len(), 1, "{seen2:?}");
    assert_eq!(
        keys_of(dfail[0]),
        key_set(&["type", "app", "adapter", "port", "reason"])
    );
    assert_eq!(dfail[0]["app"], "job");
    assert!(dfail[0]["reason"].is_string());
    let fail = of(&seen2, "fail");
    assert!(!fail.is_empty(), "{seen2:?}");
    for f in &fail {
        // `type`, `app`, `reason` as ever; since 5.0.0 one added field,
        // `tail` (the app's own last lines), when the app printed any.
        let mut keys = keys_of(f);
        if keys.remove("tail") {
            assert!(
                f["tail"]
                    .as_array()
                    .is_some_and(|t| !t.is_empty() && t.iter().all(|l| l.is_string())),
                "{f}"
            );
        }
        assert_eq!(keys, key_set(&["type", "app", "reason"]));
        assert!(f["app"].is_string() && f["reason"].is_string());
    }

    // 3. What Pluck's own fixtures give each event: never a field Issei
    // does not write.
    if pluck_sources().is_some() {
        let real: Vec<&serde_json::Value> = seen.iter().chain(seen2.iter()).collect();
        for kind in ["planned", "debug_ready", "debug_fail", "fail", "down"] {
            let (top, apps) = pluck_fixture_keys(kind).unwrap();
            let ours: KeySet = real
                .iter()
                .filter(|e| e["type"] == kind)
                .flat_map(|e| keys_of(e))
                .collect();
            let missing: Vec<&String> = top.difference(&ours).collect();
            assert!(
                missing.is_empty(),
                "Pluck's fixtures give `{kind}` {missing:?}, Issei does not"
            );
            let our_apps: KeySet = real
                .iter()
                .filter(|e| e["type"] == kind)
                .flat_map(|e| e["apps"].as_array().cloned().unwrap_or_default())
                .flat_map(|a| keys_of(&a))
                .collect();
            let missing: Vec<&String> = apps.difference(&our_apps).collect();
            assert!(
                missing.is_empty(),
                "Pluck's fixtures give `{kind}.apps[]` {missing:?}, Issei does not"
            );
        }
    } else {
        eprintln!("no Pluck sources beside issei: its fixtures not compared");
    }

    // 4. `list --json` and `profile list --json`: every field Pluck
    // reads (its parser's struct fields when its sources are here).
    let issei = |args: &[&str]| {
        let out = Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args(args)
            .assert()
            .success();
        json_of(&out)
    };
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["profile", "save", "both", "p", "--mode", "debug"])
        .assert()
        .success();
    let written = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let (project_f, app_f, profile_f) = match pluck_sources() {
        Some(dir) => {
            let src = std::fs::read_to_string(dir.join("issei/parse.rs")).unwrap();
            (
                struct_fields(&src, "Project"),
                struct_fields(&src, "App"),
                struct_fields(&src, "Profile"),
            )
        }
        None => (
            written(&["slug", "name", "root", "apps"]),
            written(&[
                "id",
                "dir",
                "kind",
                "role",
                "enabled",
                "env_target",
                "sample",
                "port_key",
                "ports",
                "run",
                "test",
                "debug",
                "debug_pre",
                "debug_kind",
                "debug_program",
                "required_keys",
                "env_policy",
                "env_policy_effective",
                "venv",
                "venv_activate",
            ]),
            written(&["name", "env", "mode", "apps", "default"]),
        ),
    };
    assert!(app_f.contains(&"debug_kind".to_string()), "{app_f:?}");
    let list = issei(&["list", "--json"]);
    for p in list.as_array().unwrap() {
        let have = keys_of(p);
        for f in &project_f {
            assert!(have.contains(f), "list --json: a project has no `{f}`: {p}");
        }
        for a in p["apps"].as_array().unwrap() {
            let have = keys_of(a);
            for f in &app_f {
                assert!(have.contains(f), "list --json: an app has no `{f}`: {a}");
            }
        }
    }
    let profiles = issei(&["profile", "list", "--json"]);
    assert!(!profiles.as_array().unwrap().is_empty());
    for p in profiles.as_array().unwrap() {
        let have = keys_of(p);
        for f in &profile_f {
            assert!(
                have.contains(f),
                "profile list --json: a profile has no `{f}`: {p}"
            );
        }
    }
}

/// A profile across two projects, debugged: each app's `debug_ready`
/// carries its own project's folder as `cwd` (what Kludge roots that
/// app's workspace at).
#[test]
fn a_profile_across_two_projects_reports_each_app_s_own_cwd() {
    use issei::model::{App, AppKind, AppRole, DebugKind, Project};
    let home = tempfile::tempdir().unwrap();
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_issei").to_string();
    {
        let db = issei::db::Db::open(home.path()).unwrap();
        for (slug, id, root) in [("one", "api", one.path()), ("two", "web", two.path())] {
            let mut app = App::new(id, ".", AppKind::Custom);
            app.role = AppRole::Service;
            app.default_port = Some(free_port());
            app.env_target = format!("{id}.env").into();
            app.run = vec![bin.clone(), "fake".into(), "listen".into(), "{port}".into()];
            app.debug_kind = DebugKind::Debugpy;
            app.debug = app.run.clone();
            app.debug
                .extend(["--debug-port".to_string(), "{debug_port}".to_string()]);
            let mut p = Project {
                id: None,
                slug: slug.into(),
                name: slug.into(),
                root: root.to_path_buf(),
                apps: vec![app],
                added_at: String::new(),
            };
            db.insert_project(&mut p).unwrap();
        }
    }
    Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["profile", "save", "both", "one", "two", "--mode", "debug"])
        .assert()
        .success();
    own_debug_ports(home.path());
    let events = home.path().join("events.jsonl");
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_issei"));
    cmd.args(["launch", "--profile", "both", "--force", "--events"])
        .arg(&events);
    let (mut child, _rx, errs, _stop, _reader) = spawn_launch_with(home.path(), cmd);
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = wait_file_for(&events, "all_up", deadline);
    let ready = of(&seen, "debug_ready");
    assert_eq!(ready.len(), 2, "{seen:?}; {}", errs.lock().unwrap());
    let cwd = |app: &str| {
        ready
            .iter()
            .find(|e| e["app"] == app)
            .unwrap_or_else(|| panic!("no debug_ready for {app}: {seen:?}"))["cwd"]
            .clone()
    };
    assert_eq!(cwd("one/api"), json!(one.path()));
    assert_eq!(cwd("two/web"), json!(two.path()));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    wait_exit(&mut child, deadline, "SIGTERM");
    wait_file_for(&events, "down", deadline);
}

/// F-1 (6.0.0): `settings get editor-is-a-terminal-app --json` is the
/// effective value, `auto` while it is decided from the command; a set
/// value wins; `auto` unsets. Pluck reads exactly this.
#[test]
fn the_terminal_setting_is_decided_from_the_editor_until_set() {
    let home = tempfile::tempdir().unwrap();
    let issei = || {
        let mut c = Command::cargo_bin("issei").unwrap();
        c.env("ISSEI_HOME", home.path())
            .env_remove("VISUAL")
            .env_remove("EDITOR");
        c
    };
    let get = || {
        let out = issei()
            .args(["settings", "get", "editor-is-a-terminal-app", "--json"])
            .assert()
            .success();
        let v = json_of(&out);
        (
            v["value"].as_str().unwrap_or("?").to_string(),
            v["auto"].as_bool(),
        )
    };
    let set = |k: &str, v: &str| {
        issei().args(["settings", "set", k, v]).assert().success();
    };
    set("editor-command", "nvim");
    assert_eq!(get(), ("true".into(), Some(true)));
    set("editor-command", "code");
    assert_eq!(get(), ("false".into(), Some(true)));
    set("editor-command", "some-new-editor");
    assert_eq!(get(), ("true".into(), Some(true)), "unknown: terminal");
    set("editor-is-a-terminal-app", "false");
    assert_eq!(get(), ("false".into(), Some(false)));
    set("editor-command", "nvim");
    assert_eq!(get(), ("false".into(), Some(false)), "a set false wins");
    set("editor-is-a-terminal-app", "auto");
    assert_eq!(get(), ("true".into(), Some(true)));
}

/// `issei keys --json`: one JSON value, schema 1, every row of the key
/// tables (the help the TUI shows); `--tsv` the same rows; a query
/// narrows; nothing matching is exit 1. Nothing is written to the store
/// folder.
#[test]
fn keys_prints_every_row_of_the_tables() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .arg("keys")
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["--json"]);
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["product"], "issei");
    let rows = v["keys"].as_array().unwrap();
    let help = issei::tui::keys::help();
    assert_eq!(rows.len(), help.rows().len());
    for t in issei::tui::keys::all() {
        for r in t.rows() {
            assert!(
                rows.iter()
                    .any(|x| x["topic"] == t.here && x["keys"] == r.keys && x["what"] == r.full),
                "{}: {}",
                t.here,
                r.keys
            );
        }
    }
    let tsv = run(&["--tsv"]);
    assert!(tsv.status.success());
    let text = String::from_utf8(tsv.stdout).unwrap();
    assert_eq!(
        text.lines().count(),
        rows.len() + 1,
        "a header, then the rows"
    );
    let some = run(&["--json", "secret"]);
    let v: serde_json::Value = serde_json::from_slice(&some.stdout).unwrap();
    let n = v["keys"].as_array().unwrap().len();
    assert!(n > 0 && n < rows.len(), "{n}");
    let plain = run(&["master"]);
    assert!(plain.status.success());
    assert!(String::from_utf8_lossy(&plain.stdout).contains("env › master"));
    let none = run(&["zzqxv"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&none.stderr).contains("no key matches"));
    assert!(
        std::fs::read_dir(home.path()).unwrap().next().is_none(),
        "keys wrote nothing to the store folder"
    );
}
