//! Onboarding: turn a repo path into a [`Draft`] of apps with default
//! commands, port keys and env samples. Pure filesystem, no store; the
//! TUI runs it in `spawn_blocking` and the `add` command calls it
//! directly.
//!
//! The walk is shallow (depth ≤ 4) and skips build output, so a monorepo
//! of a few dozen packages scans in milliseconds.

pub mod browse;
pub mod deps;
pub mod locust;
pub mod make;
pub mod node;
pub mod ports;
pub mod python;
pub mod rust;
pub mod vscode;

use std::path::{Path, PathBuf};

use crate::{
    config::Config,
    envfile::EnvDoc,
    model::{App, AppKind, AppRole},
};

/// Directories never descended into.
pub const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    ".venv",
    "venv",
    "dist",
    "build",
    "__pycache__",
    ".next",
    "coverage",
    ".turbo",
    ".cache",
    ".idea",
    ".vscode",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
];

pub const MAX_DEPTH: usize = 4;

/// What a scan found; the user reviews it before it is stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub root: PathBuf,
    pub name: String,
    pub apps: Vec<App>,
    /// Things worth telling the user (a workspace container skipped,
    /// a missing lockfile, a sample used from the root).
    pub notes: Vec<String>,
    /// The project's own VS Code launch configs (`vscode`); the checked
    /// ones are stored as apps too.
    pub vscode: Vec<vscode::Candidate>,
}

/// Marker files the walk collects, in walk order.
#[derive(Debug, Default)]
struct Markers {
    package_json: Vec<PathBuf>,
    pyproject: Vec<PathBuf>,
    cargo: Vec<PathBuf>,
    locustfile: Vec<PathBuf>,
}

/// Scan `root` for apps. The root itself is canonicalised.
pub fn scan(root: &Path, cfg: &Config) -> anyhow::Result<Draft> {
    let root = root
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("{}: {e}", root.display()))?;
    if !root.is_dir() {
        anyhow::bail!("{} is not a directory", root.display());
    }
    let mut markers = Markers::default();
    walk(&root, 0, &mut markers);

    let mut draft = Draft {
        name: root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project")
            .to_string(),
        root: root.clone(),
        ..Default::default()
    };

    for p in &markers.package_json {
        match node::detect(&root, p) {
            Ok(node::Found::App(app)) => draft.apps.push(*app),
            Ok(node::Found::Container(dir)) => draft.notes.push(format!(
                "{}: workspace container (its packages are listed on their own)",
                rel(&root, &dir).display()
            )),
            Ok(node::Found::Nothing) => {}
            Err(e) => draft
                .notes
                .push(format!("{}: {e}", rel(&root, p).display())),
        }
    }
    for p in &markers.pyproject {
        if let Some(dir) = extension_crate(&root, p) {
            draft.notes.push(format!(
                "{}: a Rust extension (pyo3 / maturin) built into an app's venv, not an app of its own",
                rel(&root, &dir).display()
            ));
            continue;
        }
        match python::detect(&root, p) {
            Ok(Some((app, notes))) => {
                draft.apps.push(app);
                draft.notes.extend(notes);
            }
            Ok(None) => {}
            Err(e) => draft
                .notes
                .push(format!("{}: {e}", rel(&root, p).display())),
        }
    }
    for p in &markers.cargo {
        match rust::detect(&root, p) {
            Ok(apps) => draft.apps.extend(apps),
            Err(e) => draft
                .notes
                .push(format!("{}: {e}", rel(&root, p).display())),
        }
    }
    for p in &markers.locustfile {
        draft.apps.push(locust::detect(&root, p));
    }

    dedup_ids(&mut draft.apps);

    for app in &mut draft.apps {
        attach_sample(&root, app, cfg, &mut draft.notes);
    }
    draft
        .apps
        .sort_by(|a, b| a.dir.cmp(&b.dir).then(a.app_id.cmp(&b.app_id)));
    // Read only: nothing is written beside them.
    let (mut configs, notes) = vscode::read(&root, &draft.apps);
    // One program is one app: a config that runs a detected app's
    // program is that app's debug setup.
    vscode::mark_debug_setups(&mut configs, &draft.apps);
    draft.vscode = configs;
    draft.notes.extend(notes);
    Ok(draft)
}

fn walk(dir: &Path, depth: usize, m: &mut Markers) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_ref()) {
                walk(&path, depth + 1, m);
            }
            continue;
        }
        match name.as_ref() {
            "package.json" => m.package_json.push(path),
            "pyproject.toml" => m.pyproject.push(path),
            "Cargo.toml" => m.cargo.push(path),
            n if n.starts_with("locustfile") && n.ends_with(".py") => m.locustfile.push(path),
            _ => {}
        }
    }
}

/// `path` relative to `root`, `.` for the root itself.
/// 7.4.0: the folder of `pyproject`, when it is a Rust extension crate
/// (pyo3 / maturin, `launch::native::crate_of`) below the project's root
/// that names nothing to run (no `[project.scripts]`, no `[tool.issei]`):
/// it is built into another app's venv (`maturin develop`), not started.
/// Before, it became a task app with no venv of its own, and the launch
/// refused the whole project in pre-flight (seen in the Kludge check's
/// real run: `nativedemo: python app: no venv found`). A crate at the
/// root stays an app (the project may be the crate).
fn extension_crate(root: &Path, pyproject: &Path) -> Option<PathBuf> {
    let dir = pyproject.parent()?;
    if dir == root {
        return None;
    }
    crate::launch::native::crate_of(dir)?;
    let text = std::fs::read_to_string(pyproject).ok()?;
    let doc = text.parse::<toml::Table>().ok()?;
    let scripts = doc
        .get("project")
        .and_then(|p| p.get("scripts"))
        .and_then(toml::Value::as_table)
        .is_some_and(|s| !s.is_empty());
    let issei = doc.get("tool").and_then(|t| t.get("issei")).is_some();
    (!scripts && !issei).then(|| dir.to_path_buf())
}

pub fn rel(root: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(root) {
        Ok(r) if r.as_os_str().is_empty() => PathBuf::from("."),
        Ok(r) => r.to_path_buf(),
        Err(_) => path.to_path_buf(),
    }
}

/// Two apps with the same id get their dir appended.
fn dedup_ids(apps: &mut [App]) {
    let ids: Vec<String> = apps.iter().map(|a| a.app_id.clone()).collect();
    for (i, app) in apps.iter_mut().enumerate() {
        let dup = ids
            .iter()
            .enumerate()
            .any(|(j, id)| j != i && *id == app.app_id);
        if dup {
            let suffix = crate::model::slugify(&app.dir.display().to_string());
            if suffix != "project" {
                app.app_id = format!("{}-{}", app.app_id, suffix);
            }
        }
    }
}

/// Words that make an env-looking file a sample, a backup or not env
/// text at all (`.env.example`, `prod.env.bak`, `.env.vault`, issei's
/// own `.env.issei.bak`).
const NOT_ENV: &[&str] = &[
    "example",
    "examples",
    "sample",
    "samples",
    "template",
    "templates",
    "tmpl",
    "tpl",
    "dist",
    "default",
    "defaults",
    "schema",
    "vault",
    "keys",
    "bak",
    "backup",
    "orig",
    "old",
    "swp",
    "save",
    "issei",
    "gpg",
    "enc",
    "age",
    "lock",
    "md",
    "txt",
    "sh",
    "json",
    "yaml",
    "yml",
];

/// How likely a file name is to be a project's own env file: `.env`
/// (0), `.env.local` (1), another `.env.<name>` naming dev or local (2)
/// or anything else (3), `<name>.env` likewise (4, 5), `env` (6).
/// `None` = not one (a sample, a backup, an encrypted vault, `.envrc`).
pub fn env_file_rank(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let not = |rest: &str| {
        rest.split('.')
            .any(|w| w.is_empty() || NOT_ENV.contains(&w))
    };
    let devish = |rest: &str| rest.contains("dev") || rest.contains("local");
    match lower.as_str() {
        ".env" => Some(0),
        ".env.local" => Some(1),
        "env" => Some(6),
        _ => {
            if let Some(rest) = lower.strip_prefix(".env.") {
                (!not(rest)).then_some(if devish(rest) { 2 } else { 3 })
            } else if let Some(stem) = lower.strip_suffix(".env")
                && !stem.starts_with('.')
                && !stem.is_empty()
            {
                (!not(stem)).then_some(if devish(stem) { 4 } else { 5 })
            } else {
                None
            }
        }
    }
}

/// Env files directly in `dir` with their rank.
fn env_files_in(dir: &Path) -> Vec<(u8, String)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(u8, String)> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| e.metadata().map(|m| m.len() <= 1 << 20).unwrap_or(false))
        .filter_map(|e| {
            let n = e.file_name().to_str()?.to_string();
            env_file_rank(&n).map(|r| (r, n))
        })
        .collect();
    out.sort();
    out
}

/// The project's own env files (not samples), the likeliest first:
/// `.env`, `.env.local`, then other `.env.<name>`, `<name>.env` and
/// `env` files, at the root, in its `env/` and `config/` folders and in
/// each app's folder. Paths relative to `root`.
pub fn env_files(root: &Path, apps: &[App]) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = vec![PathBuf::new(), "env".into(), "config".into()];
    for a in apps {
        if a.dir.as_os_str() != "." && !places.contains(&a.dir) {
            places.push(a.dir.clone());
        }
    }
    let mut found: Vec<(u8, usize, PathBuf)> = Vec::new();
    for (i, place) in places.iter().enumerate() {
        for (rank, name) in env_files_in(&root.join(place)) {
            found.push((rank, i, place.join(name)));
        }
    }
    found.sort();
    let mut out: Vec<PathBuf> = Vec::new();
    for (_, _, p) in found {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// An app's own filled-in env file: its env target, else the likeliest
/// env file in its folder, then in the folders above it up to the root.
/// Relative to `root`.
pub fn own_env_file(root: &Path, app: &App) -> Option<PathBuf> {
    if root.join(&app.env_target).is_file() {
        return Some(app.env_target.clone());
    }
    let mut dir = root.join(&app.dir);
    loop {
        if let Some((_, n)) = env_files_in(&dir).into_iter().next() {
            return Some(rel(root, &dir.join(n)));
        }
        if dir == root {
            return None;
        }
        match dir.parent() {
            Some(p) if p.starts_with(root) => dir = p.to_path_buf(),
            _ => return None,
        }
    }
}

/// Find the app's env sample (its own dir first, then up to the root),
/// read the port key, default port and required keys from it, and fix
/// the role of kinds that depend on having a port.
fn attach_sample(root: &Path, app: &mut App, cfg: &Config, notes: &mut Vec<String>) {
    let app_dir = root.join(&app.dir);
    let mut dir = app_dir.clone();
    let mut found: Option<PathBuf> = None;
    loop {
        for name in &cfg.sample_names {
            let p = dir.join(name);
            if p.is_file() {
                found = Some(p);
                break;
            }
        }
        if found.is_some() || dir == *root {
            break;
        }
        match dir.parent() {
            Some(parent) if parent.starts_with(root) => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    let Some(sample) = found else {
        // No sample, but a filled-in env file (`.env`, `.env.local`,
        // `.env.dev`, …) is as good a list of keys: onboarding imports
        // it as the local env and seeds the other envs with its keys,
        // blank.
        if let Some(own) = own_env_file(root, app) {
            let text = std::fs::read_to_string(root.join(&own)).unwrap_or_default();
            keys_from_sample(app, &text);
            notes.push(format!(
                "{}: no env sample; its env file {} is used instead (imported as local, its keys blank in dev / qa / prod)",
                app.app_id,
                own.display()
            ));
        } else {
            notes.push(format!(
                "{}: no env sample and no env file found (onboarding asks for the env file)",
                app.app_id
            ));
        }
        finish_role(app);
        return;
    };
    if sample.parent() != Some(app_dir.as_path()) {
        let sample_dir = sample.parent().unwrap_or(root);
        app.env_target = rel(root, &sample_dir.join(".env"));
        if app.env_target.starts_with("./") {
            app.env_target = app.env_target.strip_prefix("./").unwrap().to_path_buf();
        }
        notes.push(format!(
            "{}: using sample {} (outside the app dir); .env will be written there",
            app.app_id,
            rel(root, &sample).display()
        ));
    }
    app.sample = Some(rel(root, &sample));
    let text = std::fs::read_to_string(&sample).unwrap_or_default();
    keys_from_sample(app, &text);
    finish_role(app);
}

/// Port key, default port and required keys, read from sample (or
/// `.env`) text.
fn keys_from_sample(app: &mut App, text: &str) {
    let vars = EnvDoc::parse(text).to_vars();
    let keys: Vec<&str> = vars.iter().map(|v| v.key.as_str()).collect();
    if app.port_key.is_none() {
        app.port_key = ports::port_key_from_keys(&keys);
    }
    if let Some(pk) = &app.port_key
        && app.default_port.is_none()
    {
        app.default_port = vars
            .iter()
            .find(|v| &v.key == pk)
            .and_then(|v| v.value.trim().parse().ok());
    }
    let mut required: Vec<String> = app.port_key.iter().cloned().collect();
    required.extend(
        vars.iter()
            .filter(|v| v.required && Some(&v.key) != app.port_key.as_ref())
            .map(|v| v.key.clone()),
    );
    app.required_keys = required;
}

/// Whether a run command plainly serves: it goes through a server
/// launcher (uvicorn, gunicorn, hypercorn, daphne, granian, `python -m
/// http.server`, `manage.py runserver`, `flask … run`) or names the
/// `{port}` it is given. A plain `python worker.py` or `node x.js` may
/// listen too, but that is not knowable from the command.
pub(crate) fn serves(argv: &[String]) -> bool {
    const LAUNCHERS: [&str; 5] = ["uvicorn", "gunicorn", "hypercorn", "daphne", "granian"];
    let name = |t: &str| {
        std::path::Path::new(t)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    argv.iter().any(|t| t.contains("{port}"))
        || argv.iter().any(|t| LAUNCHERS.contains(&name(t).as_str()))
        || argv.iter().any(|t| t == "http.server" || t == "runserver")
        || argv
            .iter()
            .position(|t| name(t) == "flask")
            .is_some_and(|i| argv[i + 1..].iter().any(|t| t == "run"))
}

fn finish_role(app: &mut App) {
    if app.default_port.is_none() && app.port_key.is_some() {
        app.default_port = ports::default_port(app.kind);
    }
    if app.kind == AppKind::Rust {
        app.role = if app.port_key.is_some() {
            AppRole::Service
        } else {
            AppRole::Task
        };
        if app.role == AppRole::Service && app.port_key.is_none() {
            app.port_key = Some("PORT".into());
        }
    }
    if app.role == AppRole::Service && app.port_key.is_none() {
        // A service needs a port to be probed; give it the conventional key.
        app.port_key = Some("PORT".into());
        if app.default_port.is_none() {
            app.default_port = ports::default_port(app.kind);
        }
        if !app.required_keys.iter().any(|k| k == "PORT") {
            app.required_keys.insert(0, "PORT".into());
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DebugKind;

    fn app<'a>(d: &'a Draft, id: &str) -> &'a App {
        d.apps.iter().find(|a| a.app_id == id).unwrap_or_else(|| {
            panic!(
                "no app {id} in {:?}",
                d.apps.iter().map(|a| &a.app_id).collect::<Vec<_>>()
            )
        })
    }

    #[test]
    fn a_command_serves_through_a_server_launcher_or_a_port() {
        let s = |argv: &[&str]| serves(&argv.iter().map(|t| t.to_string()).collect::<Vec<_>>());
        assert!(s(&["uv", "run", "uvicorn", "a:app"]));
        assert!(s(&["python", "-m", "uvicorn", "a:app"]));
        assert!(s(&[".venv/bin/gunicorn", "a.wsgi"]));
        assert!(s(&["hypercorn", "a:app"]));
        assert!(s(&["python", "-m", "http.server", "8000"]));
        assert!(s(&["python", "manage.py", "runserver"]));
        assert!(s(&["uv", "run", "flask", "--app", "a", "run"]));
        assert!(s(&["python", "worker.py", "--port", "{port}"]));
        assert!(!s(&["uv", "run", "python", "worker.py"]));
        assert!(!s(&["node", "server.js"]));
        assert!(!s(&["flask", "db", "upgrade"]), "flask without run");
        assert!(!s(&["uv", "run", "python", "-m", "acme"]));
    }

    #[test]
    fn node_single_app() {
        let d = scan(&fixture("node-single"), &Config::default()).unwrap();
        assert_eq!(d.apps.len(), 1);
        let a = app(&d, "web");
        assert_eq!(a.kind, AppKind::Node);
        assert_eq!(a.role, AppRole::Service);
        assert_eq!(a.dir, PathBuf::from("."));
        assert_eq!(a.run, vec!["npm", "run", "dev"]);
        assert_eq!(a.test, vec!["npm", "test"]);
        assert_eq!(
            a.debug,
            vec!["node", "--inspect=127.0.0.1:{debug_port}", "src/index.js"]
        );
        assert_eq!(a.debug_kind, DebugKind::Node);
        assert_eq!(a.port_key.as_deref(), Some("PORT"));
        assert_eq!(a.default_port, Some(3000));
        assert_eq!(a.sample, Some(PathBuf::from(".env.example")));
        assert_eq!(a.env_target, PathBuf::from(".env"));
        assert_eq!(a.required_keys, vec!["PORT"]);
    }

    #[test]
    fn pnpm_monorepo_skips_container_and_rewrites_debug() {
        let d = scan(&fixture("node-pnpm-mono"), &Config::default()).unwrap();
        let ids: Vec<&str> = d.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, vec!["api", "web"]);
        assert!(
            d.notes.iter().any(|n| n.contains("workspace container")),
            "{:?}",
            d.notes
        );
        let api = app(&d, "api");
        assert_eq!(api.run, vec!["pnpm", "run", "dev"]);
        assert_eq!(api.test, vec!["pnpm", "test"]);
        assert_eq!(
            api.debug,
            vec![
                "nodemon",
                "--inspect=127.0.0.1:{debug_port}",
                "src/server.js"
            ]
        );
        assert_eq!(
            api.port_key.as_deref(),
            Some("APP_PORT"),
            "DB_PORT is not the app port"
        );
        assert_eq!(api.default_port, Some(4000));
        assert_eq!(api.env_target, PathBuf::from("packages/api/.env"));
        let web = app(&d, "web");
        assert_eq!(
            web.debug,
            vec![
                "NODE_OPTIONS=--inspect=127.0.0.1:{debug_port}",
                "pnpm",
                "run",
                "dev"
            ],
            "vite: fallback through NODE_OPTIONS"
        );
        assert!(
            web.test.is_empty(),
            "npm's placeholder test script is ignored"
        );
        assert_eq!(
            web.port_key.as_deref(),
            Some("PORT"),
            "no port key in sample: conventional one"
        );
        assert_eq!(
            web.default_port,
            Some(5173),
            "from --port in the dev script"
        );
    }

    #[test]
    fn python_fastapi_uv() {
        let d = scan(&fixture("py-uv-fastapi"), &Config::default()).unwrap();
        assert_eq!(d.apps.len(), 1);
        let a = app(&d, "svc");
        assert_eq!(a.kind, AppKind::Python);
        assert_eq!(a.role, AppRole::Service);
        assert_eq!(
            a.run,
            vec![
                "uv",
                "run",
                "uvicorn",
                "app.main:app",
                "--host",
                "127.0.0.1",
                "--port",
                "{port}"
            ]
        );
        assert_eq!(a.test, vec!["uv", "run", "pytest"]);
        assert_eq!(
            a.debug,
            vec![
                "uv",
                "run",
                "--with",
                "debugpy",
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "-m",
                "uvicorn",
                "app.main:app",
                "--host",
                "127.0.0.1",
                "--port",
                "{port}"
            ]
        );
        assert_eq!(a.debug_kind, DebugKind::Debugpy);
        assert_eq!(a.sample, Some(PathBuf::from(".env.sample")));
        assert_eq!(a.default_port, Some(8000));
    }

    #[test]
    fn python_django_and_tool_table() {
        let d = scan(&fixture("py-django"), &Config::default()).unwrap();
        let a = app(&d, "site");
        assert_eq!(
            a.run,
            vec![
                "uv",
                "run",
                "python",
                "manage.py",
                "runserver",
                "127.0.0.1:{port}"
            ]
        );
        assert_eq!(a.test, vec!["uv", "run", "pytest"], "pytest-django present");
        assert_eq!(a.port_key.as_deref(), Some("SERVER_PORT"));
        assert!(
            d.notes.iter().any(|n| n.contains("uv.lock")),
            "{:?}",
            d.notes
        );

        let d = scan(&fixture("mixed-mono"), &Config::default()).unwrap();
        let b = app(&d, "backend");
        assert_eq!(b.run, vec!["uv", "run", "serve"]);
        assert_eq!(
            b.port_key.as_deref(),
            Some("HOST_PORT"),
            "[tool.issei] wins"
        );
        assert_eq!(b.default_port, Some(5000));
        assert_eq!(
            b.debug,
            vec![
                "uv",
                "run",
                "--with",
                "debugpy",
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "-c",
                "from backend.main import run; run()"
            ]
        );
    }

    #[test]
    fn rust_workspace_bins() {
        let d = scan(&fixture("rust-ws"), &Config::default()).unwrap();
        let ids: Vec<&str> = d.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["gateway", "gateway:gw-admin"],
            "lib crate has no bins"
        );
        let g = app(&d, "gateway");
        assert_eq!(g.kind, AppKind::Rust);
        assert_eq!(
            g.run,
            vec!["cargo", "run", "-p", "gateway", "--bin", "gateway"]
        );
        assert_eq!(g.test, vec!["cargo", "test", "-p", "gateway"]);
        assert_eq!(
            g.debug_pre,
            vec!["cargo", "build", "-p", "gateway", "--bin", "gateway"]
        );
        assert_eq!(g.debug, vec!["{target_dir}/debug/gateway"]);
        assert_eq!(g.debug_kind, DebugKind::Lldb);
        assert_eq!(
            g.debug_program.as_deref(),
            Some("{target_dir}/debug/gateway")
        );
        assert_eq!(g.role, AppRole::Service, "sample has HTTP_PORT");
        assert_eq!(g.port_key.as_deref(), Some("HTTP_PORT"));
        assert_eq!(g.sample, Some(PathBuf::from(".env.example")), "root sample");
        assert_eq!(
            g.env_target,
            PathBuf::from(".env"),
            "written where the sample is"
        );
        assert_eq!(g.dir, PathBuf::from("crates/gateway"));
    }

    #[test]
    fn locust_and_mixed_mono() {
        let d = scan(&fixture("locust"), &Config::default()).unwrap();
        let l = app(&d, "locust");
        assert_eq!(l.kind, AppKind::Locust);
        assert_eq!(l.role, AppRole::Task);
        assert_eq!(
            l.test,
            vec![
                "uv",
                "run",
                "locust",
                "-f",
                "locustfile.py",
                "--headless",
                "-u",
                "10",
                "-r",
                "2",
                "--run-time",
                "30s"
            ]
        );
        assert_eq!(
            l.run,
            vec![
                "uv",
                "run",
                "locust",
                "-f",
                "locustfile.py",
                "--web-port",
                "{port}"
            ]
        );
        assert_eq!(l.port_key.as_deref(), Some("LOCUST_WEB_PORT"));
        assert_eq!(l.default_port, Some(8089));

        let d = scan(&fixture("mixed-mono"), &Config::default()).unwrap();
        let ids: Vec<&str> = d.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, vec!["backend", "locust", "frontend"]);
        let f = app(&d, "frontend");
        assert_eq!(f.run, vec!["npm", "run", "dev"], "no lockfile → npm");
        assert_eq!(f.test, vec!["npm", "test"]);
        let e = app(&d, "locust");
        assert_eq!(e.run[0], "locust", "no pyproject above it → bare locust");
        assert!(e.sample.is_none());
        assert!(d.notes.iter().any(|n| n.contains("no env sample")));
    }

    #[test]
    fn env_files_are_found_by_likelihood_and_samples_are_not() {
        for (n, want) in [
            (".env", Some(0)),
            (".env.local", Some(1)),
            (".ENV.Development", Some(2)),
            (".env.dev.local", Some(2)),
            (".env.production", Some(3)),
            ("local.env", Some(4)),
            ("prod.env", Some(5)),
            ("env", Some(6)),
            (".env.example", None),
            (".env.sample", None),
            (".env.template", None),
            (".env.dist", None),
            (".env.example.local", None),
            ("example.env", None),
            (".env.issei.bak", None),
            (".env.vault", None),
            (".envrc", None),
            (".env.", None),
            ("environment.ts", None),
        ] {
            assert_eq!(env_file_rank(n), want, "{n}");
        }
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for f in [
            ".env.example",
            ".env.prod",
            "local.env",
            "env/.env",
            "svc/.env.local",
            "svc/.env.sample",
        ] {
            let p = r.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "A=1\n").unwrap();
        }
        std::fs::create_dir_all(r.join("env.d/.env")).unwrap(); // a folder: never one
        let apps = vec![App::new("svc", "svc", AppKind::Node)];
        assert_eq!(
            env_files(r, &apps),
            vec![
                PathBuf::from("env/.env"),
                PathBuf::from("svc/.env.local"),
                PathBuf::from(".env.prod"),
                PathBuf::from("local.env"),
            ]
        );
        // The app's own: its folder first, then up.
        assert_eq!(
            own_env_file(r, &apps[0]),
            Some(PathBuf::from("svc/.env.local"))
        );
        let root_app = App::new("web", ".", AppKind::Node);
        assert_eq!(own_env_file(r, &root_app), Some(PathBuf::from(".env.prod")));
    }

    #[test]
    fn an_oddly_named_env_file_gives_the_keys_when_there_is_no_sample() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        std::fs::write(
            r.join("package.json"),
            r#"{"name":"svc-a","scripts":{"dev":"node index.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            r.join(".env.development"),
            "SVC_A_PORT=4123\nSVC_A_TOKEN=fake-x\n",
        )
        .unwrap();
        let d = scan(r, &Config::default()).unwrap();
        let a = &d.apps[0];
        assert_eq!(a.port_key.as_deref(), Some("SVC_A_PORT"));
        assert_eq!(a.default_port, Some(4123));
        assert!(
            d.notes
                .iter()
                .any(|n| n.contains("its env file .env.development is used")),
            "{:?}",
            d.notes
        );
    }

    #[test]
    fn walk_skips_noise_and_errors_on_missing_root() {
        assert!(scan(Path::new("/definitely/not/here"), &Config::default()).is_err());
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("node_modules/x")).unwrap();
        std::fs::write(tmp.path().join("node_modules/x/package.json"), "{}").unwrap();
        let d = scan(tmp.path(), &Config::default()).unwrap();
        assert!(d.apps.is_empty());
    }

    /// 7.4.0, from the Kludge check's real run: a pyo3 / maturin crate in
    /// a folder of the project (built into `api`'s venv by `maturin
    /// develop`) is not an app - it had no venv, and the launch refused
    /// the whole project. One note names it. With `[project.scripts]` or
    /// `[tool.issei]`, or at the project's root, it is still an app.
    #[test]
    fn a_rust_extension_crate_in_a_folder_is_not_an_app() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let write = |p: &str, s: &str| {
            let p = r.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        write(
            "api/pyproject.toml",
            "[project]\nname = \"api\"\ndependencies = [\"fastapi\"]\n",
        );
        write("api/api/main.py", "app = FastAPI()\n");
        const PY: &str = "[build-system]\nrequires = [\"maturin>=1,<2\"]\nbuild-backend = \"maturin\"\n\n[project]\nname = \"nativedemo\"\n";
        write("nativedemo/pyproject.toml", PY);
        write(
            "nativedemo/Cargo.toml",
            "[package]\nname = \"nativedemo\"\nversion = \"0.1.0\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\npyo3 = \"0.22\"\n",
        );
        let d = scan(r, &Config::default()).unwrap();
        let ids: Vec<&str> = d.apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(ids, ["api"], "{:?}", d.notes);
        assert!(
            d.notes.iter().any(|n| n
                == "nativedemo: a Rust extension (pyo3 / maturin) built into an app's venv, not an app of its own"),
            "{:?}",
            d.notes
        );
        // Something to run: an app again.
        write(
            "nativedemo/pyproject.toml",
            &format!("{PY}\n[project.scripts]\nnd = \"nativedemo:main\"\n"),
        );
        let d = scan(r, &Config::default()).unwrap();
        assert!(d.apps.iter().any(|a| a.app_id == "nativedemo"));
        write(
            "nativedemo/pyproject.toml",
            &format!("{PY}\n[tool.issei]\n"),
        );
        let d = scan(r, &Config::default()).unwrap();
        assert!(d.apps.iter().any(|a| a.app_id == "nativedemo"));
        // The crate at the root: the project may be the crate.
        let t2 = tempfile::tempdir().unwrap();
        std::fs::write(t2.path().join("pyproject.toml"), PY).unwrap();
        std::fs::write(
            t2.path().join("Cargo.toml"),
            "[package]\nname = \"nativedemo\"\n\n[dependencies]\npyo3 = \"0.22\"\n",
        )
        .unwrap();
        let d = scan(t2.path(), &Config::default()).unwrap();
        assert!(
            d.apps.iter().any(|a| a.app_id == "nativedemo"),
            "{:?}",
            d.notes
        );
    }
}
