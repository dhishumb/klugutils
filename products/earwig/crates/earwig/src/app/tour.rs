//! The window's app with its inputs supplied by the caller instead of
//! detected: a fixed listener list, given capabilities and sessions. The
//! screenshot tour (`tests/ui_tour.rs`) drives the real shell through this;
//! nothing here starts a thread or touches a process.

use std::path::PathBuf;

use earwig_core::Capabilities;
use earwig_core::proxy::ProxyOptions;
use earwig_core::proxy::rc::RcEnv;
use earwig_ui::{ListenerPicker, SessionView, ShellProxyState};

use super::EarwigApp;
use super::shells::ShellProxy;

/// The real [`EarwigApp`], built from given parts.
pub struct Shell(EarwigApp);

impl Shell {
    pub fn new(
        picker: ListenerPicker,
        caps: Capabilities,
        sessions: Vec<SessionView>,
        active: usize,
    ) -> Self {
        // A state directory and a home that do not exist (nothing runs,
        // nothing is read from the real ones), zsh as the login shell.
        let shells = ShellProxy::with(
            std::env::temp_dir().join(format!("earwig-tour-{}-no-state", std::process::id())),
            ProxyOptions::default(),
            Some("/bin/zsh".into()),
            "earwig".into(),
            Some(RcEnv {
                home: std::env::temp_dir()
                    .join(format!("earwig-tour-{}-no-home", std::process::id())),
                zdotdir: None,
            }),
        );
        let mut app = EarwigApp::bare(picker, caps, shells);
        // The tours picture the tab strips and the sessions' headers; the
        // window's own default hides them (`hide_bars`, read from a
        // config file with `with_config`).
        app.conf.cfg.hide_bars = false;
        app.sessions = sessions;
        app.active = active;
        Shell(app)
    }

    /// Read and write the settings at `path` (a scratch `config.toml`),
    /// as the real window does with earwig's folder's. Applied on the
    /// first frame.
    pub fn with_config(mut self, path: PathBuf) -> Self {
        self.0.conf = super::conf::Conf::at(path);
        self.0.applied_secs = 0;
        self.0.pending_apply = true;
        self
    }

    /// The settings in effect.
    pub fn config(&self) -> &earwig_core::config::Config {
        &self.0.conf.cfg
    }

    /// The line about ignored config lines, if any.
    pub fn config_problem(&self) -> Option<&str> {
        self.0.conf.problem.as_deref()
    }

    /// Whether the Settings window is open.
    pub fn settings_open(&self) -> bool {
        self.0.settings.is_some()
    }

    /// `q` asked the window to close.
    pub fn quitting(&self) -> bool {
        self.0.quitting
    }

    /// The help, when open.
    pub fn help(&self) -> Option<&earwig_ui::helpview::HelpView> {
        self.0.help.as_ref()
    }

    /// The command line's text, when open.
    pub fn command_line(&self) -> Option<&str> {
        self.0.cmdline.as_ref().map(|c| c.text.as_str())
    }

    /// The hint row's message, if one shows.
    pub fn message(&self) -> Option<&str> {
        self.0.message.as_ref().map(|m| m.1.as_str())
    }

    /// The prefix typed, waiting for its second key.
    pub fn pending_key(&self) -> Option<char> {
        self.0.keys.pending()
    }

    /// Run a `:` command line, as Enter in the command line does.
    pub fn run_command(&mut self, ctx: &egui::Context, line: &str) {
        self.0.run_command(line, ctx);
    }

    /// Use these directories for "HTTPS proxy for my shells" (the state
    /// file, the CA and the home folder whose rc files Install and Remove
    /// change, all temporary in tests) and this login shell. The proxy
    /// does not load the system's root certificates.
    pub fn with_shell_proxy(
        mut self,
        state_dir: PathBuf,
        ca_dir: PathBuf,
        home: PathBuf,
        login_shell: Option<String>,
    ) -> Self {
        self.0.shells = ShellProxy::with(
            state_dir,
            ProxyOptions {
                ca_dir: Some(ca_dir),
                system_roots: false,
                ..ProxyOptions::default()
            },
            login_shell,
            "earwig".into(),
            Some(RcEnv {
                home,
                zdotdir: None,
            }),
        );
        self
    }

    /// Whether "HTTPS proxy for my shells" reaches shells: the rc files
    /// with earwig's block.
    pub fn shell_integration(&self) -> &earwig_ui::ShellIntegration {
        self.0.shells.integration()
    }

    /// Whether the toggle is remembered as on (saved in window.json).
    pub fn shell_proxy_wanted(&self) -> bool {
        self.0.shells.want_on
    }

    /// Start the shell proxy as a launch does when it was on last time.
    pub fn restore_shell_proxy(&mut self, want: bool) {
        self.0.shells.want_on = want;
        self.0
            .shells
            .restore(&mut self.0.sessions, &mut self.0.active);
    }

    /// "Names: Folder | Package".
    pub fn naming(&self) -> earwig_core::ProjectNaming {
        self.0.picker.naming()
    }

    /// What "HTTPS proxy for my shells" shows.
    pub fn shell_proxy(&self) -> &ShellProxyState {
        self.0.shells.state()
    }

    /// Stop the shared proxy this window runs, as quitting does.
    pub fn stop_shell_proxy(&mut self) {
        self.0.shells.stop(&self.0.sessions);
    }

    pub fn sessions(&self) -> &[SessionView] {
        &self.0.sessions
    }

    pub fn sessions_mut(&mut self) -> &mut Vec<SessionView> {
        &mut self.0.sessions
    }

    pub fn active(&self) -> usize {
        self.0.active
    }

    pub fn set_active(&mut self, i: usize) {
        self.0.active = i;
    }

    /// The error line above the session tabs.
    pub fn error(&self) -> Option<&str> {
        self.0.error.as_deref()
    }

    /// Whether the side panel is shown.
    pub fn side_open(&self) -> bool {
        self.0.side_open
    }

    pub fn picker(&self) -> &ListenerPicker {
        &self.0.picker
    }
}

/// The side panel (listener picker, tool sections).
impl Shell {
    pub fn picker_mut(&mut self) -> &mut ListenerPicker {
        &mut self.0.picker
    }

    /// The title of the open tool section at the bottom of the side
    /// panel ("Run a command", ...), if one is open.
    pub fn tool_open(&self) -> Option<&'static str> {
        self.0.tool_open.map(|t| t.title())
    }
}

/// Starting programs from the window (`launch.rs`), with a scratch
/// state folder and a stand-in login shell.
impl Shell {
    /// Keep the run box's folders and commands in `state_dir`'s
    /// `projects.json` (a scratch folder), as the real window does in
    /// earwig's.
    pub fn with_state_dir(mut self, state_dir: &std::path::Path) -> Self {
        self.0.projects = super::projects::Projects::at(state_dir.join(super::projects::FILE));
        self
    }

    /// Build starts on `shell`'s login environment (a stand-in script),
    /// read within `timeout`, as a window started from the Dock does.
    pub fn with_login_shell(mut self, shell: PathBuf, timeout: std::time::Duration) -> Self {
        self.0.login = earwig_core::login_env::LoginEnv::with(Some(shell), timeout);
        self
    }

    /// Write the helpers started programs load to `dir` (scratch), not
    /// earwig's data folder.
    pub fn with_helpers_dir(mut self, dir: PathBuf) -> Self {
        self.0.helpers_dir = Some(dir);
        self
    }

    /// The session options "Restart under earwig" and the run box start
    /// programs with.
    pub fn launch_options(&self) -> earwig_core::SessionOptions {
        self.0.launch_options()
    }

    /// The folder earwig "was started in" (the run box's last resort).
    pub fn with_start_dir(mut self, dir: &str) -> Self {
        self.0.start_dir = dir.to_string();
        self
    }

    /// Open as `earwig open FOLDER` does.
    pub fn open_project(&mut self, dir: PathBuf) {
        self.0.open(super::Start::Project(dir));
    }

    /// Start `line` in `folder` as the run box's Run does.
    pub fn launch(&mut self, folder: &str, line: &str) {
        self.0.launch(folder, line);
    }

    /// The run box's folder as shown, and its command.
    pub fn run_box(&mut self) -> (String, String) {
        let default = self.0.default_run_folder();
        let run = self.0.picker.run();
        (
            run.folder_or(&default).to_string(),
            run.command().to_string(),
        )
    }

    /// The `projects.json` the window writes, when it writes one.
    pub fn projects_file(&self) -> Option<&std::path::Path> {
        self.0.projects.path()
    }

    /// Let go of what has not been used for a day, as `logic` does, at
    /// `now`. Whether the remembered folders are still held.
    pub fn sweep_at(&mut self, now: std::time::Instant) -> bool {
        self.0.projects.sweep(now);
        self.0.login.sweep(now);
        self.0.projects.held()
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.0, ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.0, ui, frame);
    }
}
