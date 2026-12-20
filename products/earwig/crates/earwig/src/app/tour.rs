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
        Shell(EarwigApp {
            picker,
            sessions,
            active,
            error: None,
            caps,
            open_path: String::new(),
            side_open: true,
            // A state directory and a home that do not exist (nothing runs,
            // nothing is read from the real ones), zsh as the login shell.
            shells: ShellProxy::with(
                std::env::temp_dir().join(format!("earwig-tour-{}-no-state", std::process::id())),
                ProxyOptions::default(),
                Some("/bin/zsh".into()),
                "earwig".into(),
                Some(RcEnv {
                    home: std::env::temp_dir()
                        .join(format!("earwig-tour-{}-no-home", std::process::id())),
                    zdotdir: None,
                }),
            ),
            tool_open: None,
            prefs: Default::default(),
        })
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

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.0, ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.0, ui, frame);
    }
}
