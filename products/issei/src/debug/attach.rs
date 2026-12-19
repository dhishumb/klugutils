//! What an editor you attach from (VS Code) needs for an app a debug
//! run started: one ready-to-paste `launch.json` configuration per app,
//! with absolute paths so it works wherever it is pasted (the project's
//! own `.vscode/launch.json`, a user-level `"launch"` setting, a
//! workspace file). Issei never writes it anywhere in the project: it is
//! shown, copied (`C` on the running screen) or printed (`issei debug
//! attach-config`, the text of `issei launch --mode debug`).
//!
//! Also: the project's own attach configurations (read only) that
//! already point at the port the app's debugger listens on, so the
//! owner is told to run theirs (`VS Code: run "Attach api"`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::model::DebugKind;

/// One app of a debug run that an editor can attach to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub app_id: String,
    pub adapter: DebugKind,
    /// The debugger's port (debugpy, node); `None` for lldb (by pid).
    pub port: Option<u16>,
    pub pid: u32,
    /// The folder the app runs in (its sources' root for the mappings).
    pub cwd: PathBuf,
}

/// The configuration's name: `Attach <app> (issei)`. Not `issei: …`:
/// that prefix is what Issei's own launch.json merge replaces, and a
/// pasted entry is the owner's.
pub fn name(app_id: &str) -> String {
    format!("Attach {app_id} (issei)")
}

/// The VS Code attach configuration for `t`; `None` when it has no
/// debugger to attach to.
pub fn vscode(t: &Target) -> Option<Value> {
    let cwd = t.cwd.display().to_string();
    Some(match (t.adapter, t.port) {
        (DebugKind::Debugpy, Some(port)) => json!({
            "name": name(&t.app_id),
            "type": "debugpy",
            "request": "attach",
            "connect": { "host": "127.0.0.1", "port": port },
            "pathMappings": [{ "localRoot": cwd, "remoteRoot": cwd }],
            "justMyCode": false,
        }),
        (DebugKind::Node, Some(port)) => json!({
            "name": name(&t.app_id),
            "type": "node",
            "request": "attach",
            "address": "127.0.0.1",
            "port": port,
            "cwd": cwd,
            "localRoot": cwd,
            "remoteRoot": cwd,
            "skipFiles": ["<node_internals>/**"],
        }),
        (DebugKind::Lldb, _) if t.pid > 0 => json!({
            "name": name(&t.app_id),
            "type": "lldb",
            "request": "attach",
            "pid": t.pid,
        }),
        _ => return None,
    })
}

/// The configurations of `targets` as one pasteable text: the entries
/// for `"configurations": [ … ]` of a launch.json, pretty, one after
/// another with commas. Empty when none has a debugger.
pub fn snippet(targets: &[Target]) -> String {
    targets
        .iter()
        .filter_map(vscode)
        .map(|v| serde_json::to_string_pretty(&v).expect("json"))
        .collect::<Vec<_>>()
        .join(",\n")
}

/// The targets in Issei's own copy of a project's attach entries (the
/// store's `launch/<slug>.json`, written by every debug launch of it):
/// each `issei: <app> (<env>)` configuration, its folder made absolute
/// under `root`.
pub fn targets_from_copy(copy: &Value, root: &Path) -> Vec<Target> {
    let mut out = Vec::new();
    for c in copy
        .get("configurations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
        if s("request") != "attach" {
            continue;
        }
        let Some(app_id) = s("name")
            .strip_prefix(super::launch_json::PREFIX)
            .and_then(|n| n.rsplit_once(" (").map(|(a, _)| a.to_string()))
        else {
            continue;
        };
        let folder = |rel: &str| -> PathBuf {
            match rel.strip_prefix("${workspaceFolder}") {
                Some(r) => match r.trim_start_matches('/') {
                    "" => root.to_path_buf(),
                    r => root.join(r),
                },
                None => PathBuf::from(rel),
            }
        };
        let port = |v: Option<&Value>| {
            v.and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
        };
        let (adapter, port, pid, cwd) = match s("type") {
            "debugpy" => (
                DebugKind::Debugpy,
                port(c.get("connect").and_then(|x| x.get("port"))),
                0,
                folder(
                    c.pointer("/pathMappings/0/localRoot")
                        .and_then(Value::as_str)
                        .unwrap_or("${workspaceFolder}"),
                ),
            ),
            "node" => (DebugKind::Node, port(c.get("port")), 0, folder(s("cwd"))),
            // 7.4.0: a debugpy app's native entry (`issei: <app> native
            // (<env>)`, no program) is that app's second debugger, not
            // an app of its own.
            "lldb" if app_id.ends_with(" native") && c.get("program").is_none() => continue,
            "lldb" => (
                DebugKind::Lldb,
                None,
                c.get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|p| u32::try_from(p).ok())
                    .unwrap_or(0),
                root.to_path_buf(),
            ),
            _ => continue,
        };
        out.push(Target {
            app_id,
            adapter,
            port,
            pid,
            cwd: if cwd.as_os_str().is_empty() {
                root.to_path_buf()
            } else {
                cwd
            },
        });
    }
    out
}

/// One configuration as one line (the launch's text output, the log).
pub fn one_line(t: &Target) -> Option<String> {
    vscode(t).map(|v| v.to_string())
}

/// The name of an attach configuration the project already has (its
/// `.vscode/launch.json`, then the app folder's; never Issei's own
/// `issei: …` entries) that attaches to `t`'s debugger: the same port,
/// a matching type (`debugpy` / `python` for debugpy, `node` /
/// `pwa-node` for node). Read only; a file that is not there or does
/// not parse is no match.
pub fn matching_config(root: &Path, t: &Target) -> Option<String> {
    let port = t.port?;
    let types: &[&str] = match t.adapter {
        DebugKind::Debugpy => &["debugpy", "python"],
        DebugKind::Node => &["node", "pwa-node"],
        _ => return None,
    };
    let mut files = vec![root.join(".vscode/launch.json")];
    if t.cwd != root {
        files.push(t.cwd.join(".vscode/launch.json"));
    }
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let Ok(doc) = super::launch_json::parse_jsonc(&text) else {
            continue;
        };
        for c in doc
            .get("configurations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
            let name = s("name");
            if name.is_empty() || super::launch_json::ours(name) || s("request") != "attach" {
                continue;
            }
            if !types.contains(&s("type")) {
                continue;
            }
            let their = c
                .get("connect")
                .and_then(|x| x.get("port"))
                .or_else(|| c.get("port"))
                .and_then(|p| {
                    p.as_u64()
                        .or_else(|| p.as_str().and_then(|s| s.trim().parse().ok()))
                });
            if their == Some(u64::from(port)) {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// The lines a terminal shows for `t` (after its `debug_ready` line):
/// the project's own matching config when there is one, and the
/// configuration to paste. No value of the app's env is in them.
pub fn lines(root: &Path, t: &Target) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(n) = matching_config(root, t) {
        out.push(format!(
            "  VS Code: run \"{n}\" (your launch.json; it attaches to port {})",
            t.port.unwrap_or_default()
        ));
    }
    if let Some(l) = one_line(t) {
        out.push(format!("  attach config (VS Code launch.json): {l}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(adapter: DebugKind, port: Option<u16>, cwd: &str) -> Target {
        Target {
            app_id: "api".into(),
            adapter,
            port,
            pid: 4242,
            cwd: PathBuf::from(cwd),
        }
    }

    #[test]
    fn debugpy_attaches_by_connect_with_its_folder_mapped() {
        let v = vscode(&t(DebugKind::Debugpy, Some(5678), "/src/shop/api")).unwrap();
        assert_eq!(
            v,
            json!({
                "name": "Attach api (issei)",
                "type": "debugpy",
                "request": "attach",
                "connect": {"host": "127.0.0.1", "port": 5678},
                "pathMappings": [{"localRoot": "/src/shop/api", "remoteRoot": "/src/shop/api"}],
                "justMyCode": false
            })
        );
    }

    #[test]
    fn node_attaches_by_port_and_lldb_by_pid() {
        let v = vscode(&t(DebugKind::Node, Some(9229), "/src/shop/web")).unwrap();
        assert_eq!(v["type"], "node");
        assert_eq!(v["request"], "attach");
        assert_eq!(v["port"], 9229);
        assert_eq!(v["address"], "127.0.0.1");
        assert_eq!(v["cwd"], "/src/shop/web");
        assert_eq!(v["localRoot"], "/src/shop/web");
        let l = vscode(&t(DebugKind::Lldb, None, "/x")).unwrap();
        assert_eq!(l["pid"], 4242);
        assert!(vscode(&t(DebugKind::Debugpy, None, "/x")).is_none());
        assert!(vscode(&t(DebugKind::None, Some(1), "/x")).is_none());
    }

    #[test]
    fn the_snippet_is_pasteable_inside_configurations() {
        let s = snippet(&[
            t(DebugKind::Debugpy, Some(5678), "/a"),
            t(DebugKind::Node, Some(9229), "/b"),
        ]);
        let arr: Value = serde_json::from_str(&format!("[{s}]")).unwrap();
        assert_eq!(arr.as_array().unwrap().len(), 2);
        assert_eq!(snippet(&[]), "");
    }

    #[test]
    fn issei_s_own_copy_reads_back_as_targets_with_absolute_folders() {
        let copy = json!({"configurations": [
            {"type": "debugpy", "request": "attach", "name": "issei: api (local)",
             "connect": {"host": "127.0.0.1", "port": 5678},
             "pathMappings": [{"localRoot": "${workspaceFolder}/services/api", "remoteRoot": "."}]},
            {"type": "node", "request": "attach", "name": "issei: web (local)",
             "address": "127.0.0.1", "port": 9229, "cwd": "${workspaceFolder}"},
            {"type": "lldb", "request": "launch", "name": "issei: core launch (local)"},
            {"type": "debugpy", "request": "attach", "name": "theirs", "connect": {"port": 1}},
        ]});
        let root = Path::new("/src/shop");
        let t = targets_from_copy(&copy, root);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].app_id, "api");
        assert_eq!(t[0].port, Some(5678));
        assert_eq!(t[0].cwd, Path::new("/src/shop/services/api"));
        assert_eq!(t[1].app_id, "web");
        assert_eq!((t[1].adapter, t[1].port), (DebugKind::Node, Some(9229)));
        assert_eq!(t[1].cwd, root);
    }

    #[test]
    fn the_project_s_own_attach_config_on_the_same_port_is_named() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".vscode")).unwrap();
        std::fs::write(
            d.path().join(".vscode/launch.json"),
            r#"{ // theirs
              "configurations": [
                {"name": "issei: api (local)", "type": "debugpy", "request": "attach", "connect": {"port": 5678}},
                {"name": "Run api", "type": "debugpy", "request": "launch", "program": "x.py"},
                {"name": "Attach other", "type": "debugpy", "request": "attach", "connect": {"port": 5999}},
                {"name": "Attach api", "type": "debugpy", "request": "attach", "connect": {"host": "localhost", "port": 5678}},
                {"name": "Attach web", "type": "node", "request": "attach", "port": "9229"},
              ]
            }"#,
        )
        .unwrap();
        let root = d.path();
        let py = Target {
            cwd: root.to_path_buf(),
            ..t(DebugKind::Debugpy, Some(5678), "/")
        };
        assert_eq!(matching_config(root, &py).as_deref(), Some("Attach api"));
        let node = Target {
            cwd: root.to_path_buf(),
            ..t(DebugKind::Node, Some(9229), "/")
        };
        assert_eq!(matching_config(root, &node).as_deref(), Some("Attach web"));
        let other = Target {
            cwd: root.to_path_buf(),
            ..t(DebugKind::Debugpy, Some(5680), "/")
        };
        assert_eq!(matching_config(root, &other), None);
        let l = lines(root, &py);
        assert_eq!(
            l[0],
            "  VS Code: run \"Attach api\" (your launch.json; it attaches to port 5678)"
        );
        assert!(l[1].starts_with("  attach config (VS Code launch.json): {"));
        // Nothing there: no match, no error.
        let nowhere = Target {
            cwd: root.join("nope"),
            ..py.clone()
        };
        assert_eq!(matching_config(&root.join("nope"), &nowhere), None);
    }
}
