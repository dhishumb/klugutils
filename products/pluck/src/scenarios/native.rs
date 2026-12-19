//! Python + Rust debugging (3.56.0): a Python app whose Rust extension
//! Issei 7.4.0 finds (`list --json`'s `native`) is debugged on both sides
//! through Kludge 8.21.0, and Projects › Run says so: the row's `debug
//! python + rust`, and under it what the Rust side still needs, read once
//! from `kludge debug --native-check --json`. Against the real debug
//! `issei` of this repository (behind a wrapper that reports 7.4.0: its
//! `Cargo.toml` is not bumped until the release) and a stand-in `kludge`
//! that never installs or attaches anything.

use super::common::*;

/// Kludge 8.21.0's answer while lldb-dap is not there yet (exit 1, the
/// JSON still on stdout).
const WILL_INSTALL: &str = r#"{"ready":false,"state":"will-install","adapter":null,"from":null,"line":"rust debugging: lldb-dap will be installed on first debug (brew install lldb)","install":"brew install lldb","blocked":null}"#;

/// The real issei behind `bin/issei`, answering `--version` with
/// `version` (the file name stays `issei`: the one-tab route needs it).
fn issei_at(sc: &Sc, version: &str) {
    std::fs::rename(sc.path("bin/issei"), sc.path("bin/issei-real")).expect("move the real issei");
    let real = sc.path("bin/issei-real").display().to_string();
    sc.install(
        "issei",
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'issei {version}'; exit 0; }}\nexec '{real}' \"$@\"\n"
        ),
    );
}

/// A stand-in Kludge at `version` whose native check answers `check`
/// (exit 1); anything else: nothing, exit 0.
fn kludge(sc: &Sc, version: &str, check: &str) {
    sc.stand_in(
        "kludge",
        &format!(
            "case \"$1\" in\n--version) echo 'kludge {version}'; exit 0;;\n\
             debug) [ \"$2\" = --native-check ] && {{ printf '%s\\n' '{check}'; exit 1; }};;\n\
             esac\nexit 0"
        ),
    );
}

/// `shop` onboarded, its `api` debugged with its Rust side (Issei's
/// *native debug* on: a crate Issei would find in its venv, set by hand
/// here), and Issei's listing saying so.
fn native_shop(sc: &Sc) {
    sc.shop("test:\n\t@echo ok\n");
    sc.issei(&[
        "app",
        "set",
        "shop",
        "api",
        "--native-debug",
        "on",
        "--json",
    ]);
    let list: serde_json::Value =
        serde_json::from_str(&sc.issei(&["list", "--json"])).expect("issei list --json");
    let api = &list[0]["apps"][0];
    assert_eq!(api["native_debug"], "on", "{list}");
    assert!(api["native"].is_object(), "no native for api: {list}");
}

/// Projects › Run with `shop`'s row on screen.
#[track_caller]
fn run_level(p: &mut Panel) {
    p.send(crate::Event::ShowIssei);
    p.wait_text("All projects");
    p.select("Run");
    p.key(Key::Enter);
    p.wait_text("shop");
}

/// The `--native-check` calls Kludge got.
fn checks(sc: &Sc) -> usize {
    sc.calls("kludge")
        .iter()
        .filter(|c| c.iter().any(|a| a == "--native-check"))
        .count()
}

scenario! {
    /// 3.56.0: with Issei 7.4.0 and Kludge 8.21.0, `shop`'s Run row says
    /// `debug python + rust` and the line under it says lldb-dap will be
    /// installed on the first debug (Kludge's `will-install`, exit 1);
    /// Kludge is asked once, and nothing is installed or attached.
    fn a_native_app_shows_python_and_rust_and_what_the_rust_side_needs(sc) {
        issei_at(sc, "7.4.0");
        kludge(sc, "8.21.0", WILL_INSTALL);
        native_shop(sc);
        let mut p = sc.panel();
        run_level(&mut p);
        p.wait_text("debug python + rust");
        p.wait_text("will be installed on first debug (brew install lldb)");
        let row = p.screen().line("debug python + rust").unwrap_or_default().to_string();
        assert!(row.contains("shop"), "not shop's row: {row:?}\n{}", p.screen().dump());
        // More frames, more visits: still one check.
        p.pump(std::time::Duration::from_millis(500));
        assert_eq!(checks(sc), 1, "{:?}", sc.calls("kludge"));
        let calls = sc.calls("kludge");
        assert!(
            calls.iter().all(|c| c.first().map(String::as_str) != Some("debug")
                || c == &["debug", "--native-check", "--json"]),
            "Kludge was asked to debug: {calls:?}"
        );
    }
}

scenario! {
    /// 3.56.0: with Kludge 8.20.1 the row stays as it was (no python +
    /// rust, no line) and the native check is never run.
    fn an_older_kludge_keeps_the_row_as_it_was(sc) {
        issei_at(sc, "7.4.0");
        kludge(sc, "8.20.1", WILL_INSTALL);
        native_shop(sc);
        let mut p = sc.panel();
        run_level(&mut p);
        p.wait_text("1 app");
        // Kludge's version is read before the row could change.
        wait_for("kludge --version", REACT, || {
            p.frame();
            sc.calls("kludge").iter().any(|c| c == &["--version"])
        });
        p.pump(std::time::Duration::from_millis(500));
        assert!(!p.screen().has("python + rust"), "{}", p.screen().dump());
        assert!(!p.screen().has("will be installed"), "{}", p.screen().dump());
        assert_eq!(checks(sc), 0, "{:?}", sc.calls("kludge"));
    }
}
