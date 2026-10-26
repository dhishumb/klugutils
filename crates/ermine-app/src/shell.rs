//! The browser shell: window, CEF browser view, egui chrome, and the ermine-core brain
//! (mode manager + command runner) that turns keys into commands.
//!
//! The shell lives in a main-thread `thread_local` so CEF callbacks (which run on the main
//! thread, outside any winit handler borrow) can route keys and run commands synchronously:
//! fast key sequences must see the mode set by the previous key.

use crate::{UserEvent, keymap, send, ui};
use cef::*;
use ermine_core::command::{CommandError, CommandRegistry, ParserConfig};
use ermine_core::commands::builtin_commands;
use ermine_core::keyparser::InputConfig;
use ermine_core::keys::{KeyEvent as CoreKeyEvent, Platform};
use ermine_core::modeman::{KeyMode, ModeEvent, ModeManager};
use ermine_core::runner::{self, Invocation};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::ModifiersState,
    window::{Fullscreen, Window, WindowId},
};

/// Maximum interval between pumps while CEF is active (CEF's reference pump uses 30 fps).
const CEF_HEARTBEAT: Duration = Duration::from_millis(1000 / 30);
/// How long after CEF's last schedule request we keep the heartbeat running.
const CEF_ACTIVE_WINDOW: Duration = Duration::from_secs(1);

/// Chrome layout in logical points.
pub const TABBAR_H: f32 = 26.0;
pub const STATUSBAR_H: f32 = 22.0;

/// `zoom.levels` default.
const ZOOM_LEVELS: &[u32] = &[
    25, 33, 50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500,
];
const START_PAGE: &str = "https://start.duckduckgo.com/";
const SEARCH_ENGINE: &str = "https://duckduckgo.com/?q={}";

/// Debug counters, reported every 5 s at debug level (`RUST_LOG=debug`).
struct Stats {
    pumps: u32,
    redraws: u32,
    since: Instant,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            pumps: 0,
            redraws: 0,
            since: Instant::now(),
        }
    }
}

impl Stats {
    fn report(&mut self) {
        let elapsed = self.since.elapsed();
        if elapsed >= Duration::from_secs(5) {
            tracing::debug!(
                "last {:.1}s: {} cef pumps, {} redraws",
                elapsed.as_secs_f32(),
                self.pumps,
                self.redraws
            );
            *self = Self::default();
        }
    }
}

#[derive(Debug)]
pub enum BrowserEvent {
    Created,
    Closed,
    Title(String),
    Url(String),
    Loading {
        is_loading: bool,
    },
    /// Something worth showing in the statusbar (auth events, diagnostics).
    Message(String),
}

// ---------------------------------------------------------------------------------------------
// Thread-local shell instance and the winit handler that drives it.

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<Vec<Box<dyn FnOnce(&mut Shell)>>> = const { RefCell::new(Vec::new()) };
}

pub fn install(shell: Shell) {
    SHELL.with(|s| *s.borrow_mut() = Some(shell));
}

/// Run `f` on the shell now. Must not be called while another borrow is active.
fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    SHELL.with(|s| match s.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => {
            tracing::error!("re-entrant shell access; dropping call");
            None
        }
    })
}

/// Run `f` on the shell now if possible, otherwise on the next loop iteration. Used by CEF
/// callbacks, which normally run outside any shell borrow (from the pump or from the native
/// event dispatch) but can re-enter when the shell itself calls into CEF.
#[allow(dead_code)]
fn shell_call(f: impl FnOnce(&mut Shell) + 'static) {
    let f: Box<dyn FnOnce(&mut Shell)> = Box::new(f);
    let deferred = SHELL.with(|s| match s.try_borrow_mut() {
        Ok(mut guard) => match guard.as_mut() {
            Some(shell) => {
                f(shell);
                None
            }
            None => Some(f),
        },
        Err(_) => Some(f),
    });
    if let Some(f) = deferred {
        DEFERRED.with(|d| d.borrow_mut().push(f));
        send(UserEvent::Wake);
    }
}

fn drain_deferred() {
    loop {
        let pending: Vec<_> = DEFERRED.with(|d| std::mem::take(&mut *d.borrow_mut()));
        if pending.is_empty() {
            break;
        }
        for f in pending {
            with_shell(f);
        }
    }
}

/// Run CEF's pending work with no shell borrow held, so callbacks may use the shell.
fn pump() {
    tracing::trace!("pump");
    do_message_loop_work();
    #[cfg(target_os = "linux")]
    glib_pump::iterate();
    with_shell(|s| s.after_pump());
    drain_deferred();
}

fn after(event_loop: &ActiveEventLoop) {
    let (exit, pump_now, next) = with_shell(|s| {
        let pump_now = s.next_cef_work.is_some_and(|t| t <= Instant::now());
        (s.should_exit, pump_now, s.next_cef_work)
    })
    .unwrap_or((true, false, None));
    if exit {
        event_loop.exit();
        return;
    }
    if pump_now {
        pump();
    }
    let next = with_shell(|s| s.next_wakeup()).flatten().or(next);
    match next {
        Some(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
        None => event_loop.set_control_flow(ControlFlow::Wait),
    }
}

/// winit application handler; a thin shim over the thread-local `Shell`.
pub struct App;

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        with_shell(|s| s.resumed(event_loop));
        after(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            with_shell(|s| s.tick());
            after(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let pump_now = with_shell(|s| s.user_event(event)).unwrap_or(false);
        if pump_now {
            pump();
        }
        drain_deferred();
        after(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        with_shell(|s| s.window_event(event));
        drain_deferred();
        after(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        after(event_loop);
    }
}

// ---------------------------------------------------------------------------------------------

/// The engine-agnostic brain: modes, bindings, commands.
pub struct Core {
    pub modeman: ModeManager,
    pub registry: CommandRegistry,
    pub parser_config: ParserConfig,
}

impl Core {
    fn new() -> Self {
        let mut input = InputConfig::with_defaults();
        // CEF reports Cmd and Ctrl distinctly; the Qt-era macOS swap must not be applied.
        input.platform = Platform::Other;
        Self {
            modeman: ModeManager::new(input),
            registry: builtin_commands(),
            parser_config: ParserConfig::default(),
        }
    }
}

pub struct Shell {
    window: Option<Arc<Window>>,
    gfx: Option<ui::Gfx>,
    browser: Option<Browser>,
    cef_ready: bool,
    next_cef_work: Option<Instant>,
    cef_active_until: Instant,
    stats: Stats,
    pub state: ui::ChromeState,
    quitting: bool,
    /// Set by `quit`: if CEF has not reported the browser closed by then, exit anyway.
    quit_deadline: Option<Instant>,
    should_exit: bool,
    core: Core,
    winit_modifiers: ModifiersState,
    /// Whether the last key event reported an editable element focused (for insert auto-enter).
    editable_focused: bool,
    last_command: HashMap<KeyMode, (String, Option<usize>)>,
    last_search: Option<(String, bool)>,
}

impl Shell {
    pub fn new() -> Self {
        Self {
            window: None,
            gfx: None,
            browser: None,
            cef_ready: false,
            next_cef_work: None,
            cef_active_until: Instant::now(),
            stats: Stats::default(),
            state: ui::ChromeState::default(),
            quitting: false,
            quit_deadline: None,
            should_exit: false,
            core: Core::new(),
            winit_modifiers: ModifiersState::empty(),
            editable_focused: false,
            last_command: HashMap::new(),
            last_search: None,
        }
    }

    // --- event loop plumbing -------------------------------------------------------------

    fn after_pump(&mut self) {
        self.next_cef_work = None;
        self.stats.pumps += 1;
        self.stats.report();
        // Mirror CEF's reference pump: keep a ~30 Hz heartbeat while CEF is active (it asked
        // for work within the last second) since it does not report leftover work; stop when
        // idle so an idle browser costs no CPU.
        if self.cef_active_until > Instant::now() {
            self.schedule_cef_work(CEF_HEARTBEAT);
        }
    }

    fn schedule_cef_work(&mut self, delay: Duration) {
        let at = Instant::now() + delay.min(CEF_HEARTBEAT);
        self.next_cef_work = Some(self.next_cef_work.map_or(at, |t| t.min(at)));
    }

    /// Earliest of the CEF pump deadline and the key parser timers.
    fn next_wakeup(&self) -> Option<Instant> {
        [
            self.next_cef_work,
            self.core.modeman.next_deadline(),
            self.quit_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.core.modeman.tick(now);
        self.process_mode_events();
        if self.quit_deadline.is_some_and(|t| t <= now) {
            tracing::warn!("browser did not close in time; exiting anyway");
            self.should_exit = true;
        }
    }

    fn user_event(&mut self, event: UserEvent) -> bool {
        let mut pump_now = false;
        match event {
            UserEvent::CefWork { delay_ms } => {
                self.cef_active_until = Instant::now() + CEF_ACTIVE_WINDOW;
                if delay_ms <= 0 {
                    pump_now = true;
                } else {
                    self.schedule_cef_work(Duration::from_millis(delay_ms as u64));
                }
            }
            UserEvent::CefReady => {
                self.cef_ready = true;
                #[cfg(target_os = "linux")]
                glib_pump::init();
                self.maybe_create_browser();
            }
            UserEvent::Browser(ev) => {
                let _: () = match ev {
                    BrowserEvent::Created => {}
                    BrowserEvent::Closed => {
                        tracing::debug!(quitting = self.quitting, "browser closed");
                        self.browser = None;
                        if self.quitting {
                            self.should_exit = true;
                        }
                    }
                    BrowserEvent::Title(t) => self.state.title = t,
                    BrowserEvent::Url(u) => self.state.url = u,
                    BrowserEvent::Loading { is_loading } => {
                        self.state.loading = is_loading;
                        if is_loading && self.core.modeman.mode == KeyMode::Insert {
                            // input.insert_mode.leave_on_load
                            let _ = self
                                .core
                                .modeman
                                .leave(KeyMode::Insert, "load started", true);
                            self.process_mode_events();
                        }
                    }
                    BrowserEvent::Message(m) => {
                        tracing::info!("{m}");
                        self.state.message = Some(m);
                    }
                };
                ().pipe(|_| self.request_redraw())
            }
            UserEvent::Quit => self.quit(),
            UserEvent::Wake => {}
        }
        pump_now
    }

    fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Ermine")
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 800.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("window"));
        self.gfx = Some(ui::Gfx::new(window.clone()));
        self.window = Some(window);
        self.maybe_create_browser();
    }

    fn window_event(&mut self, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match &event {
            WindowEvent::ModifiersChanged(m) => self.winit_modifiers = m.state(),
            WindowEvent::KeyboardInput {
                event: key_event, ..
            } if key_event.state == ElementState::Pressed => {
                // Chrome keyboard path (macOS: the winit view is first responder in command
                // mode). Bound keys run commands; the rest reach egui's text edit.
                if self.core.modeman.mode == KeyMode::Command
                    && let Some(core_ev) = keymap::from_winit(key_event, self.winit_modifiers)
                    && self.chrome_key(&core_ev)
                {
                    return;
                }
            }
            _ => {}
        }
        // egui-winit answers `RedrawRequested` with "please repaint", which would turn into an
        // endless 60 Hz redraw loop if fed back as `request_redraw`; it is handled below instead.
        if !matches!(event, WindowEvent::RedrawRequested)
            && let Some(g) = &mut self.gfx
        {
            g.on_window_event(&window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.quitting {
                    // CEF answers `close_browser` for a parented view by asking the parent window
                    // to close (`performClose:` on macOS); winit only reports that. Tear the window
                    // down for real so CEF's view is released and `on_before_close` fires.
                    tracing::debug!("close requested while quitting: dropping the window");
                    self.gfx = None;
                    self.window = None;
                } else {
                    self.quit();
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(g) = &mut self.gfx {
                    g.resize(size);
                }
                self.relayout();
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.relayout(),
            // When the window manager activates us, keyboard focus lands on the top-level
            // window; hand it to the web view unless the command line owns the keyboard.
            WindowEvent::Focused(true) => {
                if self.core.modeman.mode != KeyMode::Command {
                    self.focus_page();
                }
            }
            WindowEvent::RedrawRequested => {
                self.stats.redraws += 1;
                self.stats.report();
                self.state.mode = self.core.modeman.mode;
                if let Some(g) = &mut self.gfx {
                    g.render(&window, &mut self.state);
                }
            }
            _ => {}
        }
    }

    // --- browser view ----------------------------------------------------------------------

    fn content_rect(&self) -> Rect {
        let window = self.window.as_ref().unwrap();
        let scale = window.scale_factor();
        let size = window.inner_size().to_logical::<f64>(scale);
        Rect {
            x: 0,
            y: TABBAR_H as i32,
            width: size.width as i32,
            height: (size.height - TABBAR_H as f64 - STATUSBAR_H as f64).max(1.0) as i32,
        }
    }

    fn maybe_create_browser(&mut self) {
        if self.browser.is_some() || !self.cef_ready {
            return;
        }
        let Some(window) = self.window.clone() else {
            return;
        };
        let rect = self.content_rect();
        let parent = platform::parent_handle(&window);
        let mut window_info = WindowInfo::default().set_as_child(parent, &rect);
        // One runtime style everywhere: macOS can only do Alloy for parented views, so Linux
        // uses it too (Chrome style would add Chrome's own dialogs and focus handling).
        window_info.runtime_style = RuntimeStyle::ALLOY;
        let mut client = ErmineClient::new();
        let settings = BrowserSettings::default();
        let url = CefString::from(std::env::args().nth(1).as_deref().unwrap_or(START_PAGE));
        let browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url),
            Some(&settings),
            None,
            None,
        );
        assert!(browser.is_some(), "failed to create CEF browser");
        tracing::info!(
            "browser created, runtime style = {:?}",
            browser.as_ref().unwrap().host().unwrap().runtime_style()
        );
        self.browser = browser;
        self.focus_page();
    }

    fn relayout(&mut self) {
        let Some(browser) = &self.browser else { return };
        let rect = self.content_rect();
        let Some(host) = browser.host() else { return };
        platform::set_child_bounds(host.window_handle(), &rect);
    }

    fn host(&self) -> Option<BrowserHost> {
        self.browser.as_ref().and_then(|b| b.host())
    }

    fn frame(&self) -> Option<Frame> {
        self.browser.as_ref().and_then(|b| b.main_frame())
    }

    pub fn focus_page(&mut self) {
        if let Some(host) = self.host() {
            host.set_focus(1);
            platform::focus_child(host.window_handle());
        }
    }

    fn focus_chrome(&mut self) {
        if let Some(host) = self.host() {
            host.set_focus(0);
        }
        if let Some(window) = &self.window {
            platform::focus_window_view(window);
        }
    }

    fn navigate(&mut self, url: &str) {
        if let Some(frame) = self.frame() {
            frame.load_url(Some(&CefString::from(url)));
        }
    }

    fn eval_js(&self, code: &str) {
        if let Some(frame) = self.frame() {
            frame.execute_java_script(Some(&CefString::from(code)), None, 0);
        }
    }

    fn quit(&mut self) {
        tracing::debug!(has_browser = self.browser.is_some(), "quit requested");
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.quit_deadline = Some(Instant::now() + Duration::from_secs(3));
        if let Some(host) = self.host() {
            host.close_browser(1);
        } else {
            self.should_exit = true;
        }
    }

    // --- keys ------------------------------------------------------------------------------

    /// A key press delivered to the web view. Returns whether the page must not see it.
    pub fn page_key_press(&mut self, cef_ev: &KeyEvent) -> bool {
        let Some(core_ev) = keymap::from_cef(cef_ev) else {
            return false;
        };
        if self.core.modeman.mode == KeyMode::Command {
            // The web view still has keyboard focus (Linux/X11): route to the command line.
            let filtered = self.chrome_key(&core_ev);
            if !filtered {
                self.push_egui_events(keymap::cef_to_egui(cef_ev));
            }
            return true;
        }
        // input.insert_mode.auto_enter: entering an editable element switches to insert mode.
        let editable = cef_ev.focus_on_editable_field != 0;
        if editable && !self.editable_focused && self.core.modeman.mode == KeyMode::Normal {
            self.core
                .modeman
                .enter(KeyMode::Insert, "editable element focused", true);
        }
        self.editable_focused = editable;
        let filtered = self
            .core
            .modeman
            .handle_keypress(&core_ev, false, Instant::now());
        self.process_mode_events();
        tracing::trace!("page key {core_ev:?} -> filtered={filtered}");
        filtered
    }

    /// Key release delivered to the web view: swallow unless the press was forwarded.
    pub fn page_key_release(&mut self, cef_ev: &KeyEvent) -> bool {
        if self.core.modeman.mode == KeyMode::Command {
            self.push_egui_events(keymap::cef_to_egui(cef_ev));
            return true;
        }
        match keymap::from_cef(cef_ev) {
            Some(core_ev) => self.core.modeman.handle_keyrelease(&core_ev),
            None => false,
        }
    }

    /// A key press meant for the chrome (command line). Returns whether a binding consumed it.
    fn chrome_key(&mut self, core_ev: &CoreKeyEvent) -> bool {
        let filtered = self
            .core
            .modeman
            .handle_keypress(core_ev, false, Instant::now());
        self.process_mode_events();
        filtered
    }

    fn push_egui_events(&mut self, events: Vec<egui::Event>) {
        if events.is_empty() {
            return;
        }
        if let Some(g) = &mut self.gfx {
            g.push_events(events);
        }
        self.request_redraw();
    }

    fn process_mode_events(&mut self) {
        loop {
            let events = self.core.modeman.take_events();
            if events.is_empty() {
                break;
            }
            for ev in events {
                match ev {
                    ModeEvent::Execute { command, count } => self.run_command_line(&command, count),
                    ModeEvent::KeystringUpdated { keystring, .. } => {
                        self.state.keystring = keystring
                    }
                    ModeEvent::Entered(mode) => {
                        tracing::debug!("entered {mode}");
                        if mode == KeyMode::Command {
                            self.state.focus_cmdline = true;
                            self.focus_chrome();
                        }
                    }
                    ModeEvent::Left { mode, new_mode } => {
                        tracing::debug!("left {mode} -> {new_mode}");
                        if mode == KeyMode::Command {
                            self.state.cmdline.clear();
                            self.focus_page();
                        }
                        if mode == KeyMode::Insert {
                            self.editable_focused = true; // stay in normal mode until focus moves
                        }
                    }
                    ModeEvent::RegisterKey { mode, key } => {
                        self.state.message = Some(format!(
                            "{mode} {key}: marks and macros are not implemented yet"
                        ));
                    }
                    ModeEvent::Error(e) => self.state.message = Some(e),
                }
            }
        }
        self.state.mode = self.core.modeman.mode;
        self.request_redraw();
    }

    // --- commands --------------------------------------------------------------------------

    fn resolve_variable(url: &str, title: &str, name: &str) -> Result<String, String> {
        let parsed = url::Url::parse(url).map_err(|_| "Current URL is invalid!".to_string());
        let port = |u: &url::Url| u.port().map(|p| p.to_string()).unwrap_or_default();
        Ok(match name {
            "url" | "url:pretty" | "url:yank" => url.to_string(),
            "url:domain" => {
                let u = parsed?;
                format!(
                    "{}://{}{}",
                    u.scheme(),
                    u.host_str().unwrap_or(""),
                    u.port().map(|p| format!(":{p}")).unwrap_or_default()
                )
            }
            "url:auth" => {
                let u = parsed?;
                if u.username().is_empty() {
                    String::new()
                } else {
                    format!("{}:{}@", u.username(), u.password().unwrap_or(""))
                }
            }
            "url:scheme" => parsed?.scheme().to_string(),
            "url:username" => parsed?.username().to_string(),
            "url:password" => parsed?.password().unwrap_or("").to_string(),
            "url:host" => parsed?.host_str().unwrap_or("").to_string(),
            "url:port" => port(&parsed?),
            "url:path" => parsed?.path().to_string(),
            "url:query" => parsed?.query().unwrap_or("").to_string(),
            "title" => title.to_string(),
            "clipboard" | "primary" => clipboard_get().map_err(|e| format!("Clipboard: {e}"))?,
            other => return Err(format!("unknown variable {other}")),
        })
    }

    pub fn run_command_line(&mut self, text: &str, count: Option<usize>) {
        let mode = self.core.modeman.mode;
        let (url, title) = (self.state.url.clone(), self.state.title.clone());
        let parsed = runner::run(
            text,
            count,
            &self.core.registry,
            &self.core.parser_config,
            mode,
            |name| Self::resolve_variable(&url, &title, name),
        );
        let invocations = match parsed {
            Ok(v) => v,
            Err(CommandError::Empty) => return,
            Err(e) => {
                self.error(e.to_string());
                return;
            }
        };
        let names: Vec<String> = invocations
            .iter()
            .filter_map(|i| i.as_ref().ok())
            .map(|i| i.name.clone())
            .collect();
        for inv in invocations {
            match inv {
                Ok(inv) => self.execute(inv),
                Err(e) => self.error(e.to_string()),
            }
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        if runner::records_last_command(&names) {
            self.last_command.insert(mode, (text.to_string(), count));
        }
    }

    fn error(&mut self, msg: String) {
        tracing::warn!("{msg}");
        self.state.message = Some(msg);
        self.request_redraw();
    }

    fn info(&mut self, msg: String) {
        tracing::info!("{msg}");
        self.state.message = Some(msg);
        self.request_redraw();
    }

    fn execute(&mut self, inv: Invocation) {
        let args = &inv.args;
        let count = inv.count;
        let n = count.unwrap_or(1) as i64;
        match inv.name.as_str() {
            "nop" => {}
            "open" => {
                let target = match args.pos(0) {
                    Some(u) => u.to_string(),
                    None => START_PAGE.to_string(),
                };
                let mut url = fuzzy_url(&target);
                if args.flag("secure") {
                    url = url.replacen("http://", "https://", 1);
                }
                if args.flag("tab")
                    || args.flag("bg")
                    || args.flag("window")
                    || args.flag("private")
                {
                    self.info("tabs and windows are not implemented yet; opening here".into());
                }
                self.navigate(&url);
            }
            "home" => self.navigate(START_PAGE),
            "back" => self.eval_js(&format!("history.go(-{n})")),
            "forward" => self.eval_js(&format!("history.go({n})")),
            "reload" => {
                if let Some(b) = &self.browser {
                    if args.flag("force") {
                        b.reload_ignore_cache()
                    } else {
                        b.reload()
                    }
                }
            }
            "stop" => {
                if let Some(b) = &self.browser {
                    b.stop_load();
                }
            }
            "print" => {
                if let Some(h) = self.host() {
                    h.print();
                }
            }
            "devtools" => {
                if let Some(h) = self.host() {
                    h.show_dev_tools(None, None, None, None);
                }
            }
            "view-source" => {
                let url = format!(
                    "view-source:{}",
                    self.state.url.trim_start_matches("view-source:")
                );
                self.navigate(&url);
            }
            "scroll" => {
                let step = 40 * n;
                let (x, y) = match args.pos(0).unwrap_or("") {
                    "up" => (0, -step),
                    "down" => (0, step),
                    "left" => (-step, 0),
                    "right" => (step, 0),
                    "top" => return self.eval_js("window.scrollTo(window.scrollX, 0)"),
                    "bottom" => return self.eval_js("window.scrollTo(window.scrollX, document.documentElement.scrollHeight)"),
                    "page-up" => return self.eval_js(&format!("window.scrollBy(0, -window.innerHeight*{n})")),
                    "page-down" => return self.eval_js(&format!("window.scrollBy(0, window.innerHeight*{n})")),
                    "page-left" => return self.eval_js(&format!("window.scrollBy(-window.innerWidth*{n}, 0)")),
                    "page-right" => return self.eval_js(&format!("window.scrollBy(window.innerWidth*{n}, 0)")),
                    other => return self.error(format!("scroll: Invalid value {other} - expected one of: up, down, left, right, top, bottom, page-up, page-down, page-left, page-right")),
                };
                self.eval_js(&format!("window.scrollBy({x}, {y})"));
            }
            "scroll-px" => {
                let x: i64 = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(0);
                let y: i64 = args.pos(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                self.eval_js(&format!("window.scrollBy({}, {})", x * n, y * n));
            }
            "scroll-page" => {
                let x: f64 = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                let y: f64 = args.pos(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                self.eval_js(&format!(
                    "window.scrollBy(window.innerWidth*{}, window.innerHeight*{})",
                    x * n as f64,
                    y * n as f64
                ));
            }
            "scroll-to-perc" => {
                let perc: f64 = match (count, args.pos(0).and_then(|v| v.parse::<f64>().ok())) {
                    (Some(c), _) => c as f64,
                    (None, Some(p)) => p,
                    (None, None) => 100.0,
                };
                let perc = perc.clamp(0.0, 100.0) / 100.0;
                if args.flag("horizontal") {
                    self.eval_js(&format!("window.scrollTo((document.documentElement.scrollWidth - window.innerWidth)*{perc}, window.scrollY)"));
                } else {
                    self.eval_js(&format!("window.scrollTo(window.scrollX, (document.documentElement.scrollHeight - window.innerHeight)*{perc})"));
                }
            }
            "scroll-to-anchor" => {
                if let Some(name) = args.pos(0) {
                    self.eval_js(&format!("location.hash = {}", js_string(name)));
                }
            }
            "zoom-in" | "zoom-out" | "zoom" => self.zoom(&inv.name, args.pos(0), count),
            "yank" => self.yank(args.pos(0).unwrap_or("url"), args.flag("quiet")),
            "search" => {
                let text = args.pos(0).unwrap_or("").to_string();
                let forward = !args.flag("reverse");
                if let Some(h) = self.host() {
                    if text.is_empty() {
                        h.stop_finding(1);
                        self.last_search = None;
                    } else {
                        h.find(Some(&CefString::from(text.as_str())), forward as i32, 0, 0);
                        self.last_search = Some((text, forward));
                    }
                }
            }
            "search-next" | "search-prev" => {
                if let (Some(h), Some((text, forward))) = (self.host(), self.last_search.clone()) {
                    let forward = if inv.name == "search-next" {
                        forward
                    } else {
                        !forward
                    };
                    for _ in 0..n {
                        h.find(Some(&CefString::from(text.as_str())), forward as i32, 0, 1);
                    }
                }
            }
            "jseval" => {
                let code = args.pos(0).unwrap_or("").to_string();
                self.eval_js(&code);
            }
            "mode-enter" => {
                if let Err(e) = self.core.modeman.mode_enter(args.pos(0).unwrap_or("")) {
                    self.error(e.to_string());
                }
            }
            "mode-leave" => {
                if let Err(e) = self.core.modeman.mode_leave() {
                    self.error(e.to_string());
                }
            }
            "clear-keychain" => self.core.modeman.clear_keychain(),
            "cmd-set-text" => {
                let mut text = args.pos(0).unwrap_or("").to_string();
                if args.flag("space") {
                    text.push(' ');
                }
                if args.flag("append") {
                    text = format!("{}{text}", self.state.cmdline);
                }
                if args.flag("run-on-count") && count.is_some() {
                    self.run_command_line(&text, count);
                    return;
                }
                self.state.cmdline = text;
                self.state.focus_cmdline = true;
                self.core
                    .modeman
                    .enter(KeyMode::Command, "cmd-set-text", false);
            }
            "command-accept" => {
                let text = self.state.cmdline.clone();
                let rapid = args.flag("rapid");
                if !rapid {
                    let _ = self
                        .core
                        .modeman
                        .leave(KeyMode::Command, "command accepted", true);
                }
                self.run_command_line(&text, None);
            }
            "cmd-repeat-last" => {
                if let Some((text, c)) = self.last_command.get(&self.core.modeman.mode).cloned() {
                    self.run_command_line(&text, count.or(c));
                }
            }
            "repeat" => {
                let times: usize = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(1);
                if let Some(cmd) = args.pos(1).map(str::to_string) {
                    for _ in 0..times * count.unwrap_or(1) {
                        self.run_command_line(&cmd, None);
                    }
                }
            }
            "run-with-count" => {
                let c: usize = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(1);
                if let Some(cmd) = args.pos(1).map(str::to_string) {
                    self.run_command_line(&cmd, Some(c * count.unwrap_or(1)));
                }
            }
            "message-info" => self.info(args.pos(0).unwrap_or("").to_string()),
            "message-warning" | "message-error" => {
                self.error(args.pos(0).unwrap_or("").to_string())
            }
            "fullscreen" => {
                if let Some(w) = &self.window {
                    let on = if args.flag("leave") {
                        false
                    } else if args.flag("enter") {
                        true
                    } else {
                        w.fullscreen().is_none()
                    };
                    w.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
                }
            }
            "navigate" => self.navigate_cmd(args.pos(0).unwrap_or(""), n),
            "quit" | "close" | "window-only" => self.quit(),
            "tab-close" => self.info("Not closing the last tab (tabs.last_close = ignore)".into()),
            "undo" | "tab-next" | "tab-prev" | "tab-focus" | "tab-move" | "tab-only"
            | "tab-pin" | "tab-mute" | "tab-clone" | "tab-give" | "tab-take" | "tab-select" => {
                self.info(format!("{}: tabs are not implemented yet", inv.name))
            }
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    fn zoom(&mut self, name: &str, level_arg: Option<&str>, count: Option<usize>) {
        let Some(host) = self.host() else { return };
        let current = (1.2f64.powf(host.zoom_level()) * 100.0).round() as u32;
        let target = match name {
            "zoom-in" => ZOOM_LEVELS
                .iter()
                .copied()
                .find(|l| *l > current)
                .unwrap_or(*ZOOM_LEVELS.last().unwrap()),
            "zoom-out" => ZOOM_LEVELS
                .iter()
                .rev()
                .copied()
                .find(|l| *l < current)
                .unwrap_or(ZOOM_LEVELS[0]),
            _ => match (
                count,
                level_arg.map(|s| s.trim_end_matches('%').parse::<u32>()),
            ) {
                (Some(c), _) => c as u32,
                (None, Some(Ok(l))) => l,
                (None, Some(Err(_))) => {
                    return self.error(format!("zoom: Invalid value {}", level_arg.unwrap_or("")));
                }
                (None, None) => 100,
            },
        };
        let target = target.clamp(1, 1000);
        host.set_zoom_level((target as f64 / 100.0).ln() / 1.2f64.ln());
        self.info(format!("Zoom level: {target}%"));
    }

    fn yank(&mut self, what: &str, quiet: bool) {
        let url = self.state.url.clone();
        let (label, text) = match what {
            "url" | "pretty-url" => ("URL", url.clone()),
            "title" => ("title", self.state.title.clone()),
            "domain" => (
                "domain",
                Self::resolve_variable(&url, "", "url:domain").unwrap_or_default(),
            ),
            "markdown" => ("Markdown link", format!("[{}]({url})", self.state.title)),
            "inline" => ("inline", url.clone()),
            "selection" => return self.error("yank selection: not implemented yet".into()),
            other => return self.error(format!("yank: Invalid value {other}")),
        };
        match clipboard_set(&text) {
            Ok(()) => {
                if !quiet {
                    self.info(format!("Yanked {label} to clipboard: {text}"));
                }
            }
            Err(e) => self.error(format!("Clipboard: {e}")),
        }
    }

    fn navigate_cmd(&mut self, what: &str, n: i64) {
        let Ok(mut u) = url::Url::parse(&self.state.url) else {
            return self.error("Current URL is invalid!".into());
        };
        match what {
            "up" => {
                let mut segments: Vec<String> = u
                    .path_segments()
                    .map(|s| s.map(str::to_string).collect())
                    .unwrap_or_default();
                for _ in 0..n {
                    if segments.last().is_some_and(|s| s.is_empty()) {
                        segments.pop();
                    }
                    segments.pop();
                }
                u.set_query(None);
                u.set_fragment(None);
                let path = if segments.is_empty() {
                    "/".to_string()
                } else {
                    format!("/{}/", segments.join("/"))
                };
                u.set_path(&path);
                self.navigate(u.as_str());
            }
            "strip" => {
                u.set_query(None);
                u.set_fragment(None);
                self.navigate(u.as_str());
            }
            "increment" | "decrement" => {
                let s = u.to_string();
                let Some(m) = s.rfind(|c: char| c.is_ascii_digit()) else {
                    return self.error("No number found in URL!".into());
                };
                let start = s[..=m]
                    .rfind(|c: char| !c.is_ascii_digit())
                    .map_or(0, |i| i + 1);
                let num: i64 = s[start..=m].parse().unwrap_or(0);
                let new = if what == "increment" {
                    num + n
                } else {
                    (num - n).max(0)
                };
                let width = m + 1 - start;
                self.navigate(&format!("{}{:0width$}{}", &s[..start], new, &s[m + 1..]));
            }
            "prev" | "next" => self.error(format!(
                "navigate {what}: not implemented yet (needs page link scan)"
            )),
            other => self.error(format!("navigate: Invalid value {other}")),
        }
    }
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

fn js_string(s: &str) -> String {
    format!("{:?}", s)
}

/// qutebrowser's `url.auto_search = naive` behaviour, with DuckDuckGo as the engine.
pub fn fuzzy_url(input: &str) -> String {
    let input = input.trim();
    if input.contains("://")
        || input.starts_with("about:")
        || input.starts_with("data:")
        || input.starts_with("view-source:")
        || input.starts_with("chrome:")
        || input.starts_with("ermine:")
    {
        input.to_string()
    } else if input.starts_with('/') || input.starts_with("~/") {
        format!(
            "file://{}",
            input.replacen(
                "~/",
                &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                1
            )
        )
    } else if input == "localhost"
        || input.starts_with("localhost:")
        || (input.contains('.') && !input.contains(' '))
    {
        format!("http://{input}")
    } else {
        SEARCH_ENGINE.replace("{}", &urlencode(input))
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn clipboard_get() -> Result<String, String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .map_err(|e| e.to_string())
}

fn clipboard_set(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_string()))
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// CEF client handlers. All run on the CEF UI thread == main thread (external pump).

/// Native event parameter of `on_pre_key_event`; its type differs per platform.
#[cfg(target_os = "macos")]
type OsEvent<'a> = *mut u8;
#[cfg(target_os = "linux")]
type OsEvent<'a> = Option<&'a mut sys::XEvent>;

wrap_client! {
    struct ErmineClient;

    impl Client {
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ErmineKeyboardHandler::new())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(ErmineLifeSpanHandler::new())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(ErmineDisplayHandler::new())
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(ErmineLoadHandler::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(ErmineRequestHandler::new())
        }
    }
}

wrap_keyboard_handler! {
    struct ErmineKeyboardHandler;

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: OsEvent<'_>,
            _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(event) = event else { return 0 };
            // Printable keys arrive as RAWKEYDOWN then CHAR, then KEYUP. The RAWKEYDOWN decides;
            // the verdict is remembered so the matching CHAR is suppressed too.
            thread_local! { static SWALLOW_CHAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
            let ev = event.clone();
            match event.type_ {
                KeyEventType::RAWKEYDOWN | KeyEventType::KEYDOWN => {
                    let consumed = with_shell(|s| s.page_key_press(&ev)).unwrap_or(false);
                    SWALLOW_CHAR.with(|c| c.set(consumed));
                    consumed as i32
                }
                // macOS still delivers the CHAR of a consumed key-down; Linux does not.
                KeyEventType::CHAR => SWALLOW_CHAR.with(|c| c.get()) as i32,
                KeyEventType::KEYUP => with_shell(|s| s.page_key_release(&ev)).unwrap_or(false) as i32,
                _ => 0,
            }
        }
    }
}

wrap_life_span_handler! {
    struct ErmineLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_after_created(&self, _browser: Option<&mut Browser>) {
            send(UserEvent::Browser(BrowserEvent::Created));
        }
        fn do_close(&self, _browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            // Allow the close; the native view will be destroyed and on_before_close follows.
            0
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            tracing::debug!("on_before_close");
            send(UserEvent::Browser(BrowserEvent::Closed));
        }
    }
}

wrap_display_handler! {
    struct ErmineDisplayHandler;

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            send(UserEvent::Browser(BrowserEvent::Title(title)));
        }
        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.map(|f| f.is_main() != 0).unwrap_or(false) {
                let url = url.map(CefString::to_string).unwrap_or_default();
                send(UserEvent::Browser(BrowserEvent::Url(url)));
            }
        }
    }
}

wrap_load_handler! {
    struct ErmineLoadHandler;

    impl LoadHandler {
        fn on_loading_state_change(&self, _browser: Option<&mut Browser>, is_loading: ::std::os::raw::c_int, _can_go_back: ::std::os::raw::c_int, _can_go_forward: ::std::os::raw::c_int) {
            send(UserEvent::Browser(BrowserEvent::Loading { is_loading: is_loading != 0 }));
        }
    }
}

fn cef_str(s: Option<&CefString>) -> String {
    s.map(CefString::to_string).unwrap_or_default()
}

fn userfree(s: &CefStringUserfree) -> String {
    CefString::from(s).to_string()
}

// Request-level hooks. These are the attachment points for the SSO subsystem:
// `resource_request_handler` (per-navigation header injection, Entra PRT cookies),
// `auth_credentials` (Basic/Digest/NTLM prompts), `on_select_client_certificate`
// (smart cards / Keychain identities), `on_certificate_error` (enterprise CA gaps).
wrap_request_handler! {
    struct ErmineRequestHandler;

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            // Only navigations (document loads) get a per-request handler; subresources are
            // left on Chromium's fast path.
            (is_navigation != 0).then(ErmineResourceRequestHandler::new)
        }

        /// Runs on the UI thread. For now credentials come from `ERMINE_TEST_AUTH=user:pass`;
        /// the real implementation queues a prompt and answers the (held) callback later.
        fn auth_credentials(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            is_proxy: ::std::os::raw::c_int,
            host: Option<&CefString>,
            port: ::std::os::raw::c_int,
            realm: Option<&CefString>,
            scheme: Option<&CefString>,
            callback: Option<&mut AuthCallback>,
        ) -> ::std::os::raw::c_int {
            let (host, realm, scheme) = (cef_str(host), cef_str(realm), cef_str(scheme));
            let what = if is_proxy != 0 { "proxy" } else { "server" };
            match (std::env::var("ERMINE_TEST_AUTH"), callback) {
                (Ok(creds), Some(cb)) => {
                    let (user, pass) = creds.split_once(':').unwrap_or((creds.as_str(), ""));
                    send(UserEvent::Browser(BrowserEvent::Message(format!(
                        "auth: {what} {host}:{port} realm={realm:?} scheme={scheme} -> answering as {user}"
                    ))));
                    cb.cont(Some(&CefString::from(user)), Some(&CefString::from(pass)));
                    1
                }
                _ => {
                    send(UserEvent::Browser(BrowserEvent::Message(format!(
                        "auth: {what} {host}:{port} realm={realm:?} scheme={scheme} -> no credentials (set ERMINE_TEST_AUTH)"
                    ))));
                    0
                }
            }
        }

        /// Runs on the UI thread with the identities Chromium found (Keychain / NSS) that match
        /// the server's accepted issuers. Policy for now: `ERMINE_TEST_CLIENT_CERT=<index>` picks
        /// one, otherwise a single candidate is auto-selected, otherwise continue without a cert.
        fn on_select_client_certificate(
            &self,
            _browser: Option<&mut Browser>,
            is_proxy: ::std::os::raw::c_int,
            host: Option<&CefString>,
            port: ::std::os::raw::c_int,
            certificates: Option<&[Option<X509Certificate>]>,
            callback: Option<&mut SelectClientCertificateCallback>,
        ) -> ::std::os::raw::c_int {
            let certs: Vec<X509Certificate> =
                certificates.map(|c| c.iter().flatten().cloned().collect()).unwrap_or_default();
            let what = if is_proxy != 0 { "proxy" } else { "server" };
            let mut lines = Vec::new();
            for (i, cert) in certs.iter().enumerate() {
                let subject = cert.subject().map(|p| userfree(&p.display_name())).unwrap_or_default();
                let issuer = cert.issuer().map(|p| userfree(&p.display_name())).unwrap_or_default();
                lines.push(format!("[{i}] subject={subject:?} issuer={issuer:?}"));
            }
            let pick = std::env::var("ERMINE_TEST_CLIENT_CERT")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .or_else(|| (certs.len() == 1).then_some(0));
            send(UserEvent::Browser(BrowserEvent::Message(format!(
                "client cert: {what} {}:{port} offered {} identit{}: {} -> selecting {:?}",
                cef_str(host),
                certs.len(),
                if certs.len() == 1 { "y" } else { "ies" },
                lines.join(", "),
                pick
            ))));
            let Some(cb) = callback else { return 0 };
            match pick.and_then(|i| certs.get(i).cloned()) {
                Some(mut cert) => cb.select(Some(&mut cert)),
                None => cb.select(None),
            }
            1
        }

        /// `ERMINE_TEST_IGNORE_CERT_ERRORS=1` continues past TLS errors so a local self-signed test
        /// server can exercise the client-certificate path.
        fn on_certificate_error(
            &self,
            _browser: Option<&mut Browser>,
            cert_error: Errorcode,
            request_url: Option<&CefString>,
            _ssl_info: Option<&mut Sslinfo>,
            callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            let ignore = std::env::var_os("ERMINE_TEST_IGNORE_CERT_ERRORS").is_some();
            send(UserEvent::Browser(BrowserEvent::Message(format!(
                "certificate error {:?} for {} -> {}",
                cert_error,
                cef_str(request_url),
                if ignore { "ignored (ERMINE_TEST_IGNORE_CERT_ERRORS)" } else { "blocked" }
            ))));
            match (ignore, callback) {
                (true, Some(cb)) => {
                    cb.cont();
                    1
                }
                _ => 0,
            }
        }
    }
}

// Per-navigation hook. `on_before_resource_load` runs on the IO thread before the request is
// sent, with a mutable `Request`: this is where Entra PRT / device headers get attached.
// For now it adds a marker header so a test server can confirm injection works.
wrap_resource_request_handler! {
    struct ErmineResourceRequestHandler;

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if let Some(req) = request {
                req.set_header_by_name(
                    Some(&CefString::from("X-Ermine-Spike")),
                    Some(&CefString::from("1")),
                    1,
                );
                tracing::debug!("navigation {} {} (header injected)", userfree(&req.method()), userfree(&req.url()));
            }
            ReturnValue::CONTINUE
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Platform glue for parenting the CEF view into the winit window.

#[cfg(target_os = "macos")]
mod platform {
    use cef::{Rect, sys::cef_window_handle_t};
    use objc2_app_kit::NSView;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    fn ns_view(window: &Window) -> *mut NSView {
        match window.window_handle().unwrap().as_raw() {
            RawWindowHandle::AppKit(h) => h.ns_view.as_ptr().cast(),
            _ => unreachable!("non-AppKit handle on macOS"),
        }
    }

    pub fn parent_handle(window: &Window) -> cef_window_handle_t {
        ns_view(window).cast()
    }

    pub fn set_child_bounds(handle: cef_window_handle_t, rect: &Rect) {
        // The winit content view is flipped (origin top-left), so bounds map directly.
        let view: *mut NSView = handle.cast();
        if let Some(view) = unsafe { view.as_ref() } {
            view.setFrame(NSRect::new(
                NSPoint::new(rect.x as f64, rect.y as f64),
                NSSize::new(rect.width as f64, rect.height as f64),
            ));
        }
    }

    pub fn focus_window_view(window: &Window) {
        let view = ns_view(window);
        if let Some(view) = unsafe { view.as_ref() }
            && let Some(ns_window) = view.window()
        {
            ns_window.makeFirstResponder(Some(view));
        }
    }

    /// `BrowserHost::set_focus(1)` already makes the CEF view first responder.
    pub fn focus_child(_handle: cef_window_handle_t) {}
}

#[cfg(target_os = "linux")]
mod platform {
    use cef::{Rect, sys::cef_window_handle_t};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::OnceCell;
    use winit::window::Window;
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConfigureWindowAux, ConnectionExt},
        rust_connection::RustConnection,
    };

    thread_local! {
        static X11: OnceCell<RustConnection> = const { OnceCell::new() };
    }

    fn with_x11<R>(f: impl FnOnce(&RustConnection) -> R) -> Option<R> {
        X11.with(|cell| {
            let conn = match cell.get() {
                Some(c) => c,
                None => {
                    let (conn, _) = x11rb::connect(None).ok()?;
                    let _ = cell.set(conn);
                    cell.get()?
                }
            };
            Some(f(conn))
        })
    }

    pub fn parent_handle(window: &Window) -> cef_window_handle_t {
        match window.window_handle().unwrap().as_raw() {
            RawWindowHandle::Xlib(h) => h.window as cef_window_handle_t,
            RawWindowHandle::Xcb(h) => h.window.get() as cef_window_handle_t,
            other => panic!("CEF windowed mode needs X11 (got {other:?})"),
        }
    }

    pub fn set_child_bounds(handle: cef_window_handle_t, rect: &Rect) {
        let values = ConfigureWindowAux::new()
            .x(rect.x)
            .y(rect.y)
            .width(rect.width.max(1) as u32)
            .height(rect.height.max(1) as u32);
        with_x11(|conn| {
            if let Ok(cookie) = conn.configure_window(handle as u32, &values) {
                let _ = cookie.check();
            }
            let _ = conn.flush();
        });
    }

    /// X keyboard focus stays on the web view: X delivers key events to the focused window's
    /// descendant under the pointer anyway, so chrome input is forwarded from the CEF key hook
    /// instead of moving focus around.
    pub fn focus_window_view(_window: &Window) {}

    /// CEF's `set_focus(1)` is a no-op when it believes it already has focus, which is wrong
    /// after the window manager re-focused our top-level on a click. Do what CefWindowX11
    /// does: give X focus to the innermost child (Chromium's own ozone window).
    pub fn focus_child(handle: cef_window_handle_t) {
        use x11rb::protocol::xproto::InputFocus;
        let mut target = handle as u32;
        with_x11(|conn| {
            for _ in 0..4 {
                let Some(tree) = conn.query_tree(target).ok().and_then(|c| c.reply().ok()) else {
                    break;
                };
                match tree.children.first() {
                    Some(child) => target = *child,
                    None => break,
                }
            }
            if let Ok(cookie) =
                conn.set_input_focus(InputFocus::PARENT, target, x11rb::CURRENT_TIME)
            {
                let _ = cookie.check();
            }
            let _ = conn.flush();
        });
    }
}

/// Linux: libcef (Chromium) registers its X11 event watcher as a GSource on GLib's default main
/// context. With `external_message_pump` nobody iterates that context (cefclient relies on GTK's
/// main loop for it), so the browser never sees mouse or keyboard events. We iterate the context
/// after every pump, and a helper thread polls the context's file descriptors (Chromium's X
/// socket among them) to wake the winit loop when X events arrive.
#[cfg(target_os = "linux")]
mod glib_pump {
    use crate::{UserEvent, send};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};

    struct Shared {
        fds: Mutex<(Vec<libc::pollfd>, u64)>,
        changed: Condvar,
    }

    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

    pub fn init() {
        let shared = Arc::new(Shared {
            fds: Mutex::new((Vec::new(), 0)),
            changed: Condvar::new(),
        });
        if SHARED.set(shared.clone()).is_err() {
            return;
        }
        unsafe {
            glib_sys::g_main_context_acquire(glib_sys::g_main_context_default());
        }
        std::thread::Builder::new()
            .name("glib-poller".into())
            .spawn(move || poller(shared))
            .expect("spawn glib poller");
        iterate();
    }

    /// Dispatch ready GLib sources, then publish the current fd set to the poller.
    pub fn iterate() {
        let Some(shared) = SHARED.get() else { return };
        unsafe {
            let ctx = glib_sys::g_main_context_default();
            let mut dispatched = 0u32;
            while glib_sys::g_main_context_pending(ctx) != 0 {
                glib_sys::g_main_context_iteration(ctx, 0);
                dispatched += 1;
            }
            if dispatched > 0 {
                tracing::trace!("glib: dispatched {dispatched} iterations");
            }
            // prepare + query hands us the fds GLib would poll; iteration() above does the full
            // prepare/query/check/dispatch cycle itself.
            let mut priority = 0;
            glib_sys::g_main_context_prepare(ctx, &mut priority);
            let mut timeout = 0;
            let mut fds: Vec<glib_sys::GPollFD> = vec![std::mem::zeroed(); 16];
            loop {
                let n = glib_sys::g_main_context_query(
                    ctx,
                    priority,
                    &mut timeout,
                    fds.as_mut_ptr(),
                    fds.len() as i32,
                );
                if (n as usize) <= fds.len() {
                    fds.truncate(n.max(0) as usize);
                    break;
                }
                fds.resize(n as usize, std::mem::zeroed());
            }
            let pollfds: Vec<libc::pollfd> = fds
                .iter()
                .map(|f| libc::pollfd {
                    fd: f.fd,
                    events: f.events as i16,
                    revents: 0,
                })
                .collect();
            let mut guard = shared.fds.lock().unwrap();
            if guard.0.len() != pollfds.len() {
                tracing::trace!(
                    "glib: fd set now {:?}",
                    pollfds.iter().map(|f| (f.fd, f.events)).collect::<Vec<_>>()
                );
            }
            guard.0 = pollfds;
            guard.1 += 1;
            shared.changed.notify_all();
        }
    }

    fn poller(shared: Arc<Shared>) {
        let mut seen = 0u64;
        loop {
            let mut fds = {
                let guard = shared.fds.lock().unwrap();
                seen = guard.1;
                guard.0.clone()
            };
            if fds.is_empty() {
                // Nothing to watch yet: wait for the main thread to publish a set.
                let guard = shared.fds.lock().unwrap();
                let _unused = shared.changed.wait_while(guard, |g| g.1 == seen).unwrap();
                continue;
            }
            // Block until a source is ready; the timeout only serves to pick up fd-set changes.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 1000) };
            if ready < 0 {
                tracing::warn!(
                    "glib poller: poll failed: {}",
                    std::io::Error::last_os_error()
                );
            }
            if ready > 0 {
                tracing::trace!(
                    "glib poller: {ready} of {} fds ready (gen {seen}); waking main",
                    fds.len()
                );
                send(UserEvent::CefWork { delay_ms: 0 });
                // Block until the main thread iterated (generation bump) so we don't spin on a
                // level-triggered fd it has not drained yet.
                let guard = shared.fds.lock().unwrap();
                let _unused = shared.changed.wait_while(guard, |g| g.1 == seen).unwrap();
            }
        }
    }
}
