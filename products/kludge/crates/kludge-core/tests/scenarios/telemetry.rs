//! The user's report (8.20.0): `[telemetry] debugpy` on the status row.
//! debugpy sends an `output` event of category `telemetry` at every
//! start; it must reach neither the status row nor a panel. Driven
//! through the real path: `kludge debug --project` -> a fake Issei whose
//! app's debugger "listens" -> a fake debugpy (DAP over TCP).

use crate::common::*;
use kludge_scenario::fakes::{FakeDap, issei_script};
use serde_json::json;

#[test]
fn adapter_telemetry_never_reaches_the_status_row_or_a_panel() {
    // Telemetry right after `initialize`, as debugpy sends it.
    let dap = FakeDap::start(vec![
        json!({"category": "telemetry", "output": "debugpy", "data": {"packageVersion": "1.8.0"}}),
    ]);
    let mut s = scratch("telemetry");
    let proj = project(&s);
    let root = proj.display().to_string();
    s.install(
        "issei",
        &issei_script(&[
            json!({"type": "planned", "apps": [{"app": "api", "kind": "python", "role": "service",
                "port": 8000, "debug_port": dap.port, "argv": [], "venv": null, "mode": "debug",
                "adapter": "debugpy"}]}),
            json!({"type": "spawned", "app": "api", "pid": 1}),
            json!({"type": "output", "app": "api", "stream": "stdout", "line": "api is starting"}),
            json!({"type": "debug_ready", "app": "api", "adapter": "debugpy", "port": dap.port, "pid": 1,
                "root": root, "cwd": root, "launch_json": null, "config": "api", "entry": null}),
        ]),
    );
    s.start_server();
    let t = s.client(&["debug", "--project", "acme"], &proj, 40, 150);
    t.watch("telemetry");
    t.wait_text("api is starting", START);
    t.wait_until("the fake adapter to be configured", REACT, |_| {
        dap.commands().iter().any(|c| c == "configurationDone")
    });
    t.wait_text("1 api [attached]", REACT);
    // Whatever the telemetry did is on screen by now.
    t.settle(ms(500), REACT);
    // A console line after it reaches the DEBUG CONSOLE (the console has
    // the keys; `c` shows it): the adapter's output is handled, and the
    // telemetry was left out of it.
    dap.output(json!({"category": "console", "output": "fake adapter console line\n"}));
    t.keys(&["c"]);
    t.wait_text("fake adapter console line", REACT);
    assert!(
        !t.seen("telemetry"),
        "{}",
        t.failure("telemetry on some frame")
    );
    drop(t);
    s.finish();
}
