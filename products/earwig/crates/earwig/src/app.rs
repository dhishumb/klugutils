//! The window: listening processes on the left, one tab per session.
//! Exported sessions open as tabs too.

use std::time::Duration;

use earwig_core::{AppCategory, Session, SessionOptions, capabilities};
use earwig_ui::{ListenerPicker, PickerAction, SessionView, Tone, capabilities_line, expand_tilde};
use egui::{RichText, Ui};

use side::SideTool;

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
    /// The side panel's open tool section (run, open export, shells).
    tool_open: Option<SideTool>,
    /// Where the side panel's state is remembered (none in tests).
    prefs: side::Prefs,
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
            tool_open: None,
            prefs: side::Prefs::default(),
        };
        app.prefs = side::Prefs::at(earwig_core::proxy::shared::state_dir().join("window.json"));
        app.load_prefs();
        // "HTTPS proxy for my shells" was on when earwig quit: on again.
        app.shells.restore(&mut app.sessions, &mut app.active);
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
                            let mut view = SessionView::new(s);
                            // The tab says what the list says: the project.
                            if let Some(app) = self
                                .picker
                                .listeners()
                                .iter()
                                .find(|l| l.pid == pid)
                                .and_then(|l| l.app.as_ref())
                                .filter(|a| a.category == AppCategory::Project)
                            {
                                view.set_app(app);
                            }
                            view.set_naming(self.picker.naming());
                            self.sessions.push(view);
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
                    // earwig's helpers inside the program (off by default
                    // in the SDK).
                    in_process: earwig_core::InProcessOptions::ON,
                    ..SessionOptions::default()
                };
                match Session::launch_with(&argv, opts) {
                    Ok(s) => {
                        let mut view = SessionView::new(s);
                        view.set_naming(self.picker.naming());
                        self.sessions.push(view);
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
                let (tone, why) = s.state_tone();
                if earwig_ui::session_tab(ui, self.active == i, &label, tone, why).clicked() {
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

impl EarwigApp {
    /// Take in what every session has sent. Runs before each frame and,
    /// while the window is hidden (minimized, covered, the screen
    /// locked), on its own: eframe then calls `logic` but not `ui`, and a
    /// session's events would otherwise pile up unread for as long as the
    /// window stays hidden.
    fn keep_up(&mut self, ctx: &egui::Context) {
        for s in &mut self.sessions {
            s.pump();
        }
        if !self.sessions.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

impl eframe::App for EarwigApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.keep_up(ctx);
    }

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
                .show(root, |ui| self.side_panel(ui));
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
            // Names follow the list's "Names: Folder | Package" (`logic`
            // keeps every session's channel drained).
            let naming = self.picker.naming();
            for s in self.sessions.iter_mut() {
                s.set_naming(naming);
            }
            if self.sessions.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.heading("earwig");
                    ui.label(
                        "Click an app on the left to see what it is and watch its traffic, \
                         connections and logs,",
                    );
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

/// Tests only: `EARWIG_TEST_NO_WINDOW=1` makes the window process stand
/// in for the window without opening one (it says it started, then
/// waits, at most two minutes, to be killed); `=fail` makes it fail the
/// way a window that cannot open does. The launch around it is the real
/// one, so a test can check how `earwig` starts its window on a machine
/// whose screen it must not touch.
pub const TEST_NO_WINDOW: &str = "EARWIG_TEST_NO_WINDOW";

fn stand_in(mode: &std::ffi::OsStr) -> i32 {
    if mode == "fail" {
        eprintln!("earwig: window failed: no display (test stand-in)");
        return 1;
    }
    eprintln!(
        "earwig: test stand-in for the window (pid {})",
        std::process::id()
    );
    crate::detach::ready();
    let until = std::time::Instant::now() + Duration::from_secs(120);
    while std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    0
}

/// Open the window, optionally with an exported session already open.
pub fn run(open: Option<String>) -> i32 {
    if crate::detach::is_detached() {
        crate::detach::trim_while_running();
    }
    if let Some(mode) = std::env::var_os(TEST_NO_WINDOW).filter(|m| !m.is_empty()) {
        return stand_in(&mode);
    }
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
        Box::new(move |cc| {
            // The window exists: a launcher waiting in a terminal can go.
            crate::detach::ready();
            Ok(Box::new(EarwigApp::new(&cc.egui_ctx, open)))
        }),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("earwig: window failed: {e}");
            1
        }
    }
}

mod shells;
mod side;
#[doc(hidden)]
pub mod tour;
