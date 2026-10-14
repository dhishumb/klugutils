//! `package.json` → a Node app (or a workspace container to skip).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{App, AppKind, AppRole, DebugKind};

use super::{ports, rel};

pub enum Found {
    App(Box<App>),
    /// A workspace root with no runnable script of its own.
    Container(PathBuf),
    Nothing,
}

/// The package manager implied by the lockfile in `dir` or any ancestor
/// up to `root`.
pub fn package_manager(root: &Path, dir: &Path) -> &'static str {
    let mut d = dir.to_path_buf();
    loop {
        if d.join("pnpm-lock.yaml").exists() {
            return "pnpm";
        }
        if d.join("yarn.lock").exists() {
            return "yarn";
        }
        if d.join("bun.lockb").exists() || d.join("bun.lock").exists() {
            return "bun";
        }
        if d.join("package-lock.json").exists() {
            return "npm";
        }
        if d == root {
            break;
        }
        match d.parent() {
            Some(p) if p.starts_with(root) => d = p.to_path_buf(),
            _ => break,
        }
    }
    "npm"
}

/// The script run by `<pm> run <name>`; `npm test` is special-cased.
fn run_script(pm: &str, name: &str) -> Vec<String> {
    if name == "test" {
        return vec![pm.into(), "test".into()];
    }
    vec![pm.into(), "run".into(), name.into()]
}

/// A debug argv for a script body, when its first word is a runner we
/// know how to hand an inspector flag to. Otherwise `None`: the caller
/// falls back to `NODE_OPTIONS` on the script itself.
pub fn debug_argv_for_script(body: &str) -> Option<Vec<String>> {
    let toks: Vec<&str> = body.split_whitespace().collect();
    let (first, rest) = toks.split_first()?;
    if rest
        .iter()
        .any(|t| *t == "&&" || *t == "||" || *t == "|" || *t == ";")
    {
        return None;
    }
    let inspect = "--inspect=127.0.0.1:{debug_port}".to_string();
    let rest: Vec<String> = rest.iter().map(|s| s.to_string()).collect();
    let mut argv: Vec<String> = match *first {
        "node" => vec!["node".into(), inspect],
        "nodemon" => vec!["nodemon".into(), inspect],
        "tsx" => vec!["node".into(), inspect, "--import".into(), "tsx".into()],
        "ts-node" => vec![
            "node".into(),
            inspect,
            "-r".into(),
            "ts-node/register".into(),
        ],
        _ => return None,
    };
    argv.extend(rest);
    Some(argv)
}

pub fn detect(root: &Path, pkg_path: &Path) -> anyhow::Result<Found> {
    let text = std::fs::read_to_string(pkg_path)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("package.json: {e}"))?;
    let dir = pkg_path.parent().unwrap_or(root);
    let scripts = v.get("scripts").and_then(Value::as_object);
    let script = |name: &str| -> Option<String> {
        scripts
            .and_then(|s| s.get(name))
            .and_then(Value::as_str)
            .map(String::from)
    };

    let dev_script = ["dev", "start:dev", "serve", "start"]
        .into_iter()
        .find(|n| script(n).is_some());
    let is_workspace = v.get("workspaces").is_some() || dir.join("pnpm-workspace.yaml").exists();
    if is_workspace && dev_script.is_none() {
        return Ok(Found::Container(dir.to_path_buf()));
    }
    if scripts.is_none() {
        return Ok(Found::Nothing);
    }

    let pm = package_manager(root, dir);
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .map(|n| n.rsplit('/').next().unwrap_or(n).to_string())
        .unwrap_or_else(|| {
            dir.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string()
        });
    let mut app = App::new(crate::model::slugify(&name), rel(root, dir), AppKind::Node);
    app.name = name;

    match dev_script {
        Some(s) => {
            app.role = AppRole::Service;
            app.run = run_script(pm, s);
            let body = script(s).unwrap_or_default();
            app.default_port = ports::port_from_script(&body);
            app.debug = match debug_argv_for_script(&body) {
                Some(argv) => argv,
                None => {
                    let mut argv =
                        vec!["NODE_OPTIONS=--inspect=127.0.0.1:{debug_port}".to_string()];
                    argv.extend(run_script(pm, s));
                    argv
                }
            };
            app.debug_kind = DebugKind::Node;
        }
        None => {
            app.role = AppRole::Task;
            if let Some(s) = ["test", "build", "lint"]
                .into_iter()
                .find(|n| script(n).is_some())
            {
                app.run = run_script(pm, s);
            }
        }
    }

    // Test: the `test` script unless it is npm's placeholder; else a
    // runner we see in devDependencies.
    let placeholder = |s: &str| s.contains("no test specified");
    app.test = match script("test") {
        Some(s) if !placeholder(&s) => run_script(pm, "test"),
        _ => {
            let dev_deps = v.get("devDependencies").and_then(Value::as_object);
            let has = |d: &str| dev_deps.is_some_and(|m| m.contains_key(d));
            if has("vitest") {
                vec![pm.into(), "exec".into(), "vitest".into(), "run".into()]
            } else if has("jest") {
                vec![pm.into(), "exec".into(), "jest".into()]
            } else {
                Vec::new()
            }
        }
    };
    Ok(Found::App(Box::new(app)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_rewrites() {
        assert_eq!(
            debug_argv_for_script("node src/index.js --flag").unwrap(),
            vec![
                "node",
                "--inspect=127.0.0.1:{debug_port}",
                "src/index.js",
                "--flag"
            ]
        );
        assert_eq!(
            debug_argv_for_script("tsx watch src/main.ts").unwrap(),
            vec![
                "node",
                "--inspect=127.0.0.1:{debug_port}",
                "--import",
                "tsx",
                "watch",
                "src/main.ts"
            ]
        );
        assert_eq!(
            debug_argv_for_script("ts-node src/main.ts").unwrap(),
            vec![
                "node",
                "--inspect=127.0.0.1:{debug_port}",
                "-r",
                "ts-node/register",
                "src/main.ts"
            ]
        );
        assert!(debug_argv_for_script("vite").is_none());
        assert!(
            debug_argv_for_script("node a.js && node b.js").is_none(),
            "compound scripts"
        );
        assert!(debug_argv_for_script("").is_none());
    }

    #[test]
    fn package_manager_from_lockfiles() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let sub = root.join("packages/a");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(package_manager(root, &sub), "npm");
        std::fs::write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(package_manager(root, &sub), "yarn", "ancestor lockfile");
        std::fs::write(sub.join("bun.lock"), "").unwrap();
        assert_eq!(package_manager(root, &sub), "bun", "nearest wins");
    }
}
