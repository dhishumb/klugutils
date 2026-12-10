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
                    let legacy = c.legacy.as_ref().is_some_and(|(run, debug)| {
                        (!run.is_empty() && *run == a.run)
                            || (!debug.is_empty() && *debug == a.debug)
                    });
                    c.name == a.name
                        && norm_dir(&c.dir) == norm_dir(&a.dir)
                        && ((!c.run.is_empty() && c.run == a.run)
                            || (!c.debug.is_empty() && c.debug == a.debug)
                            || legacy)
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
/// made from a launch config) run the same program: in the same folder
/// an identical run command; else the program the config runs (its
/// file, its module, a launcher's target, lldb's program), taken from
/// the project root, is the one the folder app's run or debug command
/// names from its own folder (so a config at the root that runs
/// `${workspaceFolder}/svc/main.py` is the `svc` app running
/// `main.py`); else both name the same service port and one folder
/// holds the other.
pub fn same_program(folder: &App, config: &App) -> bool {
    let fdir = norm_dir(&folder.dir);
    let cdir = norm_dir(&config.dir);
    if fdir == cdir && !folder.run.is_empty() && folder.run == config.run {
        return true;
    }
    let entries = entries(config, &cdir);
    if !entries.is_empty()
        && folder
            .run
            .iter()
            .chain(folder.debug.iter())
            .flat_map(|t| rooted_forms(t, &fdir))
            .any(|f| entries.contains(&f))
    {
        return true;
    }
    matches!(
        (folder.default_port, config.default_port),
        (Some(a), Some(b)) if a == b
    ) && folder.kind == config.kind
        && (cdir.starts_with(&fdir) || fdir.starts_with(&cdir))
}

/// A form of a command token as the project root sees it: a path
/// (anything with a `/` or a file's extension) joined onto the folder
/// it is named from; a bare module name keeps its folder beside it, so
/// a module only matches one named from the same folder.
fn rooted(form: &str, dir: &Path) -> String {
    if form.contains('/') || is_entry_file(form) {
        normalize(&dir.join(form)).display().to_string()
    } else {
        format!("{}::{form}", dir.display())
    }
}

/// `.` and `..` folded away, without touching the disk.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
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
fn entries(app: &App, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(e) = entry_token(&app.run) {
        out.extend(rooted_forms(&e, dir));
    }
    if let Some(p) = &app.debug_program {
        out.extend(rooted_forms(p, dir));
    }
    out.sort();
    out.dedup();
    out
}

/// [`forms`] of a token named from `dir`, as the root sees them
/// ([`rooted`]); a `{root}/…` token is named from the root itself.
fn rooted_forms(token: &str, dir: &Path) -> Vec<String> {
    let base = if token.trim().starts_with("{root}/") {
        Path::new("")
    } else {
        dir
    };
    forms(token).iter().map(|f| rooted(f, base)).collect()
}

/// The token of `argv` that names what it runs: `-m <module>` (a
/// launcher's target for `uvicorn` and the like), `-c "from x import
/// f; f()"`'s module, else the first file a command runs (`main.py`,
/// `src/server.js`). A debugpy wrapper (`-m debugpy --listen … <what>`)
/// is looked through.
fn entry_token(argv: &[String]) -> Option<String> {
    let mut i = 0;
    while i < argv.len() {
        let t = argv[i].as_str();
        if t == "-m" {
            let module = argv.get(i + 1)?;
            if module == "debugpy" {
                // Its own flags, then what it runs.
                i += 2;
                while i < argv.len() {
                    match argv[i].as_str() {
                        "--listen" | "--connect" | "--log-to" | "--pid" => i += 2,
                        f if f.starts_with("--configure-") => i += 2,
                        f if f.starts_with("--") => i += 1,
                        _ => break,
                    }
                }
                continue;
            }
            if LAUNCHERS.contains(&module.as_str()) {
                return argv
                    .iter()
                    .skip(i + 2)
                    .find(|t| !t.starts_with('-') && !t.starts_with('{'))
                    .cloned();
            }
            return Some(module.clone());
        }
        if t == "-c" {
            return argv.get(i + 1).and_then(|code| code_module(code));
        }
        if i > 0 && is_entry_file(t) {
            return Some(t.to_string());
        }
        i += 1;
    }
    None
}

/// `from pkg.mod import main; main()` → `pkg.mod`.
fn code_module(code: &str) -> Option<String> {
    let rest = code.trim().strip_prefix("from ")?;
    let (module, _) = rest.split_once(" import ")?;
    let module = module.trim();
    (!module.is_empty() && !module.contains(char::is_whitespace)).then(|| module.to_string())
}

/// `main.py`, `src/server.js`, …: a file a command runs.
fn is_entry_file(t: &str) -> bool {
    [".py", ".js", ".mjs", ".cjs", ".ts", ".mts", ".tsx"]
        .iter()
        .any(|e| t.ends_with(e))
}

/// One command token in the forms it can be compared in: without a
/// leading `{app_dir}/`, `{root}/` or `./`; a dotted module also as its
/// file (`app.main` → `app/main.py`, `app/main/__main__.py`, and the
/// same under `src/`); a `module:attr` (uvicorn's) as the module;
/// `from x import f; f()` (a script entry's debug command) as `x`.
fn forms(token: &str) -> Vec<String> {
    let mut t = token.trim();
    if let Some(m) = code_module(t) {
        return forms(&m);
    }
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
        out.push(format!("src/{path}.py"));
        out.push(format!("src/{path}/__main__.py"));
    }
    out
}

/// The file a debugged app's program starts in, absolute, when it can
/// be told from its command and is there: the script, the module's file
/// (`-m app.main`, a launcher's `app.main:app`, a script entry's `from
/// app.main import run`), looked for in the folder and under `src/`.
/// What Kludge opens first in a debug set (`debug_ready`'s `entry`).
pub fn entry_file(cwd: &Path, argv: &[String]) -> Option<PathBuf> {
    let token = entry_token(argv)?;
    let token = token
        .strip_prefix("{app_dir}/")
        .or_else(|| token.strip_prefix("./"))
        .unwrap_or(&token)
        .to_string();
    let candidates: Vec<PathBuf> = if token.contains('/') || is_entry_file(&token) {
        vec![PathBuf::from(&token)]
    } else {
        let module = token.split_once(':').map(|(m, _)| m).unwrap_or(&token);
        let path = module.replace('.', "/");
        vec![
            PathBuf::from(format!("{path}.py")),
            PathBuf::from(format!("{path}/__main__.py")),
            PathBuf::from(format!("{path}/__init__.py")),
            PathBuf::from(format!("src/{path}.py")),
            PathBuf::from(format!("src/{path}/__main__.py")),
            PathBuf::from(format!("src/{path}/__init__.py")),
        ]
    };
    candidates
        .into_iter()
        .map(|c| if c.is_absolute() { c } else { cwd.join(c) })
        .find(|p| p.is_file())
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
            debugs: None,
            legacy: None,
        };
        // The folder app is named `api`, not `API`: only the config's app
        // matches by name.
        assert_eq!(origins(&p, &[cand]), [None, Some("API".to_string())]);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_root_config_that_runs_an_app_folders_file_is_that_app() {
        // The work layout: the app in its own folder, launch.json at the
        // root naming the app's file from there.
        let web = folder(
            "adaptcli",
            "adaptcli",
            &["uv", "run", "python", "server.py"],
        );
        let cfg = config(
            "debug-server-py",
            "debug-server-py",
            ".",
            &["python", "adaptcli/server.py"],
        );
        assert!(same_program(&web, &cfg));
        let rooted = config("d", "d", "tools", &["python", "{root}/adaptcli/server.py"]);
        assert!(
            same_program(&web, &rooted),
            "a {{root}} path from any folder"
        );
        let other = config("t", "t", ".", &["python", "adaptcli/tools/migrate.py"]);
        assert!(
            !same_program(&web, &other),
            "another file is another program"
        );
    }

    #[test]
    fn a_script_entry_matches_through_its_debug_command() {
        // `uv run adapt-serve` (a pyproject script): its debug command
        // names the module the script calls.
        let mut app = folder("adaptcli", "svc", &["uv", "run", "adapt-serve"]);
        app.debug = s(&[
            "python",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:{debug_port}",
            "-c",
            "from adapt.server import main; main()",
        ]);
        let file = config("d", "D", "svc", &["python", "src/adapt/server.py"]);
        assert!(same_program(&app, &file), "the src layout's file");
        let module = config("m", "M", "svc", &["python", "-m", "adapt.server"]);
        assert!(same_program(&app, &module), "the module");
        let wrapped = config(
            "w",
            "W",
            "svc",
            &[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "5678",
                "--wait-for-client",
                "-m",
                "adapt.server",
            ],
        );
        assert!(same_program(&app, &wrapped), "looked through debugpy");
    }

    #[test]
    fn the_same_service_port_in_a_folder_and_its_parent_is_one_program() {
        let mut web = folder("web", "svc", &["uv", "run", "serve"]);
        web.default_port = Some(8500);
        let mut cfg = config("c", "C", ".", &["python", "-m", "something.else"]);
        cfg.default_port = Some(8500);
        assert!(same_program(&web, &cfg));
        cfg.default_port = Some(8501);
        assert!(!same_program(&web, &cfg));
    }

    #[test]
    fn the_entry_file_is_the_script_or_the_module_file_that_is_there() {
        let t = tempfile::tempdir().unwrap();
        let cwd = t.path();
        std::fs::write(cwd.join("server.py"), "").unwrap();
        std::fs::create_dir_all(cwd.join("src/adapt")).unwrap();
        std::fs::write(cwd.join("src/adapt/server.py"), "").unwrap();
        let debugpy = [
            "uv",
            "run",
            "--no-sync",
            "python",
            "-Xfrozen_modules=off",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:5678",
        ];
        let with = |tail: &[&str]| -> Vec<String> {
            let mut v = s(&debugpy);
            v.extend(s(tail));
            v
        };
        assert_eq!(
            entry_file(cwd, &with(&["server.py", "--port", "1"])),
            Some(cwd.join("server.py"))
        );
        assert_eq!(
            entry_file(cwd, &with(&["-m", "adapt.server"])),
            Some(cwd.join("src/adapt/server.py"))
        );
        assert_eq!(
            entry_file(cwd, &with(&["-c", "from adapt.server import main; main()"])),
            Some(cwd.join("src/adapt/server.py"))
        );
        assert_eq!(
            entry_file(
                cwd,
                &with(&["-m", "uvicorn", "adapt.server:app", "--port", "1"])
            ),
            Some(cwd.join("src/adapt/server.py"))
        );
        assert_eq!(
            entry_file(cwd, &with(&["missing.py"])),
            None,
            "only a file that is there"
        );
        assert_eq!(entry_file(cwd, &s(&["npm", "run", "dev"])), None);
    }
}
