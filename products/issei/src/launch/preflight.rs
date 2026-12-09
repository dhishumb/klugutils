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
        if !a.blank_required.is_empty() {
            out.push(Finding::error(
                &a.app_id,
                format!(
                    "required value(s) blank in {}: {}",
                    plan.env,
                    a.blank_required.join(", ")
                ),
            ));
        }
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
    for (port, apps) in by_port {
        if apps.len() > 1 {
            out.push(Finding {
                level: Level::Warn,
                app_id: None,
                text: format!(
                    "port {port} is used by more than one selected app: {}",
                    apps.join(", ")
                ),
            });
        }
    }
    out.sort_by(|a, b| b.level.cmp(&a.level).then(a.app_id.cmp(&b.app_id)));
    follow_missing_secrets(&mut out);
    out
}

/// The info line naming missing secrets that are secret only by the
/// pre-5.0 rule ([`crate::projenv::OLD_RULE`]) goes right after its
/// app's missing-secrets warning, the line it explains, instead of with
/// the other info lines at the end.
fn follow_missing_secrets(out: &mut Vec<Finding>) {
    let notes: Vec<Finding> = out
        .iter()
        .filter(|f| f.level == Level::Info && f.text.contains(crate::projenv::OLD_RULE))
        .cloned()
        .collect();
    for n in notes {
        let Some(at) = out.iter().position(|f| {
            f.level == Level::Warn
                && f.app_id == n.app_id
                && f.text.starts_with(crate::projenv::MISSING_SECRETS)
        }) else {
            continue;
        };
        if let Some(from) = out.iter().position(|f| *f == n) {
            let f = out.remove(from);
            out.insert(at + 1, f);
        }
    }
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
            blank_required: Vec::new(),
            warnings: Vec::new(),
            errors: Vec::new(),
            notes: Vec::new(),
            mode: Mode::Run,
            debug_wait: false,
            secret_keys: Vec::new(),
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
        }
    }

    #[test]
    fn clashes_busy_ports_blank_required_and_missing_programs() {
        let mut b = app("b", 3000, &["definitely-not-a-program-xyz"]);
        b.blank_required = vec!["API_KEY".into()];
        let p = plan(vec![app("a", 3000, &["sh", "-c", "true"]), b]);
        let busy = |port: u16| port != 3000;
        let f = check(&p, &busy);
        let texts: Vec<&str> = f.iter().map(|x| x.text.as_str()).collect();
        assert!(
            texts.iter().any(|t| t.contains("used by more than one")),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("already in use")),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("required value(s) blank")),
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
}
