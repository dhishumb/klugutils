//! `locustfile*.py` → a Locust app: a task by default (headless run
//! against the services), with a `run` that opens the web UI instead.
//! Locust reads `LOCUST_HOST` from the environment, so the target host
//! comes from the env like everything else.

use std::path::Path;

use crate::model::{App, AppKind, AppRole, DebugKind};

use super::rel;

/// Whether a `pyproject.toml` sits in `dir` or an ancestor within
/// `root` — then locust runs through `uv run`.
fn under_uv(root: &Path, dir: &Path) -> bool {
    let mut d = dir.to_path_buf();
    loop {
        if d.join("pyproject.toml").exists() {
            return true;
        }
        if d == root {
            return false;
        }
        match d.parent() {
            Some(p) if p.starts_with(root) => d = p.to_path_buf(),
            _ => return false,
        }
    }
}

pub fn detect(root: &Path, path: &Path) -> App {
    let dir = path.parent().unwrap_or(root);
    let file = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "locustfile.py".into());
    let prefix: Vec<String> = if under_uv(root, dir) {
        vec!["uv".into(), "run".into(), "locust".into()]
    } else {
        vec!["locust".into()]
    };
    let mut app = App::new("locust", rel(root, dir), AppKind::Locust);
    app.role = AppRole::Task;
    app.run = prefix
        .iter()
        .cloned()
        .chain(
            ["-f", &file, "--web-port", "{port}"]
                .iter()
                .map(|s| s.to_string()),
        )
        .collect();
    app.test = prefix
        .iter()
        .cloned()
        .chain(
            [
                "-f",
                &file,
                "--headless",
                "-u",
                "10",
                "-r",
                "2",
                "--run-time",
                "30s",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .collect();
    app.debug = app.run.clone();
    app.debug_kind = DebugKind::None;
    app.port_key = Some("LOCUST_WEB_PORT".into());
    app.default_port = Some(8089);
    app
}
