//! `pyproject.toml` → a Python app run through `uv`.
//!
//! Precedence: an explicit `[tool.issei]` table, then a console script,
//! then a FastAPI / Flask app object we can find, then `manage.py`, then
//! `main.py` / `app.py` / `server.py`, else a task that runs the package.

use std::path::{Path, PathBuf};

use toml::Value;

use crate::model::{App, AppKind, AppRole, DebugKind, VenvSetting};

use super::{SKIP_DIRS, rel};

const DEBUGPY: [&str; 9] = [
    "uv",
    "run",
    "--with",
    "debugpy",
    "python",
    "-m",
    "debugpy",
    "--listen",
    "127.0.0.1:{debug_port}",
];

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn debug_with(tail: &[&str]) -> Vec<String> {
    let mut argv = strs(&DEBUGPY);
    argv.extend(strs(tail));
    argv
}

/// Every dependency name mentioned anywhere in the project tables.
fn dependency_names(doc: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_list = |v: Option<&Value>| {
        if let Some(arr) = v.and_then(Value::as_array) {
            for d in arr.iter().filter_map(Value::as_str) {
                let name: String = d
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .collect();
                out.push(name.to_ascii_lowercase().replace('_', "-"));
            }
        }
    };
    push_list(doc.get("project").and_then(|p| p.get("dependencies")));
    if let Some(opt) = doc
        .get("project")
        .and_then(|p| p.get("optional-dependencies"))
        .and_then(Value::as_table)
    {
        for v in opt.values() {
            push_list(Some(v));
        }
    }
    if let Some(groups) = doc.get("dependency-groups").and_then(Value::as_table) {
        for v in groups.values() {
            push_list(Some(v));
        }
    }
    if let Some(dev) = doc
        .get("tool")
        .and_then(|t| t.get("uv"))
        .and_then(|u| u.get("dev-dependencies"))
    {
        push_list(Some(dev));
    }
    out
}

/// Find a `.py` file (depth ≤ 3) containing `needle`, as a dotted module
/// path relative to the app dir with a leading `src.` stripped.
fn find_module_with(dir: &Path, needle: &str) -> Option<String> {
    fn walk(dir: &Path, base: &Path, depth: usize, needle: &str, out: &mut Option<PathBuf>) {
        if out.is_some() || depth > 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && name != "tests" {
                    walk(&p, base, depth + 1, needle, out);
                }
            } else if name.ends_with(".py")
                && std::fs::read_to_string(&p).is_ok_and(|s| s.contains(needle))
            {
                *out = Some(p.strip_prefix(base).unwrap_or(&p).to_path_buf());
                return;
            }
        }
    }
    let mut found = None;
    walk(dir, dir, 0, needle, &mut found);
    let f = found?;
    let mut parts: Vec<String> = f
        .with_extension("")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if parts.first().is_some_and(|p| p == "src") {
        parts.remove(0);
    }
    Some(parts.join("."))
}

pub fn detect(root: &Path, path: &Path) -> anyhow::Result<Option<(App, Vec<String>)>> {
    let text = std::fs::read_to_string(path)?;
    let doc: Value = text
        .parse()
        .map_err(|e| anyhow::anyhow!("pyproject.toml: {e}"))?;
    let dir = path.parent().unwrap_or(root);
    let Some(project) = doc.get("project") else {
        return Ok(None);
    };
    let name = project
        .get("name")
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| {
            dir.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string()
        });
    let package = name.replace('-', "_");
    let mut notes = Vec::new();
    let mut app = App::new(
        crate::model::slugify(&name),
        rel(root, dir),
        AppKind::Python,
    );
    app.name = name.clone();
    app.debug_kind = DebugKind::Debugpy;

    let deps = dependency_names(&doc);
    let has = |d: &str| deps.iter().any(|x| x == d);
    let tool = doc.get("tool").and_then(|t| t.get("issei"));
    let tool_list = |k: &str| -> Option<Vec<String>> {
        tool.and_then(|t| t.get(k))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
    };

    let scripts = project.get("scripts").and_then(Value::as_table);
    let first_script = scripts.and_then(|s| s.iter().next());

    if let Some((script_name, target)) = first_script {
        app.run = strs(&["uv", "run", script_name]);
        app.role = AppRole::Service;
        if let Some((module, func)) = target.as_str().and_then(|t| t.split_once(':')) {
            let code = format!("from {module} import {func}; {func}()");
            app.debug = debug_with(&["-c", &code]);
        }
    } else if has("fastapi") || has("uvicorn") {
        let module = find_module_with(dir, "FastAPI(").unwrap_or_else(|| format!("{package}.main"));
        let target = format!("{module}:app");
        app.role = AppRole::Service;
        app.run = strs(&[
            "uv",
            "run",
            "uvicorn",
            &target,
            "--host",
            "127.0.0.1",
            "--port",
            "{port}",
        ]);
        app.debug = debug_with(&[
            "-m",
            "uvicorn",
            &target,
            "--host",
            "127.0.0.1",
            "--port",
            "{port}",
        ]);
    } else if has("flask") {
        let module = find_module_with(dir, "Flask(").unwrap_or_else(|| format!("{package}.app"));
        app.role = AppRole::Service;
        app.run = strs(&[
            "uv", "run", "flask", "--app", &module, "run", "--port", "{port}",
        ]);
        app.debug = debug_with(&["-m", "flask", "--app", &module, "run", "--port", "{port}"]);
    } else if dir.join("manage.py").exists() {
        app.role = AppRole::Service;
        app.run = strs(&[
            "uv",
            "run",
            "python",
            "manage.py",
            "runserver",
            "127.0.0.1:{port}",
        ]);
        app.debug = debug_with(&["manage.py", "runserver", "--noreload", "127.0.0.1:{port}"]);
    } else if let Some(entry) = ["main.py", "app.py", "server.py"]
        .into_iter()
        .find(|f| dir.join(f).exists())
    {
        app.role = AppRole::Service;
        app.run = strs(&["uv", "run", "python", entry]);
        app.debug = debug_with(&[entry]);
    } else {
        app.role = AppRole::Task;
        app.run = strs(&["uv", "run", "python", "-m", &package]);
        app.debug = debug_with(&["-m", &package]);
    }

    if dir.join("manage.py").exists() && app.test.is_empty() {
        app.test = if has("pytest-django") || has("pytest") {
            strs(&["uv", "run", "pytest"])
        } else {
            strs(&["uv", "run", "python", "manage.py", "test"])
        };
    } else if has("pytest") || dir.join("tests").is_dir() {
        app.test = strs(&["uv", "run", "pytest"]);
    }

    // Explicit overrides.
    if let Some(v) = tool_list("run") {
        app.run = v;
    }
    if let Some(v) = tool_list("test") {
        app.test = v;
    }
    if let Some(v) = tool_list("debug") {
        app.debug = v;
    }
    if let Some(v) = tool_list("debug_pre") {
        app.debug_pre = v;
    }
    if let Some(pk) = tool.and_then(|t| t.get("port_key")).and_then(Value::as_str) {
        app.port_key = Some(pk.to_string());
    }
    // No entry file is a weak sign of a one-shot task: a run command
    // that serves (a server launcher, a `{port}` to listen on) or a
    // port key set says otherwise. `[tool.issei] role` still decides.
    if app.role == AppRole::Task && (super::serves(&app.run) || app.port_key.is_some()) {
        app.role = AppRole::Service;
        if app.default_port.is_none() {
            app.default_port = super::vscode::port_in_args(&app.run);
        }
    }
    if let Some(role) = tool.and_then(|t| t.get("role")).and_then(Value::as_str)
        && let Ok(r) = role.parse()
    {
        app.role = r;
    }
    // `venv = "path"` (relative to this dir) or `venv = false`;
    // `venv_activate = true` runs the commands through its bin/activate.
    match tool.and_then(|t| t.get("venv")) {
        Some(Value::Boolean(false)) => app.venv = VenvSetting::Off,
        Some(Value::String(p)) => app.venv = p.parse().unwrap_or_default(),
        _ => {}
    }
    if tool
        .and_then(|t| t.get("venv_activate"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        app.venv_activate = true;
    }
    // `native_debug = "auto" | "on" | "off"` (7.4.0).
    if let Some(n) = tool
        .and_then(|t| t.get("native_debug"))
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
    {
        app.native_debug = n;
    }

    if !dir.join("uv.lock").exists() {
        notes.push(format!(
            "{}: no uv.lock; the first `uv run` will resolve and lock dependencies",
            app.app_id
        ));
    }
    Ok(Some((app, notes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_names_cover_all_tables() {
        let doc: Value = r#"
[project]
dependencies = ["Fast_API>=0.1", "uvicorn[standard]"]
[project.optional-dependencies]
x = ["flask"]
[dependency-groups]
dev = ["pytest>=8"]
[tool.uv]
dev-dependencies = ["ruff"]
"#
        .parse()
        .unwrap();
        assert_eq!(
            dependency_names(&doc),
            vec!["fast-api", "uvicorn", "flask", "pytest", "ruff"]
        );
    }

    #[test]
    fn module_path_strips_src() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("src/pkg")).unwrap();
        std::fs::write(t.path().join("src/pkg/web.py"), "app = FastAPI()").unwrap();
        assert_eq!(
            find_module_with(t.path(), "FastAPI(").as_deref(),
            Some("pkg.web")
        );
        assert_eq!(find_module_with(t.path(), "Flask("), None);
    }

    /// The guess for a folder with no entry file: a task, unless its
    /// run command serves or it has a port key; `[tool.issei] role`
    /// still decides.
    #[test]
    fn no_entry_file_is_a_task_unless_the_command_serves() {
        let guess = |tool: &str| {
            let t = tempfile::tempdir().unwrap();
            std::fs::write(t.path().join("worker.py"), "print('hi')\n").unwrap();
            std::fs::write(
                t.path().join("pyproject.toml"),
                format!("[project]\nname = \"acme\"\n\n[tool.issei]\n{tool}\n"),
            )
            .unwrap();
            let (app, _) = detect(t.path(), &t.path().join("pyproject.toml"))
                .unwrap()
                .unwrap();
            (app.role, app.default_port)
        };
        assert_eq!(guess(""), (AppRole::Task, None), "python -m acme");
        assert_eq!(
            guess(r#"run = ["uv", "run", "python", "worker.py"]"#),
            (AppRole::Task, None),
            "a plain script may serve, but nothing says so"
        );
        assert_eq!(
            guess(r#"run = ["uv", "run", "uvicorn", "acme:app", "--port", "9100"]"#),
            (AppRole::Service, Some(9100))
        );
        assert_eq!(
            guess(r#"run = ["uv", "run", "python", "-m", "http.server", "{port}"]"#),
            (AppRole::Service, None)
        );
        assert_eq!(
            guess(r#"run = ["gunicorn", "acme.wsgi"]"#),
            (AppRole::Service, None)
        );
        assert_eq!(
            guess(r#"port_key = "WORKER_PORT""#),
            (AppRole::Service, None)
        );
        assert_eq!(
            guess("run = [\"uv\", \"run\", \"uvicorn\", \"acme:app\"]\nrole = \"task\""),
            (AppRole::Task, None),
            "the stated role wins"
        );
    }
}
