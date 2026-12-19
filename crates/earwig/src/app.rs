//! The window: listening processes on the left, one tab per session.
//! Exported sessions open as tabs too.

use std::time::Duration;

use earwig_core::{Session, SessionOptions, capabilities};
use earwig_ui::{ListenerPicker, PickerAction, SessionView, Tone, capabilities_line, expand_tilde};
use egui::{RichText, Ui};

const TITLE: &str = "earwig";

struct EarwigApp {
    picker: ListenerPicker,
    sessions: Vec<SessionView>,
    active: usize,
    error: Option<String>,
    caps: earwig_core::Capabilities,
    open_path: String,
    /// The side panel (listeners, run box) is shown.
    side_open: bool,
    /// "HTTPS proxy for my shells".
    shells: shells::ShellProxy,
}

impl EarwigApp {
    fn new(ctx: &egui::Context, open: Option<String>) -> Self {
        let mut app = EarwigApp {
            picker: ListenerPicker::new(ctx, Duration::from_secs(2)),
            sessions: Vec::new(),
            active: 0,
            error: None,
            caps: capabilities(),
            open_path: open.clone().unwrap_or_default(),
            side_open: true,
            shells: shells::ShellProxy::new(),
        };
        if let Some(p) = open {
            app.open_export(&p);
        }
        app
    }

    /// Reopen an exported session as a (finished) tab.
    fn open_export(&mut self, path: &str) {
        match Session::load(expand_tilde(path)) {
            Ok(s) => {
                let mut view = SessionView::new(s);
                // Recorded profiling is the usual reason to open one.
                if !view.session().profiles().is_empty()
                    || !view.session().heap_snapshots().is_empty()
                {
                    view.tab = earwig_ui::Tab::Profile;
                }
                self.sessions.push(view);
                self.active = self.sessions.len() - 1;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{path}: {e}")),
        }
    }

    fn open_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.open_path)
                    .hint_text("path to earwig-….json")
                    .desired_width((ui.available_width() - 60.0).max(60.0)),
            );
            if ui.button("Open").clicked() {
                let p = self.open_path.trim().to_string();
                self.open_export(&p);
            }
        });
        ui.separator();
    }

    fn handle(&mut self, action: PickerAction) {
        self.error = None;
        match action {
            PickerAction::Open(pids) => {
                for pid in pids {
                    if let Some(i) = self
                        .sessions
                        .iter()
                        .position(|s| s.session().pid() == pid && s.is_running())
                    {
                        self.active = i;
                        continue;
                    }
                    match Session::attach(pid) {
                        Ok(s) => {
                            self.sessions.push(SessionView::new(s));
                            self.active = self.sessions.len() - 1;
                        }
                        Err(e) => self.error = Some(format!("pid {pid}: {e}")),
                    }
                }
            }
            PickerAction::Launch(cmd) => {
                // Through the shell so quoting, pipes and env assignments
                // work; a simple command is exec'd in place by sh.
                let argv = ["/bin/sh".to_string(), "-c".to_string(), cmd.clone()];
                let opts = SessionOptions {
                    // Opt-in: only this program gets the proxy and CA
                    // variables; nothing system-wide changes.
                    proxy: self
                        .picker
                        .decrypt_https()
                        .then(earwig_core::proxy::ProxyOptions::default),
                    ..SessionOptions::default()
                };
                match Session::launch_with(&argv, opts) {
                    Ok(s) => {
                        self.sessions.push(SessionView::new(s));
                        self.active = self.sessions.len() - 1;
                    }
                    Err(e) => self.error = Some(format!("{cmd}: {e}")),
                }
            }
        }
    }

    fn session_tabs(&mut self, ui: &mut Ui) {
        let mut close = None;
        ui.horizontal_wrapped(|ui| {
            for (i, s) in self.sessions.iter().enumerate() {
                let mut label = s.title().to_string();
                if s.recorded().is_some() {
                    label.push_str(" · recorded");
                } else if !s.is_running() {
                    label.push_str(" · ended");
                }
                if ui.selectable_label(self.active == i, label).clicked() {
                    self.active = i;
                }
                if ui
                    .small_button("x")
                    .on_hover_text("close (kills a process started here)")
                    .clicked()
                {
                    close = Some(i);
                }
                ui.add_space(8.0);
            }
        });
        if let Some(i) = close {
            self.sessions.remove(i);
            if self.active >= self.sessions.len() {
                self.active = self.sessions.len().saturating_sub(1);
            }
        }
    }
}

impl eframe::App for EarwigApp {
    fn ui(&mut self, root: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        // About a quarter of the window, within reason; the user can drag
        // it wider or hide it.
        let width = root.available_width();
        let side = (width * 0.26).clamp(220.0, 340.0);
        if self.side_open {
            egui::Panel::left("listeners")
                .resizable(true)
                .default_size(side)
                .size_range(200.0..=(width * 0.5).max(240.0))
                .show(root, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Open an exported session").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // ⏴: in egui's default fonts.
                            if ui
                                .small_button("\u{23F4} Hide")
                                .on_hover_text("hide this panel (more room for the tables)")
                                .clicked()
                            {
                                self.side_open = false;
                            }
                        });
                    });
                    self.open_panel(ui);
                    self.picker.set_reserve_below(self.shells.height + 12.0);
                    if let Some(a) = self.picker.show(ui) {
                        self.handle(a);
                    }
                    ui.separator();
                    self.shells.show(ui, &mut self.sessions, &mut self.active);
                });
        }
        egui::CentralPanel::default().show(root, |ui| {
            if !self.side_open
                && ui
                    .small_button("\u{23F5} Processes")
                    .on_hover_text("show the listening processes and the run box")
                    .clicked()
            {
                self.side_open = true;
            }
            if let Some(e) = &self.error {
                ui.colored_label(Tone::Bad.of(ui), e);
            }
            // Keep background sessions' channels drained.
            for (i, s) in self.sessions.iter_mut().enumerate() {
                if i != self.active {
                    s.pump();
                }
            }
            if self.sessions.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.heading("earwig");
                    ui.label("Pick one or more listening processes on the left and press Open,");
                    ui.label("or run a command under earwig to capture its output too.");
                    ui.add_space(16.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.vertical_centered(|ui| {
                            capabilities_line(ui, &self.caps);
                            ui.label(
                                RichText::new("Hover the line above for what each mode can see.")
                                    .weak(),
                            );
                        });
                    });
                });
                return;
            }
            self.session_tabs(ui);
            ui.separator();
            if let Some(s) = self.sessions.get_mut(self.active) {
                s.show(ui);
            }
        });
        if !self.sessions.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Remove the shared proxy's state file now, so shells let go at
        // their next prompt (dropping the sessions would too).
        self.shells.stop(&self.sessions);
    }
}

/// Open the window, optionally with an exported session already open.
pub fn run(open: Option<String>) -> i32 {
    let viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_app_id("earwig")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([720.0, 420.0]);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(EarwigApp::new(&cc.egui_ctx, open)))),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("earwig: window failed: {e}");
            1
        }
    }
}

mod shells;
#[doc(hidden)]
pub mod tour;
