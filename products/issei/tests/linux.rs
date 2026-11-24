//! Linux only: the store key in the Secret Service (`db::key`).
//!
//! - With no Secret Service on the session bus the store stays closed,
//!   the line says so, and no store file or key is made. Always run: the
//!   bus is an address with nothing behind it.
//! - The round trip through a real Secret Service runs only when
//!   `ISSEI_TEST_SECRET_SERVICE=1`, which the scratch Linux run sets
//!   inside `dbus-run-session` with its own gnome-keyring unlocked by a
//!   test password. Anywhere else it says why it did not run. Its account
//!   is always a scratch one (`ISSEI_HOME`: `db-key-<hash>`), never
//!   `db-key`.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

use assert_cmd::Command;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// issei on `home`, reading its key from the platform's keystore: the
/// cargo test key is taken away.
fn issei(home: &Path) -> Command {
    let mut c = Command::cargo_bin("issei").unwrap();
    c.env("ISSEI_HOME", home).env_remove("ISSEI_TEST_KEY");
    c
}

#[test]
fn no_secret_service_keeps_the_store_closed_and_makes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let bus = format!("unix:path={}", home.path().join("no-bus").display());
    for json in [false, true] {
        let mut c = issei(home.path());
        c.env("DBUS_SESSION_BUS_ADDRESS", &bus).arg("list");
        if json {
            c.arg("--json");
        }
        let out = c.assert().failure();
        let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
        assert!(
            err.contains("no Secret Service (start gnome-keyring); the store stays closed"),
            "json={json}: {err}"
        );
        assert!(
            !home.path().join("issei.db").exists(),
            "no store is made without a key"
        );
    }
    // Nothing but the (empty) folder: no key file, no store, no sidecars.
    let left: Vec<_> = std::fs::read_dir(home.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n != "logs")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// secret-tool on the session bus's Secret Service. keyring 3 files an
/// item under the attributes `service` and `username` (the account).
fn secret_tool(args: &[&str]) -> std::process::Output {
    std::process::Command::new("secret-tool")
        .args(args)
        .output()
        .expect("secret-tool")
}

#[test]
fn the_store_key_round_trips_through_a_scratch_secret_service() {
    if std::env::var("ISSEI_TEST_SECRET_SERVICE").as_deref() != Ok("1") {
        eprintln!(
            "not run: ISSEI_TEST_SECRET_SERVICE=1 is set only inside a scratch dbus-run-session with its own gnome-keyring"
        );
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let where_out = issei(home.path())
        .args(["store", "where", "--json"])
        .assert()
        .success();
    let where_json: serde_json::Value =
        serde_json::from_slice(&where_out.get_output().stdout).unwrap();
    let account = where_json["account"].as_str().unwrap().to_string();
    assert!(account.starts_with("db-key-"), "{account}");

    // The first open makes the key, keeps it, and makes the store.
    issei(home.path())
        .arg("add")
        .arg(fixture("node-single"))
        .assert()
        .success();
    assert!(home.path().join("issei.db").exists());
    let item = secret_tool(&[
        "lookup",
        "service",
        "dev.dhishumb.issei",
        "username",
        &account,
    ]);
    assert!(item.status.success(), "{item:?}");
    let hex = String::from_utf8_lossy(&item.stdout).trim().to_string();
    assert_eq!(hex.len(), 64, "kept as 64 hex digits");
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));

    // Closed and opened again, by a program (bounded) and by a person.
    for json in [true, false] {
        let mut c = issei(home.path());
        c.arg("list");
        if json {
            c.arg("--json");
        }
        let out = c.assert().success();
        let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
        assert!(text.contains("node-single"), "{text}");
    }
    issei(home.path())
        .args(["store", "unlock"])
        .assert()
        .success();
    let doctor = issei(home.path())
        .args(["doctor", "--json"])
        .assert()
        .success();
    let d: serde_json::Value = serde_json::from_slice(&doctor.get_output().stdout).unwrap();
    assert_eq!(d["store"]["key"]["present"], true, "{d}");
    assert_eq!(d["store"]["encrypted"], true, "{d}");

    // The item gone: the encrypted store stays closed, and no new key is
    // made over it.
    assert!(
        secret_tool(&[
            "clear",
            "service",
            "dev.dhishumb.issei",
            "username",
            &account
        ])
        .status
        .success()
    );
    let out = issei(home.path()).arg("list").assert().failure();
    let err = String::from_utf8_lossy(&out.get_output().stderr).to_string();
    assert!(
        err.contains("this machine's Secret Service has no key for it"),
        "{err}"
    );
    let after = secret_tool(&[
        "lookup",
        "service",
        "dev.dhishumb.issei",
        "username",
        &account,
    ]);
    assert!(!after.status.success(), "no key was made over the store");
}
