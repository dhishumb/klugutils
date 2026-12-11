//! What brings an app's dependencies up to date (6.1.0): "we can give
//! options likes dependency updates. most node, rust, go or python have a
//! file that can do syncs." From the app's folder, the tool is picked by
//! the files there, in this order (the first that applies wins):
//!
//! | files                                  | command                               |
//! |----------------------------------------|---------------------------------------|
//! | `uv.lock`                              | `uv sync`                             |
//! | `poetry.lock`                          | `poetry install`                      |
//! | `pyproject.toml` with uv               | `uv sync`                             |
//! | `requirements.txt` with a venv         | `<venv>/bin/pip install -r requirements.txt` |
//! | `pnpm-lock.yaml`                       | `pnpm install`                        |
//! | `yarn.lock`                            | `yarn install`                        |
//! | `package-lock.json`                    | `npm install`                         |
//! | `package.json`                         | the lock above it up to the root (`pnpm` / `yarn` / `npm install` there), else `npm install` |
//! | `Cargo.toml`                           | `cargo fetch`                         |
//! | `go.mod`                               | `go mod download`                     |
//!
//! A `pyproject.toml` is uv's when a uv root (`uv.lock`, a uv workspace)
//! is at or above the folder up to the root, it has a `[tool.uv]` table,
//! or (no `[tool.poetry]` in it) `uv` is on the launch PATH; with
//! `[tool.poetry]` it is `poetry install`. Pure filesystem, read only:
//! Issei runs nothing here and writes nothing into the project. The
//! command is data (`issei list --json`'s `sync`); Pluck runs it.

use std::path::{Path, PathBuf};

/// The command that syncs an app's dependencies, and where it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sync {
    /// The tool's short name: `uv`, `poetry`, `pip`, `pnpm`, `yarn`,
    /// `npm`, `cargo`, `go`.
    pub tool: &'static str,
    /// The command, argv (no shell).
    pub argv: Vec<String>,
    /// The folder it runs in (absolute).
    pub cwd: PathBuf,
    /// The file that decided it, from the project's root.
    pub by: String,
}

fn sync(tool: &'static str, argv: &[&str], cwd: &Path, root: &Path, file: &Path) -> Sync {
    Sync {
        tool,
        argv: argv.iter().map(|s| s.to_string()).collect(),
        cwd: cwd.to_path_buf(),
        by: super::rel(root, file).to_string_lossy().into_owned(),
    }
}

/// The table of tables in `pyproject.toml` at `file`, if it reads.
fn pyproject(file: &Path) -> Option<toml::Table> {
    std::fs::read_to_string(file)
        .ok()?
        .parse::<toml::Table>()
        .ok()
}

fn has_tool(t: &toml::Table, name: &str) -> bool {
    t.get("tool").and_then(|t| t.get(name)).is_some()
}

/// The nearest folder from `dir` up to `root` (both included; `dir`
/// alone when it is not under `root`) holding one of `names`: the folder
/// and the name found.
fn above<'a>(dir: &Path, root: &Path, names: &[&'a str]) -> Option<(PathBuf, &'a str)> {
    let mut d = Some(dir);
    while let Some(x) = d {
        if let Some(n) = names.iter().find(|n| x.join(n).is_file()) {
            return Some((x.to_path_buf(), n));
        }
        if x == root || !dir.starts_with(root) {
            break;
        }
        d = x.parent();
    }
    None
}

/// The node tool for a lock file's name.
fn node_tool(lock: &str) -> (&'static str, &'static [&'static str]) {
    match lock {
        "pnpm-lock.yaml" => ("pnpm", &["pnpm", "install"]),
        "yarn.lock" => ("yarn", &["yarn", "install"]),
        _ => ("npm", &["npm", "install"]),
    }
}

const NODE_LOCKS: [&str; 3] = ["pnpm-lock.yaml", "yarn.lock", "package-lock.json"];

/// The sync command for the app in folder `dir` of the project at
/// `root` (module docs). `venv`: the app's venv when it has one (a
/// `requirements.txt` app syncs into it); `uv_on_path`: `uv` is on the
/// launch PATH. None: nothing Issei knows how to sync.
pub fn sync_for(root: &Path, dir: &Path, venv: Option<&Path>, uv_on_path: bool) -> Option<Sync> {
    let has = |n: &str| dir.join(n).is_file();
    if has("uv.lock") {
        return Some(sync("uv", &["uv", "sync"], dir, root, &dir.join("uv.lock")));
    }
    if has("poetry.lock") {
        return Some(sync(
            "poetry",
            &["poetry", "install"],
            dir,
            root,
            &dir.join("poetry.lock"),
        ));
    }
    if has("pyproject.toml") {
        let file = dir.join("pyproject.toml");
        let t = pyproject(&file).unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if let Some(ur) = crate::launch::venv::uv_root(dir, root, home.as_deref()) {
            let by = if ur.join("uv.lock").is_file() {
                ur.join("uv.lock")
            } else {
                ur.join("pyproject.toml")
            };
            return Some(sync("uv", &["uv", "sync"], dir, root, &by));
        }
        if has_tool(&t, "poetry") {
            return Some(sync("poetry", &["poetry", "install"], dir, root, &file));
        }
        if has_tool(&t, "uv") || uv_on_path {
            return Some(sync("uv", &["uv", "sync"], dir, root, &file));
        }
    }
    if has("requirements.txt")
        && let Some(v) = venv
    {
        let pip = v.join("bin/pip");
        let mut argv: Vec<String> = if pip.is_file() {
            vec![pip.to_string_lossy().into_owned()]
        } else {
            vec![
                v.join("bin/python").to_string_lossy().into_owned(),
                "-m".into(),
                "pip".into(),
            ]
        };
        argv.extend(["install", "-r", "requirements.txt"].map(String::from));
        return Some(Sync {
            tool: "pip",
            argv,
            cwd: dir.to_path_buf(),
            by: super::rel(root, &dir.join("requirements.txt"))
                .to_string_lossy()
                .into_owned(),
        });
    }
    for lock in NODE_LOCKS {
        if has(lock) {
            let (tool, argv) = node_tool(lock);
            return Some(sync(tool, argv, dir, root, &dir.join(lock)));
        }
    }
    if has("package.json") {
        // A workspace's one lock file sits at its root.
        return Some(match above(dir, root, &NODE_LOCKS) {
            Some((at, lock)) => {
                let (tool, argv) = node_tool(lock);
                sync(tool, argv, &at, root, &at.join(lock))
            }
            None => sync(
                "npm",
                &["npm", "install"],
                dir,
                root,
                &dir.join("package.json"),
            ),
        });
    }
    if has("Cargo.toml") {
        return Some(sync(
            "cargo",
            &["cargo", "fetch"],
            dir,
            root,
            &dir.join("Cargo.toml"),
        ));
    }
    if has("go.mod") {
        return Some(sync(
            "go",
            &["go", "mod", "download"],
            dir,
            root,
            &dir.join("go.mod"),
        ));
    }
    None
}

/// [`sync_for`] for a stored app of the project at `root`: its folder,
/// its venv (its *venv* setting, else the look a launch makes), and `uv`
/// looked up on `launch_path` (the *launch PATH* setting) or ours.
pub fn sync_of(root: &Path, app: &crate::model::App, launch_path: Option<&str>) -> Option<Sync> {
    let dir = if app.dir.as_os_str().is_empty() || app.dir.as_os_str() == "." {
        root.to_path_buf()
    } else {
        root.join(&app.dir)
    };
    if !dir.is_dir() {
        return None;
    }
    let venv = crate::launch::venv::resolve(app, &dir, root)
        .ok()
        .flatten()
        .map(|v| v.path);
    let uv = crate::launch::plan::program_exists("uv", &dir, launch_path);
    sync_for(root, &dir, venv.as_deref(), uv)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with `files` (a trailing `/` makes a folder; a
    /// `pyproject.toml` gets `pyproject`).
    fn tree(files: &[&str], pyproject: &str) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        for f in files {
            let p = t.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            if f.ends_with('/') {
                std::fs::create_dir_all(&p).unwrap();
            } else if f.ends_with("pyproject.toml") {
                std::fs::write(&p, pyproject).unwrap();
            } else {
                std::fs::write(&p, "").unwrap();
            }
        }
        t
    }

    fn got(
        files: &[&str],
        app: &str,
        py: &str,
        venv: bool,
        uv: bool,
    ) -> Option<(String, String, String)> {
        let t = tree(files, py);
        let root = t.path().canonicalize().unwrap();
        let dir = root.join(app);
        let v = venv.then(|| root.join(app).join(".venv"));
        if let Some(v) = &v {
            std::fs::create_dir_all(v.join("bin")).unwrap();
            std::fs::write(v.join("bin/pip"), "").unwrap();
        }
        sync_for(&root, &dir, v.as_deref(), uv).map(|s| {
            let argv = s
                .argv
                .iter()
                .map(|a| {
                    a.strip_prefix(&format!("{}/", root.display()))
                        .unwrap_or(a)
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join(" ");
            let cwd = super::super::rel(&root, &s.cwd)
                .to_string_lossy()
                .into_owned();
            (argv, cwd, s.by)
        })
    }

    /// Every row of the module's table, and the order when several files
    /// are there.
    #[test]
    fn the_tool_is_picked_by_the_files_in_the_brief_s_order() {
        let r = |argv: &str, cwd: &str, by: &str| Some((argv.into(), cwd.into(), by.into()));
        #[allow(clippy::type_complexity)]
        let cases: Vec<(
            &str,
            &str,
            Vec<&str>,
            &str,
            bool,
            bool,
            Option<(String, String, String)>,
        )> = vec![
            (
                "uv.lock",
                "api",
                vec!["api/uv.lock", "api/pyproject.toml"],
                "",
                false,
                false,
                r("uv sync", "api", "api/uv.lock"),
            ),
            (
                "poetry.lock",
                "api",
                vec!["api/poetry.lock", "api/pyproject.toml"],
                "",
                false,
                true,
                r("poetry install", "api", "api/poetry.lock"),
            ),
            (
                "uv.lock beats poetry.lock",
                "api",
                vec!["api/uv.lock", "api/poetry.lock"],
                "",
                false,
                false,
                r("uv sync", "api", "api/uv.lock"),
            ),
            (
                "a uv workspace above",
                "api",
                vec!["uv.lock", "api/pyproject.toml"],
                "",
                false,
                false,
                r("uv sync", "api", "uv.lock"),
            ),
            (
                "[tool.uv]",
                "api",
                vec!["api/pyproject.toml"],
                "[tool.uv]\ndev-dependencies = []\n",
                false,
                false,
                r("uv sync", "api", "api/pyproject.toml"),
            ),
            (
                "[tool.poetry]",
                "api",
                vec!["api/pyproject.toml"],
                "[tool.poetry]\nname = \"x\"\n",
                false,
                true,
                r("poetry install", "api", "api/pyproject.toml"),
            ),
            (
                "pyproject, uv on PATH",
                "api",
                vec!["api/pyproject.toml"],
                "[project]\nname = \"x\"\n",
                false,
                true,
                r("uv sync", "api", "api/pyproject.toml"),
            ),
            (
                "pyproject, no uv",
                "api",
                vec!["api/pyproject.toml"],
                "[project]\nname = \"x\"\n",
                false,
                false,
                None,
            ),
            (
                "pyproject with uv beats requirements",
                "api",
                vec!["api/pyproject.toml", "api/requirements.txt"],
                "[tool.uv]\n",
                true,
                false,
                r("uv sync", "api", "api/pyproject.toml"),
            ),
            (
                "requirements.txt, a venv",
                "api",
                vec!["api/requirements.txt"],
                "",
                true,
                false,
                r(
                    "api/.venv/bin/pip install -r requirements.txt",
                    "api",
                    "api/requirements.txt",
                ),
            ),
            (
                "requirements.txt, no venv",
                "api",
                vec!["api/requirements.txt"],
                "",
                false,
                true,
                None,
            ),
            (
                "python beats node",
                "api",
                vec!["api/uv.lock", "api/package.json", "api/pnpm-lock.yaml"],
                "",
                false,
                false,
                r("uv sync", "api", "api/uv.lock"),
            ),
            (
                "pnpm",
                "web",
                vec!["web/pnpm-lock.yaml", "web/package.json"],
                "",
                false,
                false,
                r("pnpm install", "web", "web/pnpm-lock.yaml"),
            ),
            (
                "pnpm beats yarn and npm",
                "web",
                vec![
                    "web/pnpm-lock.yaml",
                    "web/yarn.lock",
                    "web/package-lock.json",
                ],
                "",
                false,
                false,
                r("pnpm install", "web", "web/pnpm-lock.yaml"),
            ),
            (
                "yarn beats npm",
                "web",
                vec!["web/yarn.lock", "web/package-lock.json"],
                "",
                false,
                false,
                r("yarn install", "web", "web/yarn.lock"),
            ),
            (
                "package-lock.json",
                "web",
                vec!["web/package-lock.json", "web/package.json"],
                "",
                false,
                false,
                r("npm install", "web", "web/package-lock.json"),
            ),
            (
                "package.json alone",
                "web",
                vec!["web/package.json"],
                "",
                false,
                false,
                r("npm install", "web", "web/package.json"),
            ),
            (
                "package.json, the workspace's lock at the root",
                "web",
                vec!["pnpm-lock.yaml", "web/package.json"],
                "",
                false,
                false,
                // The lock's folder is the root (`rel` says `.`).
                r("pnpm install", ".", "pnpm-lock.yaml"),
            ),
            (
                "Cargo.toml",
                "svc",
                vec!["svc/Cargo.toml"],
                "",
                false,
                false,
                r("cargo fetch", "svc", "svc/Cargo.toml"),
            ),
            (
                "node beats cargo",
                "svc",
                vec!["svc/Cargo.toml", "svc/package.json"],
                "",
                false,
                false,
                r("npm install", "svc", "svc/package.json"),
            ),
            (
                "cargo beats go",
                "svc",
                vec!["svc/Cargo.toml", "svc/go.mod"],
                "",
                false,
                false,
                r("cargo fetch", "svc", "svc/Cargo.toml"),
            ),
            (
                "go.mod",
                "svc",
                vec!["svc/go.mod"],
                "",
                false,
                false,
                r("go mod download", "svc", "svc/go.mod"),
            ),
            (
                "nothing",
                "svc",
                vec!["svc/README.md"],
                "",
                true,
                true,
                None,
            ),
        ];
        for (what, app, files, py, venv, uv, want) in cases {
            assert_eq!(got(&files, app, py, venv, uv), want, "{what}");
        }
    }

    /// The venv's pip when it has one, else its python's `-m pip`.
    #[test]
    fn a_venv_without_pip_runs_its_python_dash_m_pip() {
        let t = tree(&["requirements.txt", ".venv/bin/"], "");
        let root = t.path();
        let s = sync_for(root, root, Some(&root.join(".venv")), false).unwrap();
        assert_eq!(s.tool, "pip");
        assert_eq!(
            s.argv,
            vec![
                root.join(".venv/bin/python").to_string_lossy().into_owned(),
                "-m".into(),
                "pip".into(),
                "install".into(),
                "-r".into(),
                "requirements.txt".into()
            ]
        );
    }

    /// Reading decides nothing is written: the folder is as it was.
    #[test]
    fn detection_writes_nothing() {
        let t = tree(&["api/uv.lock", "web/package.json"], "");
        let before: Vec<PathBuf> = walk(t.path());
        for d in ["api", "web"] {
            assert!(sync_for(t.path(), &t.path().join(d), None, true).is_some());
        }
        assert_eq!(walk(t.path()), before);
    }

    fn walk(d: &Path) -> Vec<PathBuf> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                v.extend(walk(&p));
            }
            v.push(p);
        }
        v.sort();
        v
    }
}
