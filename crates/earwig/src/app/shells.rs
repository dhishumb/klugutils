//! The side panel's "HTTPS proxy for my shells": starts and stops the
//! shared proxy in this process (as a session tab) and shows whether one
//! runs elsewhere. See `earwig_core::proxy::shared`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use earwig_core::proxy::ProxyOptions;
use earwig_core::proxy::shared::{SharedProxyStatus, shared_status, state_dir};
use earwig_core::proxy::shell::{Shell, setup_line};
use earwig_core::{Error, Session, SharedProxyOptions};
use earwig_ui::{
    SessionView, ShellProxyAction, ShellProxyPanel, ShellProxyState, Tone, shell_proxy_panel,
    shell_proxy_status,
};
use egui::Ui;

/// How often the state file is checked (it may belong to another
/// process, which can start or stop at any time).
const CHECK_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct ShellProxy {
    /// Where the state file lives.
    pub(crate) state_dir: PathBuf,
    /// How to run the proxy (CA directory, ...).
    pub(crate) proxy: ProxyOptions,
    /// `$SHELL`.
    pub(crate) login_shell: Option<String>,
    /// How the setup line names earwig.
    pub(crate) earwig: String,
    /// Session id of the shared proxy this window runs.
    ours: Option<String>,
    state: ShellProxyState,
    checked: Option<Instant>,
    error: Option<String>,
    copied: Option<Instant>,
}

impl ShellProxy {
    /// For the real window: earwig's state directory and CA, `$SHELL`.
    pub(crate) fn new() -> ShellProxy {
        ShellProxy::with(
            state_dir(),
            ProxyOptions::default(),
            std::env::var("SHELL").ok().filter(|s| !s.is_empty()),
            crate::earwig_command(),
        )
    }

    pub(crate) fn with(
        state_dir: PathBuf,
        proxy: ProxyOptions,
        login_shell: Option<String>,
        earwig: String,
    ) -> ShellProxy {
        ShellProxy {
            state_dir,
            proxy,
            login_shell,
            earwig,
            ours: None,
            state: ShellProxyState::Off { note: None },
            checked: None,
            error: None,
            copied: None,
        }
    }

    pub(crate) fn state(&self) -> &ShellProxyState {
        &self.state
    }

    fn our_index(&self, sessions: &[SessionView]) -> Option<usize> {
        let id = self.ours.as_deref()?;
        sessions.iter().position(|s| s.session().id() == id)
    }

    /// Our proxy session, while it runs.
    fn our_running(&self, sessions: &[SessionView]) -> Option<usize> {
        self.our_index(sessions)
            .filter(|&i| sessions[i].session().is_running())
    }

    /// Re-read the state (ours first, else the state file).
    pub(crate) fn refresh(&mut self, sessions: &[SessionView]) {
        self.checked = Some(Instant::now());
        if let Some(i) = self.our_running(sessions) {
            let s = sessions[i].session();
            let st = s.proxy_status().unwrap_or_default();
            self.state = ShellProxyState::Running {
                address: s
                    .proxy_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "?".into()),
                connections: st.connections,
                decrypted: st.decrypted,
            };
            return;
        }
        self.state = match shared_status(&self.state_dir) {
            SharedProxyStatus::Running(s) => ShellProxyState::Elsewhere {
                address: s.address.to_string(),
                pid: s.pid,
                owner: s.owner,
            },
            SharedProxyStatus::Stale { state, .. } => ShellProxyState::Off {
                note: Some(format!(
                    "Ignored a stale state file left by pid {} (it is gone); starting replaces it.",
                    state.pid
                )),
            },
            SharedProxyStatus::Invalid { reason } => ShellProxyState::Off {
                note: Some(format!(
                    "Ignored a state file that is not valid ({reason})."
                )),
            },
            _ => ShellProxyState::Off { note: None },
        };
    }

    fn start(&mut self, sessions: &mut Vec<SessionView>, active: &mut usize) {
        self.error = None;
        let opts = SharedProxyOptions {
            proxy: self.proxy.clone(),
            state_dir: Some(self.state_dir.clone()),
            owner: "earwig window".into(),
            ..Default::default()
        };
        match Session::shared_proxy(opts) {
            Ok(s) => {
                self.ours = Some(s.id().to_string());
                sessions.push(SessionView::new(s));
                *active = sessions.len() - 1;
            }
            Err(Error::SharedProxyRunning(_)) => {
                self.error = Some("Another process started the shared proxy first.".into());
            }
            Err(e) => self.error = Some(format!("Could not start: {e}")),
        }
        self.refresh(sessions);
    }

    /// Stop our proxy (its tab stays, ended). Shells let go at their next
    /// prompt: the state file is gone when this returns.
    pub(crate) fn stop(&mut self, sessions: &[SessionView]) {
        if let Some(i) = self.our_index(sessions) {
            sessions[i].session().stop();
        }
        self.ours = None;
        self.refresh(sessions);
    }

    /// Keep the state current; call every frame, shown or folded.
    pub(crate) fn tick(&mut self, sessions: &[SessionView], ctx: &egui::Context) {
        // Our tab closed (its session dropped and stopped) or ended.
        if self.ours.is_some() && self.our_running(sessions).is_none() {
            self.ours = None;
            self.checked = None;
        }
        if self.checked.is_none_or(|t| t.elapsed() >= CHECK_EVERY)
            || matches!(self.state, ShellProxyState::Running { .. })
        {
            self.refresh(sessions);
        }
        if self
            .copied
            .is_some_and(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.copied = None;
        }
        // Another process may start or stop the shared proxy any time.
        ctx.request_repaint_after(if self.copied.is_some() {
            Duration::from_millis(500)
        } else {
            CHECK_EVERY
        });
    }

    /// One coloured line for the folded section: running, elsewhere, or
    /// the last start failure.
    pub(crate) fn status(&self) -> Option<(Tone, String)> {
        match &self.error {
            Some(e) => Some((Tone::Bad, e.clone())),
            None => shell_proxy_status(&self.state),
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        sessions: &mut Vec<SessionView>,
        active: &mut usize,
    ) {
        let shell = self.login_shell.as_deref().and_then(Shell::parse);
        let for_shell = shell.unwrap_or(Shell::Zsh);
        let line = setup_line(for_shell, &self.earwig);
        let login = self.login_shell.as_deref().map(|s| {
            std::path::Path::new(s)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| s.to_string())
        });
        let panel = ShellProxyPanel {
            state: &self.state,
            setup_line: &line,
            rc_file: for_shell.rc_file(),
            login_shell: login.as_deref(),
            shell_supported: shell.is_some(),
            error: self.error.as_deref(),
            copied: self.copied.is_some(),
            // Open when the window has room for it and the list.
            setup_open: ui.ctx().content_rect().height() >= 760.0,
        };
        let action = shell_proxy_panel(ui, &panel);
        match action {
            Some(ShellProxyAction::Start) => self.start(sessions, active),
            Some(ShellProxyAction::Stop) => self.stop(sessions),
            Some(ShellProxyAction::Show) => {
                if let Some(i) = self.our_index(sessions) {
                    *active = i;
                }
            }
            Some(ShellProxyAction::CopySetup) => {
                ui.ctx().copy_text(line.clone());
                self.copied = Some(Instant::now());
            }
            _ => {}
        }
    }
}
