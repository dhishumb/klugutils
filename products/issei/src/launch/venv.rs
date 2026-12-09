//! The Python virtualenv an app runs in, the way `source bin/activate`
//! would have it: `VIRTUAL_ENV`, the venv's `bin` first on `PATH`, no
//! `PYTHONHOME`. Every app gets one when one is there, whatever its
//! kind (a hand-written command is as likely to be `python …` as a
//! detected one), and every command of the app runs in it: run, test,
//! debug and its pre-steps.
//!
//! Where it comes from: the app's *venv* setting when set (a path,
//! relative to the app's dir; or off), else a look from the directory
//! the command runs in up through its parents to the project root, at
//! each: `.venv`, `venv`, then any directory holding `bin/activate` and
//! `pyvenv.cfg`. uv decides first and last: the app's uv project is the
//! nearest directory from the command's up (never past `$HOME`)
//! holding `uv.lock` or a `pyproject.toml` with `[tool.uv.workspace]`;
//! when `UV_PROJECT_ENVIRONMENT` is set in issei's environment, the venv
//! it names (relative to that directory) wins over the look, and when
//! the look finds nothing up to the root, that directory's `.venv` is
//! used (a uv workspace whose root sits above the project's).
//!
//! How it is applied: the environment variables above (no shell), or,
//! when the venv has a `bin/activate` but no `pyvenv.cfg` (so the script
//! may set more than the standard three) or the app's *venv activate*
//! setting says so, the command runs as
//! `/bin/sh -c '. "$0/bin/activate" && exec "$@"' <venv> <argv…>`: the
//! script runs, then `exec` replaces the shell, so the pid issei
//! journals is the program's own.

use std::path::{Path, PathBuf};

use crate::model::{App, VenvSetting};

/// How the venv reaches the command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// `VIRTUAL_ENV`, `PATH`, `PYTHONHOME` set by issei; argv as is.
    Env,
    /// Through the venv's own `bin/activate`, the command `exec`ed after it.
    Activate,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            How::Env => "env",
            How::Activate => "activate",
        }
    }
}

/// Where the venv was decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Found by looking; the directory it was found in.
    Found(PathBuf),
    /// The app's *venv* setting.
    Set,
}

/// The venv an app runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Venv {
    pub path: PathBuf,
    pub source: Source,
    pub how: How,
}

impl Venv {
    /// The pre-flight's and the plan's line: `venv: <path> (found in
    /// <dir>)` or `venv: <path> (set)`, `, via bin/activate` when the
    /// script runs.
    pub fn line(&self) -> String {
        let mut s = format!("venv: {} ({})", self.path.display(), self.source_text());
        if self.how == How::Activate {
            s.push_str(", via bin/activate");
        }
        s
    }

    /// `found in <dir>` or `set`.
    pub fn source_text(&self) -> String {
        match &self.source {
            Source::Found(dir) => format!("found in {}", dir.display()),
            Source::Set => "set".into(),
        }
    }

    /// Put the venv on the process environment: `VIRTUAL_ENV`, `bin`
    /// first on PATH (`base_path` being the PATH it would otherwise
    /// have), `PYTHONHOME` taken out. Done for [`How::Activate`] too, so
    /// pre-flight finds `python` where the command will.
    pub fn apply(&self, env: &mut Vec<(String, String)>, unset: &mut Vec<String>, base_path: &str) {
        env.retain(|(k, _)| k != "PATH" && k != "VIRTUAL_ENV");
        env.push(("VIRTUAL_ENV".into(), self.path.display().to_string()));
        env.push((
            "PATH".into(),
            format!("{}:{base_path}", self.path.join("bin").display()),
        ));
        if !unset.iter().any(|k| k == "PYTHONHOME") {
            unset.push("PYTHONHOME".into());
        }
    }

    /// The argv to spawn for `argv`: itself, or wrapped in the activate
    /// script.
    pub fn wrap(&self, argv: &[String]) -> Vec<String> {
        match self.how {
            How::Env => argv.to_vec(),
            How::Activate => {
                let mut v = vec![
                    "/bin/sh".to_string(),
                    "-c".to_string(),
                    ". \"$0/bin/activate\" && exec \"$@\"".to_string(),
                    self.path.display().to_string(),
                ];
                v.extend(argv.iter().cloned());
                v
            }
        }
    }
}

/// Whether `dir` is a venv: `bin/activate` or `bin/python` is there.
pub fn is_venv(dir: &Path) -> bool {
    dir.join("bin/activate").is_file() || dir.join("bin/python").is_file()
}

/// Names tried first in every directory.
const NAMES: [&str; 2] = [".venv", "venv"];

/// Directories never looked into for a venv by content.
const SKIP: [&str; 6] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".git",
];

/// Look for a venv from `cwd` up through its parents to `root` (both
/// included; `cwd` alone when it is not under `root`): in each, `.venv`
/// then `venv`, then any directory holding `bin/activate` and
/// `pyvenv.cfg`. The venv and the directory it was found in.
pub fn find(cwd: &Path, root: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        for name in NAMES {
            let v = d.join(name);
            if is_venv(&v) {
                return Some((v, d.to_path_buf()));
            }
        }
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut entries: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                            !n.starts_with('.') && !SKIP.contains(&n) && !NAMES.contains(&n)
                        })
                })
                .collect();
            entries.sort();
            if let Some(v) = entries
                .into_iter()
                .find(|p| p.join("bin/activate").is_file() && p.join("pyvenv.cfg").is_file())
            {
                return Some((v, d.to_path_buf()));
            }
        }
        if d == root || !cwd.starts_with(root) {
            break;
        }
        dir = d.parent();
    }
    None
}

/// Whether `dir` is a uv project or workspace root: `uv.lock` is there,
/// or a `pyproject.toml` with `[tool.uv.workspace]`.
pub fn is_uv_root(dir: &Path) -> bool {
    if dir.join("uv.lock").is_file() {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(dir.join("pyproject.toml")) else {
        return false;
    };
    text.parse::<toml::Table>().is_ok_and(|t| {
        t.get("tool")
            .and_then(|t| t.get("uv"))
            .and_then(|u| u.get("workspace"))
            .is_some()
    })
}

/// The uv root `cwd` belongs to: the nearest directory from `cwd` up
/// that [`is_uv_root`]. The look goes no further up than `home` (itself
/// included) and, for a `cwd` not under `home` (or with no `home`), no
/// further than `root`; `cwd` alone when it is under neither.
pub fn uv_root(cwd: &Path, root: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let bound = match home {
        Some(h) if cwd.starts_with(h) => h,
        _ if cwd.starts_with(root) => root,
        _ => cwd,
    };
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        if is_uv_root(d) {
            return Some(d.to_path_buf());
        }
        if d == bound {
            break;
        }
        dir = d.parent();
    }
    None
}

/// The venv uv uses for the project at `uv_root`: `UV_PROJECT_ENVIRONMENT`
/// when set (absolute as given, else relative to `uv_root`), else
/// `.venv` there.
pub fn uv_venv(uv_root: &Path, uv_env: Option<&std::ffi::OsStr>) -> PathBuf {
    match uv_env.filter(|e| !e.is_empty()) {
        Some(e) if Path::new(e).is_absolute() => PathBuf::from(e),
        Some(e) => uv_root.join(e),
        None => uv_root.join(".venv"),
    }
}

/// The automatic look, uv's choices included: with `UV_PROJECT_ENVIRONMENT`
/// set (`uv_env`) and a uv root above `cwd`, the venv it names when it is
/// one; else [`find`] up to `root`; else the uv root's venv (`.venv`
/// there, a workspace root above `root` included). The venv and the
/// directory it was found in (the uv root for uv's).
pub fn look(
    cwd: &Path,
    root: &Path,
    home: Option<&Path>,
    uv_env: Option<&std::ffi::OsStr>,
) -> Option<(PathBuf, PathBuf)> {
    let uv_env = uv_env.filter(|e| !e.is_empty());
    let uv = uv_root(cwd, root, home);
    if uv_env.is_some()
        && let Some(ur) = &uv
    {
        let v = uv_venv(ur, uv_env);
        if is_venv(&v) {
            return Some((v, ur.clone()));
        }
    }
    if let Some(found) = find(cwd, root) {
        return Some(found);
    }
    let ur = uv?;
    let v = uv_venv(&ur, None);
    is_venv(&v).then_some((v, ur))
}

/// The venv for `app`, whose command runs in `cwd` under `root`:
/// `Ok(None)` when the setting is off or nothing is found, `Err` when
/// the setting names something that is not a venv.
pub fn resolve(app: &App, cwd: &Path, root: &Path) -> Result<Option<Venv>, String> {
    let (path, source) = match &app.venv {
        VenvSetting::Off => return Ok(None),
        VenvSetting::Path(p) => {
            let path = if Path::new(p).is_absolute() {
                PathBuf::from(p)
            } else {
                cwd.join(p)
            };
            if !is_venv(&path) {
                return Err(format!(
                    "venv: {} (set) is not a venv: no bin/activate or bin/python there; fix the app's venv setting (issei app set … --venv <path>, or --venv auto to look again)",
                    path.display()
                ));
            }
            (path, Source::Set)
        }
        VenvSetting::Auto => {
            let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
            let uv_env = std::env::var_os("UV_PROJECT_ENVIRONMENT");
            match look(cwd, root, home.as_deref().map(Path::new), uv_env.as_deref()) {
                Some((v, dir)) => (v, Source::Found(dir)),
                None => return Ok(None),
            }
        }
    };
    let activate = path.join("bin/activate").is_file();
    let how = if activate && (app.venv_activate || !path.join("pyvenv.cfg").is_file()) {
        How::Activate
    } else {
        How::Env
    };
    Ok(Some(Venv { path, source, how }))
}

/// Programs whose command is Python's business, for an app that is not
/// detected as Python but runs one.
const PYTHON_PROGRAMS: [&str; 14] = [
    "python",
    "python3",
    "uv",
    "uvicorn",
    "gunicorn",
    "pytest",
    "flask",
    "fastapi",
    "poetry",
    "pipenv",
    "celery",
    "django-admin",
    "hypercorn",
    "streamlit",
];

/// Whether `argv` runs Python: its program is one of
/// [`PYTHON_PROGRAMS`] (by file name, `python3.12` included), or a
/// token is a `.py` file.
pub fn looks_python(argv: &[String]) -> bool {
    let Some(prog) = argv.first() else {
        return false;
    };
    let name = Path::new(prog)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(prog);
    PYTHON_PROGRAMS.contains(&name)
        || name.starts_with("python3.")
        || argv.iter().skip(1).any(|t| t.ends_with(".py"))
}

/// The pre-flight warning for an app that runs Python with no venv
/// (Pluck matches its start: `python app: no venv found`).
pub fn no_venv(slug: &str, app_id: &str) -> String {
    format!(
        "python app: no venv found (.venv, venv, or a dir with bin/activate and pyvenv.cfg, from the command's dir up to the project root; nor the uv project's, at the nearest uv.lock or [tool.uv.workspace] up to $HOME, or UV_PROJECT_ENVIRONMENT), so its packages will not be found; run `uv sync` or create one there, or name it: issei app set {slug} {app_id} --venv <path>"
    )
}

/// How the pre-flight *error* for a Python app with no venv begins
/// (4.2.0: such an app is not started). The same words the old warning
/// began with, so a reader that knew it still knows it.
pub const NO_VENV: &str = "python app: no venv found";

/// The pre-flight error for app `app_id` of `slug`, which runs Python
/// (not through `uv run`) with its venv setting `auto` or a path and no
/// venv anywhere it looks: what was searched (`cwd` up to `root`), and
/// the fix, `uv sync` in `fix_in` (the uv project's root when there is
/// one, else the app's folder). Issei never runs it itself: it writes
/// into the project folder.
pub fn no_venv_error(slug: &str, app_id: &str, cwd: &Path, root: &Path, fix_in: &Path) -> String {
    let looked = if cwd == root || !cwd.starts_with(root) {
        format!("in {}", cwd.display())
    } else {
        format!("in {} and up to {}", cwd.display(), root.display())
    };
    format!(
        "{NO_VENV} for {app_id} (looked {looked}: .venv, venv, or a dir with bin/activate and pyvenv.cfg); it is not started: run `uv sync` in {} first, or name one: issei app set {slug} {app_id} --venv <path> (--venv off to start it without one)",
        fix_in.display()
    )
}

/// Where `uv sync` makes the venv an app in `cwd` would find: the uv
/// project root above it (up to `$HOME`, else `root`), else `cwd`.
pub fn sync_dir(cwd: &Path, root: &Path) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    uv_root(cwd, root, home.as_deref().map(Path::new)).unwrap_or_else(|| cwd.to_path_buf())
}

/// Whether the venv at `venv` has the package `name` installed: a
/// `<venv>/lib/python*/site-packages/<name>/` directory.
pub fn has_package(venv: &Path, name: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(venv.join("lib")) else {
        return false;
    };
    rd.flatten().any(|e| {
        e.file_name()
            .to_str()
            .is_some_and(|n| n.starts_with("python"))
            && e.path().join("site-packages").join(name).is_dir()
    })
}

/// Whether an output line is Python failing to import a package.
pub fn is_import_error(line: &str) -> bool {
    line.contains("ModuleNotFoundError") || line.contains("No module named")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AppKind;

    fn mk_venv(dir: &Path, activate: bool, cfg: bool) {
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        if activate {
            std::fs::write(dir.join("bin/activate"), "# activate\n").unwrap();
        } else {
            std::fs::write(dir.join("bin/python"), "").unwrap();
        }
        if cfg {
            std::fs::write(dir.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        }
    }

    #[test]
    fn the_look_goes_from_the_command_s_dir_up_to_the_root_and_the_setting_wins() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("repo");
        let svc = root.join("services/api");
        std::fs::create_dir_all(&svc).unwrap();
        assert_eq!(find(&svc, &root), None);
        // A venv at the root, two levels up, by content (any name).
        mk_venv(&root.join("envs-py"), true, true);
        assert_eq!(
            find(&svc, &root),
            Some((root.join("envs-py"), root.clone()))
        );
        // A `venv` one level up wins over it (nearer).
        mk_venv(&root.join("services/venv"), false, true);
        assert_eq!(
            find(&svc, &root),
            Some((root.join("services/venv"), root.join("services")))
        );
        // `.venv` in the command's dir wins over everything.
        mk_venv(&svc.join(".venv"), true, true);
        assert_eq!(find(&svc, &root), Some((svc.join(".venv"), svc.clone())));
        // A dir with bin/activate but no pyvenv.cfg is not found by
        // content (too loose), but is one when named.
        let loose = t.path().join("other/tool");
        std::fs::create_dir_all(&loose).unwrap();
        mk_venv(&loose.join("myenv"), true, false);
        assert_eq!(find(&loose, &loose), None);
        assert!(is_venv(&loose.join("myenv")));
        // The look never leaves the root.
        mk_venv(&t.path().join(".venv"), true, true);
        let bare = t.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(find(&bare, &bare), None);

        let mut app = App::new("api", "services/api", AppKind::Custom);
        let v = resolve(&app, &svc, &root).unwrap().unwrap();
        assert_eq!(v.path, svc.join(".venv"));
        assert_eq!(v.source, Source::Found(svc.clone()));
        assert_eq!(v.how, How::Env, "pyvenv.cfg is there: env vars, no shell");
        assert_eq!(
            v.line(),
            format!(
                "venv: {} (found in {})",
                svc.join(".venv").display(),
                svc.display()
            )
        );
        app.venv = VenvSetting::Path("../../envs-py".into());
        let v = resolve(&app, &svc, &root).unwrap().unwrap();
        assert_eq!(v.path, svc.join("../../envs-py"));
        assert_eq!(v.source, Source::Set);
        assert!(v.line().ends_with("(set)"), "{}", v.line());
        app.venv_activate = true;
        let v = resolve(&app, &svc, &root).unwrap().unwrap();
        assert_eq!(v.how, How::Activate);
        assert!(
            v.line().ends_with("(set), via bin/activate"),
            "{}",
            v.line()
        );
        app.venv = VenvSetting::Off;
        assert_eq!(resolve(&app, &svc, &root), Ok(None));
        app.venv = VenvSetting::Path("nope".into());
        let err = resolve(&app, &svc, &root).unwrap_err();
        assert!(err.contains("is not a venv"), "{err}");
        // An activate-only venv (no pyvenv.cfg) goes through its script.
        app.venv = VenvSetting::Path(loose.join("myenv").display().to_string());
        app.venv_activate = false;
        let v = resolve(&app, &svc, &root).unwrap().unwrap();
        assert_eq!(v.how, How::Activate);
        let argv = vec!["python".to_string(), "app.py".to_string()];
        let w = v.wrap(&argv);
        assert_eq!(&w[..2], &["/bin/sh".to_string(), "-c".to_string()]);
        assert_eq!(w[3], loose.join("myenv").display().to_string());
        assert_eq!(&w[4..], &argv[..]);
        // Applied: VIRTUAL_ENV, bin first on PATH, PYTHONHOME out.
        let mut env = vec![("PATH".to_string(), "/old".to_string())];
        let mut unset = Vec::new();
        v.apply(&mut env, &mut unset, "/usr/bin:/bin");
        assert_eq!(
            env,
            vec![
                (
                    "VIRTUAL_ENV".to_string(),
                    loose.join("myenv").display().to_string()
                ),
                (
                    "PATH".to_string(),
                    format!("{}:/usr/bin:/bin", loose.join("myenv/bin").display())
                )
            ]
        );
        assert_eq!(unset, vec!["PYTHONHOME".to_string()]);
    }

    #[test]
    fn a_uv_workspace_s_venv_is_found_above_the_root_never_past_home() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let ws = home.join("src/ws");
        let root = ws.join("apps/web");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(ws.join("packages/lib")).unwrap();
        std::fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = \"web\"\n[tool.uv.sources]\nlib = { workspace = true }\n",
        )
        .unwrap();
        mk_venv(&ws.join(".venv"), true, true);
        let none: Option<&std::ffi::OsStr> = None;
        // No uv.lock nor [tool.uv.workspace] above: the look stops at the
        // root, as before.
        assert_eq!(uv_root(&root, &root, Some(&home)), None);
        assert_eq!(look(&root, &root, Some(&home), none), None);
        // The workspace root by its pyproject's [tool.uv.workspace]...
        std::fs::write(
            ws.join("pyproject.toml"),
            "[project]\nname = \"ws\"\n\n[tool.uv.workspace]\nmembers = [\"apps/*\", \"packages/*\"]\n",
        )
        .unwrap();
        assert!(is_uv_root(&ws) && !is_uv_root(&root));
        assert_eq!(uv_root(&root, &root, Some(&home)), Some(ws.clone()));
        assert_eq!(
            look(&root, &root, Some(&home), none),
            Some((ws.join(".venv"), ws.clone()))
        );
        // ... or by its uv.lock alone; from a subdir of the app too.
        std::fs::write(ws.join("pyproject.toml"), "[project]\nname = \"ws\"\n").unwrap();
        assert!(!is_uv_root(&ws));
        std::fs::write(ws.join("uv.lock"), "version = 1\n").unwrap();
        let sub = root.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(
            look(&sub, &root, Some(&home), none),
            Some((ws.join(".venv"), ws.clone()))
        );
        // A venv up to the root still wins over the workspace's.
        mk_venv(&root.join(".venv"), true, true);
        assert_eq!(
            look(&root, &root, Some(&home), none),
            Some((root.join(".venv"), root.clone()))
        );
        std::fs::remove_dir_all(root.join(".venv")).unwrap();
        // Never past $HOME: with HOME below the workspace root, or no
        // HOME (the look then ends at the root), nothing.
        assert_eq!(look(&root, &root, Some(&ws.join("apps")), none), None);
        assert_eq!(look(&root, &root, None, none), None);
        // The nearest uv root decides: a uv.lock at the app with no
        // .venv there means none, not the workspace's further up.
        std::fs::write(root.join("uv.lock"), "version = 1\n").unwrap();
        assert_eq!(look(&root, &root, Some(&home), none), None);
        std::fs::remove_file(root.join("uv.lock")).unwrap();

        // UV_PROJECT_ENVIRONMENT, relative to the uv root: wins over the
        // look, and over a venv in the command's dir.
        mk_venv(&ws.join(".uv-env"), true, true);
        mk_venv(&root.join(".venv"), true, true);
        let rel = std::ffi::OsString::from(".uv-env");
        assert_eq!(
            look(&root, &root, Some(&home), Some(&rel)),
            Some((ws.join(".uv-env"), ws.clone()))
        );
        // Absolute, as given (anywhere).
        let abs_dir = t.path().join("elsewhere/env");
        mk_venv(&abs_dir, false, true);
        let abs = abs_dir.clone().into_os_string();
        assert_eq!(
            look(&root, &root, Some(&home), Some(&abs)),
            Some((abs_dir.clone(), ws.clone()))
        );
        // Naming no venv (not synced yet), or empty: the look as without it.
        let missing = std::ffi::OsString::from("nope");
        let empty = std::ffi::OsString::new();
        for e in [&missing, &empty] {
            assert_eq!(
                look(&root, &root, Some(&home), Some(e)),
                Some((root.join(".venv"), root.clone()))
            );
        }
        // No uv root: the variable alone is not a reason to use it.
        std::fs::remove_file(ws.join("uv.lock")).unwrap();
        std::fs::remove_dir_all(root.join(".venv")).unwrap();
        assert_eq!(look(&root, &root, Some(&home), Some(&abs)), None);
        assert_eq!(uv_venv(&ws, None), ws.join(".venv"));
        assert_eq!(uv_venv(&ws, Some(&rel)), ws.join(".uv-env"));
        assert_eq!(uv_venv(&ws, Some(&abs)), abs_dir);
    }

    #[test]
    fn python_commands_are_known_by_program_or_script() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(looks_python(&s(&["python", "-m", "x"])));
        assert!(looks_python(&s(&["/usr/bin/python3.12", "x"])));
        assert!(looks_python(&s(&["uv", "run", "x"])));
        assert!(looks_python(&s(&["uvicorn", "app:app"])));
        assert!(looks_python(&s(&["./run", "manage.py", "runserver"])));
        assert!(!looks_python(&s(&["npm", "start"])));
        assert!(!looks_python(&s(&["cargo", "run"])));
        assert!(!looks_python(&[]));
        assert!(is_import_error(
            "ModuleNotFoundError: No module named 'fastapi'"
        ));
        assert!(is_import_error("ImportError: No module named foo"));
        assert!(!is_import_error("INFO: started"));
        assert!(no_venv("p", "api").starts_with("python app: no venv found"));
    }

    #[test]
    fn a_package_is_found_under_any_python_s_site_packages() {
        let t = tempfile::tempdir().unwrap();
        let v = t.path().join(".venv");
        mk_venv(&v, true, true);
        assert!(!has_package(&v, "debugpy"));
        std::fs::create_dir_all(v.join("lib/python3.12/site-packages/rich")).unwrap();
        assert!(!has_package(&v, "debugpy"));
        std::fs::create_dir_all(v.join("lib/python3.12/site-packages/debugpy")).unwrap();
        assert!(has_package(&v, "debugpy"));
        assert!(!has_package(&t.path().join("nowhere"), "debugpy"));
    }
}
