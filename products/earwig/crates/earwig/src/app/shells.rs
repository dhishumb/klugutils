//! The side panel's "HTTPS proxy for my shells": the one toggle for the
//! shared proxy. It runs the proxy in this process (as a session tab),
//! shows one that runs elsewhere (`earwig proxy on`, another window) and
//! turns that off too, remembers whether it should be on, and installs or
//! removes the shell integration. See `earwig_core::proxy::{shared, rc}`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use earwig_core::proxy::ProxyOptions;
use earwig_core::proxy::rc::{self, RcChange, RcEnv};
use earwig_core::proxy::shared::{self, SharedProxyStatus, StopOutcome, shared_status, state_dir};
use earwig_core::proxy::shell::Shell;
use earwig_core::{Error, Session, SharedProxyOptions};
use earwig_ui::{
    SessionView, ShellIntegration, ShellProxyAction, ShellProxyPanel, ShellProxyState, Tone,
    shell_proxy_panel, shell_proxy_status,
};
use egui::Ui;

/// How often the state file and rc files are checked (another process
/// can start or stop the proxy at any time).
const CHECK_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct ShellProxy {
    /// Where the state file lives.
    pub(crate) state_dir: PathBuf,
    /// How to run the proxy (CA directory, ...).
    pub(crate) proxy: ProxyOptions,
    /// `$SHELL`.
    pub(crate) login_shell: Option<String>,
    /// How the rc block names earwig.
    pub(crate) earwig: String,
    /// Where rc files are (`None`: no `$HOME`, nothing can be installed).
    rc_env: Option<RcEnv>,
    /// Session id of the shared proxy this window runs.
    ours: Option<String>,
    /// The user wants it on (remembered in window.json; started again at
    /// the next launch).
    pub(crate) want_on: bool,
    state: ShellProxyState,
    integration: ShellIntegration,
    checked: Option<Instant>,
    error: Option<String>,
    message: Option<String>,
    copied: Option<Instant>,
}

impl ShellProxy {
    /// For the real window: earwig's state directory and CA, `$SHELL`,
    /// `$HOME` and `$ZDOTDIR`.
    pub(crate) fn new() -> ShellProxy {
        ShellProxy::with(
            state_dir(),
            ProxyOptions::default(),
            std::env::var("SHELL").ok().filter(|s| !s.is_empty()),
            crate::earwig_command(),
            RcEnv::from_env(),
        )
    }

    pub(crate) fn with(
        state_dir: PathBuf,
        proxy: ProxyOptions,
        login_shell: Option<String>,
        earwig: String,
        rc_env: Option<RcEnv>,
    ) -> ShellProxy {
        let mut s = ShellProxy {
            state_dir,
            proxy,
            login_shell,
            earwig,
            rc_env,
            ours: None,
            want_on: false,
            state: ShellProxyState::Off { note: None },
            integration: ShellIntegration::default(),
            checked: None,
            error: None,
            message: None,
            copied: None,
        };
        s.refresh_integration();
        s
    }

    pub(crate) fn state(&self) -> &ShellProxyState {
        &self.state
    }

    pub(crate) fn integration(&self) -> &ShellIntegration {
        &self.integration
    }

    /// The shell the panel is about: the login shell when earwig supports
    /// it, else zsh.
    fn shell(&self) -> Shell {
        self.login_shell
            .as_deref()
            .and_then(Shell::parse)
            .unwrap_or(Shell::Zsh)
    }

    /// `path` with the home directory as `~`.
    fn tilde(&self, path: &Path) -> String {
        if let Some(env) = &self.rc_env
            && let Ok(rest) = path.strip_prefix(&env.home)
        {
            return format!("~/{}", rest.display());
        }
        path.display().to_string()
    }

    /// The shells Install sets up: the defaults (zsh, bash when
    /// ~/.bashrc exists) plus the login shell.
    fn install_shells(&self, env: &RcEnv) -> Vec<Shell> {
        let mut v = env.default_shells();
        if !v.contains(&self.shell()) {
            v.push(self.shell());
        }
        v
    }

    fn refresh_integration(&mut self) {
        let Some(env) = self.rc_env.clone() else {
            self.integration = ShellIntegration {
                problem: Some("$HOME is not set: earwig cannot find your shell's rc file.".into()),
                ..Default::default()
            };
            return;
        };
        let mut installed_in = Vec::new();
        let mut problem = None;
        for sh in [Shell::Zsh, Shell::Bash] {
            let path = env.rc_path(sh);
            let st = rc::rc_status(sh, &path, &self.earwig, &self.state_dir);
            if st.installed {
                installed_in.push(self.tilde(&path));
            }
            if let Some(e) = st.error
                && sh == self.shell()
            {
                problem = Some(format!("{}: {e}", self.tilde(&path)));
            }
        }
        self.integration = ShellIntegration {
            installed_in,
            install_to: self.tilde(&env.rc_path(self.shell())),
            problem,
        };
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

    /// Re-read the state (ours first, else the state file) and the rc
    /// files.
    pub(crate) fn refresh(&mut self, sessions: &[SessionView]) {
        let full = self.checked.is_none_or(|t| t.elapsed() >= CHECK_EVERY);
        if full {
            self.checked = Some(Instant::now());
            self.refresh_integration();
        }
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
        if !full && !matches!(self.state, ShellProxyState::Running { .. }) {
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

    fn force_refresh(&mut self, sessions: &[SessionView]) {
        self.checked = None;
        self.refresh(sessions);
    }

    /// Start the proxy here (and show its tab).
    pub(crate) fn start(&mut self, sessions: &mut Vec<SessionView>, active: &mut usize) {
        self.error = None;
        self.want_on = true;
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
            // Another process runs it: on already, shown as elsewhere.
            Err(Error::SharedProxyRunning(_)) => {}
            Err(e) => {
                self.want_on = false;
                self.error = Some(format!("Could not start: {e}"));
            }
        }
        self.force_refresh(sessions);
    }

    /// At launch: on again when it was on last time (and nobody else runs
    /// it).
    pub(crate) fn restore(&mut self, sessions: &mut Vec<SessionView>, active: &mut usize) {
        if !self.want_on {
            return;
        }
        if shared::is_running(&self.state_dir) {
            self.force_refresh(sessions);
            return;
        }
        let keep = *active;
        self.start(sessions, active);
        // Restored quietly: the tab is there, not brought to the front.
        if sessions.len() > 1 {
            *active = keep;
        }
    }

    /// Stop our proxy (its tab stays, ended). Shells let go at their next
    /// prompt: the state file is gone when this returns. Used when
    /// quitting, which keeps `want_on`.
    pub(crate) fn stop(&mut self, sessions: &[SessionView]) {
        if let Some(i) = self.our_index(sessions) {
            sessions[i].session().stop();
        }
        self.ours = None;
        self.force_refresh(sessions);
    }

    /// The user turned it off: ours, or another process's (asked by a
    /// stop request, which every earwig shared proxy honours).
    pub(crate) fn turn_off(&mut self, sessions: &[SessionView]) {
        self.error = None;
        self.want_on = false;
        if self.our_running(sessions).is_some() {
            self.stop(sessions);
            return;
        }
        match shared::stop(&self.state_dir, Duration::from_millis(1500)) {
            Ok(StopOutcome::Requested(s)) => {
                self.error = Some(format!(
                    "Asked pid {} ({}) to stop; it has not yet.",
                    s.pid,
                    if s.owner.is_empty() {
                        "unknown"
                    } else {
                        &s.owner
                    }
                ));
            }
            Ok(_) => {}
            Err(e) => self.error = Some(format!("Could not ask it to stop: {e}")),
        }
        self.force_refresh(sessions);
    }

    fn install(&mut self) {
        self.error = None;
        self.message = None;
        let Some(env) = self.rc_env.clone() else {
            return;
        };
        let mut changed = Vec::new();
        for sh in self.install_shells(&env) {
            let path = env.rc_path(sh);
            match rc::install(sh, &path, &self.earwig, &self.state_dir) {
                Ok(r) => {
                    if matches!(r.change, RcChange::Added | RcChange::Updated) {
                        changed.push(self.tilde(&r.target));
                    }
                }
                Err(e) => {
                    self.error = Some(format!("Could not change {}: {e}", self.tilde(&path)));
                    break;
                }
            }
        }
        if !changed.is_empty() {
            self.message = Some(format!(
                "Added the earwig block to {}. New terminals follow the toggle; in one already \
                 open, run `exec {}`.",
                changed.join(" and "),
                self.shell().name()
            ));
        }
        self.checked = None;
        self.refresh_integration();
    }

    fn remove(&mut self) {
        self.error = None;
        self.message = None;
        let Some(env) = self.rc_env.clone() else {
            return;
        };
        let mut removed = Vec::new();
        for sh in [Shell::Zsh, Shell::Bash] {
            let path = env.rc_path(sh);
            match rc::remove(sh, &path, &self.state_dir) {
                Ok(r) if r.change == RcChange::Removed => removed.push(self.tilde(&r.target)),
                Ok(_) => {}
                Err(e) => {
                    self.error = Some(format!("Could not change {}: {e}", self.tilde(&path)));
                }
            }
        }
        if !removed.is_empty() {
            self.message = Some(format!(
                "Removed the earwig block from {}; nothing else changed. New terminals no \
                 longer follow the toggle.",
                removed.join(" and ")
            ));
        }
        self.refresh_integration();
    }

    /// Keep the state current; call every frame, shown or folded.
    pub(crate) fn tick(&mut self, sessions: &[SessionView], ctx: &egui::Context) {
        // Our tab closed (its session dropped and stopped) or ended, e.g.
        // turned off by `earwig proxy off`: the user's choice is off.
        if self.ours.is_some() && self.our_running(sessions).is_none() {
            self.ours = None;
            self.checked = None;
            self.want_on = false;
        }
        self.refresh(sessions);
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

    /// One coloured line for the folded section: running, elsewhere, not
    /// set up, or the last failure.
    pub(crate) fn status(&self) -> Option<(Tone, String)> {
        if let Some(e) = &self.error {
            return Some((Tone::Bad, e.clone()));
        }
        let st = shell_proxy_status(&self.state);
        if st.is_some() && !self.integration.installed() {
            return Some((
                Tone::Warn,
                "on \u{B7} no shell is set up to follow it".into(),
            ));
        }
        st
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        sessions: &mut Vec<SessionView>,
        active: &mut usize,
    ) {
        let shell = self.login_shell.as_deref().and_then(Shell::parse);
        let for_shell = self.shell();
        let line = format!(
            "{} --default-on)\"",
            earwig_core::proxy::shell::setup_line(for_shell, &self.earwig).trim_end_matches(")\"")
        );
        let login = self.login_shell.as_deref().map(|s| {
            Path::new(s)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| s.to_string())
        });
        let rc_file = self
            .rc_env
            .as_ref()
            .map(|e| self.tilde(&e.rc_path(for_shell)))
            .unwrap_or_else(|| for_shell.rc_file().to_string());
        let panel = ShellProxyPanel {
            state: &self.state,
            integration: &self.integration,
            message: self.message.as_deref(),
            setup_line: &line,
            rc_file: &rc_file,
            login_shell: login.as_deref(),
            shell_supported: shell.is_some(),
            error: self.error.as_deref(),
            copied: self.copied.is_some(),
            // Open when the window has room for it and the list.
            setup_open: ui.ctx().content_rect().height() >= 900.0,
        };
        let action = shell_proxy_panel(ui, &panel);
        match action {
            Some(ShellProxyAction::Start) => self.start(sessions, active),
            Some(ShellProxyAction::Stop) => self.turn_off(sessions),
            Some(ShellProxyAction::Show) => {
                if let Some(i) = self.our_index(sessions) {
                    *active = i;
                }
            }
            Some(ShellProxyAction::CopySetup) => {
                ui.ctx().copy_text(line.clone());
                self.copied = Some(Instant::now());
            }
            Some(ShellProxyAction::InstallShell) => self.install(),
            Some(ShellProxyAction::RemoveShell) => self.remove(),
            _ => {}
        }
    }
}
