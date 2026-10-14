//! The binary end to end, against a temporary store.

use std::path::Path;

use assert_cmd::Command;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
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
