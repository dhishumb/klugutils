//! The binary end to end, against a temporary store.

use std::path::Path;

use assert_cmd::Command;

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

/// A git repo made from the node-single fixture, committed on `main`.
fn git_fixture(dir: &Path) -> std::path::PathBuf {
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
    let git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            st.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&st.stderr)
        );
        String::from_utf8_lossy(&st.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
    repo
}

#[test]
fn story_add_from_file_then_prep_cuts_the_branch() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let repo = git_fixture(work.path());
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

    let out = issei().args(["story", "prep", "PAY-7"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(
        s.contains("created feature/pay-7-add-refunds-to-checkout from main"),
        "{s}"
    );
    let head = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&head.stdout).trim(),
        "feature/pay-7-add-refunds-to-checkout"
    );
    let out = issei().args(["story", "show", "PAY-7"]).assert().success();
    let s = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(s.contains("state: prepared"), "{s}");
    assert!(
        s.contains("repo: payments-web") && s.contains("feature/pay-7-add-refunds-to-checkout"),
        "{s}"
    );
    assert!(s.contains("As a shopper"), "{s}");

    // A dirty tree refuses a second prep of a new story in the same repo.
    std::fs::write(repo.join("dirty.txt"), "x").unwrap();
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
        .args(["story", "prep", "PAY-8"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("uncommitted"));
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
