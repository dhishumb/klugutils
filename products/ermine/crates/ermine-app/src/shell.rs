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
use ermine_core::completion::{Completion, Focus, Sources, TabEntry};
use ermine_core::config::{Config, Scope, Value};
use ermine_core::keyparser::ForwardUnboundKeys;
use ermine_core::keyparser::InputConfig;
use ermine_core::keys::{Key, KeyEvent as CoreKeyEvent, KeySequence, Modifiers, Platform};
use ermine_core::modeman::{KeyMode, ModeEvent, ModeManager};
use ermine_core::runner::{self, Invocation};
use ermine_core::urlmatch::UrlPattern;

use crate::history::History;
use crate::session::{self, Session, SessionTab};
use downloads::{DlUpdate, Download};
use ermine_core::hints::WordHinter;
use hints::Hinting;
use urlmarks::Urlmarks;

mod aging;
mod caret;
mod chrome;
mod chromium_check;
mod discard;
mod downloads;
mod extra;
mod fileselect;
mod framemap;
mod frames;
mod hidden;
pub use downloads::DOWNLOAD_ROW_H;
mod hints;
mod linknav;
mod marks;
mod nav;
mod ondemand;
pub mod pages;
mod panes;
mod passwords;
mod permissions;
mod retention;
mod rpc;
mod safety;
mod scripts;
mod search;
mod serp;
mod spawn;
mod urlmarks;
mod viewer;
mod watch;
mod windows;
mod world;
use ermine_core::panes::{Layout, NewPosition, Removed};
use panes::{Tab, tab_private};
use std::collections::VecDeque;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{PendingWindow, WindowSlot};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::ModifiersState,
    window::{Fullscreen, Window, WindowId},
};
use world::{Doc, Eval};

/// Maximum interval between pumps while CEF is active (CEF's reference pump uses 30 fps).
const CEF_HEARTBEAT: Duration = Duration::from_millis(1000 / 30);
/// How long after CEF's last schedule request we keep the heartbeat running.
const CEF_ACTIVE_WINDOW: Duration = Duration::from_secs(1);
/// X11: how often a window that left the keyboard to a covering one looks again
/// (`Shell::yield_if_covered`).
#[cfg(target_os = "linux")]
const YIELD_RECHECK: Duration = Duration::from_millis(500);

/// Chrome layout in logical points.
pub const TABBAR_H: f32 = 26.0;
pub const STATUSBAR_H: f32 = 22.0;

/// Used when `url.start_pages` is empty or invalid.
const FALLBACK_PAGE: &str = "ermine://start";

/// `Shell::completion_cache`.
#[derive(Default)]
struct CompletionCache {
    history: Vec<(String, String)>,
    sessions: Vec<String>,
    bindings: Vec<(String, String, String)>,
    /// URLs the database had for a word (`History::search_older`): the word, and the rows
    /// once they came (None while asked).
    older: Option<(String, Option<HistoryRows>)>,
}

/// `(url, title)` rows of the browsing history.
type HistoryRows = Vec<(String, String)>;

/// Counters reported every 5 s (`RUST_LOG=ermine_perf=debug`, read by `tools/perf.py`).
struct Stats {
    pumps: u32,
    redraws: u32,
    /// CEF events handled (each one syncs the chrome).
    events: u32,
    /// Pumps the pump watch forced; pumps at a deadline CEF gave (past the heartbeat).
    forced: u32,
    deadline: u32,
    /// CEF's pump requests, and those with a delay.
    requests: u32,
    delayed: u32,
    since: Instant,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            pumps: 0,
            redraws: 0,
            events: 0,
            forced: 0,
            deadline: 0,
            requests: 0,
            delayed: 0,
            since: Instant::now(),
        }
    }
}

impl Stats {
    /// `egui` gives the redraws egui asked for: (after a frame, for window events).
    fn report(&mut self, egui: impl FnOnce() -> (u32, u32)) {
        let elapsed = self.since.elapsed();
        if elapsed >= Duration::from_secs(5) {
            let (output, input) = egui();
            tracing::debug!(
                target: "ermine_perf",
                "last {:.1}s: {} cef pumps, {} redraws, {} browser events, egui asked {} + {}; \
                 pumps forced {}, at CEF's deadline {}; CEF asked {} times ({} with a delay)",
                elapsed.as_secs_f32(),
                self.pumps,
                self.redraws,
                self.events,
                output,
                input,
                self.forced,
                self.deadline,
                self.requests,
                self.delayed,
            );
            *self = Self::default();
        }
    }
}

/// Events from CEF handlers, keyed by `Browser::identifier` so they land on the right tab.
#[derive(Debug)]
pub enum BrowserEvent {
    Created {
        id: i32,
    },
    Closed {
        id: i32,
    },
    Title {
        id: i32,
        title: String,
    },
    Url {
        id: i32,
        url: String,
    },
    Loading {
        id: i32,
        is_loading: bool,
    },
    /// A main-frame load failed (CEF's `on_load_error`, not `ERR_ABORTED`).
    LoadError {
        id: i32,
        code: i32,
        text: String,
        url: String,
    },
    /// Something worth showing in the statusbar (auth events, diagnostics).
    Message(String),
    /// Answer to a DevTools `Runtime.evaluate` sent by `eval_js_result`.
    JsResult {
        id: i32,
        message_id: i32,
        success: bool,
        result: String,
    },
    /// CEF's `FindHandler::on_find_result`; `request` is CEF's per-browser find counter.
    Find {
        id: i32,
        request: i32,
        count: i32,
        ordinal: i32,
        final_update: bool,
    },
}

impl BrowserEvent {
    /// The browser the event is about (`Message` has none).
    fn browser_id(&self) -> Option<i32> {
        match self {
            BrowserEvent::Created { id, .. }
            | BrowserEvent::Closed { id, .. }
            | BrowserEvent::Title { id, .. }
            | BrowserEvent::Url { id, .. }
            | BrowserEvent::Loading { id, .. }
            | BrowserEvent::JsResult { id, .. }
            | BrowserEvent::LoadError { id, .. }
            | BrowserEvent::Find { id, .. } => Some(*id),
            BrowserEvent::Message(_) => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Thread-local shell instance and the winit handler that drives it.

/// A closure queued for the shell, run once it is no longer borrowed.
type Deferred = Box<dyn FnOnce(&mut Shell)>;

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<Vec<Deferred>> = const { RefCell::new(Vec::new()) };
}

pub fn install(shell: Shell) {
    SHELL.with(|s| *s.borrow_mut() = Some(shell));
}

/// Take the shell out of its thread-local so it drops at a time of our choosing.
pub fn uninstall() -> Option<Shell> {
    drop(CLIPBOARD.with(|c| c.borrow_mut().take()));
    SHELL.with(|s| s.borrow_mut().take())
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
/// `forced`: the pump watch's own pump (a safety pump, a rescue's heartbeat), not one CEF
/// asked for (`watch.rs`).
fn pump(forced: bool) {
    tracing::trace!(forced, "pump");
    let started = Instant::now();
    watch::set_pump_forced(forced);
    crate::hang::pump_started();
    do_message_loop_work();
    crate::hang::pump_ended();
    watch::set_pump_forced(false);
    let took = started.elapsed();
    #[cfg(target_os = "linux")]
    glib_pump::iterate();
    with_shell(|s| s.after_pump(took, forced));
    drain_deferred();
}

/// Whether winit creates a window with its title bar. macOS: always, and
/// `platform::set_titlebar` hides it, so the window stays a titled, standard one (winit's
/// borderless window has no buttons for a window manager to press and kept only the
/// content rect when the style changed). Elsewhere `decorated`.
fn create_decorated(decorated: bool) -> bool {
    cfg!(target_os = "macos") || decorated
}

fn after(event_loop: &ActiveEventLoop) {
    // A theme change reaches the open `ermine://` pages, whichever path changed the config.
    with_shell(|s| s.push_page_theme());
    // Windows asked for by commands are created here, where the event loop is at hand.
    let pending = with_shell(|s| s.take_pending_windows()).unwrap_or_default();
    // `window.hide_decoration` or `window-top-toggle`: no title bar or frame.
    let decorated = with_shell(|s| s.decorated()).unwrap_or(true);
    let fullscreen = with_shell(|s| s.core.config.get_bool("window.fullscreen")).unwrap_or(false);
    for p in pending {
        let mut attrs = Window::default_attributes()
            .with_title("Ermine")
            .with_decorations(create_decorated(decorated))
            .with_visible(!crate::test_invisible())
            .with_active(!crate::test_background())
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 800.0))
            .with_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
        // A restored window goes back where it was (session geometry).
        if let Some(g) = p.geometry {
            attrs = attrs.with_inner_size(winit::dpi::LogicalSize::new(g.width, g.height));
            if windows::on_screen(event_loop.available_monitors(), g) {
                attrs = attrs.with_position(winit::dpi::LogicalPosition::new(g.x, g.y));
            }
        }
        match event_loop.create_window(attrs) {
            Ok(window) => {
                let window = Arc::new(window);
                #[cfg(target_os = "macos")]
                platform::set_titlebar(&window, decorated);
                #[cfg(target_os = "linux")]
                with_shell(|s| s.note_appeared(&window));
                let gfx = ui::Gfx::new(window.clone());
                with_shell(|s| s.add_window(window, gfx, p));
                drain_deferred();
            }
            Err(e) => tracing::error!("creating a window failed: {e}"),
        }
    }
    crate::hang::beat();
    // A pump is due for the heartbeat, for CEF's own deadline, or for the pump watch (a
    // safety pump). It is forced when CEF did not ask for it (`watch.rs`).
    let (exit, pump_now, forced, next) = with_shell(|s| {
        let now = Instant::now();
        s.watch_tick(now);
        let beat = s.next_cef_work.is_some_and(|t| t <= now);
        let due = s.cef_deadline_due(now);
        let asked = due || (beat && !s.watch.heartbeat_forced);
        let safety = std::mem::take(&mut s.watch.pump_now);
        if due && !beat {
            s.stats.deadline += 1;
        } else if !asked && (beat || safety) {
            s.stats.forced += 1;
        }
        (
            s.should_exit,
            beat || asked || safety,
            !asked,
            s.next_cef_work,
        )
    })
    .unwrap_or((true, false, false, None));
    if exit {
        event_loop.exit();
        return;
    }
    if pump_now {
        pump(forced);
    }
    let next = with_shell(|s| {
        s.watch_after_loop();
        s.arm_sweep();
        s.next_wakeup()
    })
    .flatten()
    .or(next);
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
            pump(false);
        }
        drain_deferred();
        after(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        with_shell(|s| s.window_event(id, event));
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
    pub config: Config,
    /// Problems found while loading config files, shown once the window exists.
    pub config_warnings: Vec<String>,
    /// The chrome's colours (`colors.theme` and `colors.*`), resolved by `apply_config`.
    pub palette: ui::Palette,
    /// `apply_config` changed the `ermine://` pages' theme style; `after` pushes it into
    /// the open pages (`push_page_theme`) once the event is handled.
    pub page_theme_changed: bool,
}

impl Core {
    fn new() -> Self {
        let mut core = Self {
            modeman: ModeManager::new(InputConfig::with_defaults()),
            registry: {
                let mut r = builtin_commands();
                for name in NOT_IMPLEMENTED {
                    if let Some(mut spec) = r.unregister(name) {
                        spec.not_implemented = true;
                        r.register(spec);
                    }
                }
                r
            },
            parser_config: ParserConfig::default(),
            config: Config::new(),
            config_warnings: Vec::new(),
            palette: ui::Palette::default(),
            page_theme_changed: false,
        };
        core.load_config_files(None);
        core
    }

    /// Read `config.toml` then `autoconfig.toml` from the home directory (or one explicit
    /// file) into a fresh `Config`, keeping warnings for the statusbar.
    fn load_config_files(&mut self, only: Option<&std::path::Path>) {
        let dir = crate::ermine_dir();
        let files: Vec<std::path::PathBuf> = match only {
            Some(p) => vec![p.to_path_buf()],
            None => vec![dir.join("config.toml"), dir.join("autoconfig.toml")],
        };
        let mut config = Config::new();
        let mut warnings = Vec::new();
        for path in files {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            let scope = if file_name(&path) == "autoconfig.toml" || only.is_some() {
                Scope::Auto
            } else {
                Scope::File
            };
            match config.load_toml(&text, scope) {
                Ok(w) => {
                    warnings.extend(w.into_iter().map(|w| format!("{}: {w}", file_name(&path))))
                }
                Err(e) => warnings.push(format!("{}: {e}", file_name(&path))),
            }
            tracing::info!("loaded {}", path.display());
        }
        // A binding to a command 1.0.0 removed (`tile-*`) would only say so when pressed.
        // Unknown commands are left alone: startup scripts register theirs over RPC later.
        let parser = ParserConfig {
            aliases: config.get_aliases().into_iter().collect(),
            ..ParserConfig::default()
        };
        warnings.extend(
            ermine_core::check::binding_problems(&config, &self.registry, &parser)
                .into_iter()
                .filter(|(kind, _)| *kind == ermine_core::check::Kind::Removed)
                .map(|(_, w)| w),
        );
        self.config = config;
        self.config_warnings = warnings;
        self.apply_config();
    }

    /// Push the input-related settings into the key parser and the command parser.
    fn apply_config(&mut self) {
        let cfg = &self.config;
        crate::auth::sync(cfg);
        crate::entra::sync(cfg);
        crate::hardening::sync_jit(cfg);
        crate::site_settings::sync(cfg);
        crate::tracking::sync(cfg);
        crate::safety::sync(cfg);
        fileselect::sync(cfg);
        crate::spellcheck::sync(cfg);
        self.palette = ui::Palette::from_config(cfg);
        if pages::sync_theme(cfg) {
            self.page_theme_changed = true;
        }
        crate::cookies::configure(
            cfg.get_str_list("auth.cookies.persist_session")
                .iter()
                .filter_map(|p| match UrlPattern::parse(p) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        tracing::warn!("auth.cookies.persist_session: {p}: {e}");
                        None
                    }
                })
                .collect(),
        );
        let mut input = InputConfig::with_defaults();
        // CEF reports Cmd and Ctrl distinctly; the Qt-era macOS swap must not be applied.
        input.platform = Platform::Other;
        input.match_counts = cfg.get_bool("input.match_counts");
        input.partial_timeout = cfg.get_int("input.partial_timeout").max(0) as u64;
        input.keyhint_delay = cfg.get_int("keyhint.delay").max(0) as u64;
        input.forward_unbound_keys = match cfg.get_string("input.forward_unbound_keys").as_str() {
            "all" => ForwardUnboundKeys::All,
            "none" => ForwardUnboundKeys::None,
            _ => ForwardUnboundKeys::Auto,
        };
        if let Value::Dict(mappings) = cfg.get("bindings.key_mappings") {
            input.key_mappings.clear();
            for (from, to) in mappings {
                match (
                    KeySequence::parse(&from),
                    KeySequence::parse(to.as_str().unwrap_or("")),
                ) {
                    (Ok(a), Ok(b)) => {
                        input.key_mappings.insert(a, b);
                    }
                    _ => tracing::warn!("bindings.key_mappings: invalid mapping {from} -> {to}"),
                }
            }
        }
        for (mode, key, command) in cfg.user_bindings() {
            match KeySequence::parse(&key) {
                Ok(seq) => input.bind(&mode, seq, &command),
                Err(e) => tracing::warn!("bindings.commands.{mode}: {key}: {e}"),
            }
        }
        self.modeman.set_config(input);
        self.parser_config.aliases = match cfg.get("aliases") {
            Value::Dict(d) => d
                .into_iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k, v.to_string())))
                .collect(),
            _ => Default::default(),
        };
        self.parser_config.use_best_match = cfg.get_bool("completion.use_best_match");
    }
}

/// qutebrowser commands Ermine does not implement yet: kept registered (so `:help` and
/// the error message know them) but hidden from completion.
const NOT_IMPLEMENTED: &[&str] = &[
    "config-write-py",
    "debug-all-objects",
    "debug-cache-stats",
    "debug-clear-ssl-errors",
    "debug-console",
    "debug-crash",
    "debug-dump-history",
    "debug-dump-page",
    "debug-keytester",
    "debug-log-capacity",
    "debug-log-filter",
    "debug-pyeval",
    "debug-set-fake-clipboard",
    "debug-trace",
    "debug-webaction",
    "process",
];

fn scope_of(temp: bool) -> Scope {
    if temp { Scope::Temp } else { Scope::Auto }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One pane: a CEF browser in its own native child view. A tab (`panes::Tab`, the core's
/// `Tab<Pane>`) holds one or more; only the current tab's panes are visible, the others
/// stay parented but hidden, so switching is a show/hide, not a reload. A pane whose
/// browser was asked to close leaves its tab at once and waits in `Shell::closing_panes`
/// for `on_before_close`: its native view may be detached or gone, so nothing may show,
/// lay out or focus it again.
///
/// A pane has two ids. `pane_id` is its own (`ermine_core::panes::next_pane_id`), kept for
/// its whole life: RPC names panes by it. `id` is its current browser's id, which CEF
/// events carry and `locate` routes by. A discarded pane (`discard.rs`) has no browser and
/// a placeholder `id` no browser can have (`-pane_id`); showing it again gives it a new
/// browser and that browser's id.
pub struct Pane {
    browser: Option<Browser>,
    id: i32,
    pane_id: u64,
    /// When the pane was last in its window's current tab (`discard.rs`).
    last_used: Instant,
    /// The page has camera, microphone or screen access (`on_media_access_change`).
    capturing: bool,
    /// The discard probe found media playing or form input; not asked again before this.
    busy_until: Option<Instant>,
    title: String,
    url: String,
    /// CEF reported a URL for this pane's browser. The first report is a visit even when
    /// it is the URL the pane was created with (`url` is set before the page loads).
    url_reported: bool,
    loading: bool,
    muted: bool,
    /// The user's name for the pane (`pane-rename`).
    name: Option<String>,
    /// Input mode the pane was in when the focus left it (`tabs.mode_on_change`).
    saved_mode: Option<KeyMode>,
    /// Keeps the DevTools observer alive once JavaScript results were needed in this tab.
    devtools: Option<Registration>,
    /// DevTools identifiers of the page scripts (greasemonkey, user stylesheets) installed.
    page_scripts: Vec<String>,
    /// Bumped by every `reinstall_page_scripts`: an identifier from an earlier install
    /// that arrives after it is removed at once, not kept (`scripts.rs`).
    scripts_gen: u32,
    /// The DevTools sessions of its cross-site frames and their page scripts (`frames.rs`).
    frames: Vec<frames::FrameSession>,
    /// Ermine's world in its documents (`world.rs`).
    worlds: world::Worlds,
    /// The fingerprinting levels (`content.fingerprinting`) of the script installed for
    /// the documents it loads next, None without one (`scripts.rs`).
    fp_next: Option<ermine_core::fingerprint::Plan>,
    /// The same for the document it shows: `fp_next` when its load started.
    fp_doc: Option<ermine_core::fingerprint::Plan>,
    /// The pane is private: what its tab shares (`Private`). Every pane of a tab has the
    /// same one, or none (`panes.rs`, `tab_private`).
    private: Option<Rc<Private>>,
}

/// What makes a tab private: an in-memory CEF request context (cookies and storage that
/// no other tab sees and that go when the last pane using it closes) and a fingerprinting
/// key of its own. Shared by the tab's panes, the pop-ups they open and the tabs opened
/// from their links.
pub struct Private {
    context: RequestContext,
    fp_key: [u32; 4],
}

/// A popup CEF is creating as a child view of window `window` (`Shell::popup_parent`).
struct PendingPopup {
    opener: i32,
    popup_id: i32,
    window: WindowId,
    url: String,
    background: bool,
}

/// What `eval_js_result` calls with the value of the expression.
type JsCallback = Box<dyn FnOnce(&mut Shell, Result<serde_json::Value, String>)>;

/// A DevTools call waiting for its answer (`Shell::pending_js`): the browser it went to
/// (failed when it closes: `fail_pending_js`), when it was sent (failed after
/// `watch::JS_TIMEOUT`), and who waits.
struct PendingJs {
    browser: i32,
    since: Instant,
    callback: JsCallback,
}

/// CEF callback objects are thread-safe by contract (`cont`/`cancel` may be called from any
/// thread) but hold raw pointers; this lets a prompt raised on CEF's IO thread carry its
/// callback to the main thread.
pub struct ThreadSafe<T>(pub T);
unsafe impl<T> Send for ThreadSafe<T> {}

/// Work for the shell sent from another thread (`UserEvent::Call`).
pub struct ShellCall(pub Box<dyn FnOnce(&mut Shell) + Send>);

impl std::fmt::Debug for ShellCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ShellCall")
    }
}

/// URLs the OS asked to open (macOS open events: a link clicked in another app, an HTML
/// file from Finder). The launch event comes before the window and CEF are ready, so they
/// wait here for `open_initial_tab` instead of racing it through the event queue.
static EXTERNAL_URLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn open_external(urls: Vec<String>) {
    EXTERNAL_URLS.lock().unwrap().extend(urls);
    call_on_main(|s| s.open_external_urls());
}

/// macOS: the reopen event (Dock, Finder, `open -a` while Ermine runs; a hidden start only).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn reopened() {
    call_on_main(|s| s.reopened());
}

/// Run `f` on the main thread with the shell, from any thread.
pub fn call_on_main(f: impl FnOnce(&mut Shell) + Send + 'static) {
    send(UserEvent::Call(ShellCall(Box::new(f))));
}

/// Answers a yes/no prompt.
pub type YesNoAnswer = Box<dyn FnOnce(&mut Shell, bool) + Send>;

/// Answers a text prompt; `None` when it was cancelled.
pub type TextAnswer = Box<dyn FnOnce(&mut Shell, Option<String>) + Send>;

/// Answers a user and password prompt; `None` when it was cancelled.
pub type UserPassAnswer = Box<dyn FnOnce(&mut Shell, Option<(String, String)>) + Send>;

/// Answers a choice prompt with the picked index; `None` when it was cancelled.
pub type ChoiceAnswer = Box<dyn FnOnce(&mut Shell, Option<usize>) + Send>;

/// Completion panel suggestions of a text prompt: (category name, items).
pub type Suggestions = (String, Vec<ermine_core::completion::Item>);

/// What a prompt asks for and what to do with the answer. Answer closures run on the main
/// thread with the shell borrowed, after the prompt has been removed.
pub enum PromptKind {
    YesNo {
        default_yes: bool,
        on_answer: YesNoAnswer,
    },
    Alert {
        on_close: Box<dyn FnOnce(&mut Shell) + Send>,
    },
    Text {
        default: String,
        /// Suggestions listed in the completion panel, filtered as the answer is typed
        /// (category name, items); Tab/Up/Down pick one.
        suggest: Option<Suggestions>,
        on_answer: TextAnswer,
    },
    UserPass {
        username: Option<String>,
        on_answer: UserPassAnswer,
    },
    Choice {
        items: Vec<String>,
        selected: usize,
        on_answer: ChoiceAnswer,
    },
    /// `:bookmark-jump`: the picker (its keys go to `jump_key`), and where what it picks
    /// opens besides Shift's new tab (`-b`, `-w`).
    Jump {
        picker: Box<ermine_core::bookmark_jump::Picker>,
        bg: bool,
        window: bool,
    },
}

pub struct Prompt {
    pub title: String,
    pub kind: PromptKind,
}

impl std::fmt::Debug for Prompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Prompt({:?})", self.title)
    }
}

enum PromptAnswer {
    Cancel,
    Bool(bool),
    Text(String),
    Index(usize),
}

impl Prompt {
    fn mode(&self) -> KeyMode {
        match self.kind {
            PromptKind::YesNo { .. } | PromptKind::Alert { .. } => KeyMode::Yesno,
            _ => KeyMode::Prompt,
        }
    }
}

/// Command lines of a macro: (line, count).
type MacroLines = Vec<(String, Option<usize>)>;

pub struct Shell {
    window: Option<Arc<Window>>,
    gfx: Option<ui::Gfx>,
    tabs: Vec<Tab>,
    current: usize,
    /// Pane id of the previously focused tab's focused pane (`tab-focus last`).
    last_tab: Option<u64>,
    /// The tabs the focus left, for `tab-focus stack-prev`/`stack-next` (per window).
    focus_stack: ermine_core::focusstack::FocusStack<u64>,
    /// Closed tabs and panes, most recent last (`undo`): `tabs.undo_stack_size`, at most
    /// `UNDO_HARD_CAP`, each for a day (`ermine_core::aging`).
    closed_tabs: ermine_core::aging::AgedList<SessionTab>,
    /// Panes whose browsers are closing (see `Pane`), until `on_before_close`.
    closing_panes: Vec<Pane>,
    /// `tab-close --prev/--opposite`: select the tab before the closed one instead of after.
    select_prev_on_close: bool,
    /// Popups `on_before_popup` let CEF create, until `on_after_created` (any window).
    pending_popups: Vec<PendingPopup>,
    /// `:later` queue: command lines to run once their time comes.
    delayed: Vec<(Instant, String)>,
    /// Calls to make once their time comes (`call_after`).
    timers: Vec<(Instant, Deferred)>,
    /// Process start, for the startup budget log lines.
    started: Instant,
    first_frame_logged: bool,
    /// The first tab (or the restored session) opened: until then a quit saves no session,
    /// since an empty one would replace the one waiting to be restored.
    initial_tabs_opened: bool,
    /// The next start restores this run's tabs (`:restart`, an upgrade's `_upgrade`
    /// session): a quit leaves the session cookies for it (`cookies::at_quit`).
    restore_next: bool,
    /// X11: top-levels that left the keyboard to a window covering them
    /// (`yield_if_covered`), re-checked until uncovered.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    keyboard_yielded: Vec<u32>,
    /// X11: when each top-level appeared, and which fullscreen covers it asked since
    /// (`handle_covered`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    appearances: crate::cover::Appearances,
    /// A frame is being drawn: what changes now is in it, so no further redraw is asked.
    painting: bool,
    /// The completion menu for the current command line, in command mode.
    completion: Option<Completion>,
    /// What the completion draws from that does not change while the command line is
    /// open (history most recent first, sessions, bindings): built on the first edit and
    /// dropped when command mode ends, instead of copied, sorted and re-read every key.
    completion_cache: Option<CompletionCache>,
    /// The active text prompt's suggestions filtered by what was typed (`PromptKind::Text`
    /// with `suggest`).
    prompt_completion: Option<Completion>,
    /// Commands accepted this session, oldest first (`completion-item-focus --history`):
    /// `completion.cmd_history_max_items`, at most `CMD_HISTORY_HARD_CAP`; never let go
    /// for age (the user typed it, and it is in memory only).
    cmd_history: ermine_core::aging::AgedList<String>,
    /// Position while browsing `cmd_history` with Up/Down, and the text typed before.
    history_pos: Option<(usize, String)>,
    /// `completion.show = auto`: the menu appears only after the first focus command.
    completion_requested: bool,
    /// The key hint's level while it is shown (`keyhint::level`), and its page.
    keyhint_level: Option<ermine_core::keyhint::Level>,
    keyhint_page: usize,
    /// `:keys` as the drill-down, while the command line holds `keys ...`.
    keys_view: Option<chrome::KeysView>,
    history: History,
    /// Prompts waiting behind the active one (qutebrowser's PromptQueue).
    prompts: VecDeque<Prompt>,
    active_prompt: Option<Prompt>,
    /// `prompt-accept --save` is running: a permission prompt keeps its answer.
    prompt_save: bool,
    /// Name `:session-save` without arguments writes to (`session.default_name`, or the
    /// session last loaded without `--temp`).
    current_session: Option<String>,
    cef_ready: bool,
    next_cef_work: Option<Instant>,
    cef_active_until: Instant,
    /// The pump watch: safety pumps, engine probes, stall reports, the crash-recovery
    /// session (`watch.rs`).
    watch: watch::PumpWatch,
    /// Renderers CEF reported unresponsive, by browser id, with the callback that waits or
    /// ends them (`renderer_unresponsive`).
    unresponsive: HashMap<i32, UnresponsiveProcessCallback>,
    /// `window-top-toggle` hid the title bar and the tab bar: the `tabs.show` override
    /// (`:set -t`) it replaced, to put back.
    top_hidden: Option<Option<Value>>,
    stats: Stats,
    pub state: ui::ChromeState,
    quitting: bool,
    /// The URL `page_closed` last reopened, since when and how often: a page that closes
    /// itself on load is reopened three times in 10 s, not in a loop.
    page_close_kept: Option<(String, Instant, u32)>,
    /// When a key last reached `page_key_press`: a page closing itself right after one
    /// (Escape) is reopened however often, see `page_closed`.
    last_page_key: Option<Instant>,
    /// A bare Escape went on to the page (`ModeManager::escape_reaches_page`): which pane
    /// and when, for `page_key_unhandled`.
    escape_to_page: Option<(i32, Instant)>,
    /// Set by `quit`: if CEF has not reported the browser closed by then, exit anyway.
    quit_deadline: Option<Instant>,
    should_exit: bool,
    core: Core,
    winit_modifiers: ModifiersState,
    /// Whether the last key event reported an editable element focused (for insert auto-enter).
    editable_focused: bool,
    last_command: HashMap<KeyMode, (String, Option<usize>)>,
    /// The search on the page (`search`, `/`, `?`), for `n`/`N` and the find results.
    search: Option<search::Search>,
    next_search_waiter: u64,
    /// The command line was accepted (`command-accept`), not abandoned: read when command
    /// mode is left, where an abandoned `/` line clears its highlights.
    cmdline_accepted: bool,
    /// Command mode was entered from caret mode: a search typed there returns to caret
    /// mode at the match.
    cmdline_from_caret: bool,
    /// The hint the caret target fired: caret mode starts at its text (in the page, or
    /// in a frame of another site's session).
    caret_hint: Option<(Doc, u32)>,
    /// Where caret mode runs: the page, or a frame's document of another origin.
    caret_target: caret::CaretTarget,
    /// Counts caret mode entries and exits: a frame search answering late is dropped.
    caret_gen: u64,
    /// `caret.js` is installed in the page's document (its `enable` answered there): a
    /// key sends only its call (`caret::Shell::caret_js`).
    caret_installed: bool,
    /// The running hint session, if any.
    hinting: Option<Hinting>,
    /// The hints of the last session in frames of other sites.
    hint_frames: hints::HintFrames,
    /// The pane whose page last put up a link highlight (`link-select`), for Escape to
    /// take it down (`linknav.rs`).
    link_nav: Option<i32>,
    /// Quickmarks and bookmarks (`~/.ermine/quickmarks`, `~/.ermine/bookmarks/urls`).
    urlmarks: Urlmarks,
    /// Downloads in list order (`download-*` counts are 1-based indexes into it).
    downloads: Vec<Download>,
    /// `downloads.location.remember`: the directory of the last chosen destination.
    download_dir_remembered: Option<std::path::PathBuf>,
    /// `:download --dest` destinations by URL, consumed by `on_before_download`.
    /// Kept a day at most and 64 at once (`ermine_core::aging`): a download that never
    /// starts must not leave its entry for good.
    pending_dests: ermine_core::aging::AgedMap<String, std::path::PathBuf>,
    /// The downloads bar's height and hidden count last logged (`downloads bar:`).
    downloads_logged: (f32, usize),
    /// Next `downloads.remove_finished` sweep.
    downloads_cleanup: Option<Instant>,
    /// The last `:spawn --output` (last shown, command line, stdout, stderr) for
    /// `ermine://spawn-output`; released a day after it was last shown.
    spawn_output: Option<(std::cell::Cell<Instant>, String, String, String)>,
    /// RPC connections by id (`crate::rpc`) and their event subscriptions.
    rpc_conns: HashMap<u64, rpc::RpcConn>,
    /// Message capture stack: `command.run` collects what a command says.
    rpc_capture: Vec<Vec<(String, String)>>,
    /// Scroll marks (`set-mark`/`jump-mark`); global marks keyed by their letter, local
    /// ones by `url\nkey`. `MAX_MARKS` at most (the least recently used go); never let go
    /// for age.
    marks: ermine_core::aging::AgedMap<String, marks::Mark>,
    /// A mark jump waiting for the page it navigated to.
    pending_mark: Option<(f64, f64)>,
    /// `macro-record` in progress: register and the command lines so far.
    macro_recording: Option<(String, MacroLines)>,
    /// Recorded macros by register: `MAX_MACROS` at most; never let go for age.
    macros: ermine_core::aging::AgedMap<String, MacroLines>,
    /// Count given to `macro-run` while it waits for the register key.
    macro_pending_count: Option<usize>,
    /// Periodic session autosave (`auto_save.interval`).
    last_autosave: Instant,
    autosave_text: String,
    /// Remote invocations sent while the current `command.run` ran: `(conn, request id)`.
    rpc_inflight: Vec<(u64, u64)>,
    /// `command.run` requests waiting for remote commands to answer.
    rpc_waiters: Vec<rpc::RpcWaiter>,
    /// The bundled ermine-extras when it starts on first use (`ondemand.rs`).
    extras: Option<ondemand::Extras>,
    /// Id of the active window (`tab-give`, `:tabs` page); `others` holds the rest.
    win_id: u32,
    next_win_id: u32,
    others: Vec<WindowSlot>,
    pending_windows: Vec<PendingWindow>,
    /// The active window's tabs are closing; drop it once they are gone.
    window_closing: bool,
    /// The greasemonkey bundle (None when no scripts) and the user stylesheet CSS.
    greasemonkey: Option<String>,
    user_css: Option<String>,
    /// The fingerprinting key of this run's normal tabs (a private tab has its own,
    /// `Private`), and the levels last installed (`scripts.rs`).
    fp_key: [u32; 4],
    fp_plan: Option<ermine_core::fingerprint::Plan>,
    /// `hints.dictionary` contents, keyed by path.
    word_hinter: Option<(String, WordHinter)>,
    /// DevTools calls waiting for their result, by message id, with the browser they went
    /// to (failed when it closes: `fail_pending_js`).
    pending_js: HashMap<i32, PendingJs>,
    next_js_id: i32,
    /// Ermine's world asked for in a document, with the calls that wait for it
    /// (`world.rs`).
    world_waiting: world::WorldWaiting,
    /// The `frame-focus` on its way and the calls waiting for it (`framemap.rs`).
    focus_moves: framemap::FocusTurns,
    /// Next discard check (`discard.rs`); None while there is nothing to discard.
    discard_at: Option<Instant>,
    /// The system reported memory pressure and it has not eased yet.
    memory_pressure: bool,
    /// A session is being opened: its background tabs stay discarded even while one of
    /// them is momentarily the current tab (`relayout` wakes nothing).
    restoring: bool,
    /// The Chromium update alert (`chromium_check.rs`); the shell's, not a window's.
    chromium_check: chromium_check::ChromiumCheck,
    /// The one-day sweep's clock (`aging.rs`, `ermine_core::aging`).
    sweep: ermine_core::aging::Sweep,
    /// RPC `search.results`: the hidden results pages (one at a time, plus those closing),
    /// the overviews kept for a late `search.summary`, and the last search's id
    /// (`serp.rs`; the shell's, not a window's).
    serps: Vec<serp::Serp>,
    serps_done: Vec<serp::SerpDone>,
    next_serp: u64,
    /// `ermine --hidden`: hidden until promoted, and the idle clock (`hidden.rs`).
    hidden: ermine_core::hidden::Hidden,
    /// What the first tabs open (`open_initial_tab`): set by a promotion, else the
    /// command line's.
    launch: Option<hidden::Launch>,
    /// RPC requests that came before Chromium was ready and wait for it (`hidden.rs`).
    rpc_parked: Vec<hidden::Parked>,
    /// `content.retention.*`: the open/closed clock, the wipe timer and the wipes
    /// (`retention.rs`); the shell's, not a window's.
    retention: retention::Retention,
    /// Phishing and malware warnings (`safety.rs`); the shell's, not a window's.
    safety: safety::Safety,
    /// Saved logins (`passwords.rs`); the shell's, not a window's.
    passwords: passwords::Passwords,
}

impl Shell {
    pub fn new() -> Self {
        Self {
            window: None,
            gfx: None,
            tabs: Vec::new(),
            current: 0,
            last_tab: None,
            focus_stack: ermine_core::focusstack::FocusStack::new(10),
            closed_tabs: ermine_core::aging::AgedList::new(UNDO_HARD_CAP),
            closing_panes: Vec::new(),
            select_prev_on_close: false,
            pending_popups: Vec::new(),
            delayed: Vec::new(),
            timers: Vec::new(),
            started: Instant::now(),
            first_frame_logged: false,
            initial_tabs_opened: false,
            restore_next: false,
            keyboard_yielded: Vec::new(),
            appearances: Default::default(),
            painting: false,
            completion: None,
            completion_cache: None,
            prompt_completion: None,
            cmd_history: new_cmd_history(),
            history_pos: None,
            completion_requested: false,
            keyhint_level: None,
            keyhint_page: 0,
            keys_view: None,
            history: History::open(),
            prompts: VecDeque::new(),
            active_prompt: None,
            prompt_save: false,
            current_session: None,
            cef_ready: false,
            next_cef_work: None,
            cef_active_until: Instant::now(),
            watch: Default::default(),
            unresponsive: HashMap::new(),
            top_hidden: None,
            stats: Stats::default(),
            state: ui::ChromeState::default(),
            quitting: false,
            page_close_kept: None,
            last_page_key: None,
            escape_to_page: None,
            quit_deadline: None,
            should_exit: false,
            core: Core::new(),
            winit_modifiers: ModifiersState::empty(),
            editable_focused: false,
            last_command: HashMap::new(),
            search: None,
            next_search_waiter: 0,
            cmdline_accepted: false,
            cmdline_from_caret: false,
            caret_hint: None,
            hint_frames: Default::default(),
            link_nav: None,
            caret_target: caret::CaretTarget::Page,
            caret_gen: 0,
            caret_installed: false,
            hinting: None,
            word_hinter: None,
            urlmarks: Urlmarks::load(),
            downloads: Vec::new(),
            download_dir_remembered: None,
            pending_dests: ermine_core::aging::AgedMap::new(64),
            downloads_logged: (0.0, 0),
            downloads_cleanup: None,
            spawn_output: None,
            rpc_conns: HashMap::new(),
            rpc_capture: Vec::new(),
            marks: new_marks(),
            pending_mark: None,
            macro_recording: None,
            macros: new_macros(),
            macro_pending_count: None,
            last_autosave: Instant::now(),
            autosave_text: String::new(),
            rpc_inflight: Vec::new(),
            rpc_waiters: Vec::new(),
            extras: None,
            greasemonkey: None,
            user_css: None,
            fp_key: ermine_core::fingerprint::key_from_hex(&urlmarks::new_token()),
            fp_plan: None,
            win_id: 1,
            next_win_id: 1,
            others: Vec::new(),
            pending_windows: Vec::new(),
            window_closing: false,
            pending_js: HashMap::new(),
            next_js_id: 0,
            world_waiting: HashMap::new(),
            focus_moves: Default::default(),
            discard_at: None,
            memory_pressure: false,
            restoring: false,
            serps: Vec::new(),
            serps_done: Vec::new(),
            next_serp: 0,
            hidden: ermine_core::hidden::Hidden::new(
                crate::hidden_start(),
                ermine_core::hidden::idle_from(
                    std::env::var("ERMINE_HIDDEN_IDLE_SECS").ok().as_deref(),
                ),
                Instant::now(),
            ),
            launch: None,
            rpc_parked: Vec::new(),
            chromium_check: Default::default(),
            sweep: Default::default(),
            retention: Default::default(),
            safety: Default::default(),
            passwords: Default::default(),
        }
    }

    // --- event loop plumbing -------------------------------------------------------------

    /// After a CEF pump that took `took` (`forced`: the pump watch's own).
    fn after_pump(&mut self, took: Duration, forced: bool) {
        self.next_cef_work = None;
        self.stats.pumps += 1;
        self.watch_pumped(forced);
        self.report_stats();
        // A pump that ran for longer than a heartbeat found work, and CEF does not ask
        // again for work it already has queued: without this, a pump busy past the active
        // window (a 20 MB DevTools message takes seconds) ended the heartbeat with work
        // left over, and CEF stopped for good.
        if took > CEF_HEARTBEAT {
            if took > CEF_ACTIVE_WINDOW / 4 {
                tracing::debug!(ms = took.as_millis() as u64, "long CEF pump");
            }
            self.cef_active_until = Instant::now() + CEF_ACTIVE_WINDOW;
        }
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
            self.delayed.iter().map(|d| d.0).min(),
            self.timers.iter().map(|d| d.0).min(),
            self.downloads_cleanup_deadline(),
            self.autosave_deadline(),
            self.tabbar_deadline(),
            self.redraw_deadline(),
            self.search_deadline(),
            self.extras_deadline(),
            self.discard_at,
            self.chromium_check_deadline(),
            self.retention_deadline(),
            self.safety_deadline(),
            self.hidden_deadline(),
            self.watch_deadline(),
            self.sweep_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.core.modeman.tick(now);
        self.download_tick(now);
        self.autosave_tick(now);
        self.tabbar_tick(now);
        self.redraw_tick(now);
        self.search_tick(now);
        self.extras_tick(now);
        self.discard_tick(now);
        self.chromium_check_tick(now);
        self.retention_tick(now);
        self.safety_tick(now);
        self.hidden_tick(now);
        self.sweep_tick(now);
        self.process_mode_events();
        if self.quit_deadline.is_some_and(|t| t <= now) {
            tracing::warn!("browser did not close in time; exiting anyway");
            self.should_exit = true;
        }
        if self.delayed.iter().any(|d| d.0 <= now) {
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.delayed)
                .into_iter()
                .partition(|d| d.0 <= now);
            self.delayed = later;
            for (_, cmd) in due {
                self.run_command_line(&cmd, None);
            }
        }
        if self.timers.iter().any(|d| d.0 <= now) {
            let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.timers)
                .into_iter()
                .partition(|d| d.0 <= now);
            self.timers = later;
            for (_, call) in due {
                call(self);
            }
        }
    }

    /// Trim the logs every 5 minutes (`logfiles.rs`; the start trimmed them already), on
    /// a thread of its own that ends when done.
    fn schedule_log_trim(&mut self) {
        self.call_after(
            Duration::from_secs(ermine_core::logtrim::EVERY),
            |s: &mut Shell| {
                crate::logfiles::trim_in_background(crate::ermine_dir());
                s.schedule_log_trim();
            },
        );
    }

    /// Run `f` on the shell after `delay` (from `tick`; the active window's fields are
    /// whichever window is active then).
    fn call_after(&mut self, delay: Duration, f: impl FnOnce(&mut Shell) + 'static) {
        self.timers.push((Instant::now() + delay, Box::new(f)));
    }

    fn user_event(&mut self, event: UserEvent) -> bool {
        let mut pump_now = false;
        match event {
            UserEvent::CefWork { delay_ms } => {
                // Counted by the pump watch; dropped by its test knob.
                if !self.watch_request(delay_ms) {
                    return false;
                }
                self.stats.requests += 1;
                if delay_ms > 0 {
                    self.stats.delayed += 1;
                }
                self.cef_active_until = Instant::now() + CEF_ACTIVE_WINDOW;
                if delay_ms <= 0 {
                    pump_now = true;
                } else {
                    self.schedule_cef_work(Duration::from_millis(delay_ms as u64));
                }
            }
            UserEvent::CefReady => {
                self.cef_ready = true;
                if let Some(after) = watch::drop_cef_work_after() {
                    tracing::warn!(
                        target: crate::NOTICE,
                        "ERMINE_TEST_DROP_CEF_WORK: CEF's pump requests are dropped from {} ms on",
                        after.as_millis()
                    );
                    self.watch.drop_from = Some(Instant::now() + after);
                }
                crate::startup::reached(crate::startup::Stage::CefReady);
                discard::watch_memory_pressure();
                // The sandbox verdict once the first renderer runs (`hardening.rs`).
                crate::hardening::read_switches();
                crate::hardening::spawn_startup_check();
                crate::hardening::jit_ready();
                crate::site_settings::ready();
                crate::spellcheck::ready();
                crate::scheme::register();
                // Session cookies are decided once the start knows whether it restores
                // the last session (`open_initial_tab`).
                self.schedule_log_trim();
                self.load_greasemonkey(true);
                self.sync_blocking_config();
                let safety_lists = self.core.config.get_str_list("content.safety.lists");
                crate::blocking::load_caches(
                    |result| call_on_main(move |s| s.blocking_loaded(result)),
                    move || {
                        let cache = crate::safety::load_cache(&safety_lists);
                        call_on_main(move |s| s.safety_loaded(cache));
                    },
                );
                #[cfg(target_os = "linux")]
                glib_pump::init();
                // Early settings Ermine refused (shown with the config warnings).
                self.core
                    .config_warnings
                    .extend(crate::early::warnings(crate::early::load()));
                self.open_initial_tab();
                // Requests that came while Chromium started (`hidden.rs`).
                self.rpc_release_parked();
            }
            UserEvent::Browser(ev) => {
                let bid = ev.browser_id();
                self.with_browser_window(bid, |s| s.browser_event(ev));
                self.drop_closed_windows();
            }
            UserEvent::Quit => self.quit(),
            UserEvent::Wake => {}
            UserEvent::SystemWoke(why) => self.system_woke(why),
            UserEvent::Prompt(prompt) => self.ask(prompt),
            UserEvent::Call(call) => (call.0)(self),
            UserEvent::HistoryLoaded(entries) => {
                tracing::debug!(entries = entries.len(), "history available for completion");
                // The look-alike targets count every URL's visits, before the in-memory
                // copy keeps only the recent ones (`history::MAX_IN_MEMORY`).
                crate::safety::history_loaded(entries.iter().map(|e| (e.url.as_str(), e.visits)));
                self.history.set_loaded(entries);
                self.retention_start();
            }
        }
        pump_now
    }

    fn report_stats(&mut self) {
        let gfx = &mut self.gfx;
        self.stats.report(|| {
            gfx.as_mut().map_or((0, 0), |g| {
                (
                    std::mem::take(&mut g.egui_requested_redraws),
                    std::mem::take(&mut g.event_requested_redraws),
                )
            })
        });
    }

    /// A CEF browser event, with the owning window swapped in.
    fn browser_event(&mut self, ev: BrowserEvent) {
        self.stats.events += 1;
        let ends_navigation = matches!(
            ev,
            BrowserEvent::Url { .. }
                | BrowserEvent::Loading { .. }
                | BrowserEvent::Title { .. }
                | BrowserEvent::Closed { .. }
                | BrowserEvent::LoadError { .. }
        );
        self.watch_progress(ev.browser_id(), ends_navigation);
        tracing::trace!(target: "ermine_perf", "browser event {}", {
            // The kind only: a title, a URL or a DevTools answer (what a page's form held)
            // stays out of the log.
            let s = format!("{ev:?}");
            s.split([' ', '{', '(']).next().unwrap_or_default().to_string()
        });
        {
            {
                let _: () = match ev {
                    // `tab.opened`/`pane.opened` and `tab.closed`/`pane.closed` are sent when
                    // the tab list changes (`insert_tab`, `add_pane_to`, `retire_pane`, ...),
                    // not when CEF reports the browser.
                    BrowserEvent::Created { id } => {
                        tracing::trace!(id, "browser created");
                        crate::startup::reached(crate::startup::Stage::Browser);
                        // X11: a pane created hidden is hidden now (`create_pane`).
                        if cfg!(target_os = "linux") {
                            self.relayout();
                        }
                    }
                    BrowserEvent::Closed { id } => {
                        tracing::debug!(id, quitting = self.quitting, "browser closed");
                        self.browser_closed(id);
                    }
                    BrowserEvent::Title { id, title } => {
                        tracing::debug!(id, chars = title.chars().count(), "title changed");
                        let url = self.pane_mut(id).map(|t| {
                            t.title = title.clone();
                            t.url.clone()
                        });
                        if let Some(url) = url
                            && !self.pane_private(id)
                        {
                            self.history.set_title(&url, &title);
                        }
                        if let Some((tab, pane)) = self.rpc_ids_of(id) {
                            self.rpc_emit(
                                "tab.title",
                                serde_json::json!({"id": tab, "pane": pane, "title": title}),
                            );
                        }
                    }
                    BrowserEvent::Url { id, url } => {
                        let (changed, first) = self
                            .pane_mut(id)
                            .map(|t| {
                                let changed = t.url != url;
                                let first = !std::mem::replace(&mut t.url_reported, true);
                                t.url = url.clone();
                                (changed, first)
                            })
                            .unzip();
                        if (changed == Some(true) || first == Some(true))
                            && !self.pane_private(id)
                            && !self.history_excluded(&url)
                        {
                            self.history.visit(&url, "");
                            crate::safety::visited(&url);
                        }
                        if changed == Some(true) {
                            self.retention_sync();
                        }
                        if changed == Some(true)
                            && let Some((tab, pane)) = self.rpc_ids_of(id)
                        {
                            self.rpc_emit(
                                "tab.url",
                                serde_json::json!({"id": tab, "pane": pane, "url": url}),
                            );
                        }
                    }
                    BrowserEvent::Loading { id, is_loading } => {
                        if let Some(t) = self.pane_mut(id) {
                            t.loading = is_loading;
                            if is_loading {
                                t.fp_doc = t.fp_next.clone();
                            }
                        }
                        if !is_loading && self.current_id() == Some(id) {
                            self.apply_pending_mark();
                        }
                        if !is_loading {
                            self.viewer_probe(id);
                            self.chromium_check_arm();
                            self.safety_page_loaded();
                        }
                        if let Some((tab, pane)) = self.rpc_ids_of(id) {
                            self.rpc_emit(
                                "tab.loading",
                                serde_json::json!({"id": tab, "pane": pane, "loading": is_loading}),
                            );
                        }
                        if is_loading
                            && self.current_id() == Some(id)
                            && self.core.modeman.mode == KeyMode::Insert
                            && self.core.config.get_bool("input.insert_mode.leave_on_load")
                        {
                            // input.insert_mode.leave_on_load
                            let _ = self
                                .core
                                .modeman
                                .leave(KeyMode::Insert, "load started", true);
                            self.process_mode_events();
                        }
                        if is_loading
                            && self.hinting.as_ref().is_some_and(|h| h.tab == id)
                            && self.core.config.get_bool("hints.leave_on_load")
                        {
                            let _ = self.core.modeman.leave(KeyMode::Hint, "load started", true);
                            self.process_mode_events();
                        }
                    }
                    BrowserEvent::LoadError {
                        id,
                        code,
                        text,
                        url,
                    } => {
                        // Kept a day (errors), the address without its path or query.
                        let place = self
                            .locate(id)
                            .map_or("a hidden page".to_string(), |(t, _)| {
                                format!("tab {}", t + 1)
                            });
                        tracing::error!(
                            "load failed in {place}: {text} ({code}) for {}",
                            ermine_core::redact::url(&url)
                        );
                    }
                    BrowserEvent::Message(m) => {
                        tracing::info!("{m}");
                        self.state.message = Some(m);
                        self.state.message_level = ui::MessageLevel::Info;
                    }
                    BrowserEvent::JsResult {
                        id,
                        message_id,
                        success,
                        result,
                    } => self.js_result(id, message_id, success, &result),
                    BrowserEvent::Find {
                        id,
                        request,
                        count,
                        ordinal,
                        final_update,
                    } => self.find_result(id, request, count, ordinal, final_update),
                };
                self.sync_chrome();
                self.request_redraw();
            }
        }
    }

    #[track_caller]
    fn request_redraw(&self) {
        tracing::trace!(target: "ermine_perf", at = %std::panic::Location::caller(), "redraw asked");
        // A hidden start's window is not drawn until it is shown (`promote` asks then).
        if self.painting || self.hidden.is_hidden() {
            return;
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // A hidden start (`ermine --hidden`) creates the window unshown: never ordered in
        // (macOS) or mapped (X11), and not fullscreen until it is shown (`promote`).
        let plan =
            ermine_core::hidden::first_window(self.hidden.is_hidden(), crate::test_background());
        let attrs = Window::default_attributes()
            .with_title("Ermine")
            .with_decorations(create_decorated(self.decorated()))
            .with_visible(plan.visible && !crate::test_invisible())
            .with_active(plan.active)
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 800.0))
            .with_fullscreen(
                (plan.visible && self.core.config.get_bool("window.fullscreen"))
                    .then_some(Fullscreen::Borderless(None)),
            );
        let window = Arc::new(event_loop.create_window(attrs).expect("window"));
        #[cfg(target_os = "macos")]
        platform::set_titlebar(&window, self.decorated());
        #[cfg(target_os = "linux")]
        if plan.visible {
            self.note_appeared(&window);
        }
        self.gfx = Some(ui::Gfx::new(window.clone()));
        self.window = Some(window);
        if plan.opens_tabs {
            self.open_initial_tab();
        }
    }

    fn window_event(&mut self, id: WindowId, event: WindowEvent) {
        match &event {
            // Input lands in the window the user is using: make it the active one.
            WindowEvent::Focused(true)
            | WindowEvent::KeyboardInput { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. } => {
                if !self.activate_window(id) {
                    return;
                }
                self.window_event_active(event);
            }
            WindowEvent::CloseRequested if !self.quitting => self.close_window_or_quit(id),
            _ => {
                self.with_window(id, |s| s.window_event_active(event));
            }
        }
    }

    fn window_event_active(&mut self, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match &event {
            WindowEvent::ModifiersChanged(m) => self.winit_modifiers = m.state(),
            WindowEvent::KeyboardInput {
                event: key_event, ..
            } if key_event.state == ElementState::Pressed => {
                // Named keys only: characters may be a password typed into a prompt.
                let named = match &key_event.logical_key {
                    winit::keyboard::Key::Named(n) => Some(*n),
                    _ => None,
                };
                tracing::debug!(target: "ermine_perf", key = ?named, "key in (chrome)");
                // Chrome keyboard path (macOS: the winit view is first responder in command
                // mode). Bound keys run commands; the rest reach egui's text edit.
                let core_ev = keymap::from_winit(key_event, self.winit_modifiers);
                if let Some(ev) = &core_ev
                    && self.platform_shortcut(ev)
                {
                    return;
                }
                if matches!(self.core.modeman.mode, KeyMode::Command | KeyMode::Prompt)
                    && let Some(core_ev) = core_ev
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
                    self.quit_confirmed(None);
                }
            }
            WindowEvent::Resized(size) => {
                // macOS: leaving fullscreen puts the window's old style back (AppKit, winit);
                // the title bar goes again if it should. A no-op when it is as it should be.
                #[cfg(target_os = "macos")]
                self.sync_decorations();
                if let Some(g) = &mut self.gfx {
                    g.resize(size);
                }
                self.relayout();
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.relayout(),
            // When the window manager activates us, keyboard focus lands on the top-level
            // window; hand it to the web view unless the command line owns the keyboard.
            // Only while X still has the focus in this window: a stale FocusIn, after the
            // window manager gave the focus to another window, must not take it back
            // (`platform::holds_focus`: that was a focus fight with dwm and a keyring dialog).
            WindowEvent::Focused(true) => {
                // X11: focused while another window covers all of it (dwm, a fullscreen
                // window above): the keyboard goes back to the window the person sees.
                #[cfg(target_os = "linux")]
                if self.handle_covered(&window) {
                    return;
                }
                if self.core.modeman.mode != KeyMode::Command
                    && !windows::focus_bounce(self.win_id)
                    && platform::holds_focus(&window)
                {
                    self.focus_page();
                }
            }
            WindowEvent::RedrawRequested => {
                // A hidden start's window draws nothing until it is shown (`promote`).
                if self.hidden.is_hidden() {
                    return;
                }
                // Too soon after the last frame: drawing now would wait in the swapchain
                // with the main thread blocked; draw when an image is free instead.
                if let Some(at) = self.gfx.as_ref().and_then(|g| g.not_before()) {
                    self.state.redraw_at = Some(at);
                    return;
                }
                self.state.redraw_at = None;
                self.stats.redraws += 1;
                self.report_stats();
                self.state.mode = self.core.modeman.mode;
                self.pane_fullscreen_statusbar();
                let started = Instant::now();
                let pal = &self.core.palette;
                if let Some(mut out) = self
                    .gfx
                    .as_mut()
                    .map(|g| g.run(&window, &mut self.state, pal))
                {
                    // A command-line edit refilters the completion before this frame is
                    // painted, so the list changes with the typed character (it used to
                    // follow one frame later).
                    if std::mem::take(&mut self.state.cmdline_edited) {
                        let started = Instant::now();
                        self.history_pos = None;
                        self.painting = true;
                        self.update_completion();
                        self.search_incremental();
                        self.painting = false;
                        tracing::debug!(target: "ermine_perf", us = started.elapsed().as_micros() as u64, "completion");
                        if let Some(g) = &mut self.gfx {
                            out = g.rerun(&window, &mut self.state, &self.core.palette, out);
                        }
                    }
                    if let Some(g) = &mut self.gfx {
                        g.paint(&window, out);
                    }
                }
                // The chrome presented a frame (`tools/perf.py`).
                tracing::debug!(target: "ermine_perf", us = started.elapsed().as_micros() as u64, "frame");
                if !self.first_frame_logged {
                    self.first_frame_logged = true;
                    crate::startup::reached(crate::startup::Stage::Frame);
                    tracing::info!(
                        "first chrome frame {:?} after start",
                        self.started.elapsed()
                    );
                }
                if let Some(idx) = self.state.clicked_tab.take() {
                    self.switch_to(idx);
                }
                // The downloads bar's ✕.
                if std::mem::take(&mut self.state.downloads_dismissed) {
                    self.downloads_hide();
                }
                if let Some(sel) = self.state.clicked_item.take()
                    && let Some(c) = &mut self.completion
                {
                    c.selected = Some(sel);
                    self.apply_completion_text();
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
        let completion = match (&self.state.completion, self.core.modeman.mode) {
            // Prompt mode too: choice prompts and text prompt suggestions use the panel.
            (Some(v), KeyMode::Command | KeyMode::Prompt) if v.height > 0.0 => v.height as f64,
            // Otherwise the keyhint sheet may have it.
            _ => self.state.keyhint.as_ref().map_or(0.0, |v| v.height as f64),
        };
        let downloads = self.state.downloads_height as f64;
        let tabbar = if self.state.tabbar_shown {
            TABBAR_H as f64
        } else {
            0.0
        };
        let (tab_top, tab_bottom) = if self.state.tabbar_bottom {
            (0.0, tabbar)
        } else {
            (tabbar, 0.0)
        };
        let (dl_top, dl_bottom) = if self.state.downloads_top {
            (downloads, 0.0)
        } else {
            (0.0, downloads)
        };
        let top = tab_top + dl_top;
        let statusbar = if self.state.statusbar_shown {
            STATUSBAR_H as f64
        } else {
            0.0
        };
        Rect {
            x: 0,
            y: top as i32,
            width: size.width as i32,
            height: (size.height - top - statusbar - tab_bottom - dl_bottom - completion).max(1.0)
                as i32,
        }
    }

    /// The first tab: the URL from the command line, else the start page. A hidden start
    /// opens nothing until it is shown (`promote`), which sets `launch`.
    fn open_initial_tab(&mut self) {
        // Runs from both `resumed` and `CefReady`; only the later of the two can open a tab
        // (and must find the OS's launch URLs still queued).
        if !self.tabs.is_empty()
            || self.quitting
            || !self.cef_ready
            || self.window.is_none()
            || self.hidden.is_hidden()
        {
            return;
        }
        // qutebrowser's command line: `ermine [URL] [:command ...]`. Commands run once the
        // first tab exists, in order; `:later <ms> <command>` sequences them.
        let launch = self.launch.take().unwrap_or_else(hidden::Launch::from_args);
        let promoted = launch.promoted;
        let (mut commands, mut urls) = (launch.commands, launch.urls);
        urls.append(&mut EXTERNAL_URLS.lock().unwrap());
        let mut urls = urls.into_iter().map(|u| self.fuzzy_url(&u));
        let explicit_url = urls.next();
        let more_urls: Vec<String> = urls.collect();
        // `ermine ':session-load NAME'` (`:restart`, install.sh's upgrade) opens that
        // session's tabs and windows instead of the start page and `_autosave`.
        let mut restored = false;
        if explicit_url.is_none()
            && commands
                .first()
                .is_some_and(|c| c[1..].split_whitespace().next() == Some("session-load"))
        {
            let cmd = commands.remove(0);
            self.run_command_line(&cmd[1..], None);
            restored = !self.tabs.is_empty();
        }
        // The previous run ended without quitting (killed, crashed, the machine went
        // down): its tabs come back from the crash-recovery session (`watch.rs`), whatever
        // else this start was asked to open, which opens after them. Not after `:restart`
        // or an upgrade (their session came first) and never after a clean quit, which
        // leaves no such session.
        let crashed = (!restored).then(|| self.crash_waiting()).flatten();
        let restored = restored
            || crashed.as_ref().is_some_and(|s| {
                let n = s.tabs.len() + s.windows.iter().map(|w| w.tabs.len()).sum::<usize>();
                let ok = self.load_session_tabs(s, true);
                if ok {
                    tracing::error!(
                        tabs = n,
                        "the last run did not quit cleanly; its tabs were restored"
                    );
                    self.core.config_warnings.push(format!(
                        "Ermine did not quit cleanly last time; its {n} tab{} are back",
                        if n == 1 { "" } else { "s" }
                    ));
                }
                ok
            });
        // auto_save.session: restore what was open when Ermine last quit. A promoted
        // hidden start restores it whatever it is then asked to open, which opens after it
        // as in a running Ermine.
        let restored = restored
            || ((explicit_url.is_none() || promoted)
                && self.core.config.get_bool("auto_save.session")
                && session::exists("_autosave")
                && match session::load("_autosave") {
                    Ok(s) if !s.tabs.is_empty() => self.load_session_tabs(&s, true),
                    Ok(_) => false,
                    Err(e) => {
                        self.core.config_warnings.push(e);
                        false
                    }
                });
        // A closed store (no key, a key that does not open it) is never replaced by a
        // plain-text one: say so, with the way out.
        // A locked login keyring (Linux) says it all in one line: nothing asked it, so no
        // unlock dialog came up (`secret_service`).
        if crate::in_memory_profile()
            && let Some(line) = crate::secret_service::at_start().line()
        {
            self.core.config_warnings.push(line.to_string());
        } else if let Err(e) = crate::store::key() {
            self.core
                .config_warnings
                .push(format!("History and sessions are off: {e}"));
        }
        // The URLs not yet open: all of them after a restored session, the rest after the
        // first otherwise. A promotion whose request opens its own page (`tab.open`) has
        // no start page.
        let (first, rest): (Option<String>, Vec<String>) = if restored {
            (None, explicit_url.into_iter().chain(more_urls).collect())
        } else {
            let first = explicit_url.or_else(|| (!launch.no_start_page).then(|| self.start_page()));
            (first, more_urls)
        };
        // Session cookies stay with the session they belong to, as in Chrome: kept when
        // this start restored the last run's tabs, deleted otherwise (`cookies.rs`), before
        // the first page of a start that restored nothing asks for them.
        let decision = crate::cookies::at_start(restored);
        tracing::info!(target: crate::NOTICE, restored, ?decision, "cookies: session cookies at start");
        crate::cookies::apply(decision);
        let opened = restored
            || match &first {
                Some(url) => self.open_tab(url, false, 0),
                None => promoted,
            };
        if opened {
            self.initial_tabs_opened = true;
            // Every further URL gets its own tab, in order, the last one current (as
            // qutebrowser does).
            for u in rest {
                let at = self.tabs.len();
                self.open_tab(&u, false, at);
            }
            for w in std::mem::take(&mut self.core.config_warnings) {
                self.error(w);
            }
            // Scripts first: the on-demand ermine-extras' placeholders serve `ermine ':jump x'`.
            self.run_startup_scripts();
            for cmd in commands {
                self.run_command_line(&cmd[1..], None);
            }
            self.retention_start();
        }
    }

    /// URLs from the OS (`open_external`): before the first tab they are the command
    /// line's URLs, afterwards they open as `ermine URL` from another process would
    /// (`new_instance_open_target`).
    fn open_external_urls(&mut self) {
        // A hidden start is shown with them (`open_initial_tab` takes them).
        if self.is_hidden() {
            let any = !EXTERNAL_URLS.lock().unwrap().is_empty();
            self.promote(ermine_core::hidden::Why::External, any);
            return;
        }
        if !self.cef_ready || self.tabs.is_empty() {
            return; // open_initial_tab takes them
        }
        let urls = std::mem::take(&mut *EXTERNAL_URLS.lock().unwrap());
        if !urls.is_empty() {
            let mut p = serde_json::Map::new();
            p.insert("urls".into(), serde_json::json!(urls));
            let _ = self.rpc_instance_open(&p);
        }
    }

    /// Create a browser view for `url` in the active window, hidden unless `visible`; the
    /// caller puts it into a tab, installs its page scripts and lays it out. None while CEF
    /// is not ready. With `private` the browser lives in that request context.
    fn create_pane(
        &mut self,
        url: &str,
        visible: bool,
        private: Option<Rc<Private>>,
    ) -> Option<Pane> {
        if !self.cef_ready {
            return None;
        }
        let window = self.window.clone()?;
        let mut rect = self.content_rect();
        // X11: Chromium learns that a view is hidden when another window covers it, not
        // when it is unmapped (`platform::set_child_visible`). A pane hidden from the start
        // is created one pixel small and left mapped; `relayout` (again once CEF reports
        // it created) raises the current tab's panes over it, then unmaps it. Unmapped
        // right away, it stayed "visible" to Chromium and rendered every frame: ten busy
        // background tabs took 70% of a core, as much as visible ones.
        if cfg!(target_os = "linux") && !visible {
            rect.width = 1;
            rect.height = 1;
        }
        let parent = platform::parent_handle(&window);
        let mut window_info = WindowInfo::default().set_as_child(parent, &rect);
        // One runtime style everywhere: macOS can only do Alloy for parented views, so Linux
        // uses it too (Chrome style would add Chrome's own dialogs and focus handling).
        window_info.runtime_style = RuntimeStyle::ALLOY;
        let mut client = ErmineClient::new();
        let settings = self.browser_settings_for(url);
        let cef_url = CefString::from(url);
        let Some(browser) = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&cef_url),
            Some(&settings),
            None,
            private.as_ref().map(|p| p.context.clone()).as_mut(),
        ) else {
            self.error("failed to create a browser view".into());
            return None;
        };
        let id = browser.identifier();
        self.watch_navigation(id);
        let is_private = private.is_some();
        tracing::info!(id, url, visible, private = is_private, elapsed = ?self.started.elapsed(), "pane opened");
        let mut pane = self.wrap_pane(browser, url, visible);
        pane.private = private;
        Some(pane)
    }

    /// The `Pane` for a new browser (ours or a popup CEF created): default zoom, hidden
    /// unless `visible`.
    fn wrap_pane(&self, browser: Browser, url: &str, visible: bool) -> Pane {
        let id = browser.identifier();
        if let Some(h) = &browser.host() {
            let zoom = self.zoom_default();
            if zoom != 100 {
                h.set_zoom_level((zoom as f64 / 100.0).ln() / 1.2f64.ln());
            }
            // X11 hides it in `relayout`, covered first (`create_pane`).
            if !visible && !cfg!(target_os = "linux") {
                platform::set_child_visible(h.window_handle(), false);
            }
        }
        // `content.mute`: a new pane starts muted (`tab-mute` unmutes it).
        let muted = self
            .core
            .config
            .get_for("content.mute", Some(url))
            .as_bool()
            == Some(true);
        if muted && let Some(h) = browser.host() {
            h.set_audio_muted(1);
        }
        Pane {
            id,
            browser: Some(browser),
            loading: true,
            muted,
            ..Pane::discarded(url)
        }
    }

    /// Open a new tab with one pane for `url` at `position`. Foreground tabs are switched
    /// to; background tabs are created hidden. Returns false if CEF is not ready yet.
    /// The tab is what the current tab is: opened from a private tab it is private and
    /// shares that tab's logins. What starts outside any tab (another app, RPC `tab.open`,
    /// a restored tab) goes through `open_tab_in` with None.
    fn open_tab(&mut self, url: &str, background: bool, position: usize) -> bool {
        let private = self.cur_private();
        self.open_tab_in(url, background, position, private)
    }

    /// `open_tab`, private with `private`: a new one (`new_private`) for a private tab of
    /// its own, a tab's (`cur_private`) for a tab opened from it, which shares its logins.
    fn open_tab_in(
        &mut self,
        url: &str,
        background: bool,
        position: usize,
        private: Option<Rc<Private>>,
    ) -> bool {
        let Some(pane) = self.create_pane(url, !background, private) else {
            return false;
        };
        let tab = self.new_tab(pane);
        self.insert_tab(tab, background, position);
        true
    }

    /// Open a saved tab (a session, `undo`, `tab-give`) with every pane it had. A
    /// background tab opens discarded (lazy restore, as Chrome restores sessions): its
    /// pages load when it is first shown, so a session's background tabs cost no renderer
    /// and no startup time.
    fn open_session_tab(&mut self, saved: &SessionTab, background: bool, position: usize) -> bool {
        self.open_session_tab_in(saved, background, position, None)
    }

    /// `open_session_tab` as a private tab (a tab moved between windows; sessions hold
    /// none).
    fn open_session_tab_in(
        &mut self,
        saved: &SessionTab,
        background: bool,
        position: usize,
        private: Option<Rc<Private>>,
    ) -> bool {
        if !self.cef_ready {
            return false;
        }
        let mut panes = Vec::new();
        for p in saved.pane_list() {
            let pane = if background {
                Some(Pane::discarded(&p.url))
            } else {
                self.create_pane(&p.url, false, private.clone())
            };
            if let Some(mut pane) = pane {
                pane.private = private.clone();
                pane.title = p.title.clone();
                pane.name = p.name.clone();
                panes.push(pane);
            }
        }
        let mut panes = panes.into_iter();
        let Some(first) = panes.next() else {
            return false;
        };
        let mut tab = self.new_tab(first);
        for p in panes {
            tab.add(p, NewPosition::Stack);
        }
        tab.focus(saved.focused.min(tab.len() - 1));
        if let Some(layout) = saved.layout.as_deref().and_then(Layout::parse) {
            tab.set_layout(layout);
        }
        if let Some(r) = saved.ratio {
            tab.set_ratio(r as f32);
        }
        if let Some(m) = saved.masters {
            tab.set_masters(m);
        }
        tab.set_name(saved.name.clone());
        tab.set_pinned(saved.pinned);
        self.insert_tab(tab, background, position);
        true
    }

    /// Put a new tab into the list at `position` and show it unless `background`.
    fn insert_tab(&mut self, tab: Tab, background: bool, position: usize) -> usize {
        let ids: Vec<(i32, bool)> = tab
            .panes()
            .iter()
            .map(|p| (p.id, p.browser.is_some()))
            .collect();
        let idx = position.min(self.tabs.len());
        self.tabs.insert(idx, tab);
        self.emit_tab_opened(idx);
        for (id, live) in ids {
            if live {
                self.install_page_scripts(id);
            }
            self.emit_pane_opened(id);
        }
        self.arm_discard();
        self.retention_sync();
        if self.tabs.len() > 1 && idx <= self.current {
            self.current += 1;
        }
        if background {
            self.relayout();
            self.sync_chrome();
            self.request_redraw();
        } else {
            self.switch_to(idx);
        }
        idx
    }

    /// Make tab `idx` current: show and lay out its panes, hide the others, drop back to
    /// normal mode (`tabs.mode_on_change = normal`) and hand its focused pane keyboard focus.
    fn switch_to(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let from = self.current_id();
        if idx != self.current
            && let Some(p) = self.cur_pane()
        {
            self.last_tab = Some(p.pane_id);
            self.push_focus_stack();
            self.touch_current();
            self.arm_discard();
        }
        self.current = idx;
        self.tabbar_switched();
        self.update_tabbar();
        self.relayout();
        self.focus_moved(from);
        let tab = self.rpc_tab(idx);
        self.rpc_emit("tab.focused", tab);
    }

    /// The keyboard focus moved from pane `from` (a browser id) to the focused pane of the
    /// current tab: apply `tabs.mode_on_change` (leave an input mode, remembering it on
    /// `from` for `restore`) and focus the new pane's view.
    fn focus_moved(&mut self, from: Option<i32>) {
        let mode = self.core.modeman.mode;
        let policy = self.core.config.get_string("tabs.mode_on_change");
        if policy != "persist" && mode.is_input_mode() {
            if let Some(p) = from.and_then(|id| self.pane_mut(id)) {
                p.saved_mode = Some(mode);
            }
            let _ = self.core.modeman.leave(mode, "tab changed", true);
            self.process_mode_events();
        }
        if policy == "restore"
            && let Some(saved) = self
                .tabs
                .get_mut(self.current)
                .and_then(|t| t.focused_pane_mut().saved_mode.take())
            && saved.is_input_mode()
        {
            self.core.modeman.enter(saved, "tab changed", true);
            self.process_mode_events();
        }
        self.editable_focused = false;
        if self.core.modeman.mode != KeyMode::Command {
            self.focus_page();
        }
        self.sync_chrome();
        self.request_redraw();
    }

    /// Close tab `idx` with all its panes. The tab leaves the list now; the browsers wait in
    /// `closing_panes` until CEF reports them gone.
    fn close_tab(&mut self, idx: usize, force: bool) -> bool {
        let Some(tab) = self.tabs.get(idx) else {
            return false;
        };
        if tab.pinned() && !force {
            self.error("Tab is pinned! Use :tab-close --force to close it.".into());
            return false;
        }
        if self.tabs.len() == 1 && !self.quitting {
            match self.core.config.get_string("tabs.last_close").as_str() {
                "close" => {
                    if self.others.iter().any(|o| !o.closing) {
                        if let Some(id) = self.window.as_ref().map(|w| w.id()) {
                            self.close_window(id);
                        }
                    } else {
                        self.quit();
                    }
                    return true;
                }
                "blank" => self.navigate("about:blank"),
                "startpage" => {
                    let url = self.start_page();
                    self.navigate(&url);
                }
                "default-page" => {
                    let url = self.default_page();
                    self.navigate(&url);
                }
                _ => self.info("Not closing the last tab (tabs.last_close = ignore)".into()),
            }
            return false;
        }
        let tab = self.tabs.remove(idx);
        // A private tab is forgotten when it closes: `undo` does not bring it back.
        if !self.quitting && !tab_private(&tab) {
            self.remember_closed(session_tab(&tab));
        }
        let tab_id = tab.id();
        for pane in tab.into_panes() {
            self.retire_pane(pane, tab_id);
        }
        self.emit_tab_closed(tab_id);
        self.tab_removed(idx);
        true
    }

    /// Keep a closed tab or pane for `undo`: at most `tabs.undo_stack_size` per window
    /// (-1: `UNDO_HARD_CAP`), each for a day.
    fn remember_closed(&mut self, tab: SessionTab) {
        let max = self.core.config.get_int("tabs.undo_stack_size");
        self.closed_tabs.set_cap(hard_capped(max, UNDO_HARD_CAP));
        self.closed_tabs.push(Instant::now(), tab);
    }

    /// Hide `pane` (of tab `tab`, by id) and ask CEF to close its browser; it waits in
    /// `closing_panes` for `on_before_close`. Hiding first keeps a dying view from covering
    /// its neighbours.
    fn retire_pane(&mut self, pane: Pane, tab: u64) {
        self.emit_pane_closed(tab, pane.pane_id);
        // A discarded pane has no browser to wait for.
        if pane.browser.is_some() {
            self.close_pane_browser(pane);
        }
        self.retention_sync();
    }

    /// Hide `pane`'s view, ask CEF to close its browser and park it in `closing_panes`
    /// until `on_before_close`.
    fn close_pane_browser(&mut self, pane: Pane) {
        if let Some(h) = pane.browser.as_ref().and_then(|b| b.host()) {
            platform::set_child_visible(h.window_handle(), false);
            h.close_browser(1);
        }
        let mut pane = pane;
        pane.last_used = Instant::now(); // in `closing_panes`: since when it waits
        self.closing_panes.push(pane);
    }

    /// Tab `idx` left the list: keep `current` on the same tab, or pick the neighbour if it
    /// was the current one (`tabs.select_on_remove = next`, or prev for `tab-close --prev`).
    fn tab_removed(&mut self, idx: usize) {
        if self.tabs.is_empty() {
            self.current = 0;
            self.sync_chrome();
            self.request_redraw();
            return;
        }
        if self.quitting {
            return;
        }
        if idx < self.current {
            self.current -= 1;
        } else if idx == self.current {
            let policy = self.core.config.get_string("tabs.select_on_remove");
            let flip = std::mem::take(&mut self.select_prev_on_close);
            let prefer_prev = (policy == "prev") != flip;
            self.current = usize::MAX; // nothing to remember: the old pane is gone
            let last_used = (policy == "last-used" && !flip)
                .then_some(self.last_tab)
                .flatten()
                .and_then(|id| self.locate_pane(id))
                .map(|(t, _)| t);
            let neighbour = if prefer_prev && idx > 0 {
                idx - 1
            } else {
                idx.min(self.tabs.len() - 1)
            };
            self.switch_to(last_used.unwrap_or(neighbour));
            return;
        }
        self.relayout();
        self.sync_chrome();
        self.request_redraw();
    }

    /// CEF reported a browser destroyed. Normally it was retired already; a browser that
    /// closed on its own leaves its tab here.
    fn browser_closed(&mut self, id: i32) {
        // Its question is moot once it is gone (the callback would be kept for good).
        self.unresponsive.remove(&id);
        if let Some(i) = self.closing_panes.iter().position(|p| p.id == id) {
            self.closing_panes.remove(i);
        } else if self.serp_browser_closed(id) {
            // A hidden results page (`serp.rs`).
        } else if let Some((t, p)) = self.locate(id) {
            drop(self.remove_closed_pane(t, p));
        }
        self.fail_pending_js(id);
        if self.quitting && self.total_browsers() == 0 {
            self.should_exit = true;
        }
        self.sync_chrome();
        self.request_redraw();
    }

    /// Take pane `p` of tab `t`, whose browser is closing on its own (`window.close()`), out
    /// of the tab list, dropping the tab with its last pane. A popup's tab gives the focus
    /// back to its opener's tab, as Chrome does.
    fn remove_closed_pane(&mut self, t: usize, p: usize) -> Pane {
        let tab_id = self.tabs[t].id();
        let had_focus = self.tabs[t].focused() == p;
        let (pane, removed) = self.tabs[t].remove(p);
        self.emit_pane_closed(tab_id, pane.pane_id);
        self.retention_sync();
        if removed == Removed::LastPane {
            self.tabs.remove(t);
            self.emit_tab_closed(tab_id);
            let opener = pane
                .browser
                .as_ref()
                .and_then(|b| b.host())
                .map(|h| h.opener_identifier());
            match opener.filter(|&o| o != 0).and_then(|o| self.locate(o)) {
                Some((o, _)) if t == self.current && !self.quitting => {
                    self.current = usize::MAX; // as in `tab_removed`: the old pane is gone
                    self.switch_to(if o > t { o - 1 } else { o });
                }
                _ => self.tab_removed(t),
            }
        } else {
            if had_focus {
                self.emit_pane_focused(t);
            }
            self.relayout();
        }
        pane
    }

    /// CEF is closing browser `id` (`do_close`). One Ermine retired is in `closing_panes`
    /// already; one whose page closed it (`window.close()`) leaves its tab now and waits
    /// there too, so nothing lays out or focuses the view CEF is tearing down.
    fn browser_closing(&mut self, id: i32) {
        self.with_browser_window(Some(id), |s| {
            let Some((t, p)) = s.locate(id) else {
                return;
            };
            tracing::debug!(id, "page closed its pane");
            let was_tab = s.tabs[t].len() == 1;
            let pane = s.remove_closed_pane(t, p);
            if let Some(h) = pane.browser.as_ref().and_then(|b| b.host()) {
                platform::set_child_visible(h.window_handle(), false);
            }
            s.page_closed(t, was_tab, &pane);
            let mut pane = pane;
            pane.last_used = Instant::now(); // in `closing_panes`: since when it waits
            s.closing_panes.push(pane);
            s.sync_chrome();
            s.request_redraw();
        });
    }

    /// A page closed pane `p` of tab `t` itself (`window.close()`). Chromium allows that
    /// for a popup and for any tab with one history entry, and CEF cannot refuse it; since
    /// 1.6.0 pages see a bare Escape, and a page that closes itself on Escape took the
    /// last tab and left an empty window. A popup (a sign-in window posting back to its
    /// opener) may close itself; another tab or pane is reopened at its URL unless
    /// `content.javascript.can_close_tabs`, as qutebrowser does not let pages close tabs.
    /// A window never stays without tabs: `tabs.last_close` decides.
    fn page_closed(&mut self, t: usize, was_tab: bool, pane: &Pane) {
        if self.quitting {
            return;
        }
        let popup = pane
            .browser
            .as_ref()
            .and_then(|b| b.host())
            .is_some_and(|h| h.opener_identifier() != 0);
        let url = pane.url.clone();
        let count = match &self.page_close_kept {
            Some((u, at, n)) if *u == url && at.elapsed() < Duration::from_secs(10) => *n,
            _ => 0,
        };
        // A close right after a key was the user's doing (a page closing on Escape), not
        // a page closing itself on load: it does not count.
        let by_key = self
            .last_page_key
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
        let count = if by_key { 0 } else { count };
        if !popup
            && count < 3
            && !url.is_empty()
            && !self
                .core
                .config
                .get_bool("content.javascript.can_close_tabs")
        {
            let since = match &self.page_close_kept {
                Some((_, at, _)) if count > 0 => *at,
                _ => Instant::now(),
            };
            self.page_close_kept = Some((url.clone(), since, count + 1));
            let what = if was_tab {
                let private = pane.private.clone();
                self.open_tab_in(&url, false, t.min(self.tabs.len()), private);
                "tab"
            } else {
                self.add_pane_to(t, &url, NewPosition::Stack);
                "pane"
            };
            self.info(format!(
                "The page closed its {what}; reopened (content.javascript.can_close_tabs)"
            ));
            return;
        }
        if self.tabs.is_empty() {
            match self.core.config.get_string("tabs.last_close").as_str() {
                "close" => {
                    if self.others.iter().any(|o| !o.closing) {
                        if let Some(id) = self.window.as_ref().map(|w| w.id()) {
                            self.close_window(id);
                        }
                    } else {
                        self.quit();
                    }
                }
                "blank" => {
                    self.open_tab("about:blank", false, 0);
                }
                "default-page" => {
                    let url = self.default_page();
                    self.open_tab(&url, false, 0);
                }
                _ => {
                    let url = self.start_page();
                    self.open_tab(&url, false, 0);
                }
            }
        }
    }

    /// Browser id of the current tab's focused pane.
    fn current_id(&self) -> Option<i32> {
        self.cur_pane().map(|p| p.id)
    }

    fn current_browser(&self) -> Option<&Browser> {
        self.cur_pane().and_then(|p| p.browser.as_ref())
    }

    /// Mirror the tab list and the current tab into the chrome state.
    fn sync_chrome(&mut self) {
        self.pane_fullscreen_check();
        if self.update_tabbar() {
            self.relayout();
        }
        self.state.panes = self.pane_frames();
        self.state.private = self.cur_private().is_some();
        self.state.win_id = self.win_id;
        let cur = self.tabs.get(self.current).map(|t| t.focused_pane());
        self.state.title = cur.map(|t| t.title.clone()).unwrap_or_default();
        self.state.url = cur.map(|t| t.url.clone()).unwrap_or_default();
        self.state.loading = cur.is_some_and(|t| t.loading);
        self.state.current = self.current;
        // In monocle the other panes are out of sight: say which one this is.
        self.state.pane_position = self
            .tabs
            .get(self.current)
            .filter(|t| t.len() > 1 && t.layout() == Layout::Monocle)
            .map(|t| (t.focused() + 1, t.len()));
        self.state.tabs = self
            .tabs
            .iter()
            .map(|t| {
                let p = t.focused_pane();
                ui::TabLabel {
                    title: t
                        .name()
                        .or(p.name.as_deref())
                        .unwrap_or(&p.title)
                        .to_string(),
                    loading: p.loading,
                    pinned: t.pinned(),
                    muted: t.panes().iter().any(|p| p.muted),
                    discarded: p.browser.is_none(),
                    panes: t.len(),
                    private: p.private.is_some(),
                }
            })
            .collect();
    }

    fn host(&self) -> Option<BrowserHost> {
        self.current_browser().and_then(|b| b.host())
    }

    fn frame(&self) -> Option<Frame> {
        self.current_browser().and_then(|b| b.main_frame())
    }

    pub fn focus_page(&mut self) {
        if self.tabs.get(self.current).is_none() {
            return;
        }
        // A covered window left the keyboard to the one in front (`yield_if_covered`):
        // taking it back here (CEF's `set_focus` sets X's focus too) would undo that.
        #[cfg(target_os = "linux")]
        if self
            .window
            .as_ref()
            .is_some_and(|w| self.keyboard_yielded.contains(&platform::top_level(w)))
        {
            return;
        }
        tracing::trace!(id = self.current_id(), "focus page");
        windows::page_focused(self.win_id);
        if let Some(id) = self.current_id() {
            panes::focus_requested(id);
        }
        if let Some(host) = self.host() {
            host.set_focus(1);
            platform::focus_child(host.window_handle());
        }
    }

    /// X11: Ermine's top-level `top` appeared (mapped, or raised by `ermine URL`): a
    /// fullscreen window that covers it in the next moments may be asked to leave
    /// fullscreen (`crate::cover`).
    #[cfg(target_os = "linux")]
    fn note_appeared(&mut self, window: &Window) {
        self.appearances
            .appeared(platform::top_level(window), Instant::now());
    }

    /// X11: another window covers all of `window` (`crate::cover`: dwm gives a new tiled
    /// window the focus and leaves a fullscreen one above it, so Ermine was invisible and
    /// took every key while the window in front looked frozen). A fullscreen cover over a
    /// window that just appeared is asked to leave fullscreen (once), and looked at again
    /// after [`crate::cover::ASK_WAIT`]; any other cover keeps the keyboard
    /// (`yield_keyboard`). True when the keyboard was left to the cover (the caller then
    /// does not focus the page).
    #[cfg(target_os = "linux")]
    fn handle_covered(&mut self, window: &Window) -> bool {
        use crate::cover::Decision;
        let top = platform::top_level(window);
        let Some(cover) = platform::covered_by(top) else {
            return false;
        };
        match self.appearances.decide(top, &cover, Instant::now()) {
            Decision::AskUnfullscreen => {
                let sent = platform::leave_fullscreen(cover.client);
                tracing::info!(
                    target: crate::NOTICE,
                    "window: opened under the fullscreen window 0x{:x} ({:?}); asked the window \
                     manager to take it out of fullscreen so both are tiled ({})",
                    cover.client,
                    cover.class,
                    if sent { "sent" } else { "could not send" }
                );
                self.call_after(crate::cover::ASK_WAIT, move |s: &mut Shell| {
                    s.after_unfullscreen(top)
                });
                false
            }
            Decision::Wait => false,
            Decision::Yield => {
                if platform::focus_within(top) {
                    self.yield_keyboard(top, &cover);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// [`crate::cover::ASK_WAIT`] after asking the window manager to take a cover out of
    /// fullscreen: shown, or (a window manager that ignored it) the keyboard back to it.
    #[cfg(target_os = "linux")]
    fn after_unfullscreen(&mut self, top: u32) {
        use crate::cover::AfterAsk;
        self.appearances.settle(top);
        let cover = platform::covered_by(top);
        match crate::cover::after_ask(cover.is_some(), platform::focus_within(top)) {
            AfterAsk::Shown => tracing::info!(
                target: crate::NOTICE,
                "window: shown (nothing covers it now); it keeps the keyboard"
            ),
            AfterAsk::Yield => {
                if let Some(cover) = cover {
                    tracing::info!(
                        target: crate::NOTICE,
                        "window: still covered {} ms after asking (the window manager did not \
                         take 0x{:x} out of fullscreen)",
                        crate::cover::ASK_WAIT.as_millis(),
                        cover.client
                    );
                    self.yield_keyboard(top, &cover);
                }
            }
            AfterAsk::Leave => tracing::info!(
                target: crate::NOTICE,
                "window: still covered after asking; the keyboard is elsewhere, left there"
            ),
        }
    }

    /// Leave the keyboard to `cover`: `WM_HINTS` input = False on `top` (dwm then does not
    /// focus it again), X's focus to the cover, one line in the log. Checked again every
    /// [`YIELD_RECHECK`] until nothing covers the window; then it takes input again (the
    /// window manager gives it the focus the next time it is chosen).
    #[cfg(target_os = "linux")]
    fn yield_keyboard(&mut self, top: u32, cover: &crate::cover::Cover) {
        platform::set_input_hint(top, false);
        platform::give_focus(cover.client);
        if !self.keyboard_yielded.contains(&top) {
            tracing::info!(
                target: crate::NOTICE,
                "window: under another window (0x{:x} {:?}{}) that covers all of it, so the \
                 keyboard stays with that one; Ermine shows and takes keys once it is \
                 uncovered (take that window out of fullscreen, or switch to Ermine)",
                cover.client,
                cover.class,
                if cover.fullscreen { ", fullscreen" } else { "" }
            );
            if self.keyboard_yielded.is_empty() {
                self.call_after(YIELD_RECHECK, Self::recheck_yielded);
            }
            self.keyboard_yielded.push(top);
        }
    }

    /// See [`Self::yield_keyboard`]: a yielded window that nothing covers any more (or
    /// that is gone) takes input again.
    #[cfg(target_os = "linux")]
    fn recheck_yielded(&mut self) {
        self.keyboard_yielded
            .retain(|&top| match platform::covered_by(top) {
                Some(_) => true,
                None => {
                    platform::set_input_hint(top, true);
                    tracing::info!(
                        target: crate::NOTICE,
                        "window: no longer covered; it takes the keyboard again when chosen"
                    );
                    false
                }
            });
        if !self.keyboard_yielded.is_empty() {
            self.call_after(YIELD_RECHECK, Self::recheck_yielded);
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
            if let Some(id) = self.current_id() {
                self.watch_navigation(id);
            }
        }
    }

    /// Run Ermine's JavaScript in the current pane's page (in Ermine's world, `world.rs`;
    /// fire and forget).
    fn eval_js(&mut self, code: &str) {
        if let Some(id) = self.current_id() {
            self.eval_js_in(id, code);
        }
    }

    /// A call on `js/scroll.js` (`__ermine_scroll`) in the current tab: scrolls the focused
    /// element's scroller, the window, or the largest scrollable element, in the document
    /// the keyboard focus is in. A page without frames of other origins gets it in one
    /// call, as before frames counted; with them it goes through `eval_focused`, which
    /// follows the focus into those frames (two DevTools round trips for a key in such a
    /// frame: the page says which frame, the frame scrolls). A PDF answers where to send a
    /// mouse wheel (Chromium's viewer scrolls in a frame no page script reaches). While a
    /// `frame-focus` moves the focus, `eval_focused` waits for it.
    fn scroll_js(&mut self, call: &str) {
        let Some(pane) = self.current_id() else {
            return;
        };
        if !self.has_foreign_frames(pane) && !self.frame_focus_moving() {
            let code = format!("{SCROLL_JS}\n__ermine_scroll.outer.{call}");
            return self.world_eval(pane, &Doc::default(), &code, Eval::VALUE, move |s, r| {
                s.scrolled(pane, None, r)
            });
        }
        let call = call.to_string();
        let code: framemap::FocusedCode = Rc::new(move |outer| {
            let at = if outer { "outer." } else { "" };
            format!("{SCROLL_JS}\n__ermine_scroll.{at}{call}")
        });
        self.eval_focused(
            pane,
            Doc::default(),
            code,
            false,
            Box::new(move |s, at, r| s.scrolled(pane, Some(at), r)),
        );
    }

    /// A scroll call answered: what it scrolled, or `{wheel: [x, y, dx, dy]}` from a PDF.
    fn scrolled(&mut self, pane: i32, at: Option<Doc>, r: Result<serde_json::Value, String>) {
        let v = match r {
            Ok(v) => v,
            Err(e) => return tracing::debug!(frame = ?at, "scroll: {e}"),
        };
        let wheel: Vec<f64> = v["wheel"]
            .as_array()
            .map(|a| a.iter().filter_map(|n| n.as_f64()).collect())
            .unwrap_or_default();
        let [x, y, dx, dy] = wheel[..] else {
            return tracing::trace!(frame = ?at, "scrolled {v}");
        };
        let params = serde_json::json!({
            "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy,
        });
        self.devtools_call_in(pane, "Input.dispatchMouseEvent", params, |_s, r| {
            if let Err(e) = r {
                tracing::warn!("PDF scroll: Input.dispatchMouseEvent: {e}");
            }
        });
    }

    /// Run Ermine's JavaScript in the page of the pane with browser id `id` (fire and
    /// forget).
    fn eval_js_in(&mut self, id: i32, code: &str) {
        self.world_js(id, &Doc::default(), code, Eval::VALUE);
    }

    /// Evaluate Ermine's JavaScript in the current tab's page and get its value back. CEF
    /// has no direct "evaluate with result" for the browser process, so this goes through
    /// the DevTools protocol (`Runtime.evaluate`, `returnByValue`, in Ermine's world:
    /// `world_eval`); the observer attaches lazily per tab and the answer arrives as
    /// `BrowserEvent::JsResult` on the main thread.
    fn eval_js_result(
        &mut self,
        code: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        match self.current_id() {
            Some(id) => self.eval_js_result_in(id, code, callback),
            None => callback(self, Err("no tab".into())),
        }
    }

    /// `eval_js_result` in the tab with browser id `tab_id`.
    fn eval_js_result_in(
        &mut self,
        tab_id: i32,
        code: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        self.world_eval(tab_id, &Doc::default(), code, Eval::VALUE, callback);
    }

    /// Evaluate JavaScript in the page's own world of pane `tab_id` (RPC `js.eval`, which
    /// scripts use to read the page's globals; a read that leaves nothing behind).
    fn eval_page_result_in(
        &mut self,
        tab_id: i32,
        code: &str,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        self.devtools_call_in(
            tab_id,
            "Runtime.evaluate",
            serde_json::json!({"expression": code, "returnByValue": true}),
            callback,
        );
    }

    /// Send a DevTools protocol method to the tab's browser; `callback` gets the result
    /// object (for `Runtime.evaluate`, the value) or the error.
    fn devtools_call_in(
        &mut self,
        tab_id: i32,
        method: &str,
        params: serde_json::Value,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        self.devtools_call(tab_id, None, method, params, callback);
    }

    /// `devtools_call_in` to the flattened session `session` of a frame in the tab (None:
    /// the tab's own session). Answers come with the same message id (`frames::route`).
    fn devtools_call(
        &mut self,
        tab_id: i32,
        session: Option<&str>,
        method: &str,
        params: serde_json::Value,
        callback: impl FnOnce(&mut Shell, Result<serde_json::Value, String>) + 'static,
    ) {
        let Some(tab) = self.pane_mut(tab_id) else {
            return callback(self, Err("no tab".into()));
        };
        let Some(browser) = &tab.browser else {
            return callback(self, Err(discard::DISCARDED.into()));
        };
        let Some(host) = browser.host() else {
            return callback(self, Err("no browser host".into()));
        };
        if tab.devtools.is_none() {
            let mut observer = ErmineDevToolsObserver::new();
            tab.devtools = host.add_dev_tools_message_observer(Some(&mut observer));
        }
        self.next_js_id += 1;
        let id = self.next_js_id;
        let bytes = frames::message(id, session, method, params);
        if host.send_dev_tools_message(Some(&bytes)) == 0 {
            return callback(self, Err("DevTools rejected the message".into()));
        }
        self.add_pending_js(id, tab_id, Box::new(callback));
    }

    /// Wait for the answer to DevTools message `id` sent to browser `browser`: at most
    /// `watch::JS_TIMEOUT`, among at most `watch::JS_MAX_PENDING`.
    fn add_pending_js(&mut self, id: i32, browser: i32, callback: JsCallback) {
        self.bound_pending_js();
        self.watch_soon();
        self.pending_js.insert(
            id,
            PendingJs {
                browser,
                since: Instant::now(),
                callback,
            },
        );
    }

    /// Fail the DevTools calls still waiting on browser `id`, which closed: its observer is
    /// gone, so no answer comes (an RPC `js.eval` would wait forever).
    fn fail_pending_js(&mut self, id: i32) {
        let mut ids: Vec<i32> = self
            .pending_js
            .iter()
            .filter(|(_, p)| p.browser == id)
            .map(|(&m, _)| m)
            .collect();
        ids.sort_unstable();
        for m in ids {
            if let Some(p) = self.pending_js.remove(&m) {
                (p.callback)(self, Err("the pane closed".into()));
            }
        }
    }

    fn js_result(&mut self, _browser: i32, message_id: i32, success: bool, result: &str) {
        let Some(PendingJs { callback, .. }) = self.pending_js.remove(&message_id) else {
            return;
        };
        let parsed: Result<serde_json::Value, String> =
            match serde_json::from_str::<serde_json::Value>(result) {
                Err(e) => Err(format!("DevTools answered with invalid JSON: {e}")),
                Ok(v) if !success => Err(v
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("DevTools error")
                    .to_string()),
                Ok(v) => {
                    if let Some(ex) = v.get("exceptionDetails") {
                        let text = ex
                            .get("exception")
                            .and_then(|e| e.get("description"))
                            .or_else(|| ex.get("text"))
                            .and_then(|t| t.as_str())
                            .unwrap_or("JavaScript exception");
                        Err(text.lines().next().unwrap_or(text).to_string())
                    } else {
                        Ok(match v.get("result") {
                            // A DOM node asked for by reference (no `returnByValue`, which
                            // gives `{}` for one): the remote object, for its `objectId`.
                            Some(r)
                                if r.get("subtype").and_then(|s| s.as_str()) == Some("node")
                                    && r.get("value").is_none() =>
                            {
                                r.clone()
                            }
                            Some(r) if r.get("type").is_some() => {
                                r.get("value").cloned().unwrap_or(serde_json::Value::Null)
                            }
                            Some(r) => r.clone(),
                            // Methods other than Runtime.evaluate answer with their own
                            // dictionary (`Page.captureScreenshot` -> `{data}`).
                            None => v.clone(),
                        })
                    }
                }
            };
        callback(self, parsed);
    }

    /// A page asked for a new window (`target=_blank`, `window.open`, modified clicks):
    /// open a tab instead.
    /// A private page's tab is private too, in the same context (`opener`: its browser).
    fn popup_requested(
        &mut self,
        opener: Option<i32>,
        url: String,
        background: bool,
        user_gesture: bool,
    ) {
        if !user_gesture
            && !self
                .core
                .config
                .get_bool("content.javascript.can_open_tabs_automatically")
        {
            tracing::debug!("popup without user gesture blocked: {url}");
            return;
        }
        let background =
            background || (!user_gesture && self.core.config.get_bool("tabs.background"));
        let private = self.private_of(opener);
        let pos = self.new_tab_index(true);
        self.open_tab_in(&url, background, pos, private);
    }

    /// `on_before_popup` for a script popup (`window.open`, `target=_blank`): None blocks
    /// it (no user gesture and `content.javascript.can_open_tabs_automatically` off),
    /// else CEF creates it as a child view of the opener's window with these bounds and
    /// settings, so `window.open` returns its window and the popup keeps `window.opener`
    /// and its name. `popup_created` makes it a tab.
    fn popup_parent(
        &mut self,
        opener: i32,
        popup_id: i32,
        url: &str,
        background: bool,
        user_gesture: bool,
    ) -> Option<(cef::sys::cef_window_handle_t, Rect, BrowserSettings)> {
        if !user_gesture
            && !self
                .core
                .config
                .get_bool("content.javascript.can_open_tabs_automatically")
        {
            tracing::debug!("popup without user gesture blocked: {url}");
            return None;
        }
        let background =
            background || (!user_gesture && self.core.config.get_bool("tabs.background"));
        let settings = self.browser_settings_for(url);
        self.with_browser_window(Some(opener), |s| {
            let window = s.window.clone()?;
            s.pending_popups.push(PendingPopup {
                opener,
                popup_id,
                window: window.id(),
                url: url.to_string(),
                background,
            });
            Some((platform::parent_handle(&window), s.content_rect(), settings))
        })
    }

    /// CEF created the popup browser `on_before_popup` allowed: put it in a new tab of the
    /// window it was parented into, where `popup_requested` would have opened the tab.
    /// Matched by opener; a popup CEF reports no opener for takes the oldest record.
    fn popup_created(&mut self, browser: Browser, opener: i32) {
        let by_opener = self.pending_popups.iter().position(|p| p.opener == opener);
        let Some(i) = by_opener.or((opener == 0 && !self.pending_popups.is_empty()).then_some(0))
        else {
            return;
        };
        let p = self.pending_popups.remove(i);
        let adopted = self.with_window(p.window, |s| {
            tracing::info!(
                id = browser.identifier(),
                opener,
                url = p.url,
                "popup opened"
            );
            // CEF made it in its opener's request context: a private tab's popup is
            // private, and its tab says so.
            let mut pane = s.wrap_pane(browser.clone(), &p.url, !p.background);
            pane.private = s.private_of_browser(&browser, p.opener);
            let tab = s.new_tab(pane);
            let pos = s.new_tab_index(true);
            s.insert_tab(tab, p.background, pos);
        });
        if adopted.is_none()
            && let Some(h) = browser.host()
        {
            h.close_browser(1); // its window is gone
        }
    }

    fn quit(&mut self) {
        tracing::debug!(
            tabs = self.tabs.len(),
            pid = std::process::id(),
            "quit requested"
        );
        if self.quitting {
            return;
        }
        self.quitting = true;
        // A hidden results page closes with the rest (`total_browsers` counts it).
        self.serp_close_all(ermine_core::serp::Status::Cancelled);
        // From here on Chromium waits on its background threads (closing pages, then its
        // shutdown); on a busy machine they get no CPU unless boosted.
        crate::qos::quitting();
        self.quit_deadline = Some(Instant::now() + Duration::from_secs(3));
        // A clean quit leaves no crash-recovery session (written by the pump watch).
        self.crash_clear();
        self.rpc_emit("quit", serde_json::json!({}));
        crate::rpc::shutdown();
        // Session cookies stay on disk for a start that will restore this run's tabs; a
        // quit before the start's tabs opened leaves them for the next start to decide.
        let restore_next = self.restore_next || self.core.config.get_bool("auto_save.session");
        let decision = crate::cookies::at_quit(self.initial_tabs_opened, restore_next);
        tracing::info!(target: crate::NOTICE, restore_next, ?decision, "cookies: session cookies at quit");
        crate::cookies::apply(decision);
        // A quit before the first tab opened (a signal, the startup watchdog, a hidden
        // start that was never shown) has nothing to save, and an empty `_autosave` would
        // replace the session it was to restore. A hidden results page is no tab.
        if self.core.config.get_bool("auto_save.session")
            && (self.initial_tabs_opened || self.total_browsers() > self.serp_browsers())
        {
            let s = self.snapshot_session();
            if let Err(e) = session::save("_autosave", &s) {
                tracing::warn!("auto_save.session: {e}");
            }
        }
        if self.total_browsers() == 0 {
            self.should_exit = true;
            return;
        }
        // Every pane of every window closes; `browser_closed` exits once all are gone.
        let tabs = std::mem::take(&mut self.tabs);
        for tab in tabs {
            let id = tab.id();
            for pane in tab.into_panes() {
                self.retire_pane(pane, id);
            }
        }
        for o in &mut self.others {
            for pane in std::mem::take(&mut o.tabs)
                .into_iter()
                .flat_map(Tab::into_panes)
            {
                let Some(browser) = &pane.browser else {
                    continue; // discarded: nothing to close
                };
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
                let mut pane = pane;
                pane.last_used = Instant::now(); // in `closing_panes`: since when it waits
                o.closing_panes.push(pane);
            }
        }
    }

    // --- keys ------------------------------------------------------------------------------

    /// A key press delivered to the web view. Returns whether the page must not see it.
    pub fn page_key_press(&mut self, cef_ev: &KeyEvent) -> bool {
        self.last_page_key = Some(Instant::now());
        let Some(core_ev) = keymap::from_cef(cef_ev) else {
            return false;
        };
        if self.platform_shortcut(&core_ev) {
            return true;
        }
        if matches!(self.core.modeman.mode, KeyMode::Command | KeyMode::Prompt) {
            // The web view still has keyboard focus (Linux/X11): route to the command line.
            // A key no binding took is the command line's: text, editing keys, and on
            // Linux paste, copy and cut (`keymap::cef_to_egui`).
            let filtered = self.chrome_key(&core_ev);
            if !filtered {
                self.push_egui_events(keymap::cef_to_egui(cef_ev, paste_selection));
            }
            return true;
        }
        // The key hint's paging and help keys, while it is shown.
        if self.keyhint_key(&core_ev) {
            return true;
        }
        // Insert mode is entered from the page's focus signals (`js/insert.js`, per
        // input.insert_mode.*), never from a keypress: bound keys work even while a page
        // has auto-focused a field, as in qutebrowser.
        self.editable_focused = cef_ev.focus_on_editable_field != 0;
        self.escape_to_page = ModeManager::escape_reaches_page(self.core.modeman.mode, &core_ev)
            .then(|| self.current_id().map(|id| (id, Instant::now())))
            .flatten();
        if self.escape_to_page.is_some() {
            self.link_nav_escape();
        }
        // A focused field keeps Shift+arrows (`ModeManager::field_keeps`); only for this
        // key, so keys from elsewhere (macros, `fake-key`) are not judged by it.
        self.core
            .modeman
            .set_editable_focused(self.editable_focused);
        let filtered = self
            .core
            .modeman
            .handle_keypress(&core_ev, false, Instant::now());
        self.core.modeman.set_editable_focused(false);
        self.process_mode_events();
        // A key typed into a field (a password, say) is logged without its text.
        tracing::trace!(
            "page key {} -> filtered={filtered}",
            if typing_mode(self.core.modeman.mode) && !core_ev.info().is_special() {
                "<text>".to_string()
            } else {
                format!("{core_ev:?}")
            }
        );
        if !filtered && self.edit_chord(&core_ev) {
            return true;
        }
        filtered
    }

    /// A key-down the page left unhandled (CEF's `on_key_event`: no listener called
    /// `preventDefault`; a `<dialog>` closing on it does not count). An Escape that
    /// `page_key_press` let through in normal or insert mode then closes a popup the page
    /// does not close on Escape, with a press outside it (`js/dismiss.js`): Jenkins's
    /// tippy.js dropdowns close only on a mousedown or click outside, so after a hint
    /// opened one, no key closed it (2.0.1).
    pub fn page_key_unhandled(&mut self, browser: i32, cef_ev: &KeyEvent) {
        let Some((pane, at)) = self.escape_to_page.take() else {
            return;
        };
        let escape = keymap::from_cef(cef_ev)
            .is_some_and(|ev| ev.key == Key::ESCAPE && ev.modifiers == Modifiers::NONE);
        if !escape || pane != browser || at.elapsed() > Duration::from_secs(2) {
            return;
        }
        tracing::debug!(pane, "escape: the page left it unhandled");
        self.world_eval(
            pane,
            &Doc::default(),
            DISMISS_JS,
            Eval::VALUE,
            |_s, r| match r {
                Ok(serde_json::Value::Null) => {}
                Ok(n) => tracing::debug!(expanded = %n, "escape: pressed outside the open popup"),
                Err(e) => tracing::debug!("escape: {e}"),
            },
        );
    }

    /// macOS: `⌘x`/`⌘c`/`⌘v`/`⌘a`/`⌘z`/`⌘⇧z` that no binding took run the edit command
    /// on the focused pane's focused frame. A parented CEF view gets them from nowhere
    /// else: Cocoa routes them through an Edit menu, which Ermine does not have, so they
    /// did nothing in a field (0.25 included). Consumed, so a page never sees them twice.
    fn edit_chord(&mut self, ev: &CoreKeyEvent) -> bool {
        if !cfg!(target_os = "macos") {
            return false; // Linux: Chromium handles Ctrl+x/c/v itself.
        }
        let key = |c: u8| ev.key == Key(c as u32);
        let shift_z = ev.modifiers == (Modifiers::META | Modifiers::SHIFT) && key(b'Z');
        if ev.modifiers != Modifiers::META && !shift_z {
            return false;
        }
        let Some(frame) = self.current_browser().and_then(|b| b.focused_frame()) else {
            return false;
        };
        let what = if shift_z {
            frame.redo();
            "redo"
        } else if key(b'X') {
            frame.cut();
            "cut"
        } else if key(b'C') {
            frame.copy();
            "copy"
        } else if key(b'V') {
            frame.paste();
            "paste"
        } else if key(b'A') {
            frame.select_all();
            "select all"
        } else if key(b'Z') {
            frame.undo();
            "undo"
        } else {
            return false;
        };
        tracing::debug!(what, "edit chord");
        true
    }

    /// Key release delivered to the web view: swallow unless the press was forwarded.
    pub fn page_key_release(&mut self, cef_ev: &KeyEvent) -> bool {
        if matches!(self.core.modeman.mode, KeyMode::Command | KeyMode::Prompt) {
            // A release is never an edit key: nothing is read.
            self.push_egui_events(keymap::cef_to_egui(cef_ev, |_| None));
            return true;
        }
        match keymap::from_cef(cef_ev) {
            Some(core_ev) => self.core.modeman.handle_keyrelease(&core_ev),
            None => false,
        }
    }

    /// Keys the platform owns regardless of mode. Cmd-Q on macOS: Cocoa's menu key equivalent
    /// is unreliable with Chromium's view as first responder (it sometimes consumes the event),
    /// so quit is handled here before the mode manager sees the key.
    fn platform_shortcut(&mut self, ev: &CoreKeyEvent) -> bool {
        if cfg!(target_os = "macos")
            && ev.modifiers == Modifiers::META
            && ev.key == Key(b'Q' as u32)
        {
            self.quit_confirmed(None);
            return true;
        }
        false
    }

    /// A key press meant for the chrome (command line). Returns whether a binding consumed it.
    fn chrome_key(&mut self, core_ev: &CoreKeyEvent) -> bool {
        if self.jump_key(core_ev)
            || self.choice_digit(core_ev)
            || self.keys_key(core_ev)
            || self.keyhint_key(core_ev)
        {
            return true;
        }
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
        let mut any = false;
        loop {
            let events = self.core.modeman.take_events();
            if events.is_empty() {
                break;
            }
            any = true;
            for ev in events {
                match ev {
                    ModeEvent::Execute { command, count } => self.run_command_line(&command, count),
                    ModeEvent::KeystringUpdated { mode, keystring } => {
                        self.state.keystring = keystring.clone();
                        if mode == KeyMode::Hint {
                            self.hint_partial_key(&keystring);
                        }
                    }
                    ModeEvent::HintFilter(filter) => self.hint_filter(&filter),
                    ModeEvent::KeyHint(prefix) => self.keyhint_show(prefix),
                    ModeEvent::Entered(mode) => {
                        tracing::debug!("entered {mode}");
                        self.rpc_emit(
                            "mode.entered",
                            serde_json::json!({"mode": mode.to_string()}),
                        );
                        if mode == KeyMode::Command {
                            self.state.focus_cmdline = true;
                            self.focus_chrome();
                            self.completion_requested = false;
                            self.history_pos = None;
                            self.update_completion();
                        }
                        if mode == KeyMode::Prompt {
                            self.state.focus_cmdline = true;
                            self.focus_chrome();
                        }
                        if mode == KeyMode::Caret {
                            self.caret_enter();
                        }
                    }
                    ModeEvent::Left { mode, new_mode } => {
                        tracing::debug!("left {mode} -> {new_mode}");
                        self.rpc_emit(
                            "mode.left",
                            serde_json::json!({"mode": mode.to_string(), "new_mode": new_mode.to_string()}),
                        );
                        if mode == KeyMode::Command {
                            self.search_left_cmdline();
                            self.state.cmdline.clear();
                            self.completion = None;
                            self.completion_cache = None;
                            self.history_pos = None;
                            self.set_completion_view();
                            self.focus_page();
                        }
                        if mode == KeyMode::Insert {
                            self.editable_focused = true; // stay in normal mode until focus moves
                        }
                        if mode == KeyMode::Hint {
                            self.hint_stop();
                        }
                        if mode == KeyMode::Caret {
                            self.cmdline_from_caret = new_mode == KeyMode::Command;
                            self.caret_leave();
                        }
                        if matches!(mode, KeyMode::Prompt | KeyMode::Yesno)
                            && let Some(p) = self.active_prompt.take()
                        {
                            // Left by Escape or a mode switch: the prompt is cancelled.
                            self.state.cmdline.clear();
                            self.state.prompt = None;
                            self.state.completion = None;
                            self.relayout();
                            self.finish_prompt(p, PromptAnswer::Cancel);
                            self.focus_page();
                            self.show_next_prompt();
                        }
                    }
                    ModeEvent::RegisterKey { mode, key } => match mode.name() {
                        "set_mark" => self.cmd_set_mark(&key),
                        "jump_mark" => self.cmd_jump_mark(&key),
                        "record_macro" => self.macro_start(&key),
                        "run_macro" => {
                            let count = self.macro_pending_count.take().unwrap_or(1);
                            self.macro_replay(&key, count);
                        }
                        _ => {}
                    },
                    ModeEvent::Error(e) => {
                        self.state.message = Some(e);
                        self.state.message_level = ui::MessageLevel::Error;
                    }
                }
            }
        }
        // Label changes from the keystring go to the page once the key's events are done:
        // a completed hint first clears the keystring (all labels shown again), then runs
        // `hint-follow`, which leaves the mode.
        self.hint_flush();
        // Only when something changed: `tick` runs this at every wake-up, which is every
        // CEF heartbeat (30 Hz) while Chromium is busy, and redrew the chrome each time.
        if any || self.state.mode != self.core.modeman.mode {
            self.state.mode = self.core.modeman.mode;
            self.request_redraw();
        }
    }

    // --- commands --------------------------------------------------------------------------

    fn resolve_variable(url: &str, title: &str, name: &str) -> Result<String, String> {
        let parsed = url::Url::parse(url).map_err(|_| "Current URL is invalid!".to_string());
        let port = |u: &url::Url| u.port().map(|p| p.to_string()).unwrap_or_default();
        Ok(match name {
            // Without the password, as qutebrowser does (`{url:password}` and `{url:auth}`
            // name it on purpose): a spawned command's arguments are visible to `ps`.
            "url" | "url:pretty" | "url:yank" => without_password(url),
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
        // The commands' names, not their arguments (URLs, search terms, `:insert-text`).
        tracing::debug!(count, chars = text.chars().count(), "command line: {}", {
            let names: Vec<&str> = text
                .split(";;")
                .filter_map(|c| c.split_whitespace().next())
                .collect();
            names.join(" ;; ")
        });
        self.rpc_emit("command", serde_json::json!({"text": text, "count": count}));
        self.macro_note(text, count);
        let mode = self.core.modeman.mode;
        let (url, title) = (self.state.url.clone(), self.state.title.clone());
        // `/TEXT` and `?TEXT` are searches, from the command line, RPC and macros alike.
        let line = ermine_core::search::command_line(text);
        // Each command is checked in the mode it runs in: `V` enters caret mode, then
        // runs a caret-mode command.
        let parsed = runner::run_deferred(
            &line,
            count,
            &self.core.registry,
            &self.core.parser_config,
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
            let inv = inv.and_then(|inv| {
                runner::check_mode(&self.core.registry, &inv.name, self.core.modeman.mode)
                    .map(|()| inv)
            });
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
        self.show_message(ui::MessageLevel::Error, msg);
    }

    fn info(&mut self, msg: String) {
        tracing::info!("{msg}");
        self.show_message(ui::MessageLevel::Info, msg);
    }

    /// A statusbar message whose text stays out of the log: the log gets `what` instead.
    /// For text that is the user's or a page's: what went to the clipboard, a username,
    /// what a spawned process printed.
    pub(crate) fn info_unlogged(&mut self, what: &str, msg: String) {
        tracing::info!("{what} (message not logged)");
        self.show_message(ui::MessageLevel::Info, msg);
    }

    /// [`info_unlogged`](Self::info_unlogged) for an error.
    pub(crate) fn error_unlogged(&mut self, what: &str, msg: String) {
        tracing::warn!("{what} (message not logged)");
        self.show_message(ui::MessageLevel::Error, msg);
    }

    fn show_message(&mut self, level: ui::MessageLevel, msg: String) {
        let name = match level {
            ui::MessageLevel::Error => "error",
            _ => "info",
        };
        self.message_shown(name, &msg);
        self.state.message = Some(msg);
        self.state.message_level = level;
        self.request_redraw();
    }

    /// Record a statusbar message for RPC: the capture of a running `command.run` and the
    /// `message` event.
    fn message_shown(&mut self, level: &str, msg: &str) {
        if let Some(c) = self.rpc_capture.last_mut() {
            c.push((level.to_string(), msg.to_string()));
        }
        self.rpc_emit("message", serde_json::json!({"level": level, "text": msg}));
    }

    fn execute(&mut self, inv: Invocation) {
        if let Some(tag) = self
            .core
            .registry
            .get(&inv.name)
            .and_then(|s| s.remote.clone())
        {
            self.rpc_invoke_remote(&inv, &tag);
            return;
        }
        let args = &inv.args;
        let count = inv.count;
        let n = count.unwrap_or(1) as i64;
        match inv.name.as_str() {
            "nop" => {}
            "open" => {
                let mut url = match args.pos(0) {
                    Some(u) => self.fuzzy_url(u),
                    None => self.default_page(),
                };
                if args.flag("secure") {
                    url = url.replacen("http://", "https://", 1);
                }
                if args.flag("window") {
                    match args.flag("private") {
                        true => self.open_window(vec![url], 0, true),
                        false => self.open_window_here(url),
                    }
                } else if args.flag("private") {
                    // A private tab of its own: a new context, which its panes, its
                    // pop-ups and the tabs opened from its links share.
                    let private = self.new_private();
                    if private.is_some() {
                        let pos = self.new_tab_index(args.flag("related"));
                        self.open_tab_in(&url, args.flag("bg"), pos, private);
                    }
                } else if args.flag("pane") {
                    self.add_pane(&url);
                } else if args.flag("tab") || args.flag("bg") || args.flag("related") {
                    let pos = self.new_tab_index(args.flag("related"));
                    self.open_tab(&url, args.flag("bg"), pos);
                } else {
                    self.navigate(&url);
                }
            }
            "home" => {
                let url = self.start_page();
                self.navigate(&url);
            }
            "back" | "forward" => self.cmd_history(inv.name == "back", n, nav::Target::of(args)),
            "reload" => {
                if let Some(b) = self.current_browser() {
                    if args.flag("force") {
                        b.reload_ignore_cache()
                    } else {
                        b.reload()
                    }
                }
            }
            "stop" => {
                if let Some(b) = self.current_browser() {
                    b.stop_load();
                }
            }
            "print" => {
                if let Some(h) = self.host() {
                    h.print();
                }
            }
            "devtools-focus" => self.cmd_devtools_focus(),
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
                let call = match args.pos(0).unwrap_or("") {
                    "up" => format!("by(0, {})", -step),
                    "down" => format!("by(0, {step})"),
                    "left" => format!("by({}, 0)", -step),
                    "right" => format!("by({step}, 0)"),
                    "top" => "toPerc(0, false)".to_string(),
                    "bottom" => "toPerc(1, false)".to_string(),
                    "page-up" => format!("page(0, -{n})"),
                    "page-down" => format!("page(0, {n})"),
                    "page-left" => format!("page(-{n}, 0)"),
                    "page-right" => format!("page({n}, 0)"),
                    other => return self.error(format!("scroll: Invalid value {other} - expected one of: up, down, left, right, top, bottom, page-up, page-down, page-left, page-right")),
                };
                self.scroll_js(&call);
            }
            "scroll-px" => {
                let x: i64 = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(0);
                let y: i64 = args.pos(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                self.scroll_js(&format!("by({}, {})", x * n, y * n));
            }
            "scroll-page" => {
                let x: f64 = args.pos(0).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                let y: f64 = args.pos(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                self.scroll_js(&format!("page({}, {})", x * n as f64, y * n as f64));
            }
            "scroll-to-perc" => {
                let perc: f64 = match (count, args.pos(0).and_then(|v| v.parse::<f64>().ok())) {
                    (Some(c), _) => c as f64,
                    (None, Some(p)) => p,
                    (None, None) => 100.0,
                };
                let perc = perc.clamp(0.0, 100.0) / 100.0;
                self.scroll_js(&format!("toPerc({perc}, {})", args.flag("horizontal")));
            }
            "scroll-to-anchor" => {
                if let Some(name) = args.pos(0) {
                    self.eval_js(&format!("location.hash = {}", js_string(name)));
                }
            }
            "zoom-in" | "zoom-out" | "zoom" => self.zoom(&inv.name, args.pos(0), count),
            "yank" if args.pos(0) == Some("selection") => {
                self.yank_selection(args.flag("sel"), args.flag("quiet"), args.flag("keep"))
            }
            "yank" => self.yank(args.pos(0).unwrap_or("url"), args.flag("quiet")),
            "move-to-next-char"
            | "move-to-prev-char"
            | "move-to-next-word"
            | "move-to-end-of-word"
            | "move-to-prev-word"
            | "move-to-next-line"
            | "move-to-prev-line"
            | "move-to-start-of-line"
            | "move-to-end-of-line"
            | "move-to-start-of-next-block"
            | "move-to-start-of-prev-block"
            | "move-to-end-of-next-block"
            | "move-to-end-of-prev-block"
            | "move-to-start-of-document"
            | "move-to-end-of-document" => self.cmd_move_to(&inv.name, n.max(1) as usize),
            "selection-toggle" | "selection-drop" | "selection-reverse" => {
                self.cmd_selection(&inv.name, args.flag("line"), args.flag("on"))
            }
            "selection-follow" => self.cmd_selection_follow(args.flag("tab")),
            "search" => {
                let text = args.pos(0).unwrap_or("").to_string();
                self.cmd_search(&text, args.flag("reverse"));
            }
            "search-next" | "search-prev" => {
                self.cmd_search_step(inv.name == "search-prev", n.max(1) as usize)
            }
            "jseval" => {
                let code = args.pos(0).unwrap_or("").to_string();
                self.eval_js(&code);
            }
            "hint" => self.cmd_hint(args),
            "hint-follow" => self.cmd_hint_follow(args.flag("select"), args.pos(0)),
            "mode-enter" => {
                if let Err(e) = self.core.modeman.mode_enter(args.pos(0).unwrap_or("")) {
                    self.error(e.to_string());
                }
                // Now, as for mode-leave: from RPC or a `;;` chain, the next command would
                // otherwise run before the mode's entry (caret mode's selection) is set up.
                self.process_mode_events();
            }
            "mode-leave" => {
                if let Err(e) = self.core.modeman.mode_leave() {
                    self.error(e.to_string());
                }
                // Now, not at the next key: from RPC or a `;;` chain, a stale "left hint"
                // event would otherwise end the next hint session as soon as it starts.
                self.process_mode_events();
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
                self.history_pos = None;
                self.update_completion();
            }
            "command-accept" => {
                let text = self.state.cmdline.clone();
                let rapid = args.flag("rapid");
                let entry = text.trim_start_matches(':').trim().to_string();
                // `completion.cmd_history_max_items`: 0 keeps none, -1 keeps up to
                // `CMD_HISTORY_HARD_CAP`.
                let max = self.core.config.get_int("completion.cmd_history_max_items");
                self.cmd_history
                    .set_cap(hard_capped(max, CMD_HISTORY_HARD_CAP));
                if !entry.is_empty() {
                    let now = Instant::now();
                    match self.cmd_history.last() {
                        // Run again: used now.
                        Some(last) if *last == entry => {
                            self.cmd_history.touch(self.cmd_history.len() - 1, now)
                        }
                        _ => self.cmd_history.push(now, entry),
                    }
                }
                if !rapid {
                    self.cmdline_accepted = self.core.modeman.mode == KeyMode::Command;
                    let _ = self
                        .core
                        .modeman
                        .leave(KeyMode::Command, "command accepted", true);
                }
                self.run_command_line(&text, None);
            }
            "completion-item-focus" => {
                let which = args.pos(0).unwrap_or("next").to_string();
                if args.flag("history") && self.history_step(&which) {
                    return;
                }
                let Some(focus) = Focus::parse(&which) else {
                    return self.error(format!("completion-item-focus: invalid direction {which}"));
                };
                self.completion_requested = true;
                if self.completion.is_none() {
                    self.update_completion();
                }
                let moved = self.completion.as_mut().is_some_and(|c| c.focus(focus));
                if moved {
                    self.apply_completion_text();
                } else {
                    self.set_completion_view();
                }
            }
            "completion-item-yank" => {
                let text = self
                    .completion
                    .as_ref()
                    .and_then(|c| c.selected_item())
                    .map(|i| i.text.clone());
                match text {
                    Some(t) => match clipboard_set(&t) {
                        Ok(()) => {
                            self.info_unlogged("yanked a completion item", format!("Yanked {t}"))
                        }
                        Err(e) => self.error(e),
                    },
                    None => self.error("No completion item selected".into()),
                }
            }
            "completion-item-del" => self.cmd_completion_item_del(),
            "cmd-repeat-last" => {
                if let Some((text, c)) = self.last_command.get(&self.core.modeman.mode).cloned() {
                    self.run_command_line(&text, count.or(c));
                }
            }
            "later" => {
                let ms: u64 = match args.pos(0).and_then(|v| v.parse().ok()) {
                    Some(ms) => ms,
                    None => return self.error("later: duration must be an integer (ms)".into()),
                };
                let cmd = args.rest(1).join(" ");
                if cmd.is_empty() {
                    return self.error("later: command required".into());
                }
                self.delayed
                    .push((Instant::now() + Duration::from_millis(ms), cmd));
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
            // `--leave` (Escape in normal mode) leaves only fullscreen a page asked for, as in
            // qutebrowser: a video's or a slideshow's element fullscreen. It used to take the
            // window out of fullscreen too, which `window.fullscreen` users hit at every Escape.
            "fullscreen" if args.flag("leave") && self.state.pane_fs.is_none() => {
                self.eval_js("document.fullscreenElement && document.exitFullscreen()");
            }
            // Under `pane-fullscreen` Escape first ends a page's own fullscreen (a video),
            // and only when there was none the pane's.
            "fullscreen" if args.flag("leave") => {
                self.eval_js_result(
                    "document.fullscreenElement ? (document.exitFullscreen(), true) : false",
                    |s, r| {
                        if !matches!(r, Ok(serde_json::Value::Bool(true))) {
                            s.pane_fullscreen_leave();
                        }
                    },
                );
            }
            "fullscreen" => {
                if let Some(w) = &self.window {
                    let on = if args.flag("enter") {
                        true
                    } else {
                        w.fullscreen().is_none()
                    };
                    w.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
                }
            }
            "navigate" => self.cmd_navigate(args.pos(0).unwrap_or(""), n, nav::Target::of(args)),
            "quit" => self.cmd_quit(args.flag("save"), args.pos(0)),
            "close" => match self.window.as_ref().map(|w| w.id()) {
                Some(id) => self.close_window_or_quit(id),
                None => self.quit_confirmed(None),
            },
            "tab-next" => self.tab_step(n),
            "tab-prev" => self.tab_step(-n),
            "tab-close" => {
                let idx = match count {
                    Some(c) => c.saturating_sub(1),
                    None => self.current,
                };
                // tabs.select_on_remove = next; --prev or --opposite flip it.
                self.select_prev_on_close =
                    idx == self.current && (args.flag("prev") || args.flag("opposite"));
                if !self.close_tab(idx, args.flag("force")) {
                    self.select_prev_on_close = false;
                }
            }
            "tab-focus" => {
                let index = args.pos(0).map(str::to_string);
                self.tab_focus(index.as_deref(), count, args.flag("no-last"));
            }
            "tab-select" => {
                let index = args.pos(0).map(str::to_string);
                self.tab_select(index.as_deref(), count);
            }
            "tab-move" => {
                let index = args.pos(0).map(str::to_string);
                self.tab_move(index.as_deref(), count);
            }
            "tab-only" => {
                let close_pinned = args.value("pinned") == Some("close");
                let keep_prev = args.flag("prev");
                let keep_next = args.flag("next");
                let cur = self.current;
                let force = args.flag("force") || close_pinned;
                let victims: Vec<usize> = (0..self.tabs.len())
                    .filter(|&i| i != cur)
                    .filter(|&i| !(keep_prev && i < cur) && !(keep_next && i > cur))
                    .filter(|&i| close_pinned || !self.tabs[i].pinned())
                    .collect();
                // Closing removes the tab at once: go from the end so indices hold.
                for i in victims.into_iter().rev() {
                    self.close_tab(i, force);
                }
            }
            "tab-clone" => {
                // The copy of a private tab shares its context; `--private` gives the copy
                // one of its own.
                let private = match args.flag("private") {
                    true => self.new_private(),
                    false => self.cur_private(),
                };
                if args.flag("private") && private.is_none() {
                    return;
                }
                if args.flag("window") {
                    let url = self.state.url.clone();
                    self.open_window_in(vec![SessionTab::single(&url)], 0, private);
                } else {
                    let url = self.state.url.clone();
                    let pos = self.new_tab_index(true);
                    self.open_tab_in(&url, args.flag("bg"), pos, private);
                }
            }
            "tab-pin" => {
                let idx = count.map_or(self.current, |c| c.saturating_sub(1));
                if let Some(t) = self.tabs.get_mut(idx) {
                    t.set_pinned(!t.pinned());
                    self.sync_chrome();
                    self.request_redraw();
                } else {
                    self.error(format!("There's no tab with index {}!", idx + 1));
                }
            }
            "tab-mute" => {
                let idx = count.map_or(self.current, |c| c.saturating_sub(1));
                if let Some(t) = self.tabs.get_mut(idx) {
                    // Every pane of the tab, following the focused one.
                    let muted = !t.focused_pane().muted;
                    for p in t.panes_mut() {
                        p.muted = muted;
                        if let Some(h) = p.browser.as_ref().and_then(|b| b.host()) {
                            h.set_audio_muted(muted as i32);
                        }
                    }
                    self.sync_chrome();
                    self.request_redraw();
                } else {
                    self.error(format!("There's no tab with index {}!", idx + 1));
                }
            }
            "undo" => {
                if args.flag("window") {
                    match self.closed_tabs.pop() {
                        Some(tab) => self.open_window_tabs(vec![tab], 0, false),
                        None => self.error("Nothing to undo!".into()),
                    }
                } else {
                    let depth = count
                        .or_else(|| args.pos(0).and_then(|d| d.parse().ok()))
                        .unwrap_or(1)
                        .max(1);
                    if depth > self.closed_tabs.len() {
                        self.error("Nothing to undo!".into());
                    } else if let Some(tab) =
                        self.closed_tabs.remove(self.closed_tabs.len() - depth)
                    {
                        let pos = self.new_tab_index(true);
                        self.open_session_tab(&tab, false, pos);
                    }
                }
            }
            // qutebrowser's `:set` without an option: the settings page.
            "set" if args.pos(0).is_none() => self.navigate("ermine://settings"),
            "set" => self.cmd_set(
                args.pos(0),
                args.pos(1),
                args.flag("temp"),
                args.flag("print"),
                args.value("pattern"),
            ),
            "bind" => {
                let mode = args.value("mode").unwrap_or("normal").to_string();
                match (args.pos(0), args.pos(1)) {
                    (None, _) => {
                        self.error("bind: key required (:bind [-m mode] key [command])".into())
                    }
                    (Some(key), None) if args.flag("default") => {
                        if self.core.config.restore_binding(&mode, key) {
                            self.core.apply_config();
                            self.sync_blocking_config();
                            self.persist_config();
                        }
                        self.info(format!(
                            "{key} restored to its default binding in {mode} mode"
                        ));
                    }
                    (Some(key), None) => {
                        let msg = match KeySequence::parse(key) {
                            Ok(seq) => match self
                                .core
                                .modeman
                                .config()
                                .bindings_for(&mode)
                                .find(|(k, _)| **k == seq)
                            {
                                Some((_, cmd)) => {
                                    format!("{key} is bound to '{cmd}' in {mode} mode")
                                }
                                None => format!("{key} is unbound in {mode} mode"),
                            },
                            Err(e) => format!("Invalid key: {e}"),
                        };
                        self.info(msg);
                    }
                    (Some(key), Some(command)) => {
                        if let Err(e) = KeySequence::parse(key) {
                            return self.error(format!("bind: invalid key {key}: {e}"));
                        }
                        if !self
                            .core
                            .registry
                            .names()
                            .any(|n| n == command.split_whitespace().next().unwrap_or(""))
                            && !self
                                .core
                                .parser_config
                                .aliases
                                .contains_key(command.split_whitespace().next().unwrap_or(""))
                        {
                            return self.error(format!("bind: no such command: {command}"));
                        }
                        self.core
                            .config
                            .bind(&mode, key, Some(command), Scope::Auto);
                        self.core.apply_config();
                        self.sync_blocking_config();
                        self.persist_config();
                    }
                }
            }
            "unbind" => {
                let mode = args.value("mode").unwrap_or("normal").to_string();
                let key = args.pos(0).unwrap_or("").to_string();
                if let Err(e) = KeySequence::parse(&key) {
                    return self.error(format!("unbind: invalid key {key}: {e}"));
                }
                self.core.config.bind(&mode, &key, None, Scope::Auto);
                self.core.apply_config();
                self.sync_blocking_config();
                self.persist_config();
            }
            "config-cycle" => {
                let Some(option) = args.pos(0).map(str::to_string) else {
                    return self.error("config-cycle: option required".into());
                };
                let mut values: Vec<String> = args.rest(1).to_vec();
                if values.is_empty() {
                    values = vec!["true".into(), "false".into()];
                }
                let pattern = match self.parse_pattern(args.value("pattern")) {
                    Ok(p) => p,
                    Err(e) => return self.error(e),
                };
                let refs: Vec<&str> = values.iter().map(String::as_str).collect();
                match self.core.config.cycle(
                    &option,
                    &refs,
                    pattern.as_ref(),
                    scope_of(args.flag("temp")),
                ) {
                    Ok(v) => {
                        self.after_config_change(args.flag("temp"));
                        if args.flag("print") {
                            self.info(format!("{option} = {v}"));
                        }
                        self.setting_note(&option);
                    }
                    Err(e) => self.error(e.to_string()),
                }
            }
            "config-unset" => {
                let Some(option) = args.pos(0).map(str::to_string) else {
                    return self.error("config-unset: option required".into());
                };
                let pattern = match self.parse_pattern(args.value("pattern")) {
                    Ok(p) => p,
                    Err(e) => return self.error(e),
                };
                if ermine_core::config::spec(&option).is_none() {
                    return self.error(format!("No option '{option}'"));
                }
                self.core
                    .config
                    .unset(&option, pattern.as_ref(), scope_of(args.flag("temp")));
                self.after_config_change(args.flag("temp"));
            }
            "config-source" => {
                let file = args.pos(0).map(|f| {
                    std::path::PathBuf::from(f.replacen(
                        "~/",
                        &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                        1,
                    ))
                });
                self.core.load_config_files(file.as_deref());
                let warnings = std::mem::take(&mut self.core.config_warnings);
                if warnings.is_empty() {
                    self.info("Config loaded".into());
                } else {
                    for w in warnings {
                        self.error(w);
                    }
                }
            }
            "config-diff" => {
                let changed: Vec<String> = ermine_core::settings::SETTINGS
                    .iter()
                    .filter(|s| self.core.config.is_customized(s.name))
                    .map(|s| format!("{} = {}", s.name, self.core.config.get(s.name)))
                    .collect();
                if changed.is_empty() {
                    self.info("No customized options".into());
                } else {
                    self.info(changed.join("; "));
                }
            }
            "history-clear" => {
                if args.flag("force") {
                    self.history.clear();
                    self.info("History cleared".into());
                } else {
                    self.ask_yesno(
                        "Clear all browsing history?".into(),
                        false,
                        Box::new(|s, yes| {
                            if yes {
                                s.history.clear();
                                s.info("History cleared".into());
                            }
                        }),
                    );
                }
            }
            "prompt-accept" => {
                let value = args.pos(0).map(str::to_string);
                self.prompt_save = args.flag("save");
                self.prompt_accept(value);
                self.prompt_save = false;
            }
            "prompt-item-focus" => {
                let which = args.pos(0).unwrap_or("next").to_string();
                self.prompt_item_focus(&which);
            }
            "prompt-yank" => {
                let text = match &self.active_prompt {
                    Some(p) => match &p.kind {
                        PromptKind::Choice {
                            items, selected, ..
                        } => items.get(*selected).cloned(),
                        PromptKind::Jump { picker, .. } => picker
                            .visible()
                            .get(picker.selected())
                            .map(|r| r.target.clone())
                            .filter(|t| !t.is_empty()),
                        _ => Some(p.title.clone()),
                    },
                    None => None,
                };
                match text {
                    Some(t) => match clipboard_set(&t) {
                        Ok(()) => self.info("Yanked prompt text".into()),
                        Err(e) => self.error(e),
                    },
                    None => self.error("No prompt active".into()),
                }
            }
            "prompt-fileselect-external" => self.cmd_prompt_fileselect_external(),
            "download"
            | "download-cancel"
            | "download-clear"
            | "download-delete"
            | "download-open"
            | "download-remove"
            | "download-retry"
            | "download-bar-toggle"
            | "prompt-open-download" => self.cmd_download(&inv),
            "session-save" => {
                let name = match (args.pos(0), args.flag("current")) {
                    (Some(n), _) => n.to_string(),
                    (None, true) => match &self.current_session {
                        Some(n) => n.clone(),
                        None => return self.error("No session loaded currently!".into()),
                    },
                    (None, false) => self.default_session_name(),
                };
                if !session::valid_name(&name) {
                    return self.error(format!("Invalid session name: {name}"));
                }
                if name.starts_with('_') && !args.flag("force") {
                    return self.error(format!(
                        "{name} is an internal session, use --force to save anyway"
                    ));
                }
                let s = self.snapshot_session();
                match session::save(&name, &s) {
                    Ok(()) => {
                        // install.sh's upgrade saves `_upgrade` and quits; the new build
                        // loads it at its start, with this run's session cookies.
                        if name == "_upgrade" {
                            self.restore_next = true;
                        }
                        if !args.flag("quiet") {
                            self.info(format!("Saved session {name}."));
                        }
                    }
                    Err(e) => self.error(format!("Error while saving session: {e}")),
                }
            }
            "session-load" => {
                let Some(name) = args.pos(0).map(str::to_string) else {
                    return self.error("session-load: name required".into());
                };
                if !session::valid_name(&name) {
                    return self.error(format!("Invalid session name: {name}"));
                }
                if name.starts_with('_') && !args.flag("force") {
                    return self.error(format!(
                        "{name} is an internal session, use --force to load anyway"
                    ));
                }
                match session::load(&name) {
                    Ok(s) => {
                        if s.tabs.is_empty() {
                            return self.error(format!("Session {name} has no tabs"));
                        }
                        self.load_session_tabs(&s, args.flag("clear"));
                        if !args.flag("temp") {
                            self.current_session = Some(name.clone());
                        }
                        if args.flag("delete")
                            && let Err(e) = session::delete(&name)
                        {
                            self.error(format!("Error while deleting session: {e}"));
                        }
                    }
                    Err(e) => self.error(e),
                }
            }
            "session-delete" => {
                let Some(name) = args.pos(0).map(str::to_string) else {
                    return self.error("session-delete: name required".into());
                };
                if !session::valid_name(&name) || !session::exists(&name) {
                    return self.error(format!("Session {name} not found!"));
                }
                if name.starts_with('_') && !args.flag("force") {
                    return self.error(format!(
                        "{name} is an internal session, use --force to delete anyway"
                    ));
                }
                match session::delete(&name) {
                    Ok(()) => self.info(format!("Deleted session {name}.")),
                    Err(e) => self.error(format!("Error while deleting session: {e}")),
                }
            }
            "tab-give" => self.cmd_tab_give(args.pos(0), args.flag("private")),
            "tab-take" => match args.pos(0) {
                Some(spec) => self.cmd_tab_take(spec),
                None => self.error("tab-take: index is required".into()),
            },
            "window-only" => self.cmd_window_only(),
            "help" | "history" | "version" | "messages" => {
                let url = match inv.name.as_str() {
                    "help" => match args.pos(0) {
                        Some(t) => format!("ermine://help/{}", t.trim_start_matches(':')),
                        None => "ermine://help".to_string(),
                    },
                    "history" => "ermine://history".to_string(),
                    "version" => "ermine://version".to_string(),
                    _ => match args.pos(0) {
                        Some(level) => format!("ermine://log?level={level}"),
                        None => "ermine://log?level=info".to_string(),
                    },
                };
                if args.flag("window") {
                    self.open_window_here(url);
                } else if args.flag("tab") || args.flag("bg") {
                    let pos = self.new_tab_index(false);
                    self.open_tab(&url, args.flag("bg"), pos);
                } else {
                    self.navigate(&url);
                }
            }
            "keys" => {
                let key = args.pos(0).map(str::to_string);
                self.cmd_keys(key.as_deref());
            }
            "fake-key" => {
                let keys = args.pos(0).unwrap_or("").to_string();
                self.cmd_fake_key(&keys, args.flag("global"));
            }
            n if n.starts_with("rl-") => {
                let n = n.to_string();
                self.cmd_readline(&n);
            }
            "cmd-edit" => self.cmd_edit(args.flag("run")),
            "macro-record" => {
                let r = args.pos(0).map(str::to_string);
                self.cmd_macro_record(r.as_deref());
            }
            "macro-run" => {
                let r = args.pos(0).map(str::to_string);
                self.cmd_macro_run(r.as_deref(), count);
            }
            "click-element" => {
                let filter = args.pos(0).unwrap_or("").to_string();
                let value = args.pos(1).map(str::to_string);
                let target = args.value("target").unwrap_or("normal").to_string();
                self.cmd_click_element(
                    &filter,
                    value.as_deref(),
                    &target,
                    args.flag("force-event"),
                );
            }
            "save" => {
                let what: Vec<String> = args.rest(0).to_vec();
                self.cmd_save(&what);
            }
            "restart" => self.cmd_restart(),
            "cmd-later" => {
                let d = args.pos(0).unwrap_or("").to_string();
                let c = args.rest(1).join(" ");
                self.cmd_later(&d, &c);
            }
            "cmd-repeat" => {
                let times: usize = match args.pos(0).and_then(|t| t.parse().ok()) {
                    Some(t) => t,
                    None => return self.error("cmd-repeat: times must be a number".into()),
                };
                let c = args.rest(1).join(" ");
                for _ in 0..times.min(1000) {
                    self.run_command_line(&c, count);
                }
            }
            "cmd-run-with-count" => {
                let n: usize = match args.pos(0).and_then(|t| t.parse().ok()) {
                    Some(t) => t,
                    None => return self.error("cmd-run-with-count: count must be a number".into()),
                };
                let c = args.rest(1).join(" ");
                self.run_command_line(&c, Some(n));
            }
            "command-history-prev" => {
                self.history_step("prev");
            }
            "command-history-next" => {
                self.history_step("next");
            }
            "report" => {
                let pos = self.new_tab_index(false);
                self.open_tab("https://github.com/dhishumb/ermine/issues/new", false, pos);
            }
            "config-clear" => self.cmd_config_clear(args.flag("save")),
            "pane-new" | "pane-close" | "pane-focus" | "pane-zoom" | "pane-fullscreen"
            | "pane-reset" | "pane-layout" | "pane-promote" | "pane-ratio" | "pane-masters"
            | "pane-break" | "pane-move" | "tab-merge" | "pane-rename" | "tab-rename" => {
                self.cmd_pane(&inv)
            }
            "tab-discard" => self.cmd_tab_discard(&inv),
            "retention-forget" => self.cmd_retention_forget(args.pos(0)),
            "password-fill" => self.cmd_password_fill(args.flag("username-only")),
            "password-save" => self.cmd_password_save(),
            "password-delete" => self.cmd_password_delete(args.pos(0), args.pos(1)),
            "password-never" => self.cmd_password_never(args.pos(0), args.flag("remove")),
            "insert-text" => {
                let text = args.pos(0).unwrap_or("").to_string();
                self.cmd_insert_text(&text);
            }
            "focus-input" => self.cmd_focus_input(),
            "window-top-toggle" => self.window_top_toggle(),
            "link-select" => self.cmd_link_select(args.pos(0), count.unwrap_or(1)),
            "link-follow" => self.cmd_link_follow(),
            "frame-focus" => self.cmd_frame_focus(args.pos(0), count.unwrap_or(1)),
            "clear-messages" => {
                self.state.message = None;
                self.request_redraw();
            }
            "set-mark" => {
                let key = args.pos(0).unwrap_or("").to_string();
                self.cmd_set_mark(&key);
            }
            "jump-mark" => {
                let key = args.pos(0).unwrap_or("").to_string();
                self.cmd_jump_mark(&key);
            }
            "screenshot" => {
                let file = args.pos(0).unwrap_or("").to_string();
                let rect = args.value("rect").map(str::to_string);
                self.cmd_screenshot(&file, rect.as_deref(), args.flag("force"));
            }
            "config-list-add" | "config-list-remove" | "config-dict-add" | "config-dict-remove" => {
                let name = inv.name.clone();
                self.cmd_config_collection(&name, args);
            }
            "greasemonkey-reload" => self.cmd_greasemonkey_reload(args.flag("quiet")),
            "adblock-update" => self.cmd_adblock_update(),
            "spawn" => self.cmd_spawn(&inv),
            "edit-text" => self.cmd_edit_text(),
            "edit-url" => self.cmd_edit_url(args),
            "config-edit" => self.cmd_config_edit(args.flag("no-source")),
            "bookmark-add"
            | "bookmark-del"
            | "bookmark-list"
            | "bookmark-load"
            | "bookmarks-reload"
            | "bookmark-move"
            | "bookmark-folder-rename"
            | "bookmark-folder-del"
            | "bookmark-folder-new"
            | "bookmark-import"
            | "bookmark-jump"
            | "bookmark-key"
            | "quickmark-add"
            | "quickmark-del"
            | "quickmark-load"
            | "quickmark-save"
            | "quickmarks-reload" => self.cmd_urlmark(&inv),
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    // --- tabs ------------------------------------------------------------------------------

    /// `tab-next`/`tab-prev` by `delta`, wrapping (`tabs.wrap = true`).
    fn tab_step(&mut self, delta: i64) {
        let len = self.tabs.len() as i64;
        if len == 0 {
            return;
        }
        let raw = self.current as i64 + delta;
        let new = if self.core.config.get_bool("tabs.wrap") {
            raw.rem_euclid(len)
        } else if !(0..len).contains(&raw) {
            return self.error(if delta > 0 { "Last tab" } else { "First tab" }.into());
        } else {
            raw
        };
        self.switch_to(new as usize);
    }

    /// `tab-focus`: 1-based index (negative from the end), `last`, or `tab-next` when absent.
    fn tab_focus(&mut self, index: Option<&str>, count: Option<usize>, no_last: bool) {
        let index = match count {
            Some(c) => c.to_string(),
            None => match index {
                Some(i) => i.to_string(),
                None => return self.tab_step(1),
            },
        };
        match index.as_str() {
            "last" => {
                let Some(id) = self.last_tab else {
                    return self.error("No last tab to focus!".into());
                };
                match self.locate_pane(id).map(|(t, _)| t) {
                    Some(idx) if idx == self.current && no_last => {}
                    Some(idx) => self.switch_to(idx),
                    None => self.error("The last tab was closed!".into()),
                }
            }
            "stack-next" | "stack-prev" => self.tab_focus_stack(index == "stack-next"),
            _ => match index.parse::<i64>() {
                Ok(i) => self.tab_focus_index(i),
                // Since 3.13 a tab's name too (`tab-rename`), with or without `name:`.
                Err(_) => {
                    let name = index
                        .strip_prefix(ermine_core::panes::NAME_PREFIX)
                        .unwrap_or(&index);
                    match self.tab_by_name(name) {
                        Ok(Some(t)) => self.switch_to(t),
                        Ok(None) => self.error(format!("Invalid tab index: {index}")),
                        Err(e) => self.error(e),
                    }
                }
            },
        }
    }

    /// The tab named `needle` (`ermine_core::panes::match_name`: exact, any case, the
    /// start, then a part of a name): `Ok(None)` when no name matches, an error naming
    /// the candidates when several match equally well.
    fn tab_by_name(&self, needle: &str) -> Result<Option<usize>, String> {
        use ermine_core::panes::{NameMatch, match_name};
        let names: Vec<Option<&str>> = self.tabs.iter().map(|t| t.name()).collect();
        match match_name(&names, needle) {
            NameMatch::One(t) => Ok(Some(t)),
            NameMatch::None => Ok(None),
            NameMatch::Several(ts) => Err(format!(
                "Several tabs are named like '{}': {}",
                needle.trim(),
                ts.iter()
                    .map(|&t| format!("{} ({})", names[t].unwrap_or_default(), t + 1))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    fn tab_focus_index(&mut self, index: i64) {
        let len = self.tabs.len() as i64;
        let i = if index < 0 { len + index + 1 } else { index };
        if (1..=len).contains(&i) {
            self.switch_to((i - 1) as usize);
        } else {
            self.error(format!("There's no tab with index {index}!"));
        }
    }

    /// `tab-select`: an index, `TAB.PANE` (a tab and one of its panes, as the completion
    /// lists them), `name:LABEL` (a tab's name only), or else a tab's name (exact, any
    /// case, the start, a part; one tab only) and then a substring of a pane's title or
    /// URL: the first pane that matches is focused, with its tab.
    fn tab_select(&mut self, index: Option<&str>, count: Option<usize>) {
        if let Some(c) = count {
            return self.tab_focus_index(c as i64);
        }
        let Some(needle) = index else {
            return self.error("tab-select: index or substring required".into());
        };
        if let Ok(i) = needle.parse::<i64>() {
            return self.tab_focus_index(i);
        }
        if let Some((tab, pane)) = ermine_core::panes::parse_tab_pane(needle) {
            let len = self.tabs.len() as i64;
            let t = if tab < 0 { len + tab + 1 } else { tab };
            if !(1..=len).contains(&t) {
                return self.error(format!("There's no tab with index {tab}!"));
            }
            let t = (t - 1) as usize;
            if pane > self.tabs[t].len() {
                return self.error(format!("Tab {tab} has no pane {pane}!"));
            }
            return self.select_pane(t, pane - 1);
        }
        if let Some(name) = needle.strip_prefix(ermine_core::panes::NAME_PREFIX) {
            return match self.tab_by_name(name) {
                Ok(Some(t)) => self.switch_to(t),
                Ok(None) => self.error(format!("No tab named '{}'!", name.trim())),
                Err(e) => self.error(e),
            };
        }
        // A name picks its tab before titles and addresses are searched; names that
        // match equally well leave it to them.
        if let Ok(Some(t)) = self.tab_by_name(needle) {
            return self.switch_to(t);
        }
        let needle = needle.to_lowercase();
        let found = self.tabs.iter().enumerate().find_map(|(t, tab)| {
            tab.panes()
                .iter()
                .position(|p| {
                    p.title.to_lowercase().contains(&needle)
                        || p.url.to_lowercase().contains(&needle)
                })
                .map(|p| (t, p))
        });
        match found {
            Some((t, p)) => self.select_pane(t, p),
            None => self.error(format!("No matching tab for '{needle}'!")),
        }
    }

    /// `tab-move`: `+`/`-` by `[count]` (wrapping), an absolute 1-based index (negative from
    /// the end, `[count]` overrides), or the first position when nothing is given.
    fn tab_move(&mut self, index: Option<&str>, count: Option<usize>) {
        let len = self.tabs.len();
        if len == 0 {
            return;
        }
        let new = match index {
            Some("+") | Some("-") => {
                let delta = count.unwrap_or(1) as i64 * if index == Some("+") { 1 } else { -1 };
                let raw = self.current as i64 + delta;
                if self.core.config.get_bool("tabs.wrap") {
                    raw.rem_euclid(len as i64) as usize
                } else {
                    raw.clamp(0, len as i64 - 1) as usize
                }
            }
            _ => {
                let abs = match (count, index) {
                    (Some(c), _) => c as i64,
                    (None, Some(i)) => match i.parse::<i64>() {
                        Ok(v) => v,
                        Err(_) => return self.error(format!("Invalid tab index: {i}")),
                    },
                    (None, None) => 1,
                };
                let i = if abs < 0 { len as i64 + abs + 1 } else { abs };
                if !(1..=len as i64).contains(&i) {
                    return self.error(format!("Can't move tab to position {abs}!"));
                }
                (i - 1) as usize
            }
        };
        if new == self.current {
            return;
        }
        let tab = self.tabs.remove(self.current);
        self.tabs.insert(new, tab);
        self.current = new;
        self.sync_chrome();
        self.request_redraw();
    }

    // --- prompts ----------------------------------------------------------------------------

    /// Queue a prompt; it shows now if nothing else is being asked.
    fn ask(&mut self, prompt: Prompt) {
        self.prompts.push_back(prompt);
        if self.active_prompt.is_none() {
            self.show_next_prompt();
        }
    }

    fn ask_yesno(&mut self, title: String, default_yes: bool, on_answer: YesNoAnswer) {
        self.ask(Prompt {
            title,
            kind: PromptKind::YesNo {
                default_yes,
                on_answer,
            },
        });
    }

    fn show_next_prompt(&mut self) {
        if self.active_prompt.is_some() || self.quitting {
            return;
        }
        let Some(prompt) = self.prompts.pop_front() else {
            return;
        };
        let mode = prompt.mode();
        let (input, password, yesno) = match &prompt.kind {
            PromptKind::YesNo { .. } => (false, false, true),
            PromptKind::Alert { .. } => (false, false, false),
            PromptKind::Text { .. } => (true, false, false),
            PromptKind::UserPass { username, .. } => (true, username.is_some(), false),
            PromptKind::Choice { .. } | PromptKind::Jump { .. } => (false, false, false),
        };
        self.state.cmdline = match &prompt.kind {
            PromptKind::Text { default, .. } => default.clone(),
            _ => String::new(),
        };
        // A second line of the title is the answer field's placeholder.
        let (title, hint) = prompt
            .title
            .split_once('\n')
            .unwrap_or((prompt.title.as_str(), ""));
        self.state.prompt = Some(ui::PromptView {
            title: title.to_string(),
            hint: hint.to_string(),
            input,
            password,
            yesno,
        });
        self.active_prompt = Some(prompt);
        self.filter_prompt_suggestions();
        self.sync_prompt_choices();
        // Leave whatever input mode is active first, then enter the prompt mode.
        let cur = self.core.modeman.mode;
        if cur != KeyMode::Normal {
            let _ = self.core.modeman.leave(cur, "prompt", true);
        }
        self.core.modeman.enter(mode, "prompt", false);
        self.process_mode_events();
        if self.state.completion.is_some() {
            // The panel's height counts only once the prompt mode is on (`content_rect`).
            self.relayout();
        }
        self.request_redraw();
    }

    /// A text prompt's suggestions, filtered by the typed answer (none for other prompts).
    fn filter_prompt_suggestions(&mut self) {
        self.prompt_completion = match &self.active_prompt {
            Some(Prompt {
                kind:
                    PromptKind::Text {
                        suggest: Some((name, items)),
                        ..
                    },
                ..
            }) => Some(Completion::for_items(
                name,
                items.clone(),
                &self.state.cmdline,
            )),
            _ => None,
        };
    }

    /// Choices, and a text prompt's suggestions, are listed in the completion panel.
    fn sync_prompt_choices(&mut self) {
        let before = self.state.completion.as_ref().map_or(0.0, |v| v.height);
        if let Some(c) = self.prompt_completion.as_ref().filter(|c| !c.is_empty()) {
            let rows = c.len() + c.categories.len();
            self.state.completion = Some(ui::CompletionView {
                categories: c
                    .categories
                    .iter()
                    .map(|cat| {
                        (
                            cat.name.clone(),
                            cat.items
                                .iter()
                                .map(|i| [i.text.clone(), i.desc.clone(), i.extra.clone()])
                                .collect(),
                        )
                    })
                    .collect(),
                selected: c.selected,
                strip: Vec::new(),
                height: (rows as f32 * ui::COMPLETION_ROW_H).min(300.0),
            });
            if before != self.state.completion.as_ref().map_or(0.0, |v| v.height) {
                self.relayout();
            }
            return;
        }
        self.state.completion = match &self.active_prompt {
            Some(Prompt {
                kind: PromptKind::Jump { picker, .. },
                ..
            }) => Some(urlmarks::jump_view(picker)),
            Some(Prompt {
                kind: PromptKind::Choice {
                    items, selected, ..
                },
                ..
            }) => Some(ui::CompletionView {
                categories: vec![(
                    "Choices".into(),
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, t)| [(i + 1).to_string(), t.clone(), String::new()])
                        .collect(),
                )],
                selected: Some((0, *selected)),
                strip: Vec::new(),
                height: ((items.len() + 1) as f32 * ui::COMPLETION_ROW_H).min(300.0),
            }),
            _ => None,
        };
        if before != self.state.completion.as_ref().map_or(0.0, |v| v.height) {
            self.relayout();
        }
    }

    /// `prompt-accept [value]`.
    fn prompt_accept(&mut self, value: Option<String>) {
        if let Some(Prompt {
            kind: PromptKind::Jump { .. },
            ..
        }) = &self.active_prompt
        {
            return self.jump_accept(value);
        }
        let Some(mut prompt) = self.active_prompt.take() else {
            return self.error("No prompt active".into());
        };
        let typed = std::mem::take(&mut self.state.cmdline);
        let answer = match &mut prompt.kind {
            PromptKind::YesNo { default_yes, .. } => {
                match value.as_deref().map(str::to_lowercase).as_deref() {
                    Some("yes") | Some("y") | Some("true") => PromptAnswer::Bool(true),
                    Some("no") | Some("n") | Some("false") => PromptAnswer::Bool(false),
                    Some(other) => {
                        self.active_prompt = Some(prompt);
                        self.state.cmdline = typed;
                        return self.error(format!("Invalid value {other}: use yes or no"));
                    }
                    None => PromptAnswer::Bool(*default_yes),
                }
            }
            PromptKind::Alert { .. } => PromptAnswer::Bool(true),
            PromptKind::Text { .. } => PromptAnswer::Text(value.unwrap_or(typed)),
            PromptKind::UserPass { username, .. } => {
                if username.is_none() {
                    // First stage done: ask for the password with the same prompt.
                    *username = Some(value.unwrap_or(typed));
                    if let Some(v) = &mut self.state.prompt {
                        v.password = true;
                        v.title = format!("{} (password)", v.title.trim_end_matches(" (username)"));
                    }
                    self.state.cmdline.clear();
                    self.state.focus_cmdline = true;
                    self.active_prompt = Some(prompt);
                    self.request_redraw();
                    return;
                }
                PromptAnswer::Text(value.unwrap_or(typed))
            }
            PromptKind::Choice {
                items, selected, ..
            } => {
                // Digits typed at the prompt (`choice_digit`) name an item too.
                let value = value.or_else(|| (!typed.is_empty()).then(|| typed.clone()));
                let idx = match value.as_deref().map(|v| v.parse::<usize>()) {
                    Some(Ok(n)) if (1..=items.len()).contains(&n) => n - 1,
                    Some(_) => {
                        self.active_prompt = Some(prompt);
                        return self.error("Invalid choice".into());
                    }
                    None => *selected,
                };
                PromptAnswer::Index(idx)
            }
            PromptKind::Jump { .. } => PromptAnswer::Cancel, // `jump_accept` above
        };
        self.state.prompt = None;
        self.state.completion = None;
        self.relayout();
        let mode = prompt.mode();
        let _ = self.core.modeman.leave(mode, "prompt accepted", true);
        self.process_mode_events();
        self.finish_prompt(prompt, answer);
        self.show_next_prompt();
        // The prompt had the keyboard (the chrome's view on macOS); give it back to the page,
        // as cancelling does, or the next chord lands nowhere.
        if self.active_prompt.is_none() && self.core.modeman.mode != KeyMode::Command {
            self.focus_page();
        }
        self.request_redraw();
    }

    /// A digit typed at a choice prompt (which has no text field): the digits so far are
    /// kept in the command-line text, and the prompt answers as soon as they name exactly
    /// one item (`3` of up to 9 items, `12` of up to 99), so `⌘p m 1` moves a pane without
    /// a Return. Returns whether the key was taken.
    fn choice_digit(&mut self, ev: &CoreKeyEvent) -> bool {
        let Some(Prompt {
            kind: PromptKind::Choice { items, .. },
            ..
        }) = &self.active_prompt
        else {
            return false;
        };
        let len = items.len();
        if !ev.modifiers.is_empty() || ev.text.len() != 1 || !ev.text.as_bytes()[0].is_ascii_digit()
        {
            return false;
        }
        self.state.cmdline.push_str(&ev.text);
        let typed = self.state.cmdline.clone();
        match typed.parse::<usize>() {
            Ok(n) if (1..=len).contains(&n) && n * 10 > len => {
                self.prompt_accept(Some(n.to_string()));
            }
            Ok(n) if n >= 1 && n <= len => {}
            _ => {
                self.state.cmdline.clear();
                self.error(format!("No choice {typed}"));
            }
        }
        true
    }

    fn prompt_item_focus(&mut self, which: &str) {
        if let Some(Prompt {
            kind: PromptKind::Jump { picker, .. },
            ..
        }) = &mut self.active_prompt
        {
            picker.focus(which != "prev");
            self.sync_prompt_choices();
            self.request_redraw();
            return;
        }
        if let Some(c) = &mut self.prompt_completion {
            let focus = if which == "prev" {
                Focus::Prev
            } else {
                Focus::Next
            };
            if c.focus(focus) {
                // The pick replaces the answer; past the last item the typed text returns.
                self.state.cmdline = c
                    .selected_item()
                    .map_or_else(|| c.typed.clone(), |i| i.text.clone());
                self.state.focus_cmdline = true;
            }
            self.sync_prompt_choices();
            self.request_redraw();
            return;
        }
        if let Some(Prompt {
            kind: PromptKind::Choice {
                items, selected, ..
            },
            ..
        }) = &mut self.active_prompt
        {
            let n = items.len();
            if n > 0 {
                *selected = match which {
                    "prev" => (*selected + n - 1) % n,
                    _ => (*selected + 1) % n,
                };
            }
            self.sync_prompt_choices();
            self.request_redraw();
        }
    }

    /// Deliver the answer (or the cancellation) to whoever asked.
    fn finish_prompt(&mut self, prompt: Prompt, answer: PromptAnswer) {
        self.prompt_completion = None;
        match (prompt.kind, answer) {
            (PromptKind::YesNo { on_answer, .. }, PromptAnswer::Bool(b)) => on_answer(self, b),
            (PromptKind::YesNo { on_answer, .. }, _) => on_answer(self, false),
            (PromptKind::Alert { on_close }, _) => on_close(self),
            (PromptKind::Text { on_answer, .. }, PromptAnswer::Text(t)) => on_answer(self, Some(t)),
            (PromptKind::Text { on_answer, .. }, _) => on_answer(self, None),
            (
                PromptKind::UserPass {
                    on_answer,
                    username,
                },
                PromptAnswer::Text(pass),
            ) => on_answer(self, Some((username.unwrap_or_default(), pass))),
            (PromptKind::UserPass { on_answer, .. }, _) => on_answer(self, None),
            (PromptKind::Choice { on_answer, .. }, PromptAnswer::Index(i)) => {
                on_answer(self, Some(i))
            }
            (PromptKind::Choice { on_answer, .. }, _) => on_answer(self, None),
            (PromptKind::Jump { .. }, _) => {} // closed without a pick
        }
    }

    // --- history and sessions ---------------------------------------------------------------

    /// `completion.web_history.exclude`: URL patterns that are never recorded.
    fn history_excluded(&self, url: &str) -> bool {
        self.core
            .config
            .get_str_list("completion.web_history.exclude")
            .iter()
            .filter_map(|p| UrlPattern::parse(p).ok())
            .any(|p| p.matches_str(url))
    }

    fn default_session_name(&self) -> String {
        match self.core.config.get("session.default_name") {
            Value::Str(s) if !s.is_empty() => s,
            _ => "default".into(),
        }
    }

    /// Every window without its private tabs: the active one first, the rest as `windows`
    /// in the order they were opened. A window with private tabs only is left out.
    fn snapshot_session(&self) -> Session {
        // The tabs a session keeps, and the place of the current tab among them (the
        // nearest kept tab before a private current one).
        fn window_of(tabs: &[Tab], current: usize, w: Option<&Window>) -> session::SessionWindow {
            let kept = |t: &&Tab| !tab_private(t);
            session::SessionWindow {
                tabs: tabs.iter().filter(kept).map(session_tab).collect(),
                current: tabs
                    .iter()
                    .take(current + 1)
                    .filter(kept)
                    .count()
                    .saturating_sub(1),
                geometry: w.and_then(windows::geometry_of),
            }
        }
        let mut windows: Vec<session::SessionWindow> = Vec::new();
        let mut first: Option<session::SessionWindow> = None;
        let here = window_of(&self.tabs, self.current, self.window.as_deref());
        if !here.tabs.is_empty() {
            first = Some(here);
        }
        for o in self.others_in_order().into_iter().filter(|o| !o.closing) {
            let w = window_of(&o.tabs, o.current, o.window.as_deref());
            if w.tabs.is_empty() {
                continue;
            }
            if first.is_none() {
                first = Some(w);
            } else {
                windows.push(w);
            }
        }
        let first = first.unwrap_or_default();
        Session {
            tabs: first.tabs,
            current: first.current,
            windows,
            geometry: first.geometry,
        }
    }

    /// Open a session's tabs; with `clear` the existing tabs are closed first. Returns
    /// whether any tab was opened. The session's other windows open as new windows, and
    /// every window goes back where it was.
    ///
    /// When the session replaces all of this window's tabs (startup, `--clear`), the
    /// windows open in `Session::restore_order`: the first one, which was the active one,
    /// opens last: a new window becomes the active one, and that is the only order X11
    /// window managers agree with (a window opened behind the active one got the window
    /// manager's focus and bounced it with the active one forever).
    fn load_session_tabs(&mut self, s: &Session, clear: bool) -> bool {
        let old = if clear { self.tabs.len() } else { 0 };
        let first = self.tabs.len();
        let (here, windows) = if self.core.config.get_bool("window.single") {
            // The session's other windows come back as tabs of this one, after its own, in
            // their saved order (each window's tabs together); none is dropped.
            let mut all = s.all_windows();
            let mut one = all.remove(0);
            one.tabs.extend(all.into_iter().flat_map(|w| w.tabs));
            if old == first
                && let (Some(g), Some(w)) = (one.geometry, self.window.clone())
            {
                windows::place_window(&w, g);
            }
            (one, Vec::new())
        } else if old == first {
            let (here, windows) = s.restore_order();
            if let (Some(g), Some(w)) = (here.geometry, self.window.clone()) {
                windows::place_window(&w, g);
            }
            (here, windows)
        } else {
            let mut all = s.all_windows();
            let here = all.remove(0);
            (here, all)
        };
        let mut opened = 0;
        self.restoring = true;
        for (i, tab) in here.tabs.iter().enumerate() {
            let background = i != here.current.min(here.tabs.len() - 1);
            if self.open_session_tab(tab, background, first + opened) {
                opened += 1;
            }
        }
        self.restoring = false;
        self.relayout();
        for w in &windows {
            self.open_session_window(w);
        }
        // Close the pre-existing tabs now that the session's own are in place (from the
        // end: each one leaves the list at once).
        if opened > 0 {
            for idx in (0..old).rev() {
                self.close_tab(idx, true);
            }
        }
        self.sync_chrome();
        self.request_redraw();
        opened > 0
    }

    // --- completion -------------------------------------------------------------------------

    /// Rebuild the menu for the current command line (`completion.show` permitting).
    fn update_completion(&mut self) {
        if self.core.modeman.mode == KeyMode::Prompt && self.prompt_completion.is_some() {
            self.filter_prompt_suggestions();
            self.sync_prompt_choices();
            self.request_redraw();
            return;
        }
        if self.core.modeman.mode != KeyMode::Command {
            self.completion = None;
            self.completion_cache = None;
            self.keys_view = None;
            if self.active_prompt.is_none() {
                self.set_completion_view();
            }
            return;
        }
        let show = self.core.config.get_string("completion.show");
        if show == "never" {
            self.completion = None;
            self.set_completion_view();
            return;
        }
        let text = self.state.cmdline.trim_start_matches(':').to_string();
        let tabs: Vec<TabEntry> = self
            .tabs
            .iter()
            .map(|t| {
                let p = t.focused_pane();
                TabEntry {
                    title: t.name().unwrap_or(&p.title).to_string(),
                    name: t.name().map(str::to_string),
                    url: p.url.clone(),
                    panes: t
                        .panes()
                        .iter()
                        .map(|p| {
                            let title = p.name.as_deref().unwrap_or(&p.title);
                            (title.to_string(), p.url.clone())
                        })
                        .collect(),
                    focused: t.focused(),
                }
            })
            .collect();
        // While the command name is typed only commands are listed: no cache needed yet.
        let naming = !text.trim_start().contains(char::is_whitespace);
        if self.completion_cache.is_none() && !naming {
            let max_items = self.core.config.get_int("completion.web_history.max_items");
            let history = if max_items == 0 {
                Vec::new()
            } else {
                self.history
                    .recent(max_items.max(0) as usize)
                    .into_iter()
                    .map(|e| (e.url, e.title))
                    .collect()
            };
            self.completion_cache = Some(CompletionCache {
                history,
                sessions: session::list(),
                bindings: self.all_bindings(),
                older: None,
            });
        }
        let none = CompletionCache::default();
        let cache = self.completion_cache.as_ref().unwrap_or(&none);
        let quickmarks: Vec<(String, String)> = self
            .urlmarks
            .quickmarks
            .iter()
            .map(|(n, u)| (n.to_string(), u.to_string()))
            .collect();
        let sources = Sources {
            registry: &self.core.registry,
            config: &self.core.config,
            tabs: &tabs,
            history: &cache.history,
            sessions: &cache.sessions,
            quickmarks: &quickmarks,
            bookmarks: self.urlmarks.bookmarks.as_slice(),
            folders: self.urlmarks.bookmarks.folders(),
            bindings: &cache.bindings,
            logins: &self.passwords.logins,
        };
        let mut completion = Completion::for_text(&text, &sources);
        self.complete_older_history(&mut completion);
        // `:keys` opened as the drill-down: its topic's keys or the filter's hits.
        if self.keys_sync(&text)
            && let Some(categories) = self.keys_categories()
        {
            let names: Vec<&str> = categories.iter().map(|c| c.name.as_str()).collect();
            tracing::debug!(
                ?names,
                rows = categories.iter().map(|c| c.items.len()).sum::<usize>(),
                "keys view"
            );
            completion.categories = categories;
            completion.selected = None;
        }
        tracing::debug!(
            items = completion.len(),
            categories = completion.categories.len(),
            chars = text.chars().count(),
            "completion"
        );
        self.completion = Some(completion);
        self.set_completion_view();
    }

    /// Put the focused item's text into the command line and refresh the view.
    fn apply_completion_text(&mut self) {
        if let Some(c) = &self.completion {
            self.state.cmdline = format!(":{}", c.text());
            self.state.focus_cmdline = true;
            tracing::debug!(selected = ?c.selected, "completion text applied");
        }
        self.set_completion_view();
    }

    /// Mirror `self.completion` into the chrome state, sized per `completion.height` /
    /// `completion.shrink`, and re-lay-out the web view if the panel height changed.
    fn set_completion_view(&mut self) {
        let show = self.core.config.get_string("completion.show");
        // The `:keys` view keeps its topic strip up when a filter has no hits.
        let keys = self.keys_view.is_some();
        let visible = match (&self.completion, show.as_str()) {
            (Some(c), "always") => !c.is_empty() || keys,
            (Some(c), "auto") => (!c.is_empty() || keys) && self.completion_requested,
            _ => false,
        };
        let before = self.state.completion.as_ref().map_or(0.0, |v| v.height);
        self.state.completion = if visible {
            let strip = self.keys_strip();
            let c = self.completion.as_ref().unwrap();
            let rows = c.len() + c.categories.len() + usize::from(!strip.is_empty());
            let window_h = self
                .window
                .as_ref()
                .map(|w| w.inner_size().to_logical::<f64>(w.scale_factor()).height as f32)
                .unwrap_or(800.0);
            let max_h = match self.core.config.get("completion.height") {
                Value::Str(s) => {
                    s.trim_end_matches('%').parse::<f32>().unwrap_or(50.0) / 100.0 * window_h
                }
                Value::Int(i) => i as f32,
                _ => window_h / 2.0,
            };
            let natural = rows as f32 * ui::COMPLETION_ROW_H;
            let height = if self.core.config.get_bool("completion.shrink") {
                natural.min(max_h)
            } else {
                max_h
            };
            Some(ui::CompletionView {
                categories: c
                    .categories
                    .iter()
                    .map(|cat| {
                        (
                            cat.name.clone(),
                            cat.items
                                .iter()
                                .map(|i| [i.text.clone(), i.desc.clone(), i.extra.clone()])
                                .collect(),
                        )
                    })
                    .collect(),
                selected: c.selected,
                strip,
                height,
            })
        } else {
            None
        };
        let after = self.state.completion.as_ref().map_or(0.0, |v| v.height);
        if before != after {
            self.relayout();
        }
        self.request_redraw();
    }

    /// Up/Down with `--history`: walk the command history (filtered by what was typed) when
    /// nothing is selected in the menu. Returns false to fall back to item focus.
    fn history_step(&mut self, which: &str) -> bool {
        // qutebrowser: Up/Down walk the completion while it is shown, the history otherwise.
        if self.state.completion.is_some()
            || self
                .completion
                .as_ref()
                .is_some_and(|c| c.selected.is_some())
        {
            return false;
        }
        let typed = match &self.history_pos {
            Some((_, t)) => t.clone(),
            None => self.state.cmdline.trim_start_matches(':').to_string(),
        };
        let matches: Vec<usize> = self
            .cmd_history
            .iter()
            .enumerate()
            .filter(|(_, h)| h.starts_with(&typed))
            .map(|(i, _)| i)
            .collect();
        if matches.is_empty() {
            return false;
        }
        let cur = self.history_pos.as_ref().map(|(i, _)| *i);
        let next = match (which, cur) {
            ("prev", None) => Some(*matches.last().unwrap()),
            ("prev", Some(i)) => matches.iter().rev().find(|&&m| m < i).copied(),
            ("next", Some(i)) => matches.iter().find(|&&m| m > i).copied(),
            ("next", None) => return false,
            _ => return false,
        };
        match next {
            Some(i) => {
                self.history_pos = Some((i, typed));
                self.state.cmdline = format!(":{}", self.cmd_history.get(i).map_or("", |s| s));
                tracing::debug!(entry = i, "history {which}");
            }
            None if which == "next" => {
                // Past the newest entry: back to what was typed.
                self.state.cmdline = format!(":{typed}");
                self.history_pos = None;
            }
            None => return true,
        }
        self.state.focus_cmdline = true;
        self.completion = None;
        self.set_completion_view();
        true
    }

    // --- settings ---------------------------------------------------------------------------

    /// `:set`: show, toggle or set an option, optionally per URL pattern or temporarily.
    fn cmd_set(
        &mut self,
        option: Option<&str>,
        value: Option<&str>,
        temp: bool,
        print: bool,
        pattern: Option<&str>,
    ) {
        let Some(option) = option else {
            return self.error("set: usage :set [-t] [-u pattern] option [value]".into());
        };
        // A name 1.0.0 removed says what to use instead (`removed::REMOVED`).
        let base = option.trim_end_matches(['?', '!']);
        if let Some(msg) = ermine_core::removed::setting(base) {
            return self.error(msg);
        }
        let pattern = match self.parse_pattern(pattern) {
            Ok(p) => p,
            Err(e) => return self.error(e),
        };
        let show = |s: &Self, name: &str| -> String {
            let v = match &pattern {
                Some(p) => s.core.config.get_pattern(name, p),
                None => s.core.config.get(name),
            };
            format!("{name} = {v}")
        };
        if let Some(name) = option.strip_suffix('?') {
            if ermine_core::config::spec(name).is_none() {
                return self.error(format!("No option '{name}'"));
            }
            let msg = show(self, name);
            return self.info(msg);
        }
        if let Some(name) = option.strip_suffix('!') {
            let current = self.core.config.get(name);
            let Some(b) = current.as_bool() else {
                return self.error(format!("set: {name} is not a boolean (or no such option)"));
            };
            match self
                .core
                .config
                .set(name, Value::Bool(!b), pattern.as_ref(), scope_of(temp))
            {
                Ok(()) => self.after_config_change(temp),
                Err(e) => return self.error(e.to_string()),
            }
            let msg = show(self, name);
            self.info(msg);
            return self.setting_note(name);
        }
        let Some(value) = value else {
            if ermine_core::config::spec(option).is_none() {
                return self.error(format!("No option '{option}'"));
            }
            let msg = show(self, option);
            return self.info(msg);
        };
        match self
            .core
            .config
            .set_str(option, value, pattern.as_ref(), scope_of(temp))
        {
            Ok(_) => {
                self.after_config_change(temp);
                if print {
                    let msg = show(self, option);
                    self.info(msg);
                }
                self.setting_note(option);
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// A setting was just changed: say so when Ermine accepts it but does not act on it,
    /// or applies it only later (`ermine_core::support`).
    fn setting_note(&mut self, name: &str) {
        if let Some(msg) = ermine_core::support::warning(name) {
            tracing::warn!("{msg}");
            self.message_shown("warning", &msg);
            self.state.message = Some(msg);
            self.state.message_level = ui::MessageLevel::Warning;
            self.request_redraw();
        } else if let Some(when) = ermine_core::support::applies(name) {
            self.info(format!("{name} takes effect {when}"));
        }
    }

    /// `(mode, key, command)` for every binding, current mode first.
    fn all_bindings(&self) -> Vec<(String, String, String)> {
        // The list opens from the command line, so "current" means the mode before it.
        let current = match self.core.modeman.mode {
            KeyMode::Command => KeyMode::Normal,
            m => m,
        };
        let mut modes: Vec<KeyMode> = vec![current];
        modes.extend(KeyMode::ALL.iter().copied().filter(|m| *m != current));
        let cfg = self.core.modeman.config();
        let mut out = Vec::new();
        for m in modes {
            let mut here: Vec<(String, String, String)> = cfg
                .bindings_for(m.name())
                .map(|(k, c)| (m.name().to_string(), k.to_string(), c.to_string()))
                .collect();
            here.sort();
            out.extend(here);
        }
        out
    }

    /// `:keys [KEY]`: without a key, open the searchable bindings list; with one, run what
    /// it is bound to (current mode first, then normal mode).
    fn cmd_keys(&mut self, key: Option<&str>) {
        let Some(key) = key else {
            return self.keys_open(None);
        };
        let Ok(seq) = KeySequence::parse(key) else {
            return self.error(format!("Invalid key: {key}"));
        };
        let current = self.core.modeman.mode;
        let cfg = self.core.modeman.config();
        let found = [current, KeyMode::Normal].iter().find_map(|m| {
            cfg.bindings_for(m.name())
                .find(|(k, _)| **k == seq)
                .map(|(_, c)| c.to_string())
        });
        match found {
            Some(command) => self.run_command_line(&command, None),
            None => self.error(format!("{key} is not bound")),
        }
    }

    /// `config-list-add/remove` and `config-dict-add/remove`.
    fn cmd_config_collection(&mut self, name: &str, args: &ermine_core::command::ParsedArgs) {
        let temp = args.flag("temp");
        let Some(option) = args.pos(0).map(str::to_string) else {
            return self.error(format!("{name}: option required"));
        };
        let current = self.core.config.get(&option);
        let value = match name {
            "config-list-add" | "config-list-remove" => {
                let Value::List(mut items) = current else {
                    return self.error(format!("{option} is not a list option!"));
                };
                let Some(v) = args.pos(1).map(str::to_string) else {
                    return self.error(format!("{name}: value required"));
                };
                if name == "config-list-add" {
                    items.push(Value::Str(v));
                } else {
                    let before = items.len();
                    items.retain(|i| i.as_str() != Some(v.as_str()));
                    if items.len() == before {
                        return self.error(format!("{v} is not in {option}!"));
                    }
                }
                Value::List(items)
            }
            _ => {
                let Value::Dict(mut items) = current else {
                    return self.error(format!("{option} is not a dict option!"));
                };
                let Some(key) = args.pos(1).map(str::to_string) else {
                    return self.error(format!("{name}: key required"));
                };
                if name == "config-dict-add" {
                    let Some(v) = args.pos(2).map(str::to_string) else {
                        return self.error(format!("{name}: value required"));
                    };
                    match items.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, slot)) if args.flag("replace") => *slot = Value::Str(v),
                        Some(_) => {
                            return self.error(format!(
                                "{key} already exists in {option} - use --replace to overwrite!"
                            ));
                        }
                        None => items.push((key, Value::Str(v))),
                    }
                } else {
                    let before = items.len();
                    items.retain(|(k, _)| *k != key);
                    if items.len() == before {
                        return self.error(format!("{key} is not in {option}!"));
                    }
                }
                Value::Dict(items)
            }
        };
        match self.core.config.set(&option, value, None, scope_of(temp)) {
            Ok(()) => {
                self.after_config_change(temp);
                self.setting_note(&option);
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    fn parse_pattern(&self, text: Option<&str>) -> Result<Option<UrlPattern>, String> {
        match text {
            None => Ok(None),
            Some(t) => UrlPattern::parse(t).map(Some),
        }
    }

    /// Re-apply the parts of the config the shell caches, and persist unless temporary.
    fn after_config_change(&mut self, temp: bool) {
        self.core.apply_config();
        self.sync_blocking_config();
        self.chromium_check_config_changed();
        self.retention_config_changed();
        // Every window: tabs.show, tabs.position, downloads.position and panes.borders change
        // their layout.
        self.for_each_window(|s| {
            s.update_tabbar();
            s.sync_decorations();
            s.relayout();
            s.sync_chrome();
            s.request_redraw();
        });
        if !temp {
            self.persist_config();
        }
        self.request_redraw();
    }

    /// Write `autoconfig.toml` (the persistent `:set`/`:bind` overrides).
    fn persist_config(&mut self) {
        let dir = crate::ermine_dir();
        let path = dir.join("autoconfig.toml");
        let text = self.core.config.persistent_toml();
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, text)) {
            self.error(format!("Could not write {}: {e}", path.display()));
        }
    }

    fn start_page(&self) -> String {
        self.core
            .config
            .get_str_list("url.start_pages")
            .into_iter()
            .next()
            .unwrap_or_else(|| FALLBACK_PAGE.to_string())
    }

    fn default_page(&self) -> String {
        let p = self.core.config.get_string("url.default_page");
        if p.is_empty() {
            "about:blank".into()
        } else {
            p
        }
    }

    fn zoom_default(&self) -> u32 {
        match self.core.config.get("zoom.default") {
            Value::Str(s) => s.trim_end_matches('%').parse().unwrap_or(100),
            Value::Int(i) => i.max(1) as u32,
            _ => 100,
        }
    }

    fn zoom_levels(&self) -> Vec<u32> {
        let mut levels: Vec<u32> = match self.core.config.get("zoom.levels") {
            Value::List(l) => l
                .iter()
                .filter_map(|v| match v {
                    Value::Str(s) => s.trim_end_matches('%').parse().ok(),
                    Value::Int(i) => Some(*i as u32),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if levels.is_empty() {
            levels = vec![
                25, 33, 50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500,
            ];
        }
        levels.sort_unstable();
        levels
    }

    /// Where a new tab goes (`tabs.new_position.related` / `.unrelated`).
    fn new_tab_index(&self, related: bool) -> usize {
        let key = if related {
            "tabs.new_position.related"
        } else {
            "tabs.new_position.unrelated"
        };
        match self.core.config.get_string(key).as_str() {
            "prev" => self.current,
            "first" => 0,
            "last" => self.tabs.len(),
            _ => (self.current + 1).min(self.tabs.len()),
        }
    }

    /// The settings a tab's browser is created with (CEF fixes them for its life): WebGL,
    /// clipboard access, `window.close()`, the background colour and local storage, per
    /// site where they support patterns. JavaScript, images and cookies are content
    /// settings instead, applied at each navigation, and fonts are preferences
    /// (`site_settings.rs`).
    fn browser_settings_for(&self, url: &str) -> BrowserSettings {
        let cfg = &self.core.config;
        let get = |name: &str| cfg.get_for(name, Some(url));
        let state = |name: &str| -> State {
            match get(name).as_bool() {
                Some(true) => State::ENABLED,
                Some(false) => State::DISABLED,
                None => State::DEFAULT,
            }
        };
        let (access, paste) = match get("content.javascript.clipboard").as_str() {
            Some("none") => (State::DISABLED, State::DISABLED),
            Some("access") => (State::ENABLED, State::DISABLED),
            Some("access-paste") => (State::ENABLED, State::ENABLED),
            _ => (State::DEFAULT, State::DEFAULT),
        };
        let bg = ui::parse_color(&cfg.get_string("colors.webpage.bg"), egui::Color32::WHITE);
        BrowserSettings {
            javascript_close_windows: match get("content.javascript.can_close_tabs").as_bool() {
                Some(true) => State::ENABLED,
                _ => State::DEFAULT,
            },
            javascript_access_clipboard: access,
            javascript_dom_paste: paste,
            local_storage: state("content.local_storage"),
            webgl: state("content.webgl"),
            background_color: u32::from_be_bytes([0xFF, bg.r(), bg.g(), bg.b()]),
            ..Default::default()
        }
    }

    /// qutebrowser's URL fuzzing: `engine term` and bare terms go to `url.searchengines`
    /// (per `url.auto_search`), paths become file URLs, host-looking input gets `http://`.
    fn fuzzy_url(&self, input: &str) -> String {
        let input = input.trim();
        if input.contains("://")
            || input.starts_with("about:")
            || input.starts_with("data:")
            || input.starts_with("view-source:")
            || input.starts_with("chrome:")
            || input.starts_with("ermine:")
            || input.starts_with("qute:")
        {
            return input.to_string();
        }
        if input.starts_with('/') || input.starts_with("~/") {
            return format!(
                "file://{}",
                input.replacen(
                    "~/",
                    &format!("{}/", std::env::var("HOME").unwrap_or_default()),
                    1
                )
            );
        }
        let engines = self.core.config.get("url.searchengines");
        let auto_search = self.core.config.get_string("url.auto_search");
        // `url.open_base_url`: a search engine's name alone opens the engine's site.
        if input != "DEFAULT"
            && self.core.config.get_bool("url.open_base_url")
            && let Some(template) = engines.get(input).and_then(|v| v.as_str())
            && let Ok(u) = url::Url::parse(&template.replace("{}", ""))
        {
            return format!("{}/", u.origin().ascii_serialization());
        }
        let (engine, term) = match input.split_once(char::is_whitespace) {
            Some((e, rest)) if engines.get(e).is_some() => (e.to_string(), rest.trim().to_string()),
            _ => ("DEFAULT".to_string(), input.to_string()),
        };
        let is_url_like = input == "localhost"
            || input.starts_with("localhost:")
            || (input.contains('.') && !input.contains(' '));
        if engine == "DEFAULT" && (is_url_like || auto_search == "never") {
            return format!("http://{input}");
        }
        let template = engines
            .get(&engine)
            .and_then(|v| v.as_str())
            .unwrap_or("https://duckduckgo.com/?q={}");
        template.replace("{}", &urlencode(&term))
    }

    fn zoom(&mut self, name: &str, level_arg: Option<&str>, count: Option<usize>) {
        let Some(host) = self.host() else { return };
        let levels = self.zoom_levels();
        let current = (1.2f64.powf(host.zoom_level()) * 100.0).round() as u32;
        let target = match name {
            "zoom-in" => levels
                .iter()
                .copied()
                .find(|l| *l > current)
                .unwrap_or(*levels.last().unwrap()),
            "zoom-out" => levels
                .iter()
                .rev()
                .copied()
                .find(|l| *l < current)
                .unwrap_or(levels[0]),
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
            // Without the tracking parameters (`url.yank_ignored_parameters`).
            "url" | "pretty-url" => {
                let ignored = self
                    .core
                    .config
                    .get_for("url.yank_ignored_parameters", Some(&url));
                let ignored: Vec<String> = match ignored {
                    Value::List(v) => v
                        .iter()
                        .filter_map(|p| p.as_str().map(str::to_string))
                        .collect(),
                    _ => Vec::new(),
                };
                (
                    "URL",
                    ermine_core::navigate::strip_query_params(&url, &ignored),
                )
            }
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
                    self.info_unlogged(
                        "yanked to the clipboard",
                        format!("Yanked {label} to clipboard: {text}"),
                    );
                }
            }
            Err(e) => self.error(format!("Clipboard: {e}")),
        }
    }
}

fn js_string(s: &str) -> String {
    format!("{:?}", s)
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

thread_local! {
    /// One `Clipboard` for the life of the shell, made at the first yank or paste. On X11
    /// the copied text lives in the process that owns the selection: arboard serves it
    /// from a thread that stops when the last `Clipboard` is dropped, so a `Clipboard`
    /// per yank kept the text only because egui-winit's `State` holds one per window.
    /// Dropped by `uninstall` (which hands the text to a clipboard manager, if one runs),
    /// not during thread-local teardown.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

fn with_clipboard<R>(
    f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>,
) -> Result<R, String> {
    CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        f(c.as_mut().expect("clipboard just made")).map_err(|e| e.to_string())
    })
}

fn clipboard_get() -> Result<String, String> {
    with_clipboard(|c| c.get_text())
}

fn clipboard_set(text: &str) -> Result<(), String> {
    with_clipboard(|c| c.set_text(text.to_string()))
}

/// The text a paste key in the command line or a prompt inserts (`keymap::cef_to_egui`):
/// the clipboard, or on X11 the primary selection. Only its length is logged: a password
/// prompt takes pastes too.
fn paste_selection(sel: keymap::Selection) -> Option<String> {
    let got = match sel {
        keymap::Selection::Clipboard => clipboard_get(),
        #[cfg(target_os = "linux")]
        keymap::Selection::Primary => with_clipboard(|c| {
            use arboard::GetExtLinux;
            c.get()
                .clipboard(arboard::LinuxClipboardKind::Primary)
                .text()
        }),
        #[cfg(not(target_os = "linux"))]
        keymap::Selection::Primary => clipboard_get(),
    };
    match got {
        Ok(text) => {
            tracing::debug!(
                ?sel,
                chars = text.chars().count(),
                "paste into the command line"
            );
            Some(text)
        }
        Err(e) => {
            tracing::debug!(?sel, "paste into the command line: nothing to paste ({e})");
            None
        }
    }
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
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(ErmineFocusHandler::new())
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
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(ErmineJsdialogHandler::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(ErmineRequestHandler::new())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(ErmineDownloadHandler::new())
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(permissions::ErminePermissionHandler::new())
        }
        fn find_handler(&self) -> Option<FindHandler> {
            Some(ErmineFindHandler::new())
        }
        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(fileselect::ErmineDialogHandler::new())
        }
    }
}

wrap_find_handler! {
    struct ErmineFindHandler;

    impl FindHandler {
        fn on_find_result(
            &self,
            browser: Option<&mut Browser>,
            identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            final_update: ::std::os::raw::c_int,
        ) {
            send(UserEvent::Browser(BrowserEvent::Find {
                id: browser_id(browser),
                request: identifier,
                count,
                ordinal: active_match_ordinal,
                final_update: final_update != 0,
            }));
        }
    }
}

wrap_download_handler! {
    struct ErmineDownloadHandler;

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let (Some(item), Some(cb)) = (download_item, callback) else { return 0 };
            let cb = cb.clone();
            let id = item.id();
            let url = userfree(&item.url());
            let suggested = cef_str(suggested_name);
            shell_call(move |s| s.download_requested(id, url, suggested, cb));
            1
        }

        fn on_download_updated(
            &self,
            browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let (Some(item), Some(cb)) = (download_item, callback) else { return };
            let interrupted = if item.is_interrupted() != 0 {
                Some(format!("{:?}", item.interrupt_reason()))
            } else {
                None
            };
            let update = DlUpdate {
                id: item.id(),
                browser: browser_id(browser),
                url: userfree(&item.url()),
                name: userfree(&item.suggested_file_name()),
                path: userfree(&item.full_path()),
                in_progress: item.is_in_progress() != 0,
                complete: item.is_complete() != 0,
                canceled: item.is_canceled() != 0,
                interrupted,
                total: item.total_bytes(),
                received: item.received_bytes(),
                speed: item.current_speed(),
                percent: item.percent_complete(),
            };
            let cb = cb.clone();
            shell_call(move |s| s.download_updated(update, cb));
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
                    // `tools/perf.py` measures interaction latency from here.
                    // The key code only for keys that type nothing: a typed password must
                    // not reach the log as codes either.
                    let code = (ev.character < 0x20 || ev.character == 0x7f)
                        .then_some(ev.windows_key_code);
                    tracing::debug!(target: "ermine_perf", ?code, "key in");
                    let started = Instant::now();
                    let bid = browser_id(_browser);
                    let consumed = with_shell(|s| {
                        s.activate_browser_window(bid);
                        s.pane_focus_browser(bid, "key");
                        s.page_key_press(&ev)
                    })
                    .unwrap_or(false);
                    SWALLOW_CHAR.with(|c| c.set(consumed));
                    tracing::debug!(target: "ermine_perf", us = started.elapsed().as_micros() as u64, "key done");
                    consumed as i32
                }
                // macOS still delivers the CHAR of a consumed key-down; Linux does not.
                KeyEventType::CHAR => SWALLOW_CHAR.with(|c| c.get()) as i32,
                KeyEventType::KEYUP => with_shell(|s| s.page_key_release(&ev)).unwrap_or(false) as i32,
                _ => 0,
            }
        }

        /// After the page: a key-down nothing in it handled (`page_key_unhandled`).
        fn on_key_event(
            &self,
            browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: OsEvent<'_>,
        ) -> ::std::os::raw::c_int {
            let Some(event) = event else { return 0 };
            if matches!(event.type_, KeyEventType::RAWKEYDOWN | KeyEventType::KEYDOWN) {
                let id = browser.as_deref().map(|b| b.identifier());
                let ev = event.clone();
                with_shell(|s| {
                    s.with_browser_window(id, |s| s.page_key_unhandled(id.unwrap_or(0), &ev))
                });
            }
            0
        }
    }
}

wrap_focus_handler! {
    struct ErmineFocusHandler;

    impl FocusHandler {
        /// A click into another pane, or the late report of a focus `focus_page` gave
        /// (`Shell::got_focus` tells them apart; UI thread, re-entrant).
        fn on_got_focus(&self, browser: Option<&mut Browser>) {
            let id = browser_id(browser);
            shell_call(move |s| s.got_focus(id));
        }
    }
}

wrap_life_span_handler! {
    struct ErmineLifeSpanHandler;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            // A popup `on_before_popup` allowed: adopt it as a tab.
            if let Some(b) = browser.as_deref() {
                let opener = b.host().map(|h| h.opener_identifier()).unwrap_or(0);
                if opener != 0 || b.is_popup() != 0 {
                    let b = b.clone();
                    shell_call(move |s| s.popup_created(b, opener));
                }
            }
            send(UserEvent::Browser(BrowserEvent::Created { id: browser_id(browser) }));
        }
        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            let id = browser.as_deref().map(|b| b.identifier()).unwrap_or(0);
            if cfg!(target_os = "macos") {
                // Returning 0 would make CEF `performClose:` our top-level window (it only
                // knows the NSWindow). Take the close over: remove CEF's view from the window
                // on the next loop turn, which releases it and yields `on_before_close`.
                if let Some(handle) = browser.and_then(|b| b.host()).map(|h| h.window_handle()) {
                    shell_call(move |s| {
                        s.browser_closing(id);
                        platform::destroy_child(handle);
                    });
                }
                1
            } else {
                // X11: CEF owns a child window per browser and destroys it itself.
                shell_call(move |s| s.browser_closing(id));
                0
            }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let id = browser_id(browser);
            tracing::debug!(id, "on_before_close");
            crate::upgrade::forget(id);
            send(UserEvent::Browser(BrowserEvent::Closed { id }));
        }
        // New windows (target=_blank, window.open) become tabs. CEF creates the browser as
        // a child view of the opener's window (so `window.open` returns it and it keeps
        // `window.opener`: sign-in popups post back to their opener and close themselves)
        // and `on_after_created` adopts it. Ctrl/Cmd-click comes through
        // `on_open_urlfrom_tab` instead.
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let url = cef_str(target_url);
            let opener = browser_id(browser);
            let background = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
            let gesture = user_gesture != 0;
            tracing::debug!(url, opener, popup_id, background, gesture, "popup requested");
            match with_shell(|s| s.popup_parent(opener, popup_id, &url, background, gesture)) {
                Some(Some((parent, rect, popup_settings))) => {
                    if let Some(info) = window_info {
                        *info = WindowInfo::default().set_as_child(parent, &rect);
                        info.runtime_style = RuntimeStyle::ALLOY;
                    }
                    if let Some(settings) = settings {
                        *settings = popup_settings;
                    }
                    0
                }
                Some(None) => 1,
                None => {
                    // The shell is busy (a re-entrant call): open a plain tab as before.
                    shell_call(move |s| s.popup_requested(Some(opener), url, background, gesture));
                    1
                }
            }
        }
        fn on_before_popup_aborted(
            &self,
            _browser: Option<&mut Browser>,
            popup_id: ::std::os::raw::c_int,
        ) {
            shell_call(move |s| s.pending_popups.retain(|p| p.popup_id != popup_id));
        }
    }
}

/// Closes the popup an unhandled Escape left open (`Shell::page_key_unhandled`).
const DISMISS_JS: &str = include_str!("js/dismiss.js");

/// The page-side scroller (`__ermine_scroll`), prepended to every scroll call.
const SCROLL_JS: &str = include_str!("js/scroll.js");

// DevTools protocol answers for `Shell::eval_js_result` (UI thread).
wrap_dev_tools_message_observer! {
    struct ErmineDevToolsObserver;

    impl DevToolsMessageObserver {
        /// The cross-site frames' sessions (`frames.rs`): their target events and the
        /// answers to calls sent to them, which CEF's parser cannot read. Everything else
        /// goes on to CEF (a prefix check, no parse).
        fn on_dev_tools_message(
            &self,
            browser: Option<&mut Browser>,
            message: Option<&[u8]>,
        ) -> ::std::os::raw::c_int {
            let Some(message) = message else { return 0 };
            match frames::route(message) {
                frames::Route::Pass => 0,
                frames::Route::Navigated(n) => {
                    let id = browser_id(browser);
                    call_on_main(move |s| s.world_navigated(id, n));
                    1
                }
                frames::Route::FrameGone { session, frame, removed } => {
                    let id = browser_id(browser);
                    call_on_main(move |s| s.world_detached(id, session, frame, removed));
                    1
                }
                frames::Route::Attached(a) => {
                    let (id, at) = (browser_id(browser), Instant::now());
                    call_on_main(move |s| s.frame_attached(id, a, at));
                    1
                }
                frames::Route::Detached { session } => {
                    let id = browser_id(browser);
                    call_on_main(move |s| s.frame_detached(id, &session));
                    1
                }
                frames::Route::Answer { id: message_id, success, result } => {
                    send(UserEvent::Browser(BrowserEvent::JsResult {
                        id: browser_id(browser),
                        message_id,
                        success,
                        result,
                    }));
                    1
                }
            }
        }

        fn on_dev_tools_method_result(
            &self,
            browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            let result = String::from_utf8_lossy(result.unwrap_or(&[])).into_owned();
            send(UserEvent::Browser(BrowserEvent::JsResult {
                id: browser_id(browser),
                message_id,
                success: success != 0,
                result,
            }));
        }
    }
}

// JavaScript dialogs become prompts (qutebrowser style) instead of Chromium's native sheets.
wrap_jsdialog_handler! {
    struct ErmineJsdialogHandler;

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            let cb = ThreadSafe(cb.clone());
            let origin = cef_str(origin_url);
            let message = cef_str(message_text);
            let default = cef_str(default_prompt_text);
            if let Some(sm) = suppress_message {
                *sm = 0;
            }
            let host = url::Url::parse(&origin).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(origin);
            shell_call(move |s| {
                let allowed = |s: &Shell, setting: &str| s.core.config.get_bool(setting);
                match dialog_type {
                    JsdialogType::ALERT => {
                        if !allowed(s, "content.javascript.alert") {
                            cb.0.cont(0, None);
                            return;
                        }
                        s.ask(Prompt {
                            title: format!("[{host}] {message}"),
                            kind: PromptKind::Alert {
                                on_close: Box::new(move |_s| cb.0.cont(1, None)),
                            },
                        });
                    }
                    JsdialogType::CONFIRM => s.ask_yesno(
                        format!("[{host}] {message}"),
                        false,
                        Box::new(move |_s, yes| cb.0.cont(yes as i32, None)),
                    ),
                    _ => {
                        if !allowed(s, "content.javascript.prompt") {
                            cb.0.cont(0, None);
                            return;
                        }
                        s.ask(Prompt {
                            title: format!("[{host}] {message}"),
                            kind: PromptKind::Text {
                                default,
                                suggest: None,
                                on_answer: Box::new(move |_s, answer| match answer {
                                    Some(t) => cb.0.cont(1, Some(&CefString::from(t.as_str()))),
                                    None => cb.0.cont(0, None),
                                }),
                            },
                        });
                    }
                }
            });
            1
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            message_text: Option<&CefString>,
            is_reload: ::std::os::raw::c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(cb) = callback else { return 0 };
            let cb = ThreadSafe(cb.clone());
            let message = cef_str(message_text);
            let what = if is_reload != 0 { "reload" } else { "leave" };
            shell_call(move |s| {
                let title = if message.is_empty() {
                    format!("This page asks you to confirm that you want to {what}. Continue?")
                } else {
                    format!("{message} ({what}?)")
                };
                s.ask_yesno(title, true, Box::new(move |_s, yes| cb.0.cont(yes as i32, None)));
            });
            1
        }
    }
}

wrap_display_handler! {
    struct ErmineDisplayHandler;

    impl DisplayHandler {
        /// Signals of our page scripts (`__ermine:KEY:...` with a key of this run,
        /// `world::signal`) are taken and swallowed; everything else stays in the page's
        /// console.
        fn on_console_message(
            &self,
            browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let msg = cef_str(message);
            // 1 for every message: CEF writes the others to `cef.log` with their source
            // URL, and a page's console output is page data (DevTools still shows it).
            let Some((from, signal)) = world::signal(&msg) else {
                return 1;
            };
            let id = browser_id(browser);
            let signal = signal.to_string();
            shell_call(move |s| s.page_signal(id, from, &signal));
            1
        }

        /// Camera, microphone or screen capture started or stopped: such a pane is not
        /// discarded.
        fn on_media_access_change(&self, browser: Option<&mut Browser>, has_video_access: ::std::os::raw::c_int, has_audio_access: ::std::os::raw::c_int) {
            let id = browser_id(browser);
            let capturing = has_video_access != 0 || has_audio_access != 0;
            shell_call(move |s| s.media_access_changed(id, capturing));
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            send(UserEvent::Browser(BrowserEvent::Title { id: browser_id(browser), title }));
        }
        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            if frame.map(|f| f.is_main() != 0).unwrap_or(false) {
                let url = url.map(CefString::to_string).unwrap_or_default();
                tracing::debug!(target: "ermine_perf", %url, "address");
                send(UserEvent::Browser(BrowserEvent::Url { id: browser_id(browser), url }));
            }
        }
    }
}

wrap_load_handler! {
    struct ErmineLoadHandler;

    impl LoadHandler {
        fn on_loading_state_change(&self, browser: Option<&mut Browser>, is_loading: ::std::os::raw::c_int, _can_go_back: ::std::os::raw::c_int, _can_go_forward: ::std::os::raw::c_int) {
            tracing::debug!(target: "ermine_perf", is_loading, "loading");
            send(UserEvent::Browser(BrowserEvent::Loading { id: browser_id(browser), is_loading: is_loading != 0 }));
        }

        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: ::std::os::raw::c_int) {
            // A frame's storage is partitioned under the page's site: retention needs the
            // pair to clear it (`retention_frame`). CEF reports no address change for frames.
            if let Some(f) = frame
                && f.is_main() == 0
                && retention::RECORD_FRAMES.load(std::sync::atomic::Ordering::Relaxed)
            {
                let url = userfree(&f.url());
                let id = browser_id(browser);
                call_on_main(move |s| s.retention_frame(id, &url));
            }
        }

        /// A main-frame load failed: logged at a level the log keeps a day (the pump
        /// watch counts it as the engine answering the navigation). `ERR_ABORTED` is a
        /// navigation replaced by another, a download or a blocked request: not logged.
        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let id = browser_id(browser);
            let code = error_code.get_raw();
            let main = frame.is_some_and(|f| f.is_main() != 0);
            if !main || code == -3 {
                return;
            }
            send(UserEvent::Browser(BrowserEvent::LoadError {
                id,
                code,
                text: cef_str(error_text),
                url: cef_str(failed_url),
            }));
        }
    }
}

/// `tabs.undo_stack_size = -1` (qutebrowser: no limit) keeps at most this many closed tabs
/// per window; a larger value is held to it too.
pub(crate) const UNDO_HARD_CAP: usize = 1000;
/// Scroll marks kept at most (local ones accumulate per page); the least recently used go.
const MAX_MARKS: usize = 1000;
/// Macros kept at most (one per register key).
const MAX_MACROS: usize = 100;
/// `completion.cmd_history_max_items = -1` keeps at most this many command lines.
const CMD_HISTORY_HARD_CAP: usize = 5000;

/// The command history: what the user typed, in memory only, so bounded but never let go
/// for age (`ermine_core::aging::AgedList::kept`).
fn new_cmd_history() -> ermine_core::aging::AgedList<String> {
    ermine_core::aging::AgedList::kept(CMD_HISTORY_HARD_CAP)
}

/// Scroll marks: set by the user, in memory only, so bounded but never let go for age.
fn new_marks() -> ermine_core::aging::AgedMap<String, marks::Mark> {
    ermine_core::aging::AgedMap::kept(MAX_MARKS)
}

/// Recorded macros: made by the user, in memory only, so bounded but never let go for age.
fn new_macros() -> ermine_core::aging::AgedMap<String, MacroLines> {
    ermine_core::aging::AgedMap::kept(MAX_MACROS)
}

/// A count setting where -1 means "no limit", held to `hard`.
fn hard_capped(setting: i64, hard: usize) -> usize {
    usize::try_from(setting).map_or(hard, |n| n.min(hard))
}

/// A tab as a session entry: the focused pane's URL and title (what older sessions held),
/// and every pane with the layout when there is more than one.
fn session_tab(t: &Tab) -> SessionTab {
    let focused = t.focused_pane();
    // A single unnamed pane is written as 0.25 wrote every tab.
    let multi = t.len() > 1 || focused.name.is_some();
    let panes = if multi {
        t.panes()
            .iter()
            .map(|p| session::SessionPane {
                url: p.url.clone(),
                title: p.title.clone(),
                name: p.name.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    SessionTab {
        url: focused.url.clone(),
        title: focused.title.clone(),
        pinned: t.pinned(),
        name: t.name().map(str::to_string),
        panes,
        focused: t.focused(),
        layout: multi.then(|| t.layout().name().to_string()),
        ratio: multi.then(|| (t.ratio() as f64 * 100.0).round() / 100.0),
        masters: multi.then(|| t.masters()),
    }
}

fn browser_id(browser: Option<&mut Browser>) -> i32 {
    browser.map(|b| b.identifier()).unwrap_or(0)
}

/// Modes whose keys type into a field or a prompt: their log lines leave the text out.
/// `url` with the password of its user info taken out (`https://u:p@h/` is `https://u@h/`).
pub(crate) fn without_password(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) if u.password().is_some() => {
            let _ = u.set_password(None);
            u.to_string()
        }
        _ => url.to_string(),
    }
}

fn typing_mode(mode: KeyMode) -> bool {
    matches!(
        mode,
        KeyMode::Insert | KeyMode::Passthrough | KeyMode::Prompt
    )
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
            // Navigations (document loads) always get a per-request handler; subresources
            // only when request blocking is on, so they otherwise stay on Chromium's fast path.
            (is_navigation != 0 || crate::blocking::enabled() || crate::safety::lists_loaded())
                .then(ErmineResourceRequestHandler::new)
        }

        /// Every navigation of every frame, redirects included, on the UI thread before
        /// Chromium picks the renderer: `content.javascript.jit` for the URL's site, and
        /// the per-site content settings (`site_settings.rs`) for its origin; where a
        /// main-frame navigation starts, for the HTTPS upgrade (`upgrade.rs`).
        fn on_before_browse(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let id = browser.as_ref().map(|b| b.identifier()).unwrap_or(0);
            let context = browser.and_then(|b| b.host()).and_then(|h| h.request_context());
            if let (Some(context), Some(request)) = (context, request) {
                let url = userfree(&request.url());
                let main = frame.is_some_and(|f| f.is_main() != 0);
                // content.safety.*: a listed or look-alike site never starts loading.
                if safety::handle_verdict(id, &url, crate::safety::navigation(&url, main)) {
                    return 1;
                }
                if is_redirect == 0 && main {
                    crate::upgrade::navigation_start(id, &url);
                }
                crate::hardening::jit_navigation(&context, &url);
                crate::site_settings::navigation(&context, &url);
            }
            0
        }

        /// A link followed "in a special way": Cmd/Ctrl+click, middle click, Shift+click.
        /// Alloy-style CEF has no tabs and would load it in this tab; open a tab instead,
        /// as `on_before_popup` does.
        fn on_open_urlfrom_tab(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let opener = browser.map(|b| b.identifier());
            let background = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
            let new_tab = background
                || target_disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB
                || target_disposition == WindowOpenDisposition::NEW_WINDOW
                || target_disposition == WindowOpenDisposition::NEW_POPUP;
            if !new_tab {
                return 0;
            }
            let url = cef_str(target_url);
            let gesture = user_gesture != 0;
            tracing::debug!(url, background, gesture, "open url from tab");
            shell_call(move |s| s.popup_requested(opener, url, background, gesture));
            1
        }

        /// A tab's renderer stopped answering (Chromium's hang timer, about 15 s): the
        /// user chooses between waiting and ending it (`renderer_unresponsive`).
        fn on_render_process_unresponsive(
            &self,
            browser: Option<&mut Browser>,
            callback: Option<&mut UnresponsiveProcessCallback>,
        ) -> ::std::os::raw::c_int {
            let id = browser_id(browser);
            let Some(cb) = callback else { return 0 };
            let cb = cb.clone();
            shell_call(move |s| {
                s.with_browser_window(Some(id), |s| s.renderer_unresponsive(id, cb));
            });
            1
        }

        fn on_render_process_responsive(&self, browser: Option<&mut Browser>) {
            let id = browser_id(browser);
            shell_call(move |s| {
                s.with_browser_window(Some(id), |s| s.renderer_responsive(id));
            });
        }

        /// A tab's renderer died (crash, kill, OOM): reload it and tell the user.
        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            status: TerminationStatus,
            _error_code: ::std::os::raw::c_int,
            error_string: Option<&CefString>,
        ) {
            let id = browser_id(browser);
            let what = format!("{status:?} {}", cef_str(error_string)).trim().to_lowercase();
            tracing::error!("renderer for browser {id} terminated: {what}");
            shell_call(move |s| {
                s.with_browser_window(Some(id), |s| s.renderer_crashed(id, &what));
            });
        }

        /// Runs on the UI thread. For now credentials come from `ERMINE_TEST_AUTH=user:pass`;
        /// the real implementation queues a prompt and answers the (held) callback later.
        fn auth_credentials(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            is_proxy: ::std::os::raw::c_int,
            host: Option<&CefString>,
            port: ::std::os::raw::c_int,
            realm: Option<&CefString>,
            scheme: Option<&CefString>,
            callback: Option<&mut AuthCallback>,
        ) -> ::std::os::raw::c_int {
            let (host, realm, scheme) = (cef_str(host), cef_str(realm), cef_str(scheme));
            let what = if is_proxy != 0 { "proxy" } else { "server" };
            tracing::debug!("auth challenge: {what} {host}:{port} realm={realm:?} scheme={scheme} callback={}", callback.is_some());
            let Some(cb) = callback else { return 0 };
            if let Ok(creds) = std::env::var("ERMINE_TEST_AUTH") {
                let (user, pass) = creds.split_once(':').unwrap_or((creds.as_str(), ""));
                tracing::info!("auth: {what} {host}:{port} realm={realm:?} scheme={scheme} -> ERMINE_TEST_AUTH");
                cb.cont(Some(&CefString::from(user)), Some(&CefString::from(pass)));
                return 1;
            }
            // auth.netrc.enabled: answer from the netrc file without asking, for a machine
            // it names, and a server only over https (or on this machine): a password from
            // netrc never crosses the network unencrypted to a host that merely asked.
            let origin = cef_str(origin_url);
            let encrypted = is_proxy != 0
                || origin.starts_with("https://")
                || ermine_core::passwords::is_loopback(&host);
            if let Some((user, pass)) =
                crate::auth::netrc_credentials(&host).filter(|_| encrypted)
            {
                tracing::info!("auth: {what} {host}:{port} realm={realm:?} scheme={scheme} -> netrc");
                cb.cont(Some(&CefString::from(user.as_str())), Some(&CefString::from(pass.as_str())));
                return 1;
            }
            // This runs on CEF's IO thread: hand the prompt to the main thread through the
            // event loop; the callback is answered when the user does.
            let cb = ThreadSafe(cb.clone());
            let title = if realm.is_empty() {
                format!("{what} {host}:{port} requires a login (username)")
            } else {
                format!("{what} {host}:{port} \"{realm}\" requires a login (username)")
            };
            send(UserEvent::Prompt(Prompt {
                title,
                kind: PromptKind::UserPass {
                    username: None,
                    on_answer: Box::new(move |_s, answer| match answer {
                        Some((user, pass)) => {
                            cb.0.cont(Some(&CefString::from(user.as_str())), Some(&CefString::from(pass.as_str())))
                        }
                        None => cb.0.cancel(),
                    }),
                },
            }));
            1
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
                // The subject names the user (and often their mail address): its length
                // only.
                lines.push(format!("[{i}] subject=({} chars) issuer={issuer:?}", subject.chars().count()));
            }
            let host = cef_str(host);
            tracing::info!(
                "client cert: {what} {host}:{port} offered {} identit{}: {}",
                certs.len(),
                if certs.len() == 1 { "y" } else { "ies" },
                lines.join(", ")
            );
            let Some(cb) = callback else { return 0 };
            // Test override, or no choice to make: answer at once.
            let pick = std::env::var("ERMINE_TEST_CLIENT_CERT")
                .ok()
                .and_then(|v| v.parse::<usize>().ok());
            if let Some(i) = pick {
                match certs.get(i).cloned() {
                    Some(mut cert) => cb.select(Some(&mut cert)),
                    None => cb.select(None),
                }
                return 1;
            }
            // auth.client_cert.rules / auth.client_cert.select decide before anyone is asked.
            let names: Vec<(String, String)> = certs
                .iter()
                .map(|c| {
                    (
                        c.subject().map(|p| userfree(&p.display_name())).unwrap_or_default(),
                        c.issuer().map(|p| userfree(&p.display_name())).unwrap_or_default(),
                    )
                })
                .collect();
            match crate::auth::cert_choice(&host, port, &names) {
                crate::auth::CertChoice::Pick(i) => {
                    tracing::info!("client cert: {what} {host}:{port} -> [{i}] by policy");
                    match certs.get(i).cloned() {
                        Some(mut cert) => cb.select(Some(&mut cert)),
                        None => cb.select(None),
                    }
                    return 1;
                }
                crate::auth::CertChoice::None => {
                    tracing::info!("client cert: {what} {host}:{port} -> none by policy");
                    cb.select(None);
                    return 1;
                }
                crate::auth::CertChoice::Ask => {}
            }
            let cb = ThreadSafe(cb.clone());
            let certs = ThreadSafe(certs);
            let items: Vec<String> = certs
                .0
                .iter()
                .map(|c| {
                    let subject = c.subject().map(|p| userfree(&p.display_name())).unwrap_or_default();
                    let issuer = c.issuer().map(|p| userfree(&p.display_name())).unwrap_or_default();
                    format!("{subject} (issued by {issuer})")
                })
                .collect();
            send(UserEvent::Prompt(Prompt {
                title: format!("Select a client certificate for {what} {host}:{port}"),
                kind: PromptKind::Choice {
                    items,
                    selected: 0,
                    on_answer: Box::new(move |_s, answer| {
                        match answer.and_then(|i| certs.0.get(i).cloned()) {
                            Some(mut cert) => cb.0.select(Some(&mut cert)),
                            None => cb.0.select(None),
                        }
                    }),
                },
            }));
            1
        }

        /// `ERMINE_TEST_IGNORE_CERT_ERRORS=1` continues past TLS errors so a local self-signed test
        /// server can exercise the client-certificate path.
        fn on_certificate_error(
            &self,
            browser: Option<&mut Browser>,
            cert_error: Errorcode,
            request_url: Option<&CefString>,
            _ssl_info: Option<&mut Sslinfo>,
            callback: Option<&mut Callback>,
        ) -> ::std::os::raw::c_int {
            let url = cef_str(request_url);
            let Some(cb) = callback else { return 0 };
            if std::env::var_os("ERMINE_TEST_IGNORE_CERT_ERRORS").is_some() {
                tracing::info!("certificate error {cert_error:?} for {url}: ignored (ERMINE_TEST_IGNORE_CERT_ERRORS)");
                cb.cont();
                return 1;
            }
            // An http:// navigation Chromium upgraded: refusing the certificate fails the
            // https attempt, and Chromium loads the http:// page instead.
            if crate::upgrade::upgraded(browser_id(browser), &url) {
                tracing::info!("https upgrade: certificate error {cert_error:?} for {url}: back to http");
                cb.cancel();
                return 1;
            }
            let cb = ThreadSafe(cb.clone());
            // content.tls.certificate_errors: ask | ask-block-thirdparty | block | load-insecurely
            shell_call(move |s| {
                let policy = s.core.config.get_string("content.tls.certificate_errors");
                match policy.as_str() {
                    "load-insecurely" => {
                        s.error(format!("Certificate error {cert_error:?} for {url}: loading anyway"));
                        cb.0.cont();
                    }
                    "block" => {
                        s.error(format!("Certificate error {cert_error:?} for {url}: blocked"));
                        cb.0.cancel();
                    }
                    _ => s.ask_yesno(
                        format!("Certificate error {cert_error:?} for {url}. Load anyway?"),
                        false,
                        Box::new(move |_s, yes| if yes { cb.0.cont() } else { cb.0.cancel() }),
                    ),
                }
            });
            1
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
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(req) = request else { return ReturnValue::CONTINUE };
            let url = userfree(&req.url());
            let kind = req.resource_type();
            let navigation = kind == ResourceType::MAIN_FRAME || kind == ResourceType::SUB_FRAME;
            let bid = browser.as_ref().map_or(0, |b| b.identifier());
            if kind == ResourceType::MAIN_FRAME && url.starts_with("http://") {
                crate::upgrade::http_request(browser_id(browser), &url);
            } else if kind == ResourceType::MAIN_FRAME
                && url.starts_with("https://")
                && crate::upgrade::upgraded(browser_id(browser), &url)
            {
                // Target `ermine::upgrade`, so tests can count upgrades alone.
                tracing::debug!(target: "ermine::upgrade", "upgraded to https: {url}");
            }
            // content.tracking_params: a changed URL is a redirect, which comes back here
            // (with nothing left to strip) before it goes out.
            if navigation
                && let Some((clean, removed)) = crate::tracking::strip(&url)
                && userfree(&req.method()) == "GET"
            {
                tracing::debug!("stripped {} from {url}", removed.join(", "));
                req.set_url(Some(&CefString::from(clean.as_str())));
                return ReturnValue::CONTINUE;
            }
            let parsed = url::Url::parse(&url).ok();
            if navigation
                && let Some(headers) = parsed.as_ref().and_then(crate::entra::test_headers)
            {
                crate::entra::note_injected(&headers);
                for (name, value) in &headers {
                    req.set_header_by_name(
                        Some(&CefString::from(name.as_str())),
                        Some(&CefString::from(value.as_str())),
                        1,
                    );
                }
                return ReturnValue::CONTINUE;
            }
            // Entra ID device sign-in: an https navigation to an authority host waits for the
            // SSO extension's headers (asked on the main thread), then continues.
            if navigation
                && let Some(u) = &parsed
                && crate::entra::wants(u)
                && let Some(cb) = callback
            {
                let host = u.host_str().unwrap_or_default().to_string();
                let cb = ThreadSafe(cb.clone());
                let req = ThreadSafe(req.clone());
                let target = url.clone();
                tracing::info!("entra: asking the SSO extension for {host}");
                call_on_main(move |_s| {
                    crate::entra::fetch(
                        target,
                        Box::new(move |headers| {
                            crate::entra::note_injected(&headers);
                            for (name, value) in &headers {
                                req.0.set_header_by_name(
                                    Some(&CefString::from(name.as_str())),
                                    Some(&CefString::from(value.as_str())),
                                    1,
                                );
                            }
                            cb.0.cont();
                        }),
                    );
                });
                return ReturnValue::CONTINUE_ASYNC;
            }
            // Anywhere else (a redirect away from the authority keeps the request's
            // headers): the device's sign-in headers must not go along.
            let injected = crate::entra::injected();
            if navigation && !injected.is_empty() {
                let mut map = CefStringMultimap::new();
                req.header_map(Some(&mut map));
                let headers: Vec<(String, Vec<String>)> = map.into_iter().collect();
                if let Some(kept) = crate::entra::strip_sso_headers(&headers, &injected) {
                    let mut map = CefStringMultimap::new();
                    for (name, values) in &kept {
                        for v in values {
                            map.append(name, v);
                        }
                    }
                    req.set_header_map(Some(&mut map));
                    let host = parsed.as_ref().and_then(|u| u.host_str()).unwrap_or("");
                    tracing::info!("entra: kept the SSO headers off a navigation to {host}");
                }
            }
            if crate::blocking::enabled() {
                let first_party = userfree(&req.first_party_for_cookies());
                let rt = crate::blocking::request_type(kind);
                if crate::blocking::should_block(&url, &first_party, rt) {
                    tracing::debug!("blocked {rt} {url} (page {first_party})");
                    return ReturnValue::CANCEL;
                }
            }
            // content.safety.lists: frames are `on_before_browse`'s, subresources here.
            if !navigation && crate::safety::block_subresource(&url) {
                tracing::debug!("safety: cancelled a subresource from a listed host: {url}");
                return ReturnValue::CANCEL;
            }
            if kind == ResourceType::MAIN_FRAME {
                tracing::debug!("navigation {} {url}", userfree(&req.method()));
            }
            // A login was just submitted in this browser: the form's request waits until the
            // shell has read the values from the document that is still there
            // (`passwords::hold`, a few milliseconds).
            if navigation
                && let Some(cb) = callback
                && crate::passwords::park(bid, ThreadSafe(cb.clone()))
            {
                tracing::debug!("passwords: a navigation waits for the login to be read");
                return ReturnValue::CONTINUE_ASYNC;
            }
            ReturnValue::CONTINUE
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Platform glue for parenting the CEF view into the winit window.

#[cfg(target_os = "macos")]
mod platform {
    use super::chrome::TitleBar;
    use cef::{Rect, sys::cef_window_handle_t};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, NSObjectProtocol};
    use objc2_app_kit::{
        NSButton, NSView, NSWindow, NSWindowButton, NSWindowStyleMask, NSWindowTitleVisibility,
    };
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

    fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
        unsafe { ns_view(window).as_ref() }?.window()
    }

    /// The three traffic lights and the view that holds them and the title
    /// (`NSTitlebarContainerView`, found up from the close button; `None` if a macOS
    /// release names it otherwise, and then only the buttons are hidden).
    fn titlebar_parts(w: &NSWindow) -> (Vec<Retained<NSButton>>, Option<Retained<NSView>>) {
        let buttons: Vec<_> = [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ]
        .into_iter()
        .filter_map(|b| w.standardWindowButton(b))
        .collect();
        // By kind, not by name: once something observes the view (Accessibility, a
        // window manager) its class is `NSKVONotifying_NSTitlebarContainerView`, and a
        // match by name hid the bar for good (seen while building 3.14.1).
        let Some(kind) = AnyClass::get(c"NSTitlebarContainerView") else {
            return (buttons, None);
        };
        // `superview` is unsafe only because the view could be released meanwhile; these
        // are retained and read on the main thread.
        let mut bar = buttons.first().and_then(|b| unsafe { b.superview() });
        while let Some(v) = bar.clone() {
            if v.isKindOfClass(kind) {
                break;
            }
            bar = unsafe { v.superview() };
        }
        (buttons, bar)
    }

    fn titlebar_state(w: &NSWindow) -> TitleBar {
        let mask = w.styleMask();
        let (buttons, bar) = titlebar_parts(w);
        TitleBar {
            fullscreen: mask.contains(NSWindowStyleMask::FullScreen),
            full_size: mask.contains(NSWindowStyleMask::FullSizeContentView),
            transparent: w.titlebarAppearsTransparent(),
            title_hidden: w.titleVisibility() == NSWindowTitleVisibility::Hidden,
            buttons_hidden: !buttons.is_empty() && buttons.iter().all(|b| b.isHidden()),
            bar_hidden: bar.map(|v| v.isHidden()),
        }
    }

    /// Show or hide the window's title bar (`window.hide_decoration`,
    /// `window-top-toggle`), decided from the window's own state, so whatever changed it
    /// last (AppKit leaving fullscreen, winit) is corrected. The window stays a titled,
    /// standard window (`AXStandardWindow`, what Tatami tiles): the content view goes
    /// under the title bar (`FullSizeContentView`; the frame stays, so the page takes the
    /// freed space), the bar goes transparent and its view hidden (so it takes no
    /// clicks), and the buttons are hidden but still answer Accessibility (verified for
    /// 3.14.1: an AX press of the hidden close button closed the window, of the minimise
    /// button minimised it), which a tiling window manager's close and minimise use.
    /// 3.13-3.14 used winit's `set_decorations`, which did nothing while winit took the
    /// window for fullscreen (also after a `:fullscreen` that never happened), put the
    /// old style back on leaving fullscreen while `is_decorated` kept the new value, and
    /// made the window borderless (no buttons; AppKit kept the content rect, so the
    /// window lost the bar's height at the top). Nothing changes while the window is in
    /// native fullscreen, where AppKit owns the bar; the `Resized` after it leaves syncs
    /// again. Returns whether it changed anything.
    pub fn set_titlebar(window: &Window, shown: bool) -> bool {
        let Some(w) = ns_window(window) else {
            return false;
        };
        let before = titlebar_state(&w);
        if !before.needs(shown) {
            return false;
        }
        let hide = !shown;
        // AppKit keeps the content rect when the style changes, so the window would
        // lose (or gain) the bar's height at the top: a strip of desktop where the bar
        // was, and a tiling window manager's tile left short. The frame is put back.
        let frame = w.frame();
        w.setTitleVisibility(if hide {
            NSWindowTitleVisibility::Hidden
        } else {
            NSWindowTitleVisibility::Visible
        });
        w.setTitlebarAppearsTransparent(hide);
        let mut mask = w.styleMask();
        mask.set(NSWindowStyleMask::FullSizeContentView, hide);
        w.setStyleMask(mask);
        if w.frame() != frame {
            w.setFrame_display(frame, true);
        }
        // After the style mask, which may rebuild the bar's views.
        let (buttons, bar) = titlebar_parts(&w);
        for b in &buttons {
            b.setHidden(hide);
        }
        if let Some(bar) = &bar {
            bar.setHidden(hide);
        }
        // Read back, for the log (and `tests/window_top.py`).
        let after = titlebar_state(&w);
        let size = w.frame().size;
        let content = w.contentView().map(|v| v.frame().size);
        let layout = w.contentLayoutRect().size;
        tracing::info!(
            "window: title bar {}: style mask {:#x}, frame {}x{}, content view {}, layout {}x{}, state {after:?}",
            if shown { "shown" } else { "hidden" },
            w.styleMask().0,
            size.width,
            size.height,
            content.map_or("none".into(), |c| format!("{}x{}", c.width, c.height)),
            layout.width,
            layout.height,
        );
        true
    }

    /// `BrowserHost::set_focus(1)` already makes the CEF view first responder.
    pub fn focus_child(_handle: cef_window_handle_t) {}

    /// AppKit reports focus truthfully; only X11 needs the check (see the Linux one).
    pub fn holds_focus(_window: &Window) -> bool {
        true
    }

    pub fn set_child_visible(handle: cef_window_handle_t, visible: bool) {
        let view: *mut NSView = handle.cast();
        if let Some(view) = unsafe { view.as_ref() } {
            view.setHidden(!visible);
        }
    }

    /// Remove CEF's view from the window; CEF notices the release and finishes the close.
    pub fn destroy_child(handle: cef_window_handle_t) {
        let view: *mut NSView = handle.cast();
        if let Some(view) = unsafe { view.as_ref() } {
            view.removeFromSuperview();
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use cef::{Rect, sys::cef_window_handle_t};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::OnceCell;
    use winit::window::Window;
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConfigureWindowAux, ConnectionExt, StackMode},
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

    /// A shown view is also raised above its siblings: Chromium on X11 learns that a view is
    /// hidden from it being fully covered (a VisibilityNotify), not from it being unmapped,
    /// so `relayout` shows the current tab's panes over the others before it unmaps them.
    pub fn set_child_visible(handle: cef_window_handle_t, visible: bool) {
        with_x11(|conn| {
            let r = if visible {
                let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
                conn.map_window(handle as u32)
                    .map(|c| c.check())
                    .and_then(|_| {
                        conn.configure_window(handle as u32, &above)
                            .map(|c| c.check())
                    })
            } else {
                conn.unmap_window(handle as u32).map(|c| c.check())
            };
            if let Err(e) = r {
                tracing::warn!("set_child_visible({visible}): {e}");
            }
            let _ = conn.flush();
        });
    }

    /// CEF destroys its own X window when a browser closes; nothing to do here.
    pub fn destroy_child(_handle: cef_window_handle_t) {}

    /// Whether X's input focus is on `window` or inside it right now. A `Focused(true)`
    /// from winit may be stale: when Ermine moves focus into its page (`focus_child`, CEF's
    /// own `CefWindowX11::Focus`), X reports a FocusIn on the top-level; a window manager
    /// that keeps focus on another window (dwm re-focuses its selected client on every
    /// FocusIn elsewhere, e.g. a keyring dialog) has taken it back by the time that event
    /// is read. Answering such an event with `focus_page` again was an endless loop: each
    /// round queued more focus events and replies on Chromium's X connection (heaptrack:
    /// libxcb replies from `CefWindowX11::Focus`), the browser grew by ~25 MB/s, and the
    /// event loop never got to CEF's work (SIGTERM was not acted on). Unknown (no X
    /// connection, an error) counts as yes.
    pub fn holds_focus(window: &Window) -> bool {
        focus_within(parent_handle(window) as u32)
    }

    /// Whether X's input focus is on the top-level `top` or inside it (see `holds_focus`).
    pub fn focus_within(top: u32) -> bool {
        with_x11(|conn| {
            let Some(mut w) = conn
                .get_input_focus()
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.focus)
            else {
                return true;
            };
            // Up from the focus window to the root: ours if it passes the top-level.
            for _ in 0..16 {
                if w == top {
                    return true;
                }
                // 0 = None, 1 = PointerRoot: nobody's window.
                if w <= 1 {
                    return false;
                }
                let Some(tree) = conn.query_tree(w).ok().and_then(|c| c.reply().ok()) else {
                    return true;
                };
                if tree.parent == 0 || tree.parent == tree.root {
                    return false;
                }
                w = tree.parent;
            }
            true
        })
        .unwrap_or(true)
    }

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

    /// The X window id of `window`'s top-level.
    pub fn top_level(window: &Window) -> u32 {
        parent_handle(window) as u32
    }

    fn atom(conn: &RustConnection, name: &str) -> Option<u32> {
        Some(
            conn.intern_atom(false, name.as_bytes())
                .ok()?
                .reply()
                .ok()?
                .atom,
        )
    }

    /// The window that covers all of the top-level `top` (`crate::cover`), with its client
    /// window, `WM_CLASS` and whether it is fullscreen. None when nothing does, or when X
    /// cannot tell.
    pub fn covered_by(top: u32) -> Option<crate::cover::Cover> {
        use crate::cover::{Above, Geom};
        use x11rb::protocol::xproto::{AtomEnum, MapState};
        with_x11(|conn| {
            let geom = |w: u32| {
                let g = conn.get_geometry(w).ok()?.reply().ok()?;
                let bw = u32::from(g.border_width) * 2;
                Some(Geom {
                    x: i32::from(g.x),
                    y: i32::from(g.y),
                    w: u32::from(g.width) + bw,
                    h: u32::from(g.height) + bw,
                })
            };
            let tree = conn.query_tree(top).ok()?.reply().ok()?;
            let root = tree.root;
            // Up to the child of the root that holds it (a reparenting window manager's
            // frame; dwm does not reparent).
            let (mut frame, mut parent) = (top, tree.parent);
            for _ in 0..8 {
                if parent == root || parent == 0 {
                    break;
                }
                frame = parent;
                parent = conn.query_tree(parent).ok()?.reply().ok()?.parent;
            }
            let ours = conn.get_window_attributes(frame).ok()?.reply().ok()?;
            if ours.map_state != MapState::VIEWABLE {
                return None;
            }
            let ours = geom(frame)?;
            let siblings = conn.query_tree(root).ok()?.reply().ok()?.children;
            let at = siblings.iter().position(|&w| w == frame)?;
            let above: Vec<Above> = siblings[at + 1..]
                .iter()
                .filter_map(|&w| {
                    let a = conn.get_window_attributes(w).ok()?.reply().ok()?;
                    Some(Above {
                        id: w,
                        geom: geom(w)?,
                        viewable: a.map_state == MapState::VIEWABLE,
                        override_redirect: a.override_redirect,
                    })
                })
                .collect();
            let id = crate::cover::covering(ours, &above)?;
            // The client: the cover itself, or under a reparenting window manager the child
            // with `WM_STATE` (the window `_NET_WM_STATE` and its requests are about).
            let wm_state = atom(conn, "WM_STATE")?;
            let has = |w: u32, prop: u32| {
                conn.get_property(false, w, prop, AtomEnum::ANY, 0, 0)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .is_some_and(|p| p.type_ != 0)
            };
            let client = if has(id, wm_state) {
                id
            } else {
                conn.query_tree(id)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .and_then(|t| t.children.into_iter().find(|&c| has(c, wm_state)))
                    .unwrap_or(id)
            };
            let (net_state, net_fs) = (
                atom(conn, "_NET_WM_STATE")?,
                atom(conn, "_NET_WM_STATE_FULLSCREEN")?,
            );
            let fullscreen = conn
                .get_property(false, client, net_state, AtomEnum::ATOM, 0, 32)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|p| p.value32().map(|mut v| v.any(|a| a == net_fs)))
                .unwrap_or(false);
            let class = conn
                .get_property(false, client, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|p| {
                    String::from_utf8_lossy(&p.value)
                        .split('\0')
                        .rfind(|s| !s.is_empty())
                        .unwrap_or_default()
                        .to_string()
                })
                .unwrap_or_default();
            Some(crate::cover::Cover {
                id,
                client,
                class,
                fullscreen,
            })
        })
        .flatten()
    }

    /// Ask the window manager to take `client` out of fullscreen: EWMH's `_NET_WM_STATE`
    /// client message to the root, action `_NET_WM_STATE_REMOVE` (0), source indication 1
    /// (an application). True when the request went out.
    pub fn leave_fullscreen(client: u32) -> bool {
        use x11rb::protocol::xproto::{ClientMessageEvent, EventMask};
        with_x11(|conn| {
            let root = conn.setup().roots.first()?.root;
            let (net_state, net_fs) = (
                atom(conn, "_NET_WM_STATE")?,
                atom(conn, "_NET_WM_STATE_FULLSCREEN")?,
            );
            let ev = ClientMessageEvent::new(32, client, net_state, [0u32, net_fs, 0, 1, 0]);
            conn.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            )
            .ok()?
            .check()
            .ok()?;
            conn.flush().ok()?;
            Some(())
        })
        .flatten()
        .is_some()
    }

    /// Set ICCCM's `WM_HINTS` input field of the top-level `top`: False tells the window
    /// manager not to give it the keyboard (dwm then leaves the X focus where it is).
    pub fn set_input_hint(top: u32, input: bool) {
        use x11rb::protocol::xproto::{AtomEnum, PropMode};
        use x11rb::wrapper::ConnectionExt as _;
        with_x11(|conn| {
            let existing: Vec<u32> = conn
                .get_property(false, top, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, 0, 9)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|p| p.value32().map(|v| v.collect()))
                .unwrap_or_default();
            let words = crate::cover::with_input_hint(&existing, input);
            if let Ok(cookie) = conn.change_property32(
                PropMode::REPLACE,
                top,
                AtomEnum::WM_HINTS,
                AtomEnum::WM_HINTS,
                &words,
            ) && let Err(e) = cookie.check()
            {
                tracing::warn!("WM_HINTS input={input}: {e}");
            }
            let _ = conn.flush();
        });
    }

    /// Give X's keyboard focus to `window` (another client's top-level).
    pub fn give_focus(window: u32) {
        use x11rb::protocol::xproto::InputFocus;
        with_x11(|conn| {
            if let Ok(cookie) =
                conn.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
                && let Err(e) = cookie.check()
            {
                tracing::warn!("focus to 0x{window:x}: {e}");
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
        loop {
            // `seen`: the generation of the set being polled. The waits below block until the
            // main thread publishes a newer one; a poll timeout re-polls without waiting.
            let (mut fds, seen) = {
                let guard = shared.fds.lock().unwrap();
                (guard.0.clone(), guard.1)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> Core {
        Core {
            modeman: ModeManager::new(InputConfig::with_defaults()),
            registry: builtin_commands(),
            parser_config: ParserConfig::default(),
            config: Config::new(),
            config_warnings: Vec::new(),
            palette: ui::Palette::default(),
            page_theme_changed: false,
        }
    }

    /// What the user typed or set stays however long Ermine runs: a day-old command line,
    /// mark or macro is still there after the sweep; the bounds still hold.
    #[test]
    fn user_made_entries_survive_the_day() {
        let t0 = Instant::now();
        let later = t0 + 3 * ermine_core::aging::MAX_AGE;
        let mut h = new_cmd_history();
        h.push(t0, "open example.com".to_string());
        assert_eq!(h.sweep(later), 0);
        assert_eq!(h.last().map(String::as_str), Some("open example.com"));
        for i in 0..2 * CMD_HISTORY_HARD_CAP {
            h.push(t0, i.to_string());
        }
        assert_eq!(h.len(), CMD_HISTORY_HARD_CAP);

        let mut m = new_marks();
        let mark = marks::Mark {
            url: "https://a.example/".into(),
            x: 0.0,
            y: 10.0,
        };
        m.insert(t0, "A".to_string(), mark);
        assert_eq!(m.sweep(later), 0);
        assert!(m.contains_key(&"A".to_string()));
        for i in 0..2 * MAX_MARKS {
            m.insert(
                t0,
                format!("u{i}\na"),
                marks::Mark {
                    url: String::new(),
                    x: 0.0,
                    y: 0.0,
                },
            );
        }
        assert_eq!(m.len(), MAX_MARKS);

        let mut mac = new_macros();
        mac.insert(t0, "q".to_string(), Vec::new());
        assert_eq!(mac.sweep(later), 0);
        assert!(mac.contains_key(&"q".to_string()));
        for i in 0..2 * MAX_MACROS {
            mac.insert(t0, i.to_string(), Vec::new());
        }
        assert_eq!(mac.len(), MAX_MACROS);
    }

    /// The undo stack keeps the newest `tabs.undo_stack_size` entries; -1 keeps up to
    /// `UNDO_HARD_CAP` (it kept all before the one-day rule), as does a larger value. Each goes
    /// after a day unused.
    #[test]
    fn undo_stack_is_bounded() {
        let t0 = Instant::now();
        let push = |v: &mut ermine_core::aging::AgedList<usize>, i, max| {
            v.set_cap(hard_capped(max, UNDO_HARD_CAP));
            v.push(t0, i);
        };
        let mut v = ermine_core::aging::AgedList::new(UNDO_HARD_CAP);
        for i in 0..5 {
            push(&mut v, i, 3);
        }
        assert_eq!(v.iter().copied().collect::<Vec<_>>(), [2, 3, 4]);
        push(&mut v, 5, 0);
        assert!(v.is_empty());
        for i in 0..5000 {
            push(&mut v, i, -1);
        }
        assert_eq!(v.len(), UNDO_HARD_CAP);
        push(&mut v, 5000, 1_000_000);
        assert_eq!(v.len(), UNDO_HARD_CAP);
        push(&mut v, 5001, 100);
        assert_eq!(v.len(), 100);
        assert_eq!((v.get(0), v.last()), (Some(&4902), Some(&5001)));
        assert_eq!(v.sweep(t0 + ermine_core::aging::MAX_AGE), 100);
        assert_eq!(hard_capped(-1, CMD_HISTORY_HARD_CAP), CMD_HISTORY_HARD_CAP);
        assert_eq!(hard_capped(100, CMD_HISTORY_HARD_CAP), 100);
    }

    /// A config that still names what 1.0.0 removed loads: the rest applies, and the
    /// startup warnings say what to use instead, for settings and for bindings alike.
    #[test]
    fn removed_names_warn_at_startup_and_the_rest_applies() {
        let path = std::env::temp_dir().join(format!("ermine-removed-{}.toml", std::process::id()));
        std::fs::write(
            &path,
            "\"tabs.layout\" = \"tile\"\n\"auth.netrc\" = false\n\"tabs.wrap\" = false\n\
             [bindings.normal]\n\",t\" = \"tile-focus left\"\n\",x\" = \"no-such-command\"\n",
        )
        .unwrap();
        let mut core = core();
        core.load_config_files(Some(&path));
        let _ = std::fs::remove_file(&path);
        let w = &core.config_warnings;
        assert_eq!(w.len(), 3, "{w:#?}");
        let name = file_name(&path);
        assert!(
            w.iter().any(|w| w.starts_with(&format!(
                "{name}: tabs.layout was removed in 1.0.0; use panes.layout"
            ))),
            "{w:#?}"
        );
        assert!(
            w.contains(&format!(
                "{name}: auth.netrc was removed in 1.0.0; use auth.netrc.enabled"
            )),
            "{w:#?}"
        );
        // Unknown commands are left to RPC scripts; removed ones are reported.
        assert!(
            w.iter()
                .any(|w| w.ends_with("tile-focus was removed in 1.0.0; use pane-focus")),
            "{w:#?}"
        );
        assert!(!core.config.get_bool("tabs.wrap"));
        assert!(core.config.get_bool("auth.netrc.enabled"));
        assert!(core.registry.get("tile-focus").is_none());
    }
}
