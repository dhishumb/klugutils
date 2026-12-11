//! What would go wrong, before anything starts.

use std::collections::HashMap;

use crate::model::{AppRole, Mode};

use super::{LaunchPlan, ReadyCheck, plan::program_exists};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Something to know, nothing to fix: the venv an app runs in.
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub app_id: Option<String>,
    pub text: String,
}

impl Finding {
    fn error(app: &str, text: impl Into<String>) -> Self {
        Self {
            level: Level::Error,
            app_id: Some(app.into()),
            text: text.into(),
        }
    }
    fn warn(app: &str, text: impl Into<String>) -> Self {
        Self {
            level: Level::Warn,
            app_id: Some(app.into()),
            text: text.into(),
        }
    }
    fn info(app: &str, text: impl Into<String>) -> Self {
        Self {
            level: Level::Info,
            app_id: Some(app.into()),
            text: text.into(),
        }
    }
}

/// Run every check. `is_free` is injected so tests do not bind ports.
pub fn check(plan: &LaunchPlan, is_free: &dyn Fn(u16) -> bool) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut by_port: HashMap<u16, Vec<&str>> = HashMap::new();
    for a in &plan.apps {
        // Which env the app gets, when the store's stands in for its .env.
        if let Some(src) = &a.env_source {
            out.push(Finding::info(&a.app_id, format!("env: {src}")));
        }
        if a.argv.is_empty() {
            out.push(Finding::error(
                &a.app_id,
                format!("no {} command (set it in the Project view)", a.mode),
            ));
        }
        if a.role == AppRole::Service {
            match a.ready {
                ReadyCheck::Tcp(0) => out.push(Finding::error(
                    &a.app_id,
                    "service without a port: set its port key / a default port, or mark it a task",
                )),
                ReadyCheck::Tcp(p) => {
                    by_port.entry(p).or_default().push(&a.app_id);
                    if !is_free(p) {
                        out.push(Finding::error(
                            &a.app_id,
                            format!("port {p} is already in use"),
                        ));
                    }
                }
                ReadyCheck::Exit0 => {}
            }
        }
        // 6.1.0: nothing about the app's own values (blank, a secret
        // with no value, a path that is not there): they go to the app
        // as stored and the app says what it needs. Only what makes the
        // launch impossible, or is Issei's own business, is checked.
        for argv in std::iter::once(&a.argv).chain(a.pre.iter()) {
            if let Some(prog) = argv.first() {
                let extra = a
                    .env
                    .iter()
                    .find(|(k, _)| k == "PATH")
                    .map(|(_, v)| v.as_str());
                if !program_exists(prog, &a.cwd, extra) {
                    out.push(Finding::error(&a.app_id, format!("`{prog}` not found")));
                }
            }
        }
        if !a.cwd.is_dir() {
            out.push(Finding::error(
                &a.app_id,
                format!("{} is not a directory", a.cwd.display()),
            ));
        }
        for w in &a.warnings {
            out.push(Finding::warn(&a.app_id, w.clone()));
        }
        for e in &a.errors {
            out.push(Finding::error(&a.app_id, e.clone()));
        }
        if let Some(v) = &a.venv {
            out.push(Finding::info(&a.app_id, v.line()));
        }
        for n in &a.notes {
            out.push(Finding::info(&a.app_id, n.clone()));
        }
        if a.mode == Mode::Debug
            && a.debug_kind != crate::model::DebugKind::None
            && a.debug_port.is_none()
            && a.debug_kind != crate::model::DebugKind::Lldb
        {
            out.push(Finding::warn(&a.app_id, "no debug port allocated"));
        }
        // Loader-specific files that override `.env`.
        if let Some(dir) = a.env_target.parent() {
            for name in [
                ".env.local",
                ".env.development",
                ".env.development.local",
                ".env.production",
            ] {
                if dir.join(name).exists() {
                    out.push(Finding::warn(
                        &a.app_id,
                        format!(
                            "{name} exists next to .env and may override the values issei writes"
                        ),
                    ));
                }
            }
        }
        if git_tracked(&a.env_target) {
            out.push(Finding::warn(
                &a.app_id,
                format!(
                    "{} is tracked by git; issei will replace it for the run and restore it after",
                    a.env_target.display()
                ),
            ));
        }
    }
    // 6.0.0: certain failures, refused before anything starts (the
    // second would die with "address in use" and take the set down).
    for (port, apps) in by_port {
        if apps.len() > 1 {
            out.push(Finding {
                level: Level::Error,
                app_id: None,
                text: format!(
                    "port {port} would be bound by more than one selected app ({}): only one can listen on it; start one of them",
                    apps.join(", ")
                ),
            });
        }
    }
    for (program, apps) in same_programs(plan) {
        out.push(Finding {
            level: Level::Error,
            app_id: None,
            text: format!(
                "{} run the same program ({}): one program is one app; start one of them (issei app fold folds a launch.json twin into its app)",
                apps.join(" and "),
                program.display()
            ),
        });
    }
    out.sort_by(|a, b| b.level.cmp(&a.level).then(a.app_id.cmp(&b.app_id)));
    out
}

/// Apps of the plan whose commands start the same program file
/// ([`crate::runnables::entry_file`]: the same script or module file),
/// grouped by it, in plan order; each group has two or more.
fn same_programs(plan: &LaunchPlan) -> Vec<(std::path::PathBuf, Vec<String>)> {
    let mut groups: Vec<(std::path::PathBuf, Vec<String>)> = Vec::new();
    for a in &plan.apps {
        let Some(file) = crate::runnables::entry_file(&a.cwd, &a.argv) else {
            continue;
        };
        let file = file.canonicalize().unwrap_or(file);
        match groups.iter_mut().find(|(f, _)| *f == file) {
            Some((_, ids)) => ids.push(a.app_id.clone()),
            None => groups.push((file, vec![a.app_id.clone()])),
        }
    }
    groups.retain(|(_, ids)| ids.len() > 1);
    groups
}

pub fn has_errors(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.level == Level::Error)
}

/// Whether anything needs a look before starting (an info line does not).
pub fn has_warnings(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.level >= Level::Warn)
}

fn git_tracked(path: &std::path::Path) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    let Some(name) = path.file_name() else {
        return false;
    };
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--error-unmatch"])
        .arg(name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        launch::AppLaunch,
        model::{AppKind, DebugKind, EnvName},
    };
    use std::path::PathBuf;

    fn app(id: &str, port: u16, argv: &[&str]) -> AppLaunch {
        AppLaunch {
            app_id: id.into(),
            project_slug: "p".into(),
            root: PathBuf::from("/repo"),
            kind: AppKind::Custom,
            role: AppRole::Service,
            pre: None,
            argv: argv.iter().map(|s| s.to_string()).collect(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            env_unset: Vec::new(),
            venv: None,
            env_target: std::env::temp_dir().join(".env"),
            env_source: None,
            env_text: String::new(),
            env_policy: crate::model::EnvPolicy::Replace,
            env_kept: 0,
            port: Some(port),
            debug_port: None,
            ready: ReadyCheck::Tcp(port),
            debug_kind: DebugKind::None,
            debug_program: None,
            warnings: Vec::new(),
            errors: Vec::new(),
            notes: Vec::new(),
            mode: Mode::Run,
            debug_wait: false,
            secret_keys: Vec::new(),
            entry: None,
        }
    }

    fn plan(apps: Vec<AppLaunch>) -> LaunchPlan {
        LaunchPlan {
            project_slug: "p".into(),
            project_id: None,
            root: PathBuf::from("/tmp"),
            env: EnvName::Local,
            mode: Mode::Run,
            apps,
            ordered: false,
            db_env: None,
        }
    }

    #[test]
    fn clashes_busy_ports_and_missing_programs() {
        let b = app("b", 3000, &["definitely-not-a-program-xyz"]);
        let p = plan(vec![app("a", 3000, &["sh", "-c", "true"]), b]);
        let busy = |port: u16| port != 3000;
        let f = check(&p, &busy);
        let texts: Vec<&str> = f.iter().map(|x| x.text.as_str()).collect();
        assert!(
            f.iter().any(|x| x.level == Level::Error
                && x.text.contains("bound by more than one selected app")),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("already in use")),
            "{texts:?}"
        );
        assert!(texts.iter().any(|t| t.contains("not found")), "{texts:?}");
        assert!(has_errors(&f));
        assert_eq!(f[0].level, Level::Error, "errors first");

        let clean = plan(vec![app("a", 3000, &["sh", "-c", "true"])]);
        assert!(!has_errors(&check(&clean, &|_| true)));
        let mut no_port = app("c", 0, &["sh"]);
        no_port.ready = ReadyCheck::Tcp(0);
        assert!(has_errors(&check(&plan(vec![no_port]), &|_| true)));
    }

    /// 6.1.0, the owner's rule: "it should not police the app startup it
    /// should just copy over what it finds in env. the app will give the
    /// error." The app's values (blank, a path that is not there, a
    /// secret's key with no value) give no finding of any level; what
    /// makes the launch impossible still refuses (a folder that is not
    /// there, a program not found).
    #[test]
    fn the_apps_values_are_never_a_finding_and_a_missing_folder_still_refuses() {
        let mut a = app("api", 3000, &["sh", "-c", "true"]);
        a.env = vec![
            ("TLS_CERT".into(), String::new()),
            (
                "SSL_CERT_FILE".into(),
                "/nonexistent/certs/local.pem".into(),
            ),
            ("API_TOKEN".into(), String::new()),
        ];
        a.secret_keys = vec!["API_TOKEN".into()];
        let f = check(&plan(vec![a.clone()]), &|_| true);
        for x in &f {
            for k in [
                "TLS_CERT",
                "SSL_CERT_FILE",
                "API_TOKEN",
                "secret",
                "required",
            ] {
                assert!(!x.text.contains(k), "{k}: {f:?}");
            }
        }
        assert!(!has_errors(&f), "{f:?}");
        assert!(!has_warnings(&f), "{f:?}");
        a.cwd = PathBuf::from("/nonexistent-issei-folder");
        let f = check(&plan(vec![a]), &|_| true);
        assert!(
            f.iter().any(|x| x.level == Level::Error
                && x.text == "/nonexistent-issei-folder is not a directory"),
            "{f:?}"
        );
    }

    #[test]
    fn two_apps_running_the_same_program_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("svc")).unwrap();
        std::fs::write(root.join("svc/server.py"), "").unwrap();
        std::fs::write(root.join("svc/other.py"), "").unwrap();
        // The folder app in svc/, and a launch.json twin at the root
        // naming the same file through its own debugpy.
        let mut a = app("adaptcli", 8500, &["python", "server.py"]);
        a.cwd = root.join("svc");
        let mut b = app(
            "debug-server-py",
            8501,
            &[
                "python",
                "-m",
                "debugpy",
                "--listen",
                "127.0.0.1:5678",
                "svc/server.py",
            ],
        );
        b.cwd = root.clone();
        let f = check(&plan(vec![a.clone(), b]), &|_| true);
        let same: Vec<&Finding> = f
            .iter()
            .filter(|x| x.text.contains("run the same program"))
            .collect();
        assert_eq!(same.len(), 1, "{f:?}");
        assert_eq!(same[0].level, Level::Error);
        assert!(same[0].text.contains("svc/server.py"), "{}", same[0].text);
        assert!(same[0].text.contains("issei app fold"), "{}", same[0].text);
        // Another file is another program.
        let mut c = app("migrate", 8502, &["python", "other.py"]);
        c.cwd = root.join("svc");
        let f = check(&plan(vec![a, c]), &|_| true);
        assert!(!f.iter().any(|x| x.text.contains("same program")), "{f:?}");
    }
}
