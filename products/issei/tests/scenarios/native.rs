//! Debugging a Python app that loads a Rust extension (7.4.0): a debug
//! launch names the extension and the Python interpreter's pid in the
//! app's `debug_ready`, and `.vscode/launch.json` gets an lldb entry for
//! that pid beside the debugpy one; the app's *native debug* setting
//! turns it off.

use serde_json::Value;

use crate::common::*;

/// The team's own entry, there before any run: a merge keeps it.
const TEAMS: &str = r#"{
  // acme's own
  "version": "0.2.0",
  "configurations": [
    { "name": "Attach to the engine", "type": "lldb", "request": "attach", "pid": "${command:pickProcess}" }
  ]
}"#;

/// Its own debug ports: scenarios run four at a time, and the default
/// base (5678) is what every other debug scenario takes. A block of
/// them: issei takes the base for the first debugged app and the next
/// free port for each after it.
fn own_debug_ports(h: &Home) {
    let base = free_ports(4).to_string();
    h.ok(&["settings", "set", "python-debug-port-base", &base]);
}

fn launch_json(acme: &Acme) -> Value {
    let text = std::fs::read_to_string(acme.root.join(".vscode/launch.json")).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| c["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The api app's venv has the project's pyo3 crate installed editable
/// (`maturin develop`); worker is plain. Its `debug_ready` carries
/// `native` with the crate and the pid of the Python process itself -
/// under `uv run` a child of the group leader (`uv`), not the leader
/// that `pid` names - and launch.json holds the debugpy entry, an lldb
/// entry for that pid and the `python + rust` compound, the team's own
/// entry kept. Worker's `debug_ready` has no `native`.
#[test]
fn a_debug_launch_names_the_rust_extension_and_the_python_pid() {
    let h = Home::new("native-debug");
    let acme = Acme::with_native(&h);
    own_debug_ports(&h);
    h.s.write("home/work/acme/.vscode/launch.json", TEAMS);

    let mut l = h.launch(&["acme", "--mode", "debug", "--apps", "api,worker"]);
    let api = l.wait_event("api's debug_ready", |e| {
        e["type"] == "debug_ready" && e["app"] == "api"
    });
    // launch.json as it is the moment api's debug_ready is out: it was
    // written again with the pid before the event.
    let lj = launch_json(&acme);
    let worker = l.wait_event("worker's debug_ready", |e| {
        e["type"] == "debug_ready" && e["app"] == "worker"
    });
    l.wait_type("all_up");
    eprintln!("api debug_ready: {api}");

    // The extension, as the files say.
    let native = &api["native"];
    let krate = acme.root.join("nativedemo").canonicalize().unwrap();
    assert_eq!(native["crates"], serde_json::json!([krate]), "{api}");
    let module = acme
        .root
        .join("api/.venv/lib/python3.12/site-packages/nativedemo/nativedemo.cpython-312-darwin.so")
        .canonicalize()
        .unwrap();
    assert_eq!(native["modules"], serde_json::json!([module]), "{api}");
    assert_eq!(native["symbols"], "unknown", "a few bytes: no object file");
    assert_eq!(native["by"], "venv");
    assert!(worker.get("native").is_none(), "worker is plain: {worker}");

    // The pid: the stand-in python (a script its shell runs), a live
    // descendant of the group issei spawned, not its leader (`uv`).
    let leader = api["pid"].as_u64().unwrap() as u32;
    let python = native["python_pid"]
        .as_u64()
        .unwrap_or_else(|| panic!("no python_pid: {api}")) as u32;
    assert_ne!(python, leader, "{api}");
    assert!(procs::alive(python));
    assert!(
        procs::descendants(&[leader]).contains(&python),
        "{python} under {leader}: {:?}",
        procs::table()
    );
    let leader_cmd = procs::command_of(leader);
    let python_cmd = procs::command_of(python);
    eprintln!("leader {leader}: {leader_cmd}\npython {python}: {python_cmd}");
    assert!(leader_cmd.contains("/bin/uv run"), "{leader_cmd}");
    assert!(
        python_cmd.contains("api/.venv/bin/python") && python_cmd.contains("-m debugpy"),
        "{python_cmd}"
    );

    // launch.json: the debugpy entry, the lldb entry with that pid, the
    // compounds, the team's own entry.
    eprintln!(
        "launch.json:\n{}",
        serde_json::to_string_pretty(&lj).unwrap()
    );
    assert_eq!(
        names(&lj, "configurations"),
        [
            "Attach to the engine",
            "issei: api (local)",
            "issei: api native (local)",
            "issei: worker (local)"
        ]
    );
    let entry = lj["configurations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "issei: api native (local)")
        .unwrap();
    assert_eq!(
        entry,
        &serde_json::json!({"type": "lldb", "request": "attach",
            "name": "issei: api native (local)", "pid": python,
            "sourceLanguages": ["rust"]})
    );
    assert_eq!(lj["configurations"][1]["type"], "debugpy");
    assert_eq!(
        names(&lj, "compounds"),
        ["issei: api python + rust (local)", "issei: all (local)"]
    );
    assert_eq!(
        lj["compounds"][0]["configurations"],
        serde_json::json!(["issei: api (local)", "issei: api native (local)"])
    );
    // The text a terminal sees says it too.
    assert!(
        l.stdout().contains(&format!(
            "  rust: python pid {python}, lldb attaches with \"issei: api native (local)\""
        )),
        "{}",
        l.stdout()
    );

    let spawned = l.spawned();
    assert_eq!(l.term(), Some(0), "stderr:\n{}", l.stderr());
    groups_gone(&spawned);
    // The team's entry is still there after the run.
    assert_eq!(
        names(&launch_json(&acme), "configurations")[0],
        "Attach to the engine"
    );
    drop(l);
    h.finish();
}

/// `issei app set acme api --native-debug off`: the next debug launch's
/// `debug_ready` has no `native`, and launch.json no native entry.
#[test]
fn native_debug_off_leaves_only_debugpy() {
    let h = Home::new("native-off");
    let acme = Acme::with_native(&h);
    own_debug_ports(&h);
    let out = h.ok(&["app", "set", "acme", "api", "--native-debug", "off"]);
    assert!(
        out.lines().any(|l| l == "acme/api: native debug off"),
        "{out}"
    );
    let mut l = h.launch(&["acme", "--mode", "debug", "--apps", "api"]);
    let api = l.wait_event("api's debug_ready", |e| {
        e["type"] == "debug_ready" && e["app"] == "api"
    });
    l.wait_type("all_up");
    assert!(api.get("native").is_none(), "{api}");
    let lj = launch_json(&acme);
    assert_eq!(names(&lj, "configurations"), ["issei: api (local)"]);
    assert!(lj.get("compounds").is_none(), "{lj}");
    let spawned = l.spawned();
    assert_eq!(l.term(), Some(0), "stderr:\n{}", l.stderr());
    groups_gone(&spawned);
    drop(l);
    h.finish();
}
