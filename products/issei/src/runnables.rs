//! What the project-first layout's Apps section lists for a project:
//! one row per thing the owner runs.
//!
//! A project can hold an app detection found in its folder and an app
//! onboarding made from one of its VS Code launch configs that run the
//! same program. The page shows those as **one** row: Enter runs the
//! folder's app, `b` debugs through the launch config's app (its debug
//! command is the one the editor would use). This is presentation only:
//! the stored apps are never changed, and the classic layout lists
//! every app as before.
//!
//! The rule ([`same_program`]): the two apps sit in the same folder, and
//! either their run commands are identical, or the program the launch
//! config runs (its `program`, its `module`, or the target a module
//! launcher such as `uvicorn` is given) is named in the folder app's run
//! or debug command. Anything else is shown as two rows, each labelled
//! with where it came from (`from folder`, `from launch.json: <name>`),
//! so the owner never has to guess.
//!
//! Which stored app was made from which launch config ([`origins`]) is
//! read from the configs found in the project's folder
//! ([`crate::detect::vscode::read`], read only): an app whose name,
//! folder and run (or debug) command are the config's.

use std::path::{Component, Path, PathBuf};

use crate::{
    detect::vscode::Candidate,
    model::{App, Project},
};

/// Where an app on the page came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Found in the project's folder by detection.
    Folder,
    /// Made from the launch config of this name.
    LaunchJson(String),
    /// Not known yet (the project's launch configs are still being
    /// read).
    Unknown,
}

/// One row of the Apps section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runnable {
    /// The app Enter runs (an index into the project's apps).
    pub run: usize,
    /// The app `b` debugs: `run` itself, or the launch config's app
    /// folded into this row.
    pub debug: usize,
    pub origin: Origin,
    /// The launch config folded into this row, by name.
    pub debugs_with: Option<String>,
}

impl Runnable {
    /// Where it came from, in plain words.
    pub fn label(&self) -> String {
        match (&self.origin, &self.debugs_with) {
            (Origin::Folder, Some(c)) => format!("folder + launch.json: {c}"),
            (Origin::Folder, None) => "from folder".into(),
            (Origin::LaunchJson(c), _) => format!("from launch.json: {c}"),
            (Origin::Unknown, _) => String::new(),
        }
    }
}

/// For each of `project`'s apps, the launch config it was made from
/// (by name), or `None` for an app found in the folder.
pub fn origins(project: &Project, cands: &[Candidate]) -> Vec<Option<String>> {
    project
        .apps
        .iter()
        .map(|a| {
            cands
                .iter()
                .find(|c| {
                    c.name == a.name
                        && norm_dir(&c.dir) == norm_dir(&a.dir)
                        && ((!c.run.is_empty() && c.run == a.run)
                            || (!c.debug.is_empty() && c.debug == a.debug))
                })
                .map(|c| c.name.clone())
        })
        .collect()
}

/// The rows of `project`'s Apps section, in the project's app order (a
/// merged row where its folder app is). `origins`: [`origins`]' answer,
/// `None` while it is not known (each app its own row then).
pub fn rows(project: &Project, origins: Option<&[Option<String>]>) -> Vec<Runnable> {
    let Some(origins) = origins.filter(|o| o.len() == project.apps.len()) else {
        return (0..project.apps.len())
            .map(|i| Runnable {
                run: i,
                debug: i,
                origin: Origin::Unknown,
                debugs_with: None,
            })
            .collect();
    };
    let configs: Vec<usize> = (0..project.apps.len())
        .filter(|i| origins[*i].is_some())
        .collect();
    let mut folded: Vec<usize> = Vec::new();
    let mut out: Vec<Runnable> = Vec::new();
    for (i, app) in project.apps.iter().enumerate() {
        if origins[i].is_some() {
            continue;
        }
        let with = configs
            .iter()
            .copied()
            .find(|c| !folded.contains(c) && same_program(app, &project.apps[*c]));
        match with {
            Some(c) => {
                folded.push(c);
                out.push(Runnable {
                    run: i,
                    debug: c,
                    origin: Origin::Folder,
                    debugs_with: origins[c].clone(),
                });
            }
            None => out.push(Runnable {
                run: i,
                debug: i,
                origin: Origin::Folder,
                debugs_with: None,
            }),
        }
    }
    for c in configs {
        if !folded.contains(&c) {
            out.push(Runnable {
                run: c,
                debug: c,
                origin: Origin::LaunchJson(origins[c].clone().unwrap_or_default()),
                debugs_with: None,
            });
        }
    }
    out.sort_by_key(|r| r.run);
    out
}

/// Whether `folder` (an app found in the folder) and `config` (an app
/// made from a launch config) run the same program: the same folder,
/// and an identical run command or the config's program named in the
/// folder app's run or debug command.
pub fn same_program(folder: &App, config: &App) -> bool {
    if norm_dir(&folder.dir) != norm_dir(&config.dir) {
        return false;
    }
    if !folder.run.is_empty() && folder.run == config.run {
        return true;
    }
    let entries = entries(config);
    if entries.is_empty() {
        return false;
    }
    folder
        .run
        .iter()
        .chain(folder.debug.iter())
        .flat_map(|t| forms(t))
        .any(|f| entries.contains(&f))
}

/// Programs a module launch hands the real target to (`-m uvicorn
/// app.main:app`): the target is the entry, not the launcher.
const LAUNCHERS: [&str; 8] = [
    "uvicorn",
    "gunicorn",
    "hypercorn",
    "flask",
    "fastapi",
    "streamlit",
    "celery",
    "pytest",
];

/// What a launch config's app runs, in every form a folder app's
/// command may name it: its program file, its module (and the module's
/// file), a launcher's target, lldb's program.
fn entries(app: &App) -> Vec<String> {
    let argv = &app.run;
    let mut out = Vec::new();
    if let Some(i) = argv.iter().position(|t| t == "-m")
        && let Some(module) = argv.get(i + 1)
    {
        if LAUNCHERS.contains(&module.as_str()) {
            if let Some(target) = argv.iter().skip(i + 2).find(|t| !t.starts_with('-')) {
                out.extend(forms(target));
            }
        } else {
            out.extend(forms(module));
        }
    } else if let Some(file) = argv.iter().skip(1).find(|t| is_entry_file(t)) {
        out.extend(forms(file));
    }
    if let Some(p) = &app.debug_program {
        out.extend(forms(p));
    }
    out.sort();
    out.dedup();
    out
}

/// `main.py`, `src/server.js`, …: a file a command runs.
fn is_entry_file(t: &str) -> bool {
    [".py", ".js", ".mjs", ".cjs", ".ts", ".mts", ".tsx"]
        .iter()
        .any(|e| t.ends_with(e))
}

/// One command token in the forms it can be compared in: without a
/// leading `{app_dir}/`, `{root}/` or `./`; a dotted module also as its
/// file (`app.main` → `app/main.py`, `app/main/__main__.py`); a
/// `module:attr` (uvicorn's) as the module.
fn forms(token: &str) -> Vec<String> {
    let mut t = token.trim();
    for p in ["{app_dir}/", "{root}/", "./"] {
        if let Some(rest) = t.strip_prefix(p) {
            t = rest;
        }
    }
    if t.is_empty() {
        return Vec::new();
    }
    let mut out = vec![t.to_string()];
    let module = match t.split_once(':') {
        Some((m, _)) if !m.contains('/') => m,
        _ => t,
    };
    if !module.contains('/') && !module.is_empty() && !is_entry_file(module) {
        out.push(module.to_string());
        let path = module.replace('.', "/");
        out.push(format!("{path}.py"));
        out.push(format!("{path}/__main__.py"));
    }
    out
}

/// A folder relative to the root, `.` and `./x/` and `x` alike.
fn norm_dir(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppKind, DebugKind};

    fn folder(id: &str, dir: &str, run: &[&str]) -> App {
        let mut a = App::new(id, dir, AppKind::Python);
        a.run = run.iter().map(|s| s.to_string()).collect();
        a
    }

    fn config(id: &str, name: &str, dir: &str, run: &[&str]) -> App {
        let mut a = folder(id, dir, run);
        a.name = name.into();
        a.debug_kind = DebugKind::Debugpy;
        a
    }

    fn project(apps: Vec<App>) -> Project {
        Project {
            id: Some(1),
            slug: "billing".into(),
            name: "billing".into(),
            root: "/r".into(),
            apps,
            added_at: String::new(),
        }
    }

    #[test]
    fn a_launch_config_that_runs_the_folder_apps_program_folds_into_it() {
        let p = project(vec![
            folder("api", ".", &["uv", "run", "python", "main.py"]),
            config("api-2", "API", ".", &["python", "main.py"]),
        ]);
        let rows = rows(&p, Some(&[None, Some("API".into())]));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].run, rows[0].debug), (0, 1));
        assert_eq!(rows[0].label(), "folder + launch.json: API");
    }

    #[test]
    fn a_module_launcher_matches_on_its_target() {
        let api = folder("api", "svc", &["uvicorn", "app.main:app", "--port", "8000"]);
        let same = config(
            "run-api",
            "Run API",
            "./svc",
            &["python", "-m", "uvicorn", "app.main:app", "--reload"],
        );
        let other = config(
            "admin",
            "Admin",
            "svc",
            &["python", "-m", "uvicorn", "admin.main:app"],
        );
        assert!(same_program(&api, &same));
        assert!(!same_program(&api, &other), "another target");
        // A module run directly: `-m app.main` is `app/main.py`.
        let direct = folder("worker", ".", &["python", "app/main.py"]);
        let module = config("w", "Worker", ".", &["python", "-m", "app.main"]);
        assert!(same_program(&direct, &module));
    }

    #[test]
    fn what_cannot_be_told_apart_stays_two_labelled_rows() {
        let p = project(vec![
            folder("web", ".", &["npm", "run", "dev"]),
            config("server", "Server", ".", &["node", "server.js"]),
            config("other", "Other dir", "tools", &["python", "main.py"]),
        ]);
        let rows = rows(
            &p,
            Some(&[None, Some("Server".into()), Some("Other dir".into())]),
        );
        let labels: Vec<String> = rows.iter().map(Runnable::label).collect();
        assert_eq!(
            labels,
            [
                "from folder",
                "from launch.json: Server",
                "from launch.json: Other dir"
            ]
        );
        assert!(rows.iter().all(|r| r.run == r.debug));
    }

    #[test]
    fn the_same_program_in_another_folder_is_another_app() {
        let a = folder("api", "a", &["python", "main.py"]);
        let b = config("b", "B", "b", &["python", "main.py"]);
        assert!(!same_program(&a, &b));
    }

    #[test]
    fn identical_commands_fold_and_one_config_folds_once() {
        let p = project(vec![
            folder("api", ".", &["python", "main.py"]),
            config("c1", "Run", ".", &["python", "main.py"]),
            config("c2", "Run again", ".", &["python", "main.py"]),
        ]);
        let rows = rows(
            &p,
            Some(&[None, Some("Run".into()), Some("Run again".into())]),
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].debugs_with.as_deref(), Some("Run"));
        assert_eq!(rows[1].label(), "from launch.json: Run again");
    }

    #[test]
    fn unknown_origins_list_every_app() {
        let p = project(vec![
            folder("api", ".", &["python", "main.py"]),
            config("c1", "Run", ".", &["python", "main.py"]),
        ]);
        let rows = rows(&p, None);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.origin == Origin::Unknown));
    }

    #[test]
    fn origins_come_from_the_configs_found() {
        let p = project(vec![
            folder("api", ".", &["python", "main.py"]),
            config("api-2", "API", ".", &["python", "main.py"]),
        ]);
        let cand = Candidate {
            name: "API".into(),
            type_: "debugpy".into(),
            file: ".vscode/launch.json".into(),
            app_id: "api-3".into(),
            dir: ".".into(),
            kind: AppKind::Python,
            role: crate::model::AppRole::Task,
            run: vec!["python".into(), "main.py".into()],
            debug: Vec::new(),
            debug_pre: Vec::new(),
            debug_kind: DebugKind::Debugpy,
            debug_program: None,
            env: Default::default(),
            env_file: None,
            port_key: None,
            port: None,
            reason: None,
            checked: false,
        };
        // The folder app is named `api`, not `API`: only the config's app
        // matches by name.
        assert_eq!(origins(&p, &[cand]), [None, Some("API".to_string())]);
    }
}
