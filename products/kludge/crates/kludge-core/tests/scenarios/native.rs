//! `kludge debug --native-check`: what Pluck reads before it offers
//! "python + rust" on a Debug row. It reads only - no install, no attach,
//! no dialog - so it may run on any machine; its verdict depends on that
//! machine (developer mode, lldb-dap), so the default run checks the
//! shape and the exit code, and a debug document that turns the native
//! side off gives a verdict that does not.

use crate::common::*;

const STATES: &[&str] = &[
    "ready",
    "off",
    "blocked",
    "will-install",
    "ask-install",
    "not-installed",
    "install-failed",
    "bad-config",
];

fn json_of(out: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn native_check_answers_one_line_or_its_json_and_exits_by_readiness() {
    let s = scratch("native-check");
    let out = s.kludge(&["debug", "--native-check", "--json"]);
    let v = json_of(&out);
    let state = v["state"].as_str().unwrap_or_default();
    assert!(STATES.contains(&state), "{v}");
    let ready = v["ready"].as_bool().unwrap();
    assert_eq!(out.status.code(), Some(if ready { 0 } else { 1 }), "{v}");
    assert_eq!(ready, state == "ready", "{v}");
    assert!(!v["line"].as_str().unwrap().contains('\n'), "{v}");

    let text = s.kludge(&["debug", "--native-check"]);
    let line = String::from_utf8_lossy(&text.stdout).to_string();
    assert_eq!(line.lines().count(), 1, "{line}");
    assert_eq!(line.trim_end(), v["line"].as_str().unwrap());

    let bad = s.kludge(&["debug", "--native-check", "--nope"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("kludge debug --native-check [--json]"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    s.finish();
}

#[test]
fn native_check_reads_the_debug_documents_native_table() {
    let s = scratch("native-check-off");
    let doc = s.write("home/debug.toml", "[native]\nmode = \"off\"\n");
    let imported = s.kludge(&["config", "import", "debug", doc.to_str().unwrap()]);
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    let out = s.kludge(&["debug", "--native-check", "--json"]);
    let v = json_of(&out);
    assert_eq!(v["state"], "off", "{v}");
    assert_eq!(out.status.code(), Some(1));
    assert!(v["line"].as_str().unwrap().contains("<leader> d m"), "{v}");
    s.finish();
}
