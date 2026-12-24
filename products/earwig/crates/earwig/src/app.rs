//! The window: listening processes on the left, one tab per session.
//! Exported sessions open as tabs too. The top strip holds the session
//! tabs and, at its right end, Settings (a gear) and Help (`?`); there
//! is no menu bar. The bottom row is the key hint, or the `:` command
//! line. `xx` hides the title bar and the tab strips.

use std::time::{Duration, Instant};

use earwig_core::config::ShellProxyAtStart;
use earwig_core::{AppCategory, Session, capabilities};
use earwig_ui::helpview::HelpView;
use earwig_ui::keys::KeyState;
use earwig_ui::settings::SettingsView;
use earwig_ui::topbar::TopAction;
use earwig_ui::{ListenerPicker, PickerAction, SessionView, Tone, capabilities_line, expand_tilde};
use egui::{RichText, Ui};

use side::SideTool;

const TITLE: &str = "earwig";

/// What kind of line the hint row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    Note,
    Good,
    Bad,
    /// A config line that was ignored (stays longer).
    Problem,
}

impl Said {
    fn tone(self) -> Tone {
        match self {
            Said::Note => Tone::Info,
            Said::Good => Tone::Good,
            Said::Bad => Tone::Bad,
            Said::Problem => Tone::Warn,
        }
    }
}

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
    /// `config.toml`: the settings in effect.
    conf: conf::Conf,
    /// The profile seconds last applied to the open sessions.
    applied_secs: u32,
    /// The keys typed so far of a two-key command.
    keys: KeyState,
    /// The hint row's page (Tab turns it).
    hint_page: usize,
    /// A line for the hint row: what, when, and whether it stays longer.
    message: Option<(Said, String, Instant, bool)>,
    cmdline: Option<input::CmdLine>,
    help: Option<HelpView>,
    settings: Option<SettingsView>,
    /// The macOS title bar, kept as `hide_bars` says.
    titlebar: titlebar::Sync,
    /// Apply the config on the next frame (it was read without a context).
    pending_apply: bool,
    /// When `q` last asked to be pressed again (a program started here
    /// would stop).
    quit_armed: Option<Instant>,
    /// `q` asked the window to close.
    quitting: bool,
    /// The This call pane's `?` text is open (`window.json`).
    call_help_open: bool,
    /// The This call pane's sub-tab (`window.json`).
    call_tab: earwig_ui::detail::profile::CallTab,
    /// The folders the window started programs in, and their commands
    /// (`projects.json`).
    projects: projects::Projects,
    /// The login shell's environment for programs started here (off when
    /// a terminal started earwig).
    login: earwig_core::login_env::LoginEnv,
    /// The folder earwig was started in (the run box's last resort).
    start_dir: String,
    /// Where the helpers loaded into started programs are written (`None`:
    /// earwig's data folder; tests give a scratch one).
    helpers_dir: Option<std::path::PathBuf>,
}

/// What the window opens with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    Empty,
    /// An exported session (`earwig open FILE`).
    Export(String),
    /// A project folder in the run box, its last command filled in and
    /// the keyboard in it (`earwig open FOLDER`). Nothing starts.
    Project(std::path::PathBuf),
}

impl Start {
    /// `earwig open PATH`: a folder is a project, a file an export. A
    /// path that is neither is refused before any window opens.
    pub fn from_arg(path: &str) -> Result<Start, String> {
        let p = std::path::Path::new(path);
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|d| d.join(p))
                .unwrap_or_else(|_| p.to_path_buf())
        };
        match std::fs::metadata(&abs) {
            Ok(m) if m.is_dir() => Ok(Start::Project(std::fs::canonicalize(&abs).unwrap_or(abs))),
            Ok(_) => Ok(Start::Export(path.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
                "{path}: no such folder or file (nothing was opened)"
            )),
            Err(e) => Err(format!("{path}: {e} (nothing was opened)")),
        }
    }
}

impl EarwigApp {
    /// The app with no config read (tests start here too).
    fn bare(
        picker: ListenerPicker,
        caps: earwig_core::Capabilities,
        shells: shells::ShellProxy,
    ) -> Self {
        EarwigApp {
            picker,
            sessions: Vec::new(),
            active: 0,
            error: None,
            caps,
            open_path: String::new(),
            side_open: true,
            shells,
            tool_open: None,
            prefs: side::Prefs::default(),
            conf: conf::Conf::default(),
            applied_secs: 0,
            keys: KeyState::default(),
            hint_page: 0,
            message: None,
            cmdline: None,
            help: None,
            settings: None,
            titlebar: titlebar::Sync::default(),
            pending_apply: false,
            quit_armed: None,
            quitting: false,
            call_help_open: false,
            call_tab: earwig_ui::detail::profile::CallTab::Summary,
            projects: projects::Projects::default(),
            login: earwig_core::login_env::LoginEnv::off(),
            start_dir: launch::start_folder(),
            helpers_dir: None,
        }
    }

    fn new(ctx: &egui::Context, start: Start) -> Self {
        let mut app = EarwigApp::bare(
            ListenerPicker::new(ctx, Duration::from_secs(2)),
            capabilities(),
            shells::ShellProxy::new(),
        );
        if let Start::Export(p) = &start {
            app.open_path = p.clone();
        }
        let dir = earwig_core::proxy::shared::state_dir();
        app.projects = projects::Projects::at(dir.join(projects::FILE));
        app.login = earwig_core::login_env::LoginEnv::for_this_process();
        let window_json = dir.join("window.json");
        let config_path = earwig_core::config::path();
        conf::first_start(&config_path, &window_json);
        app.conf = conf::Conf::at(config_path);
        app.prefs = side::Prefs::at(window_json);
        app.load_prefs();
        app.apply_config(ctx);
        if let Some(p) = app.conf.problem.clone() {
            app.say(Said::Problem, p);
        }
        // "HTTPS proxy for my shells" was on when earwig quit: on again,
        // unless the setting says off at start.
        if app.conf.cfg.shell_proxy_at_start == ShellProxyAtStart::Off {
            app.shells.want_on = false;
        }
        app.shells.restore(&mut app.sessions, &mut app.active);
        app.open(start);
        app
    }

    /// Open what the window was started with.
    fn open(&mut self, start: Start) {
        match start {
            Start::Empty => {}
            Start::Export(p) => self.open_export(&p),
            Start::Project(dir) => {
                self.side_open = true;
                self.tool_open = Some(SideTool::Run);
                let run = self.picker.run_mut();
                run.set_folder(&launch::tilde(&dir.to_string_lossy()));
                run.focus();
                self.login.prefetch();
            }
        }
    }

    /// Add a session's tab, set up as the settings say, and show it.
    fn push_session(&mut self, mut view: SessionView) {
        self.configure(&mut view);
        self.sessions.push(view);
        self.active = self.sessions.len() - 1;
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
                self.push_session(view);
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
                    if let Some(i) = self.session_of(pid) {
                        self.active = i;
                        if self.sessions[i].session().pid() != pid {
                            let title = self.sessions[i].title().to_string();
                            self.say(
                                Said::Note,
                                format!("pid {pid} runs under {title}, started here: its tab"),
                            );
                        }
                        continue;
                    }
                    match Session::attach_with(pid, self.session_options()) {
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
                            self.push_session(view);
                        }
                        Err(e) => self.error = Some(format!("pid {pid}: {e}")),
                    }
                }
            }
            PickerAction::Launch { folder, command } => self.launch(&folder, &command),
        }
    }

    /// The running session `pid` belongs to: the one watching it, or the
    /// one that started the program it is part of (`uv run` started the
    /// Python server the list shows). Such a process is shown in that
    /// session: attaching again would only see less of it.
    fn session_of(&self, pid: u32) -> Option<usize> {
        let running = |s: &&SessionView| s.is_running() && s.recorded().is_none();
        self.sessions
            .iter()
            .position(|s| running(&s) && s.session().pid() == pid)
            .or_else(|| {
                self.sessions
                    .iter()
                    .position(|s| running(&s) && s.session().owns(pid))
            })
    }

    /// "⏵ Processes", while the side panel is hidden.
    fn processes_button(&mut self, ui: &mut Ui) {
        if ui
            .small_button("\u{23F5} Processes")
            .on_hover_text("show the listening processes and the run box")
            .clicked()
        {
            self.side_open = true;
        }
    }

    /// The window's top strip: the session tabs, and at its right end the
    /// Settings and Help buttons. No menu bar.
    fn top_strip(&mut self, ui: &mut Ui) -> Option<TopAction> {
        let mut out = None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                out = earwig_ui::topbar::buttons(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if !self.side_open {
                        self.processes_button(ui);
                    }
                    self.session_tabs(ui);
                });
            });
        });
        if !self.sessions.is_empty() {
            ui.separator();
        }
        out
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
        // Nothing held over a day: the remembered folders and the login
        // shell's environment are read again when next needed.
        let now = Instant::now();
        self.projects.sweep(now);
        self.login.sweep(now);
        if !self.sessions.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

impl EarwigApp {
    /// The This call pane's sub-tab and `?` text, chosen in one session:
    /// the same in every session, and remembered. A package marked
    /// "mine" there joins `profile_own_packages`.
    fn sync_profile_panes(&mut self, ctx: &egui::Context) {
        let mut changed = None;
        let mut sections = None;
        let mut mine = None;
        for s in &mut self.sessions {
            if let Some(h) = s.take_call_help_change() {
                changed = Some(h);
            }
            if let Some(o) = s.take_call_tab_change() {
                sections = Some(o);
            }
            if let Some(p) = s.take_own_package_ask() {
                mine = Some(p);
            }
        }
        if let Some(p) = mine
            && !self.conf.cfg.profile_own_packages.contains(&p)
        {
            let mut c = self.conf.cfg.clone();
            c.profile_own_packages.push(p.clone());
            self.change_setting("profile_own_packages", c, ctx);
            self.say(
                Said::Good,
                format!("{p} counts as your code in This call panes (profile_own_packages)"),
            );
        }
        if let Some(h) = changed {
            self.call_help_open = h;
        }
        if let Some(o) = sections {
            self.call_tab = o;
        }
        for s in &mut self.sessions {
            s.set_call_help_open(self.call_help_open);
            s.set_call_tab(self.call_tab);
        }
        if changed.is_some() || sections.is_some() {
            self.save_prefs();
        }
    }
}

impl eframe::App for EarwigApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.keep_up(ctx);
    }

    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        // The file changed by hand: read it again, say what was ignored.
        if std::mem::take(&mut self.pending_apply) {
            self.apply_config(&ctx);
            if let Some(p) = self.conf.problem.clone() {
                self.say(Said::Problem, p);
            }
        }
        if self.conf.reload_if_changed() {
            self.apply_config(&ctx);
            if let Some(p) = self.conf.problem.clone() {
                self.say(Said::Problem, p);
            }
        }
        let hide_bars = self.conf.cfg.hide_bars;
        self.titlebar.sync(frame, !hide_bars);
        // Before any widget: keys taken here are not seen by them.
        self.read_keys(&ctx);
        if self.cmdline.is_some() || self.help.is_some() {
            self.keys.reset();
        }
        // The hint (or the command line), the window's whole width.
        egui::Panel::bottom("key-hint")
            .resizable(false)
            .show(root, |ui| self.bottom_row(ui));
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
        self.sync_profile_panes(&ctx);
        let mut top = None;
        egui::CentralPanel::default().show(root, |ui| {
            if !hide_bars {
                top = self.top_strip(ui);
            } else if !self.side_open {
                // The one way back to the side panel stays.
                self.processes_button(ui);
            }
            if let Some(e) = &self.error {
                ui.colored_label(Tone::Bad.of(ui), e);
            }
            // Names follow the list's "Names: Folder | Package" (`logic`
            // keeps every session's channel drained). Sessions started
            // elsewhere (the shell proxy's) follow the bars and the time
            // column too.
            let naming = self.picker.naming();
            let relative = self.conf.cfg.time_format == earwig_core::config::TimeFormat::Relative;
            for s in self.sessions.iter_mut() {
                s.set_naming(naming);
                s.set_bars_hidden(hide_bars);
                s.set_relative_time(relative);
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
            if let Some(s) = self.sessions.get_mut(self.active) {
                s.show(ui);
            }
            // A restart replaced the program in this tab: say so where it
            // shows with the bars hidden too.
            let restarted = self
                .sessions
                .get_mut(self.active)
                .and_then(|s| s.take_restarted());
            if let Some(was) = restarted {
                self.say(
                    Said::Good,
                    format!("{was}: restarted under earwig in this tab"),
                );
            }
        });
        match top {
            Some(TopAction::Settings) => self.open_settings(),
            Some(TopAction::Help) => self.open_help(),
            None => {}
        }
        self.windows(&ctx);
        if !self.sessions.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            // The config file and the hint's message need a look now and
            // then even when nothing else moves.
            ctx.request_repaint_after(conf::CHECK_EVERY);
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

/// Open the window, with an exported session or a project in the run
/// box when `start` says so.
pub fn run(start: Start) -> i32 {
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
            Ok(Box::new(EarwigApp::new(&cc.egui_ctx, start)))
        }),
    ) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("earwig: window failed: {e}");
            1
        }
    }
}

mod conf;
pub mod drive;
mod input;
mod launch;
mod projects;
mod shells;
mod side;
mod titlebar;
#[doc(hidden)]
pub mod tour;
