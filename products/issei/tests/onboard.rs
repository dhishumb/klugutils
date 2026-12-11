//! Project onboarding with its env in the store: gitops values per
//! environment, secrets from the project's .env, `local` derived from
//! dev, the master list across projects, refresh, and launches that
//! take their env from the store. The gitops fixtures are invented, in
//! the shape described (a folder per project, `values.yaml`,
//! `envs/<env>/values.yaml`, `environmentVars` nested under a top key).
//!
//! Secret values in these fixtures start with `fake-`; no assertion
//! prints one (failures name keys, never values).

use std::path::{Path, PathBuf};

use issei::{
    config::Config,
    db::Db,
    detect,
    launch::{plan, preflight},
    model::{EnvName, EnvPolicy, Mode},
    projenv::{self, Answers, GithubAnswer, GithubSource, Target},
};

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

/// A repo copied from `node-single` under `name`, with this `.env` and,
/// when given, a GitHub remote in its git config.
fn repo(tmp: &Path, name: &str, dotenv: &str, github: Option<&str>) -> PathBuf {
    let root = tmp.join(name);
    copy_dir(&fixture("node-single"), &root);
    std::fs::write(root.join(".env"), dotenv).unwrap();
    if let Some(url) = github {
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(
            root.join(".git/config"),
            format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n"),
        )
        .unwrap();
    }
    root.canonicalize().unwrap()
}

const WIDGET_ENV: &str = "WIDGET_API_TOKEN=fake-token-1\nSHARED_DB_PASSWORD=fake-pw-1\nWIDGET_LOG_LEVEL=trace\nEMPTY_ONE=\n";
const GADGET_ENV: &str = "SHARED_DB_PASSWORD=fake-pw-2\nGADGET_SESSION_KEY=fake-key-2\n";

struct World {
    _tmp: tempfile::TempDir,
    tmp: PathBuf,
    db: Db,
    cfg: Config,
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let db = Db::open(&path.join("store")).unwrap();
    World {
        _tmp: tmp,
        tmp: path,
        db,
        cfg: Config::default(),
    }
}

fn onboard(w: &World, root: &Path, answers: Answers) -> (issei::model::Project, projenv::Report) {
    let draft = detect::scan(root, &w.cfg).unwrap();
    projenv::onboard(&w.db, &w.cfg, Target::New(draft), answers).unwrap()
}

fn with_gitops(dir: PathBuf) -> Answers {
    Answers {
        gitops: Some(dir),
        ..Answers::default()
    }
}

/// `key → value` of a stored environment.
fn stored(w: &World, pid: i64, env: &str) -> Vec<(String, String)> {
    w.db.project_env_vars(pid, env)
        .unwrap()
        .into_iter()
        .map(|v| (v.key, v.value))
        .collect()
}

fn value<'a>(vars: &'a [(String, String)], k: &str) -> Option<&'a str> {
    vars.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str())
}

fn no_secret_in(text: &str) {
    assert!(!text.contains("fake-"), "a secret value was printed");
}

#[test]
fn two_projects_onboard_with_secrets_configs_and_a_master_list() {
    let w = world();
    let widget = repo(
        &w.tmp,
        "widget-api",
        WIDGET_ENV,
        Some("git@github.com:example/widget-api.git"),
    );
    let gadget = repo(&w.tmp, "gadget-web", GADGET_ENV, None);
    let (wp, wr) = onboard(&w, &widget, with_gitops(fixture("gitops/widget-api")));
    let (gp, gr) = onboard(
        &w,
        &gadget,
        Answers {
            github: GithubAnswer::No,
            ..with_gitops(fixture("gitops/gadget-web"))
        },
    );
    let (wid, gid) = (wp.id.unwrap(), gp.id.unwrap());

    // GitHub: read from the repo's remote; the other said no.
    let wo = w.db.onboarding(wid).unwrap().unwrap();
    assert_eq!(
        wo.github.as_deref(),
        Some("git@github.com:example/widget-api.git")
    );
    assert_eq!(wo.github_source, GithubSource::Detected);
    let go = w.db.onboarding(gid).unwrap().unwrap();
    assert_eq!((go.github, go.github_source), (None, GithubSource::None));

    // Environments as found on disk; a folder without a values file is
    // skipped and said.
    let names = |pid| {
        w.db.project_envs(pid)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(wid), ["dit", "pac", "prod", "xq1"]);
    assert_eq!(names(gid), ["dit", "prod"]);
    assert!(
        gr.notes.iter().any(|n| n.contains("for xq1: skipped")),
        "{:?}",
        gr.notes
    );
    assert!(w.db.project_envs(wid).unwrap()[0].dev, "dit is dev");

    // The base values.yaml under every env, the env's own over it; the
    // region files never read.
    let dit = stored(&w, wid, "dit");
    assert_eq!(value(&dit, "WIDGET_PORT"), Some("3017"));
    assert_eq!(value(&dit, "WIDGET_LOG_LEVEL"), Some("info"));
    assert_eq!(value(&dit, "WIDGET_FEATURE_X"), Some("true"));
    assert_eq!(value(&dit, "WIDGET_RETRY_ON"), Some("502,503,504"));
    assert_eq!(
        value(&dit, "WIDGET_ALLOWED_HOSTS"),
        Some("localhost,a.example.test,b.example.test")
    );
    assert_eq!(
        value(&stored(&w, wid, "xq1"), "WIDGET_LOG_LEVEL"),
        Some("debug")
    );
    for env in ["dit", "pac", "prod", "xq1"] {
        assert!(value(&stored(&w, wid, env), "WIDGET_REGION_ONLY").is_none());
    }

    // Secrets: in the .env, in no gitops env, with a value; stored for
    // the lower envs only (local, dit), never for every env.
    for env in ["local", "dit"] {
        let secrets: Vec<_> =
            w.db.project_env_vars(wid, env)
                .unwrap()
                .into_iter()
                .filter(|s| s.origin == "dotenv")
                .collect();
        let keys: Vec<&str> = secrets.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD"], "{env}");
        assert!(secrets.iter().all(|s| s.secret && s.gitops_value.is_none()));
    }
    for env in [projenv::ALL_ENVS, "pac", "prod", "xq1"] {
        assert!(
            w.db.project_env_vars(wid, env)
                .unwrap()
                .iter()
                .all(|s| s.origin == "gitops"),
            "{env}: no secret copied up"
        );
    }
    assert_eq!(wr.secrets_added, ["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD"]);
    assert_eq!(wr.secrets_total, 2);

    // Reports name keys and counts only.
    no_secret_in(&wr.lines().join("\n"));
    no_secret_in(&gr.lines().join("\n"));
    no_secret_in(&serde_json::to_string(&wr).unwrap());

    // Run / debug configs copied with the env.
    let configs = w.db.run_configs(wid).unwrap();
    assert_eq!(configs.len(), wr.configs);
    assert!(
        configs
            .iter()
            .any(|c| c.app_id == "web" && c.mode == Mode::Run && !c.argv.is_empty()),
        "{configs:?}"
    );

    // The master list: per environment, which projects, common or not.
    let master = w.db.master_env(None).unwrap();
    let row = |env: &str, key: &str| {
        master
            .iter()
            .find(|r| r.env == env && r.key == key)
            .unwrap_or_else(|| panic!("no master row {env}/{key}"))
    };
    let auth = row("dit", "SHARED_AUTH_URL");
    assert!(auth.common && auth.projects == 2);
    assert_eq!(auth.value.as_deref(), Some("https://auth.dit.example.test"));
    assert_eq!(auth.used_by, ["gadget-web", "widget-api"]);
    let timeout = row("dit", "SHARED_TIMEOUT_MS");
    assert!(!timeout.common && timeout.value.is_none());
    assert!(row("prod", "SHARED_TIMEOUT_MS").common);
    let pw = row("local", "SHARED_DB_PASSWORD");
    assert!(pw.secret && !pw.common && pw.projects == 2);
    assert!(
        !master.iter().any(|r| r.env == "*"),
        "no secret for every env"
    );
    let only = row("dit", "GADGET_PORT");
    assert_eq!((only.projects, only.common), (1, true));
    assert_eq!(gr.master_keys, master.len());

    // Removing a project takes it out of the master list.
    w.db.delete_project("gadget-web").unwrap();
    let master = w.db.master_env(Some("dit")).unwrap();
    assert!(master.iter().all(|r| r.used_by == ["widget-api"]));
    assert!(!master.iter().any(|r| r.key == "GADGET_PORT"));
}

#[test]
fn local_is_dev_with_the_app_s_host_and_port_and_a_refresh_flows_through() {
    let w = world();
    let widget = repo(&w.tmp, "widget-api", WIDGET_ENV, None);
    let gitops = w.tmp.join("gitops/widget-api");
    copy_dir(&fixture("gitops/widget-api"), &gitops);
    let (p, _) = onboard(&w, &widget, with_gitops(gitops.clone()));
    let app = p.apps[0].clone();
    assert_eq!(app.default_port, Some(3000), "the sample's PORT");

    let local = projenv::resolve(&w.db, &w.cfg, &p, Some(&app), "local").unwrap();
    let get = |r: &projenv::Resolved, k: &str| {
        r.vars.iter().find(|v| v.key == k).map(|v| v.value.clone())
    };
    assert_eq!(get(&local, "WIDGET_HOST").as_deref(), Some("localhost"));
    assert_eq!(get(&local, "WIDGET_PORT").as_deref(), Some("3000"));
    assert_eq!(
        get(&local, "WIDGET_BASE_URL").as_deref(),
        Some("https://widget.dit.example.test"),
        "everything else is dit's"
    );
    assert_eq!(
        get(&local, "DB_HOST").as_deref(),
        Some("db.dit.example.test")
    );
    assert!(
        local
            .vars
            .iter()
            .any(|v| v.key == "WIDGET_API_TOKEN" && v.secret)
    );
    assert!(
        local
            .label
            .starts_with("local = dit with WIDGET_PORT, WIDGET_HOST local"),
        "{}",
        local.label
    );
    // `local` is not a stored copy of dev: it stores only its own
    // values (the env file's secrets).
    assert!(
        w.db.project_env_vars(p.id.unwrap(), "local")
            .unwrap()
            .iter()
            .all(|v| v.origin == "dotenv" && v.secret)
    );

    // The gitops values change; the .env is gone.
    let dit = gitops.join("envs/dit/values.yaml");
    let text = std::fs::read_to_string(&dit)
        .unwrap()
        .replace(
            "https://widget.dit.example.test",
            "https://widget-v2.dit.example.test",
        )
        .replace(
            "      WIDGET_FEATURE_X: \"true\"   # quoted boolean\n",
            "      WIDGET_NEW: added\n",
        );
    std::fs::write(&dit, text).unwrap();
    std::fs::create_dir_all(gitops.join("envs/qa2")).unwrap();
    std::fs::write(
        gitops.join("envs/qa2/values.yaml"),
        "widget:\n  config:\n    environmentVars:\n      WIDGET_HOST: widget.qa2.example.test\n",
    )
    .unwrap();
    std::fs::remove_file(widget.join(".env")).unwrap();
    let stored = w.db.get_project("widget-api").unwrap().unwrap();
    let r = projenv::refresh(
        &w.db,
        &w.cfg,
        &stored,
        &issei::gitops::remote::GhCli { bin: None },
    )
    .unwrap();
    let d = r.diffs.iter().find(|d| d.env == "dit").unwrap();
    assert_eq!(d.added, ["WIDGET_NEW"]);
    assert_eq!(d.removed, ["WIDGET_FEATURE_X"]);
    assert_eq!(d.changed, ["WIDGET_BASE_URL"]);
    assert!(r.diffs.iter().any(|d| d.env == "qa2" && d.new_env));
    assert_eq!(r.secrets_total, 2, "secrets kept without the .env");
    let lines = r.lines().join("\n");
    assert!(
        lines.contains("dit: +WIDGET_NEW -WIDGET_FEATURE_X ~WIDGET_BASE_URL"),
        "{lines}"
    );
    no_secret_in(&lines);
    let local = projenv::resolve(&w.db, &w.cfg, &stored, Some(&app), "local").unwrap();
    assert_eq!(
        get(&local, "WIDGET_BASE_URL").as_deref(),
        Some("https://widget-v2.dit.example.test"),
        "a refreshed dev flows into local"
    );
    assert!(get(&local, "WIDGET_FEATURE_X").is_none());
    assert!(
        w.db.onboarding(p.id.unwrap())
            .unwrap()
            .unwrap()
            .refreshed_at
            .is_some()
    );

    // A gitops key that a secret had: the store is the source, so the
    // env file's value is kept, gitops's noted and the row marked.
    let mut f = std::fs::read_to_string(&dit).unwrap();
    f.push_str("      WIDGET_API_TOKEN: not-secret-after-all\n");
    std::fs::write(&dit, f).unwrap();
    let r = projenv::refresh(
        &w.db,
        &w.cfg,
        &stored,
        &issei::gitops::remote::GhCli { bin: None },
    )
    .unwrap();
    assert_eq!(r.shadowed, ["WIDGET_API_TOKEN"]);
    assert_eq!(r.imported.differs, 1, "{:?}", r.imported);
    let local = projenv::resolve(&w.db, &w.cfg, &stored, Some(&app), "local").unwrap();
    let tok = local
        .vars
        .iter()
        .find(|v| v.key == "WIDGET_API_TOKEN")
        .unwrap();
    assert!(tok.secret && tok.value == "fake-token-1");
    let row =
        w.db.project_var(p.id.unwrap(), "dit", "WIDGET_API_TOKEN")
            .unwrap()
            .unwrap();
    assert_eq!(
        (row.value.as_str(), row.origin.as_str(), row.gitops_differs),
        ("fake-token-1", "dotenv", true)
    );
    assert_eq!(row.gitops_value.as_deref(), Some("not-secret-after-all"));

    // A folder that cannot be read changes nothing.
    std::fs::remove_dir_all(gitops.join("envs")).unwrap();
    let e = projenv::refresh(
        &w.db,
        &w.cfg,
        &stored,
        &issei::gitops::remote::GhCli { bin: None },
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("gitops-envs-folder"), "{e}");
    assert_eq!(w.db.project_envs(p.id.unwrap()).unwrap().len(), 5);
}

#[test]
fn the_dev_env_and_the_layout_are_settings_or_project_answers() {
    let w = world();
    let widget = repo(&w.tmp, "widget-api", WIDGET_ENV, None);
    // Another dev env for this project only.
    let (p, r) = onboard(
        &w,
        &widget,
        Answers {
            layout: issei::gitops::LayoutOverride {
                dev_env: Some("pac".into()),
                ..Default::default()
            },
            ..with_gitops(fixture("gitops/widget-api"))
        },
    );
    assert!(
        r.lines()
            .iter()
            .any(|l| l.contains("local: derived from pac")),
        "{:?}",
        r.lines()
    );
    let local = projenv::resolve(&w.db, &w.cfg, &p, Some(&p.apps[0]), "local").unwrap();
    assert!(local.label.starts_with("local = pac"), "{}", local.label);
    // A dev env that is not there: resolving local says what to set.
    let mut cfg = w.cfg.clone();
    cfg.gitops.dev_env = "nope".into();
    w.db.save_onboarding(&issei::projenv::Onboarding {
        layout: Default::default(),
        ..w.db.onboarding(p.id.unwrap()).unwrap().unwrap()
    })
    .unwrap();
    let e = projenv::resolve(&w.db, &cfg, &p, None, "local")
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no `nope` environment") && e.contains("gitops-dev-env"),
        "{e}"
    );
    let e = projenv::resolve(&w.db, &cfg, &p, None, "qa9")
        .unwrap_err()
        .to_string();
    // Listed in the env order (local, dit, xq1, the rest, prod).
    assert!(e.contains("it has: dit, xq1, pac, prod"), "{e}");
}

#[test]
fn an_unreadable_gitops_folder_stores_nothing_and_says_which_setting() {
    let w = world();
    let widget = repo(&w.tmp, "widget-api", WIDGET_ENV, None);
    let bad = w.tmp.join("gitops-bad");
    std::fs::create_dir_all(bad.join("envs/dit")).unwrap();
    std::fs::write(
        bad.join("envs/dit/values.yaml"),
        "svc:\n  envVars:\n    A: 1\n",
    )
    .unwrap();
    let draft = detect::scan(&widget, &w.cfg).unwrap();
    let e = projenv::onboard(&w.db, &w.cfg, Target::New(draft), with_gitops(bad.clone()))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("`environmentVars`") && e.contains("gitops-values-key"),
        "{e}"
    );
    assert!(w.db.list_projects().unwrap().is_empty(), "nothing stored");
    // The one-line fix: this project's name for the mapping.
    let draft = detect::scan(&widget, &w.cfg).unwrap();
    let (p, _) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::New(draft),
        Answers {
            layout: issei::gitops::LayoutOverride {
                values_key: Some("envVars".into()),
                ..Default::default()
            },
            ..with_gitops(bad)
        },
    )
    .unwrap();
    assert_eq!(value(&stored(&w, p.id.unwrap(), "dit"), "A"), Some("1"));
}

#[test]
fn a_library_needs_nothing_and_launches_nothing_from_the_store() {
    let w = world();
    let lib = w.tmp.join("tiny-lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("README.md"), "a library\n").unwrap();
    let draft = detect::scan(&lib, &w.cfg).unwrap();
    assert!(draft.apps.is_empty());
    let (p, r) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::New(draft),
        Answers {
            library: true,
            github: GithubAnswer::Url("https://github.com/example/tiny-lib".into()),
            gitops: Some(fixture("gitops/widget-api")),
            ..Answers::default()
        },
    )
    .unwrap();
    assert!(p.apps.is_empty());
    let o = w.db.onboarding(p.id.unwrap()).unwrap().unwrap();
    assert!(
        o.library && o.gitops_path.is_none(),
        "a library takes no gitops"
    );
    assert_eq!(o.github_source, GithubSource::Entered);
    assert!(w.db.project_envs(p.id.unwrap()).unwrap().is_empty());
    assert_eq!(
        r.lines(),
        [
            "`tiny-lib`: a library — nothing to run, no env (GitHub https://github.com/example/tiny-lib)"
        ]
    );
    assert!(w.db.master_env(None).unwrap().is_empty());
}

#[test]
fn the_cli_onboards_refreshes_and_shows_without_printing_a_secret() {
    let home = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let widget = repo(&tmp, "widget-api", WIDGET_ENV, None);
    let gadget = repo(&tmp, "gadget-web", GADGET_ENV, None);
    let run = |args: &[&str]| -> String {
        let out = assert_cmd::Command::cargo_bin("issei")
            .unwrap()
            .env("ISSEI_HOME", home.path())
            .args(args)
            .write_stdin("")
            .assert()
            .success();
        let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
        no_secret_in(&text);
        no_secret_in(&String::from_utf8_lossy(&out.get_output().stderr));
        text
    };
    let g = fixture("gitops/widget-api").display().to_string();
    let out = run(&[
        "onboard",
        &widget.display().to_string(),
        "--gitops",
        &g,
        "--github",
        "https://github.com/example/widget-api",
        "--json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["slug"], "widget-api");
    assert_eq!(v["github_source"], "entered");
    assert_eq!(v["envs"].as_array().unwrap().len(), 4);
    assert_eq!(
        v["secrets_added"],
        serde_json::json!(["WIDGET_API_TOKEN", "SHARED_DB_PASSWORD"])
    );
    // Text, and a slug instead of a path: onboarding again keeps the
    // stored project.
    let out = run(&[
        "onboard",
        &gadget.display().to_string(),
        "--gitops",
        &fixture("gitops/gadget-web").display().to_string(),
        "--no-github",
    ]);
    assert!(
        out.starts_with("`gadget-web` onboarded\n  GitHub: none\n"),
        "{out}"
    );
    assert!(
        out.contains("  environments: dit (dev) 6 key(s), prod 4 key(s)\n"),
        "dit holds the env file's two secrets too: {out}"
    );
    assert!(
        out.contains("  gitops: 8 added, 0 updated, 0 differs\n"),
        "{out}"
    );
    let out = run(&["onboard", "gadget-web", "--no-github"]);
    assert!(out.contains("gitops: "), "the folder is kept: {out}");

    let out = run(&["refresh", "widget-api"]);
    assert!(
        out.starts_with("`widget-api` refreshed from gitops"),
        "{out}"
    );

    let out = run(&["master", "--json"]);
    let rows: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    let pw = rows
        .iter()
        .find(|r| r["env"] == "local" && r["key"] == "SHARED_DB_PASSWORD")
        .unwrap();
    assert_eq!(pw["secret"], true);
    assert_eq!(pw["projects"], 2);
    let auth = rows
        .iter()
        .find(|r| r["env"] == "dit" && r["key"] == "SHARED_AUTH_URL")
        .unwrap();
    assert_eq!(auth["value"], "https://auth.dit.example.test");
    assert_eq!(
        auth["used_by"],
        serde_json::json!(["gadget-web", "widget-api"])
    );
    // The shape is unchanged without `--detail`: these seven fields.
    let fields = |r: &serde_json::Value| -> std::collections::BTreeSet<String> {
        r.as_object().unwrap().keys().cloned().collect()
    };
    let plain: std::collections::BTreeSet<String> = [
        "env", "key", "value", "common", "secret", "projects", "used_by",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(rows.iter().all(|r| fields(r) == plain), "{out}");
    let out = run(&["master", "--env", "dit"]);
    assert!(out.starts_with("ENV  KEY"), "{out}");
    assert!(out.contains("SHARED_TIMEOUT_MS"), "{out}");

    // `--detail`: the same rows, each with `schema` 1 and each
    // project's value; a secret row's values masked as its value is.
    let out = run(&["master", "--json", "--detail"]);
    let detail: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(detail.len(), rows.len());
    let mut with = plain.clone();
    with.extend(["schema".to_string(), "values".to_string()]);
    for (d, r) in detail.iter().zip(&rows) {
        assert_eq!(fields(d), with, "{d}");
        assert_eq!(d["schema"], 1);
        for f in &plain {
            assert_eq!(d[f], r[f], "{f}");
        }
        let values = d["values"].as_array().unwrap();
        assert_eq!(values.len() as u64, d["projects"].as_u64().unwrap(), "{d}");
        let projects: Vec<&str> = values
            .iter()
            .map(|v| v["project"].as_str().unwrap())
            .collect();
        let used_by: Vec<&str> = d["used_by"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(projects, used_by, "{d}");
        if d["secret"] == true {
            assert!(values.iter().all(|v| v["value"] == "********"), "{d}");
        }
    }
    let timeout: Vec<&serde_json::Value> = detail
        .iter()
        .filter(|r| r["env"] == "dit" && r["key"] == "SHARED_TIMEOUT_MS")
        .collect();
    assert_eq!(timeout[0]["common"], false);
    assert_eq!(
        timeout[0]["values"],
        serde_json::json!([
            {"project": "gadget-web", "value": "3000"},
            {"project": "widget-api", "value": "5000"}
        ])
    );
    let out = run(&["master", "--env", "dit", "--detail"]);
    assert!(out.contains("    gadget-web: 3000\n"), "{out}");
    assert!(out.contains("    widget-api: 5000\n"), "{out}");

    let out = run(&["dbenv", "widget-api"]);
    assert!(
        out.starts_with(
            "widget-api/web  local = dit with WIDGET_PORT, WIDGET_HOST local + 2 secrets\n"
        ),
        "{out}"
    );
    assert!(out.contains("  WIDGET_HOST=localhost\n"), "{out}");
    assert!(
        out.contains("  WIDGET_API_TOKEN=********  (secret)\n"),
        "{out}"
    );
    let out = run(&["dbenv", "widget-api", "--env", "pac", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["env"], "pac");
    assert!(
        v["vars"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["key"] == "WIDGET_HOST" && x["value"] == "widget.pac.example.test")
    );

    // The dev env is a setting.
    run(&["settings", "set", "gitops-dev-env", "pac"]);
    let out = run(&["dbenv", "widget-api"]);
    assert!(out.starts_with("widget-api/web  local = pac"), "{out}");

    // What cannot be read is refused, with the setting to change.
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["onboard", "widget-api", "--gitops"])
        .arg(&widget)
        .write_stdin("")
        .assert()
        .failure();
    let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
    assert!(err.contains("gitops-envs-folder"), "{err}");
}

#[test]
fn a_launch_takes_the_store_env_and_never_reads_the_project_env() {
    let w = world();
    let widget = repo(&w.tmp, "widget-api", WIDGET_ENV, None);
    let (mut p, _) = onboard(&w, &widget, with_gitops(fixture("gitops/widget-api")));
    // Even an app that asks for its own file to be merged.
    p.apps[0].env_policy = Some(EnvPolicy::IsseiWins);
    w.db.update_app(&p.apps[0]).unwrap();
    let p = w.db.get_project("widget-api").unwrap().unwrap();
    // A project onboarded the old way, for comparison.
    let legacy_draft = detect::scan(&fixture("node-pnpm-mono"), &w.cfg).unwrap();
    issei::onboard::onboard(&w.db, legacy_draft).unwrap();
    let legacy = w.db.get_project("node-pnpm-mono").unwrap().unwrap();

    let build =
        |env: EnvName, db_env: Option<&str>, sel: &[(&issei::model::Project, &[String])]| {
            plan::build_many_opts(
                &w.db,
                &w.cfg,
                sel,
                env,
                Mode::Run,
                &plan::Opts {
                    db_env: db_env.map(String::from),
                    ..Default::default()
                },
                &|_| true,
            )
        };
    let none: &[String] = &[];
    let plan = build(EnvName::Local, None, &[(&p, none), (&legacy, none)]).unwrap();
    let web = plan
        .apps
        .iter()
        .find(|a| a.project_slug == "widget-api")
        .unwrap();
    let text = &web.env_text;
    assert!(text.contains("WIDGET_HOST=localhost\n"));
    assert!(text.contains("WIDGET_PORT=3000\n"));
    assert!(text.contains("WIDGET_BASE_URL=https://widget.dit.example.test\n"));
    assert!(
        text.contains("WIDGET_LOG_LEVEL=info\n"),
        "gitops's value, not the .env's"
    );
    assert!(
        text.contains("WIDGET_API_TOKEN="),
        "the secret is written for the app"
    );
    assert!(
        !text.contains("NODE_ENV"),
        "the app's own (old) env values are not used"
    );
    assert_eq!(web.env_policy, EnvPolicy::Replace);
    assert!(
        web.notes.iter().any(|n| n.contains("not applied")),
        "{:?}",
        web.notes
    );
    assert!(
        web.env
            .iter()
            .any(|(k, v)| k == "WIDGET_HOST" && v == "localhost")
    );
    let src = web.env_source.as_deref().unwrap();
    assert!(src.starts_with("local = dit"), "{src}");
    // The legacy project launches as it always did.
    assert!(
        plan.apps
            .iter()
            .filter(|a| a.project_slug == "node-pnpm-mono")
            .all(|a| a.env_source.is_none())
    );
    // Pre-flight says which env each store-backed app gets.
    let findings = preflight::check(&plan, &|_| true);
    assert!(
        findings
            .iter()
            .any(|f| f.app_id.as_deref() == Some("widget-api/web")
                && f.text.starts_with("env: local = dit")),
        "{findings:?}"
    );

    // dev → dit, prod → prod, --db-env picks any.
    let dev = build(EnvName::Dev, None, &[(&p, none)]).unwrap();
    assert!(
        dev.apps[0]
            .env_text
            .contains("WIDGET_HOST=widget.dit.example.test\n")
    );
    let pac = build(EnvName::Local, Some("pac"), &[(&p, none)]).unwrap();
    assert!(
        pac.apps[0]
            .env_text
            .contains("WIDGET_HOST=widget.pac.example.test\n")
    );
    // pac is a higher env: the env file's secrets are not copied up;
    // 6.1.0: the launch says nothing of them (the app will).
    assert_eq!(
        pac.apps[0].env_source.as_deref(),
        Some("pac from the store")
    );
    assert!(!pac.apps[0].env_text.contains("WIDGET_API_TOKEN"));
    assert!(
        !pac.apps[0]
            .warnings
            .iter()
            .any(|w| w.contains("secrets missing")),
        "{:?}",
        pac.apps[0].warnings
    );
    // qa is not mapped by default: the error names the setting.
    let e = build(EnvName::Qa, None, &[(&p, none)])
        .unwrap_err()
        .to_string();
    assert!(e.contains("gitops-qa-env"), "{e}");
    // --db-env with no store-backed project is a mistake, said.
    let e = build(EnvName::Local, Some("pac"), &[(&legacy, none)])
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no project in this launch takes its env from the store"),
        "{e}"
    );

    // Onboarded again without a gitops folder: its own values again,
    // the secrets kept in the store.
    let (_, r) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::Stored(p.clone()),
        Answers {
            github: GithubAnswer::No,
            ..Answers::default()
        },
    )
    .unwrap();
    assert!(r.envs.is_empty());
    let pid = p.id.unwrap();
    assert!(w.db.project_envs(pid).unwrap().is_empty());
    assert_eq!(w.db.project_env_vars(pid, "local").unwrap().len(), 2);
    assert_eq!(w.db.project_env_vars(pid, "dit").unwrap().len(), 2);
    let plan = build(EnvName::Local, None, &[(&p, none)]).unwrap();
    assert!(plan.apps[0].env_source.is_none());
    assert!(plan.apps[0].env_text.contains("NODE_ENV=development\n"));
}

/// Every file under fixture `dir`, as `(prefix/rel, text)` for a fake
/// GitHub repo.
fn repo_files(dir: &Path, prefix: &str) -> Vec<(String, String)> {
    fn walk(base: &Path, d: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, prefix, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().display().to_string();
                out.push((
                    format!("{prefix}/{rel}"),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, prefix, &mut out);
    out.sort();
    out
}

/// A fake `gh` serving `acme/gitops` on github.com with the widget-api
/// and gadget-web fixtures under `apps/`.
fn fake_gitops_repo() -> issei::gitops::remote::fake::FakeGh {
    let mut files = repo_files(&fixture("gitops/widget-api"), "apps/widget-api");
    files.extend(repo_files(&fixture("gitops/gadget-web"), "apps/gadget-web"));
    files.push(("README.md".into(), "# ops\n".into()));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    issei::gitops::remote::fake::FakeGh::new().repo("acme", "gitops", &refs)
}

#[test]
fn an_oddly_named_env_file_is_found_chosen_and_read_for_secrets() {
    let w = world();
    let root = w.tmp.join("widget-api");
    copy_dir(&fixture("node-single"), &root);
    // No `.env`: the developer's file is `.env.development`, and another
    // sits in config/.
    std::fs::write(
        root.join(".env.development"),
        "WIDGET_API_TOKEN=fake-token-dev\nWIDGET_ONLY_DEV=fake-dev-only\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::write(
        root.join("config/local.env"),
        "WIDGET_FROM_CONFIG=fake-cfg\n",
    )
    .unwrap();
    std::fs::write(root.join(".env.sample"), "NOT_A_SECRET=x\n").unwrap();
    let root = root.canonicalize().unwrap();
    let draft = detect::scan(&root, &w.cfg).unwrap();
    assert_eq!(
        detect::env_files(&root, &draft.apps),
        vec![
            PathBuf::from(".env.development"),
            PathBuf::from("config/local.env")
        ],
        "samples are not env files"
    );
    // Not chosen: the first found.
    let (p, r) = onboard(&w, &root, with_gitops(fixture("gitops/widget-api")));
    let pid = p.id.unwrap();
    assert_eq!(r.env_file, ".env.development (the first found)");
    // Its keys: the token a secret by name, the other a plain value.
    assert!(
        r.secrets_added.contains(&"WIDGET_API_TOKEN".to_string()),
        "{:?}",
        r.secrets_added
    );
    assert_eq!(r.plain_added, vec!["WIDGET_ONLY_DEV".to_string()]);
    assert!(!r.secrets_added.contains(&"WIDGET_FROM_CONFIG".to_string()));
    assert!(!r.plain_added.contains(&"WIDGET_FROM_CONFIG".to_string()));
    for l in r.lines() {
        no_secret_in(&l);
    }
    // Chosen: that file, remembered for the refresh.
    let (_, r) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::Stored(p.clone()),
        Answers {
            env_file: Some(projenv::env_file_answer(&root, "'config/local.env'\n").unwrap()),
            ..with_gitops(fixture("gitops/widget-api"))
        },
    )
    .unwrap();
    assert_eq!(r.env_file, "config/local.env");
    assert!(r.secrets_added.is_empty(), "{:?}", r.secrets_added);
    assert_eq!(r.plain_added, vec!["WIDGET_FROM_CONFIG".to_string()]);
    let o = w.db.onboarding(pid).unwrap().unwrap();
    assert_eq!(
        o.env_file,
        projenv::EnvFile::File(PathBuf::from("config/local.env"))
    );
    // Onboarding again without an answer keeps the choice.
    let (_, r) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::Stored(p.clone()),
        with_gitops(fixture("gitops/widget-api")),
    )
    .unwrap();
    assert_eq!(r.env_file, "config/local.env");
    // A typed path that is wrong says why; none is always fine.
    let e = projenv::env_file_answer(&root, "nope.env").unwrap_err();
    assert!(e.contains("no such file"), "{e}");
    let e = projenv::env_file_answer(&root, "config").unwrap_err();
    assert!(e.contains("is a folder: type the file's path"), "{e}");
    assert_eq!(
        projenv::env_file_answer(&root, "none"),
        Ok(projenv::EnvFile::None)
    );
    assert_eq!(
        projenv::env_file_answer(&root, &root.join(".env.development").display().to_string()),
        Ok(projenv::EnvFile::File(PathBuf::from(".env.development")))
    );
}

#[test]
fn a_gitops_repo_url_is_read_through_gh_stored_and_refreshed_the_same_way() {
    let w = world();
    let widget = repo(&w.tmp, "widget-api", WIDGET_ENV, None);
    let gh = fake_gitops_repo();
    let draft = detect::scan(&widget, &w.cfg).unwrap();
    let layout = projenv::layout_with(&w.db, &w.cfg, None, &Default::default()).unwrap();
    let ctx = projenv::locate_ctx(
        &w.db,
        &w.cfg,
        &widget,
        std::slice::from_ref(&draft.name),
        None,
        layout,
    );
    // The URL as a browser shows it, pasted with quotes and a newline.
    let at =
        issei::gitops::locate::resolve("\"https://github.com/acme/gitops/\"\n", &ctx, &gh).unwrap();
    let (p, r) = projenv::onboard(
        &w.db,
        &w.cfg,
        Target::New(draft),
        Answers::default().with_located(at),
    )
    .unwrap();
    let pid = p.id.unwrap();
    assert_eq!(r.envs.len(), 4, "{:?}", r.envs);
    assert_eq!(
        r.gitops,
        Some(PathBuf::from(
            "https://github.com/acme/gitops/tree/main/apps/widget-api"
        ))
    );
    let o = w.db.onboarding(pid).unwrap().unwrap();
    assert_eq!(o.gitops_path, None, "nothing on disk");
    let g = o.gitops_repo.clone().unwrap();
    assert_eq!(
        (g.host.as_str(), g.slug(), g.sub.as_str(), g.r#ref.clone()),
        (
            "github.com",
            "acme/gitops".to_string(),
            "apps/widget-api",
            None
        )
    );
    assert_eq!(
        o.gitops_text().as_deref(),
        Some("https://github.com/acme/gitops#apps/widget-api")
    );
    // gh was asked for the repo, its tree and widget-api's values only.
    let calls = gh.calls();
    assert!(calls.iter().all(|c| !c.contains("gadget-web")), "{calls:?}");
    // The store env works as for a folder.
    let res = projenv::resolve(&w.db, &w.cfg, &p, Some(&p.apps[0]), "local").unwrap();
    assert!(res.label.starts_with("local = dit"), "{}", res.label);
    // Refresh reads it through gh again.
    let r = projenv::refresh(&w.db, &w.cfg, &p, &gh).unwrap();
    assert!(r.refreshed && r.envs.len() == 4);
    // gh missing: refused, with what to do, and nothing changes.
    let e = projenv::refresh(
        &w.db,
        &w.cfg,
        &p,
        &issei::gitops::remote::GhCli { bin: None },
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("gh (GitHub's command line) is not installed"),
        "{e}"
    );
    assert!(e.contains("local folder"), "{e}");
    assert_eq!(w.db.project_envs(pid).unwrap().len(), 4);
}

#[test]
fn several_candidate_folders_on_the_cli_name_the_exact_flag() {
    let w = world();
    let home = tempfile::tempdir().unwrap();
    // A local gitops checkout with two projects, neither named like this
    // one: the CLI lists them and exits non-zero with the flag to pass.
    let ops = w.tmp.join("ops repo");
    copy_dir(&fixture("gitops/widget-api"), &ops.join("apps/svc-a"));
    copy_dir(&fixture("gitops/gadget-web"), &ops.join("apps/svc-b"));
    let thing = repo(&w.tmp, "thing", "THING_TOKEN=fake-t\n", None);
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["onboard"])
        .arg(&thing)
        .arg("--gitops")
        .arg(format!("'{}/'", ops.display()))
        .write_stdin("")
        .assert()
        .failure();
    let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
    assert!(err.contains("several folders in"), "{err}");
    let flag = format!("--gitops '{}'", ops.join("apps/svc-a").display());
    assert!(err.contains(&flag), "{err}");
    no_secret_in(&err);
    // That flag onboards it; the env file flag picks the file.
    let out = assert_cmd::Command::cargo_bin("issei")
        .unwrap()
        .env("ISSEI_HOME", home.path())
        .args(["onboard"])
        .arg(&thing)
        .arg("--gitops")
        .arg(ops.join("apps/svc-a"))
        .args(["--env-file", ".env"])
        .write_stdin("")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(text.contains("  env file: .env\n"), "{text}");
    assert!(text.contains("environments: dit (dev)"), "{text}");
    no_secret_in(&text);
}
