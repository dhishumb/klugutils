//! One program is one app (6.0.0).
//!
//! A VS Code launch configuration that runs the same program as an app
//! found in the project's folder ([`crate::runnables::same_program`]) is
//! that app's debug setup, not a second app: onboarding stores it on the
//! app ([`apply_debug_setup`], from `detect::vscode::mark_debug_setups`),
//! and a store from before 6.0.0, where it became an app of its own, has
//! that app folded into its twin ([`plan`] / [`apply`]): once, by the
//! schema v16 migration (the store kept first as `issei.db.pre-6.0.0`),
//! and on demand with `issei app fold` (`--dry-run` lists, changes
//! nothing).
//!
//! A fold keeps what the owner set on either app: the surviving app takes
//! the config's debug command (and pre-step, adapter, program), the config
//! name as `debug_from`, a role of service and a port when only the
//! folded app had them, its required keys, and every env value it lacks
//! (a value it has, even blank, stays unless blank and the folded app's
//! is not); every run profile that named the folded app names the
//! survivor instead (once, at the first place either was), and the
//! folded app's own default profile goes. Nothing in the project folder
//! is read but the launch configs, and nothing there is written.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::{
    db::Db,
    model::{App, AppRole, DebugKind, Project},
};

/// One app folded (or to be folded) into its twin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Fold {
    pub project: String,
    /// The app made from the launch config, which goes.
    pub from: String,
    /// The app that stays and takes its debug setup.
    pub into: String,
    /// The launch configuration's name.
    pub config: String,
    /// Whether its debug command becomes the survivor's (`false`: the
    /// survivor already debugs through another config, which is kept).
    pub takes_debug: bool,
}

impl Fold {
    /// One line for a person: names, never a value.
    pub fn line(&self, dry_run: bool) -> String {
        let verb = if dry_run { "would fold" } else { "folded" };
        let setup = if self.takes_debug {
            format!(
                "its debug setup (launch.json: {}) is now {}'s",
                self.config, self.into
            )
        } else {
            format!("{} keeps its own debug setup", self.into)
        };
        format!(
            "{}: {verb} `{}` into `{}`: one program, one app; {setup}",
            self.project, self.from, self.into
        )
    }
}

/// The folds a stored project needs: each app made from a launch config
/// that runs the same program as an app found in the folder. Reads the
/// project's launch configs (read only); a folder that is not there
/// gives none.
pub fn plan(project: &Project) -> Vec<Fold> {
    if !project.root.is_dir() {
        return Vec::new();
    }
    let (cands, _) = crate::detect::vscode::read(&project.root, &project.apps);
    let origins = crate::runnables::origins(project, &cands);
    plan_with(project, &origins)
}

/// [`plan`] with the origins known.
pub fn plan_with(project: &Project, origins: &[Option<String>]) -> Vec<Fold> {
    let mut out: Vec<Fold> = Vec::new();
    if origins.len() != project.apps.len() {
        return out;
    }
    for (ci, origin) in origins.iter().enumerate() {
        let Some(config) = origin else {
            continue;
        };
        let from = &project.apps[ci];
        let target = project
            .apps
            .iter()
            .enumerate()
            .find(|(fi, f)| origins[*fi].is_none() && crate::runnables::same_program(f, from));
        if let Some((_, into)) = target {
            let first = into.debug_from.is_none() && !out.iter().any(|x| x.into == into.app_id);
            out.push(Fold {
                project: project.slug.clone(),
                from: from.app_id.clone(),
                into: into.app_id.clone(),
                config: config.clone(),
                takes_debug: first,
            });
        }
    }
    out
}

/// Fold `folds` (of `project`, as [`plan`] made them) in the store, in
/// one transaction. Returns them.
pub fn apply(db: &Db, project: &Project, folds: &[Fold]) -> anyhow::Result<()> {
    if folds.is_empty() {
        return Ok(());
    }
    let mut apps = project.apps.clone();
    let tx = db.conn().unchecked_transaction()?;
    for f in folds {
        let Some(from) = apps.iter().find(|a| a.app_id == f.from).cloned() else {
            continue;
        };
        let Some(into) = apps.iter_mut().find(|a| a.app_id == f.into) else {
            continue;
        };
        if f.takes_debug {
            apply_debug_setup(into, &from, &project.root);
        } else {
            keep_settings(into, &from);
        }
        db.fold_app(&project.slug, &from, into)?;
        apps.retain(|a| a.app_id != f.from);
    }
    tx.commit()?;
    Ok(())
}

/// Every stored project's folds, applied unless `dry_run`; `only` keeps
/// one project. Folders that are not there are skipped.
pub fn run(db: &Db, only: Option<&str>, dry_run: bool) -> anyhow::Result<Vec<Fold>> {
    let mut out = Vec::new();
    for p in db.list_projects()? {
        if only.is_some_and(|s| s != p.slug) {
            continue;
        }
        let folds = plan(&p);
        if !dry_run {
            apply(db, &p, &folds)?;
        }
        out.extend(folds);
    }
    Ok(out)
}

/// Fold the app `from` of `project` into `into` by hand (`issei app fold
/// <slug> --from <app> --into <app>`): for a twin the rule did not see.
pub fn by_hand(project: &Project, from: &str, into: &str) -> anyhow::Result<Fold> {
    let known = |id: &str| project.apps.iter().any(|a| a.app_id == id);
    for id in [from, into] {
        if !known(id) {
            anyhow::bail!(
                "{}: no app `{id}` (its apps: {})",
                project.slug,
                project
                    .apps
                    .iter()
                    .map(|a| a.app_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    if from == into {
        anyhow::bail!("--from and --into are the same app");
    }
    let src = project.apps.iter().find(|a| a.app_id == from).unwrap();
    Ok(Fold {
        project: project.slug.clone(),
        from: from.to_string(),
        into: into.to_string(),
        config: src.name.clone(),
        takes_debug: true,
    })
}

/// `into` takes `from`'s debug setup (a launch config's, by name) and
/// keeps every setting of its own otherwise ([`keep_settings`]). The
/// debug command's paths are made relative to `into`'s folder (it runs
/// there), and a doubled debugpy wrapper is taken out.
pub fn apply_debug_setup(into: &mut App, from: &App, root: &Path) {
    if !from.debug.is_empty() {
        into.debug = rebase(&undouble_debugpy(&from.debug), &from.dir, &into.dir, root);
    }
    if !from.debug_pre.is_empty() {
        into.debug_pre = rebase(&from.debug_pre, &from.dir, &into.dir, root);
    }
    if from.debug_kind != DebugKind::None {
        into.debug_kind = from.debug_kind;
    }
    if from.debug_program.is_some() {
        into.debug_program = from.debug_program.clone();
    }
    into.debug_from = Some(from.name.clone());
    keep_settings(into, from);
}

/// What the folded app had that `into` lacks: a service role, a port
/// key and a port, required keys, being enabled.
pub fn keep_settings(into: &mut App, from: &App) {
    if into.role == AppRole::Task && from.role == AppRole::Service {
        into.role = AppRole::Service;
    }
    if into.port_key.is_none() {
        into.port_key = from.port_key.clone();
    }
    if into.default_port.is_none() {
        into.default_port = from.default_port;
    }
    for k in &from.required_keys {
        if !into.required_keys.contains(k) {
            into.required_keys.push(k.clone());
        }
    }
    into.enabled = into.enabled || from.enabled;
}

/// `argv` (run from `from_dir`) as run from `to_dir`: each token after
/// the program that names a file or folder under the root (or is
/// `{root}/…` / `{app_dir}/…`) is made relative to `to_dir`, or
/// `{root}/…` when it is outside it.
pub fn rebase(argv: &[String], from_dir: &Path, to_dir: &Path, root: &Path) -> Vec<String> {
    let from_dir = norm(from_dir);
    let to_dir = norm(to_dir);
    if from_dir == to_dir {
        return argv.to_vec();
    }
    argv.iter()
        .enumerate()
        .map(|(i, t)| {
            if i == 0 || t.starts_with('-') {
                return t.clone();
            }
            let rel = if let Some(r) = t.strip_prefix("{root}/") {
                Some(norm(Path::new(r)))
            } else if let Some(r) = t.strip_prefix("{app_dir}/") {
                Some(norm(&from_dir.join(r)))
            } else if !t.starts_with('{')
                && !t.contains('=')
                && !Path::new(t).is_absolute()
                && root.join(&from_dir).join(t).exists()
            {
                Some(norm(&from_dir.join(t)))
            } else {
                None
            };
            match rel {
                Some(p) => match p.strip_prefix(&to_dir) {
                    Ok(r) if !r.as_os_str().is_empty() => r.display().to_string(),
                    Ok(_) => ".".to_string(),
                    Err(_) => format!("{{root}}/{}", p.display()),
                },
                None => t.clone(),
            }
        })
        .collect()
}

/// A debug command with debugpy twice (`python -m debugpy --listen
/// {debug_port} -m debugpy --listen 5678 --wait-for-client -m app`, what
/// an issei before 6.0.0 made of a config that runs debugpy itself) with
/// the second one taken out: `python -m debugpy --listen {debug_port} -m
/// app`.
pub fn undouble_debugpy(argv: &[String]) -> Vec<String> {
    let at: Vec<usize> = argv
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] == "-m" && w[1] == "debugpy")
        .map(|(i, _)| i)
        .collect();
    if at.len() < 2 {
        return argv.to_vec();
    }
    let second = at[1];
    match crate::detect::vscode::unwrap_debugpy(&argv[second + 2..]) {
        Ok((what, rest)) => {
            let mut out = argv[..second].to_vec();
            out.extend(what);
            out.extend(rest);
            out
        }
        Err(_) => argv.to_vec(),
    }
}

/// `.` and `..` folded away; `.` itself is the empty path.
fn norm(p: &Path) -> PathBuf {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AppKind;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_doubled_debugpy_wrapper_loses_its_second_copy() {
        let argv = s(&[
            "python",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:{debug_port}",
            "-m",
            "debugpy",
            "--listen",
            "5678",
            "--wait-for-client",
            "-m",
            "app.server",
            "--port",
            "8500",
        ]);
        assert_eq!(
            undouble_debugpy(&argv),
            s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "-m",
                "app.server",
                "--port",
                "8500"
            ])
        );
        // One wrapper: as it was.
        let one = s(&["python", "-m", "debugpy", "--listen", "x", "main.py"]);
        assert_eq!(undouble_debugpy(&one), one);
    }

    #[test]
    fn paths_follow_the_app_folder() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::create_dir_all(root.join("svc/src")).unwrap();
        std::fs::write(root.join("svc/src/server.py"), "").unwrap();
        std::fs::write(root.join("tools.py"), "").unwrap();
        let argv = s(&[
            "python",
            "-m",
            "debugpy",
            "--listen",
            "127.0.0.1:{debug_port}",
            "svc/src/server.py",
            "--config",
            "tools.py",
            "--port",
            "8500",
        ]);
        assert_eq!(
            rebase(&argv, Path::new("."), Path::new("svc"), root),
            s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:{debug_port}",
                "src/server.py",
                "--config",
                "{root}/tools.py",
                "--port",
                "8500"
            ])
        );
        // The same folder: untouched.
        assert_eq!(rebase(&argv, Path::new("./"), Path::new("."), root), argv);
    }

    #[test]
    fn the_survivor_takes_the_setup_and_keeps_its_own() {
        let t = tempfile::tempdir().unwrap();
        let mut web = App::new("web", "svc", AppKind::Python);
        web.role = AppRole::Task;
        web.run = s(&["uv", "run", "python", "server.py"]);
        web.debug = s(&["python", "-m", "debugpy", "--listen", "x", "server.py"]);
        web.port_key = Some("PORT".into());
        web.enabled = false;
        let mut cfg = App::new("debug-server-py", ".", AppKind::Python);
        cfg.name = "debug-server-py".into();
        cfg.debug_kind = DebugKind::Debugpy;
        cfg.debug = s(&[
            "python",
            "-m",
            "debugpy",
            "--listen",
            "y",
            "{root}/svc/server.py",
            "--reload",
        ]);
        cfg.default_port = Some(8500);
        cfg.port_key = Some("APP_PORT".into());
        cfg.required_keys = s(&["TOKEN"]);
        apply_debug_setup(&mut web, &cfg, t.path());
        assert_eq!(
            web.debug,
            s(&[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "y",
                "server.py",
                "--reload"
            ])
        );
        assert_eq!(web.debug_from.as_deref(), Some("debug-server-py"));
        assert_eq!(web.debug_kind, DebugKind::Debugpy);
        // Its own port key stays; the port it lacked comes over.
        assert_eq!(web.port_key.as_deref(), Some("PORT"));
        assert_eq!(web.default_port, Some(8500));
        assert_eq!(web.required_keys, s(&["TOKEN"]));
        assert!(web.enabled, "enabled when either was");
        assert_eq!(
            web.run,
            s(&["uv", "run", "python", "server.py"]),
            "run untouched"
        );
    }
}
