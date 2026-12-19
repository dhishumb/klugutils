//! The window's app with its inputs supplied by the caller instead of
//! detected: a fixed listener list, given capabilities and sessions. The
//! screenshot tour (`tests/ui_tour.rs`) drives the real shell through this;
//! nothing here starts a thread or touches a process.

use earwig_core::Capabilities;
use earwig_ui::{ListenerPicker, SessionView};

use super::EarwigApp;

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
        })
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

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.0, ui, frame);
    }
}
