//! The UI's picture of a run, built from [`RunEvent`]s.

use std::{collections::VecDeque, time::Instant};

use crate::{
    model::{AppKind, AppRole, DebugKind, EnvName, Mode},
    tui::event::LogLine,
};

use super::{AppSummary, RunEvent, Stream};

/// The line a `debug_ready` makes, on the dashboard and in the text
/// output: `debugger listening on 127.0.0.1:5678 (debugpy)`, or for
/// lldb `debugger can attach to pid 4242 (lldb)`.
pub fn debug_line(adapter: DebugKind, port: Option<u16>, pid: u32) -> String {
    match port {
        Some(p) => format!("debugger listening on 127.0.0.1:{p} ({adapter})"),
        None => format!("debugger can attach to pid {pid} ({adapter})"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppStatus {
    Pending,
    Building,
    Starting,
    Ready,
    Done,
    Exited(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Ready,
    Failed(Vec<String>),
    Stopping,
    Stopped,
}

#[derive(Clone, Debug)]
pub struct AppRun {
    pub app_id: String,
    pub kind: AppKind,
    pub role: AppRole,
    pub port: Option<u16>,
    pub debug_port: Option<u16>,
    pub argv: Vec<String>,
    pub pid: Option<u32>,
    pub status: AppStatus,
    pub logs: VecDeque<LogLine>,
    pub ready_at: Option<Instant>,
    /// The debug adapter attached to it in this run (debug mode only).
    pub adapter: Option<DebugKind>,
    /// The last [`TAIL_LINES`] lines the app itself printed (stdout and
    /// stderr, as written; none of issei's own lines): what a failed
    /// start shows under issei's reason. Raw: [`mask_secrets`] before
    /// showing.
    pub tail: VecDeque<String>,
    /// Where its debugger can be attached from, once it listens: the
    /// project root and the folder it runs in (`debug_ready`).
    pub debug_at: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

impl AppRun {
    /// What an editor attaches to, once its debugger listens.
    pub fn attach_target(&self) -> Option<crate::debug::attach::Target> {
        let (_, cwd) = self.debug_at.as_ref()?;
        Some(crate::debug::attach::Target {
            app_id: self.app_id.clone(),
            adapter: self.adapter?,
            port: if self.adapter == Some(DebugKind::Lldb) {
                None
            } else {
                self.debug_port
            },
            pid: self.pid.unwrap_or(0),
            cwd: cwd.clone(),
        })
    }
}

/// How many of an app's own last output lines a failure shows (the TUI
/// under the reason, the `fail` event's `tail`).
pub const TAIL_LINES: usize = 20;

/// `line` with every one of `secrets` (an app's secret values) replaced
/// by the mask. Values shorter than [`MASK_MIN`] are left: masking a
/// two-letter value would garble the very output being shown.
pub fn mask_secrets(line: &str, secrets: &[String]) -> String {
    let mut out = line.to_string();
    // The longest first: a value inside another is not left half shown.
    let mut by_len: Vec<&String> = secrets.iter().collect();
    by_len.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in &by_len {
        if s.chars().count() >= MASK_MIN && out.contains(s.as_str()) {
            out = out.replace(s.as_str(), crate::db::browse::MASK);
        }
    }
    mask_cut_secret(out, &by_len)
}

/// A line cut at [`super::child::LINE_CAP`] may end inside a secret:
/// the start of it, just before the marker, is masked too.
fn mask_cut_secret(line: String, secrets: &[&String]) -> String {
    use super::child::TRUNCATED;
    let Some(at) = line.rfind(TRUNCATED) else {
        return line;
    };
    let (text, marker) = line.split_at(at);
    if !marker.ends_with(" more bytes]") {
        return line;
    }
    let longest = secrets
        .iter()
        .filter(|s| s.chars().count() >= MASK_MIN)
        .filter_map(|s| {
            s.char_indices()
                .map(|(i, _)| i)
                .skip(1)
                .filter(|&i| text.ends_with(&s[..i]))
                .max()
        })
        .max();
    match longest {
        Some(n) => format!(
            "{}{}{marker}",
            &text[..text.len() - n],
            crate::db::browse::MASK
        ),
        None => line,
    }
}

/// The shortest secret value [`mask_secrets`] hides.
pub const MASK_MIN: usize = 4;

/// The failure of `app` as shown: `(reason, tail)` with the tail's
/// secrets masked, or `None` when it did not fail. `secrets`: the app's
/// secret values ([`crate::launch::AppLaunch::secret_values`]).
pub fn failure(app: &AppRun, secrets: &[String]) -> Option<(String, Vec<String>)> {
    let AppStatus::Failed(reason) = &app.status else {
        return None;
    };
    Some((
        reason.clone(),
        app.tail.iter().map(|l| mask_secrets(l, secrets)).collect(),
    ))
}

#[derive(Clone, Debug)]
pub struct RunState {
    pub project_slug: String,
    pub env: EnvName,
    /// The env as shown: `env`, or the store environment(s) of a
    /// project that takes its env from the store
    /// (`LaunchPlan::env_label`).
    pub env_label: String,
    pub mode: Mode,
    pub phase: Phase,
    pub apps: Vec<AppRun>,
    pub started: Instant,
    pub log_cap: usize,
    pub launch_json: Option<std::path::PathBuf>,
    pub last_reason: Option<String>,
    /// A failed run whose teardown has completed.
    pub stopped_after_failure: bool,
    /// The project roots the editor was opened on for this debug run
    /// (*open editor on debug*: once per project).
    pub editor_opened: Vec<std::path::PathBuf>,
}

impl RunState {
    pub fn new(project_slug: String, env: EnvName, mode: Mode, log_cap: usize) -> Self {
        Self {
            project_slug,
            env_label: env.to_string(),
            env,
            mode,
            phase: Phase::Starting,
            apps: Vec::new(),
            started: Instant::now(),
            log_cap: log_cap.max(1),
            launch_json: None,
            last_reason: None,
            stopped_after_failure: false,
            editor_opened: Vec::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.phase, Phase::Stopped) && !self.stopped_after_failure
    }

    pub fn app_mut(&mut self, id: &str) -> Option<&mut AppRun> {
        self.apps.iter_mut().find(|a| a.app_id == id)
    }

    fn push_log(&mut self, id: &str, level: tracing::Level, text: String) {
        let cap = self.log_cap;
        if let Some(a) = self.app_mut(id) {
            a.logs.push_back(LogLine::new(level, id, text));
            while a.logs.len() > cap {
                a.logs.pop_front();
            }
        }
    }

    pub fn apply(&mut self, ev: &RunEvent) {
        match ev {
            RunEvent::Planned { apps } => {
                self.apps = apps
                    .iter()
                    .map(|s: &AppSummary| AppRun {
                        app_id: s.app_id.clone(),
                        kind: s.kind,
                        role: s.role,
                        port: s.port,
                        debug_port: s.debug_port,
                        argv: s.argv.clone(),
                        pid: None,
                        status: AppStatus::Pending,
                        logs: VecDeque::new(),
                        ready_at: None,
                        adapter: s.adapter,
                        tail: VecDeque::new(),
                        debug_at: None,
                    })
                    .collect();
            }
            RunEvent::EnvWritten {
                app_id,
                backed_up,
                policy,
                kept,
                restored_run,
            } => {
                let mut t = String::from(".env written");
                if *backed_up {
                    t.push_str(" (original backed up)");
                }
                if let Some(run) = restored_run {
                    t.push_str(&format!(", the backup run {run} left was put back first"));
                }
                if *policy != crate::model::EnvPolicy::Replace {
                    t.push_str(&format!(", {policy}: {kept} of its keys kept"));
                }
                self.push_log(app_id, tracing::Level::INFO, t);
            }
            RunEvent::PreStarted { app_id } => {
                if let Some(a) = self.app_mut(app_id) {
                    a.status = AppStatus::Building;
                }
            }
            RunEvent::PreDone { app_id, ok } => {
                let text = if *ok {
                    "pre-step ok"
                } else {
                    "pre-step failed"
                };
                self.push_log(app_id, tracing::Level::INFO, text.into());
            }
            RunEvent::Spawned { app_id, pid } => {
                if let Some(a) = self.app_mut(app_id) {
                    a.pid = Some(*pid);
                    a.status = AppStatus::Starting;
                }
            }
            RunEvent::Output {
                app_id,
                stream,
                line,
            } => {
                let level = match stream {
                    Stream::Stdout => tracing::Level::INFO,
                    Stream::Stderr => tracing::Level::WARN,
                };
                if let Some(a) = self.app_mut(app_id) {
                    a.tail.push_back(line.clone());
                    while a.tail.len() > TAIL_LINES {
                        a.tail.pop_front();
                    }
                }
                self.push_log(app_id, level, line.clone());
            }
            RunEvent::Ready { app_id } => {
                if let Some(a) = self.app_mut(app_id) {
                    a.status = AppStatus::Ready;
                    a.ready_at = Some(Instant::now());
                }
            }
            RunEvent::Done { app_id } => {
                if let Some(a) = self.app_mut(app_id) {
                    a.status = AppStatus::Done;
                }
            }
            RunEvent::Exited {
                app_id,
                code,
                signal,
            } => {
                let text = match (code, signal) {
                    (Some(0), _) => "exited 0".to_string(),
                    (Some(c), _) => format!("exited {c}"),
                    (None, Some(s)) => format!("killed by signal {s}"),
                    _ => "exited".into(),
                };
                if let Some(a) = self.app_mut(app_id) {
                    match (&a.status, code) {
                        (AppStatus::Failed(_), _) => {}
                        (_, Some(0)) if a.role == AppRole::Task => a.status = AppStatus::Done,
                        _ => a.status = AppStatus::Exited(text.clone()),
                    }
                }
                self.push_log(app_id, tracing::Level::INFO, text);
            }
            RunEvent::Failed { app_id, reason } => {
                if app_id.is_empty() {
                    self.last_reason = Some(reason.clone());
                } else {
                    if let Some(a) = self.app_mut(app_id) {
                        a.status = AppStatus::Failed(reason.clone());
                    }
                    self.push_log(app_id, tracing::Level::ERROR, reason.clone());
                }
            }
            RunEvent::DebugReady {
                app_id,
                adapter,
                port,
                pid,
                root,
                cwd,
                native,
                ..
            } => {
                let mut said = debug_line(*adapter, *port, *pid);
                // 7.4.0: the Python pid lldb attaches to.
                if let Some(n) = native {
                    match n.python_pid {
                        Some(p) => said.push_str(&format!(", rust: python pid {p}")),
                        None => said.push_str(", rust: python pid not found"),
                    }
                }
                self.push_log(app_id, tracing::Level::INFO, said);
                let mut line = None;
                if let Some(a) = self.app_mut(app_id) {
                    a.debug_at = Some((root.clone(), cwd.clone()));
                    if a.pid.is_none() && *pid > 0 {
                        a.pid = Some(*pid);
                    }
                    line = a
                        .attach_target()
                        .and_then(|t| crate::debug::attach::one_line(&t));
                }
                // For an editor you attach from: the configuration to
                // paste (`C` copies every ready app's).
                if let Some(l) = line {
                    self.push_log(
                        app_id,
                        tracing::Level::INFO,
                        format!("attach config (VS Code launch.json, C copies it): {l}"),
                    );
                }
            }
            RunEvent::DebugFailed {
                app_id,
                adapter,
                reason,
                ..
            } => {
                self.push_log(
                    app_id,
                    tracing::Level::ERROR,
                    format!("debugger ({adapter}) not listening: {reason}"),
                );
            }
            RunEvent::AllReady => self.phase = Phase::Ready,
            RunEvent::LaunchJsonWritten(p) => self.launch_json = Some(p.clone()),
            RunEvent::Teardown { reason, culprits } => {
                self.last_reason = Some(reason.clone());
                self.phase = if culprits.is_empty() {
                    Phase::Stopping
                } else {
                    Phase::Failed(culprits.clone())
                };
            }
            RunEvent::Stopped { .. } => {
                if !matches!(self.phase, Phase::Failed(_)) {
                    self.phase = Phase::Stopped;
                } else {
                    // Keep the failure visible; mark it finished.
                    let Phase::Failed(c) = &self.phase else {
                        unreachable!()
                    };
                    let c = c.clone();
                    self.phase = Phase::Failed(c);
                    self.last_reason = Some(format!(
                        "{} — everything stopped, .env files restored",
                        self.last_reason.clone().unwrap_or_default()
                    ));
                    self.stopped_after_failure = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::AppSummary;

    fn state() -> RunState {
        let mut s = RunState::new("p".into(), EnvName::Local, Mode::Run, 3);
        s.apply(&RunEvent::Planned {
            apps: vec![
                AppSummary {
                    app_id: "svc".into(),
                    kind: AppKind::Node,
                    role: AppRole::Service,
                    port: Some(3000),
                    debug_port: None,
                    argv: vec!["x".into()],
                    venv: None,
                    mode: Mode::Run,
                    adapter: None,
                },
                AppSummary {
                    app_id: "job".into(),
                    kind: AppKind::Python,
                    role: AppRole::Task,
                    port: None,
                    debug_port: None,
                    argv: vec!["y".into()],
                    venv: None,
                    mode: Mode::Run,
                    adapter: None,
                },
            ],
        });
        s
    }

    #[test]
    fn transitions_and_log_cap() {
        let mut s = state();
        assert_eq!(s.apps.len(), 2);
        assert!(s.is_active());
        s.apply(&RunEvent::Spawned {
            app_id: "svc".into(),
            pid: 7,
        });
        assert_eq!(s.apps[0].status, AppStatus::Starting);
        assert_eq!(s.apps[0].pid, Some(7));
        for i in 0..5 {
            s.apply(&RunEvent::Output {
                app_id: "svc".into(),
                stream: Stream::Stdout,
                line: format!("l{i}"),
            });
        }
        assert_eq!(s.apps[0].logs.len(), 3, "ring capped");
        assert_eq!(s.apps[0].logs.back().unwrap().text, "l4");
        s.apply(&RunEvent::Ready {
            app_id: "svc".into(),
        });
        assert_eq!(s.apps[0].status, AppStatus::Ready);
        s.apply(&RunEvent::Exited {
            app_id: "job".into(),
            code: Some(0),
            signal: None,
        });
        assert_eq!(s.apps[1].status, AppStatus::Done);
        s.apply(&RunEvent::AllReady);
        assert_eq!(s.phase, Phase::Ready);
        s.apply(&RunEvent::Teardown {
            reason: "stopped".into(),
            culprits: vec![],
        });
        assert_eq!(s.phase, Phase::Stopping);
        s.apply(&RunEvent::Exited {
            app_id: "svc".into(),
            code: None,
            signal: Some(15),
        });
        assert!(matches!(s.apps[0].status, AppStatus::Exited(ref t) if t.contains("signal 15")));
        s.apply(&RunEvent::Stopped {
            restored: 1,
            errors: vec![],
        });
        assert_eq!(s.phase, Phase::Stopped);
        assert!(!s.is_active());
    }

    #[test]
    fn a_failure_keeps_the_app_s_last_lines_with_its_secrets_masked() {
        let mut s = state();
        for i in 0..(TAIL_LINES + 5) {
            s.apply(&RunEvent::Output {
                app_id: "job".into(),
                stream: Stream::Stderr,
                line: format!("line {i} token=s3cret-value-long and s3cret"),
            });
        }
        assert!(failure(&s.apps[1], &[]).is_none(), "not failed yet");
        s.apply(&RunEvent::Failed {
            app_id: "job".into(),
            reason: "exited with code 1".into(),
        });
        let secrets = vec![
            "s3cret".to_string(),
            "s3cret-value-long".to_string(),
            "ab".into(),
        ];
        let (reason, tail) = failure(&s.apps[1], &secrets).unwrap();
        assert_eq!(reason, "exited with code 1");
        assert_eq!(tail.len(), TAIL_LINES, "the last lines only");
        assert_eq!(tail[0], "line 5 token=******** and ********");
        assert!(tail.iter().all(|l| !l.contains("s3cret")));
        // Too short to mask: left as printed.
        assert_eq!(mask_secrets("ab cd", &secrets), "ab cd");
    }

    #[test]
    fn a_secret_cut_by_the_line_cap_is_masked_up_to_the_marker() {
        use crate::launch::child::truncated;
        let secrets = vec!["hunter22-long".to_string()];
        // The cut fell after "hunter": its start is masked too.
        let line = format!("pw=hunter{}", truncated(40));
        assert_eq!(
            mask_secrets(&line, &secrets),
            format!("pw=********{}", truncated(40))
        );
        // A whole one before the cut is masked as ever.
        let line = format!("pw=hunter22-long x{}", truncated(3));
        assert_eq!(
            mask_secrets(&line, &secrets),
            format!("pw=******** x{}", truncated(3))
        );
        // Not cut: an ending like a secret's start is the app's text.
        assert_eq!(mask_secrets("pw=hunter", &secrets), "pw=hunter");
    }

    #[test]
    fn failure_keeps_the_culprit_visible() {
        let mut s = state();
        s.apply(&RunEvent::Failed {
            app_id: "job".into(),
            reason: "exited with code 2".into(),
        });
        s.apply(&RunEvent::Exited {
            app_id: "job".into(),
            code: Some(2),
            signal: None,
        });
        assert!(
            matches!(s.apps[1].status, AppStatus::Failed(_)),
            "Failed is not overwritten by Exited"
        );
        s.apply(&RunEvent::Teardown {
            reason: "task failed".into(),
            culprits: vec!["job".into()],
        });
        assert_eq!(s.phase, Phase::Failed(vec!["job".into()]));
        s.apply(&RunEvent::Stopped {
            restored: 0,
            errors: vec![],
        });
        assert!(matches!(s.phase, Phase::Failed(_)));
        assert!(!s.is_active());
        assert!(s.last_reason.as_deref().unwrap().contains("restored"));
    }
}
