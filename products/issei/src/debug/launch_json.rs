//! `.vscode/launch.json` attach entries for a debug run.
//!
//! One `attach` configuration per app (js-debug by port, debugpy by
//! port, codelldb by pid) plus a compound, all named `issei: …` so a later
//! run replaces exactly ours and leaves the team's own entries alone.
//! The file is merged, JSONC-tolerant (comments and trailing commas in
//! the existing file are accepted; comments are not preserved).
//! nvim-dap reads the same file through `dap.ext.vscode.load_launchjs`.
//!
//! A debugpy app with a Rust extension (7.4.0, `launch::native`) keeps
//! its debugpy entry and gets an lldb `attach` entry for its Python
//! process, `issei: <app> native (<env>)` (`pid` the editor's process
//! picker until the Python pid is known at `debug_ready`, when the file
//! is written again), and a compound `issei: <app> python + rust
//! (<env>)` starting both.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{launch::LaunchPlan, model::DebugKind};

/// The prefix every issei-owned entry name carries.
pub const PREFIX: &str = "issei: ";

/// The prefix issei's entries carried before 2.3 (from the old
/// projectrunner name): a merge replaces them too, so they go on the
/// next write.
pub const OLD_PREFIX: &str = "pr: ";

/// The name of an app's attach configuration (the `config` of a
/// `debug_ready` event); `env` by its real name ([`LaunchPlan::env_name`]:
/// `xq1`, not the `dev` it is launched as).
pub fn config_name(app_id: &str, env: impl std::fmt::Display) -> String {
    format!("{PREFIX}{app_id} ({env})")
}

/// The name of a debugpy app's native (lldb) entry: `issei: <app>
/// native (<env>)`.
pub fn native_config_name(app_id: &str, env: impl std::fmt::Display) -> String {
    format!("{PREFIX}{app_id} native ({env})")
}

/// The name of the compound starting a debugpy app's two debuggers:
/// `issei: <app> python + rust (<env>)`.
pub fn native_compound_name(app_id: &str, env: impl std::fmt::Display) -> String {
    format!("{PREFIX}{app_id} python + rust ({env})")
}

/// Whether a configuration or compound name is issei's.
pub(crate) fn ours(name: &str) -> bool {
    name.starts_with(PREFIX) || name.starts_with(OLD_PREFIX)
}

/// The configurations and compounds for `plan` (apps that run in debug
/// mode with a debug kind only). `pids`: each app's process group (an
/// lldb app's pid); `native_pids`: the Python interpreter of a debugpy
/// app with a Rust extension, once known.
pub fn render(
    plan: &LaunchPlan,
    pids: &HashMap<String, u32>,
    native_pids: &HashMap<String, u32>,
    rust_launch_fallback: bool,
) -> Value {
    let mut configs = Vec::new();
    let mut names = Vec::new();
    let mut compounds = Vec::new();
    for a in &plan.apps {
        if a.mode != crate::model::Mode::Debug {
            continue;
        }
        let rel = a.cwd.strip_prefix(&a.root).unwrap_or(&a.cwd);
        let cwd = if rel.as_os_str().is_empty() {
            "${workspaceFolder}".to_string()
        } else {
            format!("${{workspaceFolder}}/{}", rel.display())
        };
        let n = config_name(&a.app_id, plan.env_name());
        let cfg = match a.debug_kind {
            DebugKind::Node => {
                let Some(port) = a.debug_port else { continue };
                json!({
                    "type": "node",
                    "request": "attach",
                    "name": n,
                    "address": "127.0.0.1",
                    "port": port,
                    "cwd": cwd,
                    "restart": true,
                    "skipFiles": ["<node_internals>/**"],
                })
            }
            DebugKind::Debugpy => {
                let Some(port) = a.debug_port else { continue };
                json!({
                    "type": "debugpy",
                    "request": "attach",
                    "name": n,
                    "connect": { "host": "127.0.0.1", "port": port },
                    "justMyCode": false,
                    "pathMappings": [{ "localRoot": cwd, "remoteRoot": "." }],
                })
            }
            DebugKind::Lldb => {
                // Before a run no pid exists: let the editor ask for it.
                let pid = pids
                    .get(&a.app_id)
                    .map(|p| json!(p))
                    .unwrap_or_else(|| json!("${command:pickProcess}"));
                let program = a
                    .debug_program
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                if rust_launch_fallback {
                    let env: serde_json::Map<String, Value> = a
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect();
                    configs.push(json!({
                        "type": "lldb",
                        "request": "launch",
                        "name": format!("{PREFIX}{} launch ({})", a.app_id, plan.env_name()),
                        "program": program,
                        "cwd": cwd,
                        "env": env,
                        "sourceLanguages": ["rust"],
                    }));
                }
                json!({
                    "type": "lldb",
                    "request": "attach",
                    "name": n,
                    "pid": pid,
                    "program": program,
                    "sourceLanguages": ["rust"],
                })
            }
            DebugKind::None => continue,
        };
        names.push(n.clone());
        configs.push(cfg);
        // The Python process's Rust side: lldb attaches to the
        // interpreter (the editor asks for the pid until it is known).
        if a.debug_kind == DebugKind::Debugpy && a.native.is_some() {
            let native = native_config_name(&a.app_id, plan.env_name());
            let pid = native_pids
                .get(&a.app_id)
                .map(|p| json!(p))
                .unwrap_or_else(|| json!("${command:pickProcess}"));
            configs.push(json!({
                "type": "lldb",
                "request": "attach",
                "name": native,
                "pid": pid,
                "sourceLanguages": ["rust"],
            }));
            compounds.push(json!({
                "name": native_compound_name(&a.app_id, plan.env_name()),
                "configurations": [n, native],
            }));
            names.push(native);
        }
    }
    let mut out = json!({ "version": "0.2.0", "configurations": configs });
    if names.len() > 1 {
        compounds.push(json!({
            "name": format!("{PREFIX}all ({})", plan.env_name()),
            "configurations": names,
        }));
    }
    if !compounds.is_empty() {
        out["compounds"] = Value::Array(compounds);
    }
    out
}

/// Merge `generated` into an existing launch.json text: entries whose
/// name starts with [`PREFIX`] (or the old [`OLD_PREFIX`]) are
/// replaced, everything else is kept.
pub fn merge_into(existing: Option<&str>, generated: &Value) -> Result<String, String> {
    let mut base = match existing {
        Some(text) if !text.trim().is_empty() => parse_jsonc(text)?,
        _ => json!({ "version": "0.2.0" }),
    };
    if !base.is_object() {
        return Err("launch.json is not an object".into());
    }
    for key in ["configurations", "compounds"] {
        let mut kept: Vec<Value> = base
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| !c.get("name").and_then(Value::as_str).is_some_and(ours))
            .collect();
        if let Some(new) = generated.get(key).and_then(Value::as_array) {
            kept.extend(new.iter().cloned());
        }
        if kept.is_empty() && key == "compounds" {
            if let Some(o) = base.as_object_mut() {
                o.remove(key);
            }
            continue;
        }
        base[key] = Value::Array(kept);
    }
    if base.get("version").is_none() {
        base["version"] = json!("0.2.0");
    }
    serde_json::to_string_pretty(&base).map_err(|e| e.to_string())
}

/// Write the merged file into every project's `<root>/.vscode/launch.json`
/// (a plan may span projects; each repo gets its own apps) and a copy
/// under the store's `launch/<slug>.json`; a project none of whose apps
/// runs in debug mode is left alone. Returns the first repo path.
pub fn write(
    plan: &LaunchPlan,
    pids: &HashMap<String, u32>,
    native_pids: &HashMap<String, u32>,
    store_root: &Path,
    rust_launch_fallback: bool,
) -> anyhow::Result<PathBuf> {
    let copy_dir = store_root.join("launch");
    crate::db::private_dir(&copy_dir)?;
    let mut first = None;
    for (slug, root) in plan.projects() {
        let apps: Vec<_> = plan
            .apps
            .iter()
            .filter(|a| a.project_slug == slug)
            .cloned()
            .collect();
        if !apps.iter().any(|a| a.mode == crate::model::Mode::Debug) {
            continue;
        }
        let sub = LaunchPlan {
            project_slug: slug.clone(),
            project_id: None,
            root: root.clone(),
            env: plan.env,
            mode: plan.mode,
            apps,
            ordered: plan.ordered,
            db_env: plan.db_env.clone(),
        };
        let generated = render(&sub, pids, native_pids, rust_launch_fallback);
        let dir = root.join(".vscode");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("launch.json");
        let existing = std::fs::read_to_string(&path).ok();
        let merged = merge_into(existing.as_deref(), &generated)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        std::fs::write(&path, &merged)?;
        std::fs::write(
            copy_dir.join(format!("{slug}.json")),
            serde_json::to_string_pretty(&generated)?,
        )?;
        first.get_or_insert(path);
    }
    Ok(first.unwrap_or_else(|| plan.root.join(".vscode/launch.json")))
}

/// Parse JSONC text; an error names its line.
pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    serde_json::from_str(&jsonc_to_json(text)).map_err(|e| {
        let msg = e.to_string();
        let msg = match msg.rfind(" at line ") {
            Some(i) => msg[..i].to_string(),
            None => msg,
        };
        format!("line {}: {msg}", e.line())
    })
}

/// JSONC -> JSON: `//` and `/* */` comments become spaces (newlines
/// kept, so error lines still match the file) and a comma before `]` /
/// `}` goes; nothing inside a string is touched. (From kludge-dap.)
pub fn jsonc_to_json(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut no_comments = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            no_comments.push(c);
            if c == '\\' && i + 1 < chars.len() {
                no_comments.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match (c, chars.get(i + 1)) {
            ('"', _) => {
                in_str = true;
                no_comments.push(c);
                i += 1;
            }
            ('/', Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    no_comments.push(' ');
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                no_comments.push_str("  ");
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    no_comments.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
                if i < chars.len() {
                    no_comments.push_str("  ");
                    i += 2;
                }
            }
            _ => {
                no_comments.push(c);
                i += 1;
            }
        }
    }
    let chars: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(chars.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if matches!(next, Some(']') | Some('}')) {
                out.push(' ');
            } else {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EnvName;
    use crate::{
        launch::{AppLaunch, ReadyCheck},
        model::{AppKind, AppRole, Mode},
    };

    fn app(id: &str, dir: &str, kind: DebugKind, debug_port: Option<u16>) -> AppLaunch {
        AppLaunch {
            app_id: id.into(),
            project_slug: "p".into(),
            root: PathBuf::from("/repo"),
            kind: AppKind::Custom,
            role: AppRole::Service,
            pre: None,
            argv: vec!["x".into()],
            cwd: PathBuf::from("/repo").join(dir),
            env: vec![("PORT".into(), "1".into())],
            env_unset: Vec::new(),
            base: Default::default(),
            origins: Default::default(),
            venv: None,
            env_target: PathBuf::from("/repo/.env"),
            env_source: None,
            env_text: String::new(),
            env_policy: crate::model::EnvPolicy::Replace,
            env_kept: 0,
            port: Some(1),
            debug_port,
            ready: ReadyCheck::Tcp(1),
            debug_kind: kind,
            debug_program: (kind == DebugKind::Lldb)
                .then(|| PathBuf::from("/repo/target/debug/gw")),
            warnings: Vec::new(),
            errors: Vec::new(),
            notes: Vec::new(),
            mode: Mode::Debug,
            debug_wait: false,
            secret_keys: Vec::new(),
            entry: None,
            native: None,
        }
    }

    fn plan() -> LaunchPlan {
        LaunchPlan {
            project_slug: "p".into(),
            project_id: None,
            root: PathBuf::from("/repo"),
            env: EnvName::Local,
            mode: Mode::Debug,
            apps: vec![
                app("api", "services/api", DebugKind::Node, Some(9229)),
                app("worker", "worker", DebugKind::Debugpy, Some(5678)),
                app("gw", "", DebugKind::Lldb, None),
                app("e2e", "e2e", DebugKind::None, None),
            ],
            ordered: false,
            db_env: None,
        }
    }

    #[test]
    fn renders_three_kinds_and_a_compound() {
        let pids: HashMap<String, u32> = [("gw".to_string(), 4242u32)].into_iter().collect();
        let v = render(&plan(), &pids, &HashMap::new(), false);
        let configs = v["configurations"].as_array().unwrap();
        assert_eq!(configs.len(), 3, "the None-kind app is skipped");
        assert_eq!(configs[0]["type"], "node");
        assert_eq!(configs[0]["port"], 9229);
        assert_eq!(configs[0]["cwd"], "${workspaceFolder}/services/api");
        assert_eq!(configs[1]["type"], "debugpy");
        assert_eq!(configs[1]["connect"]["port"], 5678);
        assert_eq!(configs[2]["type"], "lldb");
        assert_eq!(configs[2]["pid"], 4242);
        assert_eq!(configs[2]["program"], "/repo/target/debug/gw");
        let compound = &v["compounds"][0];
        assert_eq!(compound["name"], "issei: all (local)");
        assert_eq!(compound["configurations"].as_array().unwrap().len(), 3);
        // Fallback adds a launch config carrying env.
        let v = render(&plan(), &pids, &HashMap::new(), true);
        let configs = v["configurations"].as_array().unwrap();
        assert_eq!(configs.len(), 4);
        assert!(
            configs
                .iter()
                .any(|c| c["request"] == "launch" && c["env"]["PORT"] == "1")
        );
        // 6.0.0: a store env is named by its real name, not the `dev`
        // it is launched as.
        let mut xq1 = plan();
        xq1.env = EnvName::Dev;
        xq1.db_env = Some("xq1".into());
        let v = render(&xq1, &pids, &HashMap::new(), false);
        assert_eq!(v["configurations"][1]["name"], "issei: worker (xq1)");
        assert_eq!(v["compounds"][0]["name"], "issei: all (xq1)");
    }

    #[test]
    fn merge_keeps_foreign_entries_and_accepts_jsonc() {
        let existing = r#"{
  // the team's own
  "version": "0.2.0",
  "configurations": [
    { "name": "Run tests", "type": "node", "request": "launch", },
    { "name": "pr: stale (local)", "type": "node", "request": "attach" },
    { "name": "issei: older (local)", "type": "node", "request": "attach" },
    { "name": "prod: theirs", "type": "node", "request": "attach" },
  ],
  "compounds": [ { "name": "pr: all (local)", "configurations": ["pr: stale (local)"] } ]
}"#;
        // Both issei's old `pr: ` entries and its `issei: ` ones are
        // replaced; a name that merely starts with `pr` is not ours.
        let pids = HashMap::new();
        let generated = render(&plan(), &pids, &HashMap::new(), false);
        let merged = merge_into(Some(existing), &generated).unwrap();
        let v: Value = serde_json::from_str(&merged).unwrap();
        let names: Vec<&str> = v["configurations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        // gw has no pid: its lldb entry asks the editor to pick one.
        assert_eq!(
            names,
            vec![
                "Run tests",
                "prod: theirs",
                "issei: api (local)",
                "issei: worker (local)",
                "issei: gw (local)"
            ]
        );
        assert_eq!(
            v["configurations"][4]["pid"],
            Value::String("${command:pickProcess}".into())
        );
        assert_eq!(v["compounds"].as_array().unwrap().len(), 1);
        assert_eq!(
            v["compounds"][0]["configurations"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        // No existing file.
        let fresh: Value = serde_json::from_str(&merge_into(None, &generated).unwrap()).unwrap();
        assert_eq!(fresh["version"], "0.2.0");
        assert!(
            merge_into(Some("not json"), &generated)
                .unwrap_err()
                .contains("line 1")
        );
    }

    /// A debugpy app with a Rust extension.
    fn native_plan() -> LaunchPlan {
        let mut api = app("api", "api", DebugKind::Debugpy, Some(5678));
        api.native = Some(crate::launch::native::Native {
            crates: vec![PathBuf::from("/repo/nativedemo")],
            modules: vec![],
            symbols: crate::launch::native::Symbols::Yes,
            by: crate::launch::native::NativeBy::Venv,
        });
        LaunchPlan {
            apps: vec![api, app("worker", "worker", DebugKind::Debugpy, Some(5679))],
            ..plan()
        }
    }

    #[test]
    fn a_debugpy_app_with_a_rust_extension_gets_an_lldb_entry_and_a_compound() {
        let none = HashMap::new();
        let v = render(&native_plan(), &none, &none, false);
        let configs = v["configurations"].as_array().unwrap();
        let names: Vec<&str> = configs
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "issei: api (local)",
                "issei: api native (local)",
                "issei: worker (local)"
            ]
        );
        // The debugpy entry exactly as without one.
        let plain = render(&plan(), &none, &none, false);
        assert_eq!(configs[0]["type"], "debugpy");
        assert_eq!(
            configs[0].as_object().unwrap().keys().collect::<Vec<_>>(),
            plain["configurations"][1]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
        );
        // Before the Python pid is known, the editor asks for one.
        assert_eq!(
            configs[1],
            json!({"type": "lldb", "request": "attach", "name": "issei: api native (local)",
                   "pid": "${command:pickProcess}", "sourceLanguages": ["rust"]})
        );
        let compounds = v["compounds"].as_array().unwrap();
        assert_eq!(
            compounds[0],
            json!({"name": "issei: api python + rust (local)",
                   "configurations": ["issei: api (local)", "issei: api native (local)"]})
        );
        // `all` is everything this run debugs, the native entry too.
        assert_eq!(compounds[1]["name"], "issei: all (local)");
        assert_eq!(
            compounds[1]["configurations"],
            json!([
                "issei: api (local)",
                "issei: api native (local)",
                "issei: worker (local)"
            ])
        );
        // Once known, the pid (the Python interpreter's, not the group's).
        let groups: HashMap<String, u32> = [("api".to_string(), 100u32)].into_iter().collect();
        let py: HashMap<String, u32> = [("api".to_string(), 101u32)].into_iter().collect();
        let v = render(&native_plan(), &groups, &py, false);
        assert_eq!(v["configurations"][1]["pid"], 101);
        // Without one: no native entry, no per-app compound.
        let v = render(&plan(), &groups, &py, false);
        assert!(!v.to_string().contains("native"), "{v}");
    }

    #[test]
    fn merge_keeps_the_team_s_own_entries_beside_the_native_ones() {
        let existing = r#"{
  "version": "0.2.0",
  "configurations": [
    { "name": "Attach to Rust", "type": "lldb", "request": "attach", "pid": "${command:pickProcess}" },
    { "name": "issei: api native (local)", "type": "lldb", "request": "attach", "pid": 1 }
  ],
  "compounds": [ { "name": "Ours", "configurations": ["Attach to Rust"] },
                 { "name": "issei: api python + rust (local)", "configurations": [] } ]
}"#;
        let py: HashMap<String, u32> = [("api".to_string(), 4242u32)].into_iter().collect();
        let generated = render(&native_plan(), &HashMap::new(), &py, false);
        let v: Value =
            serde_json::from_str(&merge_into(Some(existing), &generated).unwrap()).unwrap();
        let names: Vec<&str> = v["configurations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Attach to Rust",
                "issei: api (local)",
                "issei: api native (local)",
                "issei: worker (local)"
            ]
        );
        assert_eq!(v["configurations"][2]["pid"], 4242);
        let compounds: Vec<&str> = v["compounds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            compounds,
            [
                "Ours",
                "issei: api python + rust (local)",
                "issei: all (local)"
            ]
        );
        // `issei debug attach-config` reads the store's copy: the native
        // entry is not an app of its own.
        let targets = crate::debug::attach::targets_from_copy(&generated, Path::new("/repo"));
        let apps: Vec<&str> = targets.iter().map(|t| t.app_id.as_str()).collect();
        assert_eq!(apps, ["api", "worker"]);
    }

    #[test]
    fn write_merges_in_place_and_copies_to_store() {
        let repo = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let mut p = plan();
        p.root = repo.path().to_path_buf();
        for a in &mut p.apps {
            a.cwd = repo.path().join(a.cwd.strip_prefix("/repo").unwrap());
            a.root = repo.path().to_path_buf();
        }
        let pids = HashMap::new();
        let path = write(&p, &pids, &pids, store.path(), false).unwrap();
        assert_eq!(path, repo.path().join(".vscode/launch.json"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["configurations"].as_array().unwrap().len(), 3);
        assert!(store.path().join("launch/p.json").exists());
        // Second write replaces, not duplicates.
        write(&p, &pids, &pids, store.path(), false).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["configurations"].as_array().unwrap().len(), 3);
        // A mixed run: only the debugged apps get entries.
        for a in &mut p.apps {
            if a.app_id != "worker" {
                a.mode = Mode::Run;
            }
        }
        write(&p, &pids, &pids, store.path(), false).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let names: Vec<&str> = v["configurations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["issei: worker (local)"]);
        assert!(v.get("compounds").is_none(), "{v}");
    }
}
