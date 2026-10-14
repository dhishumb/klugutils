//! The UI's picture of a run, built from [`RunEvent`]s.

use std::{collections::VecDeque, time::Instant};

use crate::{
    model::{AppKind, AppRole, EnvName, Mode},
    tui::event::LogLine,
};

use super::{AppSummary, RunEvent, Stream};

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
}

#[derive(Clone, Debug)]
pub struct RunState {
    pub project_slug: String,
    pub env: EnvName,
    pub mode: Mode,
    pub phase: Phase,
    pub apps: Vec<AppRun>,
    pub started: Instant,
    pub log_cap: usize,
    pub launch_json: Option<std::path::PathBuf>,
    pub last_reason: Option<String>,
    /// A failed run whose teardown has completed.
    pub stopped_after_failure: bool,
}

impl RunState {
    pub fn new(project_slug: String, env: EnvName, mode: Mode, log_cap: usize) -> Self {
        Self {
            project_slug,
            env,
            mode,
            phase: Phase::Starting,
            apps: Vec::new(),
            started: Instant::now(),
            log_cap: log_cap.max(10),
            launch_json: None,
            last_reason: None,
            stopped_after_failure: false,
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
                    })
                    .collect();
            }
            RunEvent::EnvWritten { app_id, backed_up } => {
                let t = if *backed_up {
                    ".env written (original backed up)"
                } else {
                    ".env written"
                };
                self.push_log(app_id, tracing::Level::INFO, t.into());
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
