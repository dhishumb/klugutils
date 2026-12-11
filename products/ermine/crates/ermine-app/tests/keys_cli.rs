//! `ermine keys`: answers from the config files alone, before CEF, a display, the
//! profile or the store come into it, and creates nothing.

use std::path::PathBuf;
use std::process::Command;

/// A folder of this test's own under the system's temporary folder (not created).
fn scratch(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ermine-keys-{}-{tag}", std::process::id()))
}

fn ermine(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ermine"))
        .args(args)
        .env("ERMINE_DIR", dir)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("ERMINE_RPC_SOCKET")
        .output()
        .expect("ermine runs")
}

#[test]
fn json_from_the_defaults_creates_nothing() {
    let dir = scratch("none");
    let _ = std::fs::remove_dir_all(&dir);
    let out = ermine(&dir, &["keys", "--json"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!dir.exists(), "ermine keys made {}", dir.display());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["product"], "ermine");
    let keys = v["keys"].as_array().unwrap();
    assert!(keys.len() > 200, "{}", keys.len());
    for k in keys {
        for f in ["keys", "what", "topic", "section"] {
            assert!(k[f].is_string(), "{k}");
        }
    }
    // The `x` toggles are under window/view with their plain words.
    assert!(keys.iter().any(|k| k["keys"] == "xt"
        && k["topic"] == "window/view"
        && k["what"].as_str().unwrap().starts_with("tab bar")));
}

#[test]
fn user_binds_query_and_tsv() {
    let dir = scratch("binds");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[bindings.normal]\n\",p\" = \"tab-pin\"\n\"xt\" = \"null\"\n",
    )
    .unwrap();
    let out = ermine(&dir, &["keys", "--tsv", "pin"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("keys\twhat\ttopic\tsection\n"), "{text}");
    assert!(
        text.lines()
            .any(|l| l.contains(",p") && l.ends_with("\ttabs\tproduct")),
        "{text}"
    );
    let all = ermine(&dir, &["keys", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    assert!(
        !v["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["keys"] == "xt")
    );
    // Nothing but the config file is there afterwards.
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
    let bad = ermine(&dir, &["keys", "--nope"]);
    assert_eq!(bad.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}
