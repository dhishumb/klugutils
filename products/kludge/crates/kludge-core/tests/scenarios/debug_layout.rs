//! The user's report (8.20.0): debugging a project did not show where
//! Variables and Breakpoints go until an app stopped. Now, at 100
//! columns or more, the debug column is there from the start with what
//! fills each part; `<leader> d k` swaps it with the file tree.

use crate::common::*;
use kludge_scenario::fakes::issei_script;
use serde_json::json;

/// A home with a fake Issei whose launch runs one app, `web`, in run mode.
pub fn with_fake_issei(name: &str) -> (Scratch, std::path::PathBuf) {
    let mut s = scratch(name);
    let proj = project(&s);
    s.install(
        "issei",
        &issei_script(&[
            json!({"type": "planned", "apps": [{"app": "web", "kind": "python", "role": "service",
                "port": 8500, "debug_port": null, "argv": [], "venv": null, "mode": "run", "adapter": null}]}),
            json!({"type": "spawned", "app": "web", "pid": 1}),
            json!({"type": "output", "app": "web", "stream": "stdout", "line": "web says hello"}),
        ]),
    );
    s.start_server();
    (s, proj)
}

const EMPTY_VARIABLES: &str = "shown when an app stops";
const NO_BREAKPOINTS: &str = "F9 on a line to set one";

#[test]
fn project_debug_shows_the_debug_column_from_the_start_when_wide() {
    let (s, proj) = with_fake_issei("debug-wide");
    let t = s.client(&["debug", "--project", "acme"], &proj, 40, 150);
    t.wait_text("web says hello", START);
    t.wait_until("the debug column's empty states", REACT, |s| {
        s.contains("Locals")
            && s.contains(EMPTY_VARIABLES)
            && s.contains("Watches")
            && s.contains("Breakpoints")
            && s.contains(NO_BREAKPOINTS)
    });
    // `<leader> d k`: the file tree in its place...
    t.keys(&[SPACE, "d", "k"]);
    t.wait_until("the file tree in the column's place", REACT, |s| {
        s.contains("README.txt") && !s.contains(EMPTY_VARIABLES)
    });
    // ...and back.
    t.keys(&[ESC, SPACE, "d", "k"]);
    t.wait_until("the debug column back", REACT, |s| {
        s.contains(EMPTY_VARIABLES) && !s.contains("README.txt")
    });
    drop(t);
    s.finish();
}

#[test]
fn project_debug_keeps_the_column_away_when_narrow() {
    let (s, proj) = with_fake_issei("debug-narrow");
    let t = s.client(&["debug", "--project", "acme"], &proj, 30, 80);
    t.wait_text("web says hello", START);
    t.settle(ms(500), REACT);
    assert!(
        !t.shot().contains(EMPTY_VARIABLES),
        "{}",
        t.failure("no debug column at 80 columns")
    );
    drop(t);
    s.finish();
}
