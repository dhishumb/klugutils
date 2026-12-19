#[macro_use]
mod brand;

mod app;
mod backup;
mod cli;
mod color;
mod command;
mod config;
mod crypto;
mod display;
mod editing;
mod focus;
mod fullscreen;
mod ipc;
mod keys;
mod launchagent;
mod log;
mod migrate;
mod notes;
mod outside;
mod paste;
mod paths;
mod platform;
mod ply;
mod recovery;
#[cfg(test)]
mod scenarios;
mod secret_input;
mod secret_service;
mod secrets;
mod settings;
mod settings_app;
mod settings_security;
mod sources;
mod store;
mod storecli;
mod terminal;
mod transfer;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(not(target_os = "linux"))]
use std::cell::RefCell;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{OnceLock, RwLock};
use std::thread;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// Everything that can wake the (usually hidden) panel from outside the
/// UI thread: global hotkeys and the socket server (`pluck show`).
/// Delivered over an mpsc channel and followed by
/// `Context::request_repaint`, which is what gets eframe to run a frame on
/// a hidden window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Toggle,
    Show,
    /// Open the launcher's root (`menu_hotkey`, `pluck menu` from a
    /// terminal); visible, switch to it.
    ShowMenu,
    /// Open the panel straight into Processes (`processes_hotkey`).
    ShowProcesses,
    /// Open the note editor on a blank note (`notes_hotkey`, `pluck
    /// note`); while it is open, save and close it.
    NewNote,
    /// Open the panel straight into the Tatami source (`tatami_hotkey`).
    ShowTatami,
    /// Open the panel straight into Containers (`containers_hotkey`).
    ShowContainers,
    /// Open the panel on the Code group (`kludge_hotkey`; 3.22.0: Kludge's
    /// old top is gone).
    ShowKludge,
    /// Open the panel straight into Browser (`browser_hotkey`, 3.22.0).
    ShowBrowser,
    /// Open the panel straight into HTTP (`http_hotkey`, 3.18.0).
    ShowHttp,
    /// Open the panel straight into Passwords (`passwords_hotkey`,
    /// 3.35.0), when `yoink` is found.
    ShowPasswords,
    /// Open the panel straight into Issei (`issei_hotkey`, 3.12.0).
    ShowIssei,
    /// Open the panel straight into Artifactory (`artifactory_hotkey`,
    /// 3.15.0).
    ShowArtifactory,
    /// Open the panel straight into Keys (`keys_hotkey`, 3.51.0): every
    /// installed product's keys.
    ShowKeys,
    /// Open the Import curl form (`pluck import-curl`, 3.11.0) on the
    /// newest curl command on the clipboard.
    ImportCurl,
    /// Open the pending `pluck menu` (`sources::menu::submit` holds it).
    Menu,
    ShowSettings,
    /// Bring back what is tucked away (3.25.3): `app::TUCK_KEY`, a global
    /// hotkey only while something is tucked (`tuck_hotkey`).
    Untuck,
    PasteSlot(usize),
    /// Perform the OS copy in the frontmost app (global copy chord).
    Copy,
}

fn main() {
    // Owner-only from the first file on: data dir 0700, files 0600, the
    // socket 0600 (docs/security.md).
    set_umask();
    // Parse first: the installer smoke-tests with `--version`, and no
    // client command may spin up a window, a clipboard watcher, or touch
    // the store files. Only a bare `pluck` looks at its surroundings
    // (bundle id, stdin, the daemon socket) to pick a role (`cli::role`).
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bare = cli::is_bare(&args);
    let launch = if bare {
        cli::Launch::detect()
    } else {
        cli::Launch::default()
    };
    let cmd = match cli::parse(&args, &launch) {
        Ok(c) => c,
        Err(e) => {
            say!("{e}\n\n{}", cli::usage());
            std::process::exit(cli::USAGE_EXIT);
        }
    };
    match cmd {
        cli::Command::Daemon => run_daemon(),
        cli::Command::Settings => std::process::exit(settings_app::run()),
        // A bare `pluck` found a socket; if it is stale (the daemon was
        // killed), become the daemon instead of failing.
        cli::Command::Show if bare => match ipc::request(&ipc::Request::Show) {
            Ok(ipc::Response::Ok) => {}
            Err(e) if e == ipc::DAEMON_NOT_RUNNING => run_daemon(),
            Ok(ipc::Response::Error(e)) | Err(e) => {
                say!("{e}");
                std::process::exit(1);
            }
            Ok(other) => {
                say!("unexpected response from the daemon: {}", other.kind());
                std::process::exit(1);
            }
        },
        other => {
            restore_sigpipe();
            std::process::exit(cli::run(other))
        }
    }
}

fn set_umask() {
    #[cfg(unix)]
    // SAFETY: umask only changes this process's file-creation mask.
    unsafe {
        libc::umask(0o077);
    }
}

/// A client writing to a closed pipe (`pluck status | head -1`) should
/// end quietly, as `ls` or `cat` do, instead of panicking in `println!`.
/// Rust ignores SIGPIPE by default; clients only (the daemon writes to
/// sockets whose peer may have gone and must survive that).
fn restore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: resetting a signal disposition to its default, before any
    // threads that could be writing exist.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// The long-lived process: store, clipboard watcher, socket server,
/// hotkeys and the (usually hidden) panel. No tray icon: the panel opens
/// with the hotkey or `pluck show`; Settings is its own process
/// (`pluck settings`, `Ctrl+,` in the panel, or Pluck.app).
fn run_daemon() {
    install_panic_hook();
    // A copy started by our LaunchAgent must not exit when another copy
    // holds the lock: with KeepAlive, launchd would start it again every
    // 5 s. It waits and takes over if the other copy goes away.
    if !acquire_instance_lock(launchagent::launched_by_agent()) {
        say!("another instance is already running; exiting");
        return;
    }
    // Only now, holding the lock: a second launch must never touch the
    // running instance's log.
    log::install();
    say!(
        "starting (build {}, pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    // Linux: no display yet (systemd started us at login, before X): wait
    // for the session's under the unit, else exit `NO_DISPLAY_EXIT`. Before
    // the store key and the clipboard watcher, which would panic without
    // one (`display`).
    #[cfg(target_os = "linux")]
    display::ensure(launchagent::launched_by_agent());
    // Files never moved to ~/.klugutils/data/pluck: named, never moved;
    // Pluck carries on with the new folder.
    if let Some(line) = paths::unmigrated_line() {
        say!("{line}");
    }
    // Owner-only modes on what earlier versions (or launchd) created.
    if let Some(dir) = paths::dir() {
        let n = paths::tighten(&dir);
        if n > 0 {
            say!(
                "modes: tightened {n} entries under {} to 0700/0600",
                dir.display()
            );
        }
    }
    // The store key, before anything reads the store: the Keychain item,
    // moving a pre-3.17 `.key` into it once (`crypto::resolve`).
    secrets::init();
    // Read with Keychain dialogs off, at most 5 s (`crypto::QUIET_BOUND`):
    // a new build the Keychain has not allowed yet is closed and says
    // so (`crypto::LOCKED_LINE`); it never asks, hangs or mints a key.
    let key = crypto::init(crypto::Mode::Owner);
    match &key.why {
        Some(why) => say!(
            "store key: {}; {} said: {why}",
            key.note,
            crypto::STORE_NAME
        ),
        None => say!("store key: {}", key.note),
    }
    // On the first start after the 3.0 rename this seeds the data dir
    // from the old one (`migrate`), under the key above.
    migrate::run(key.key());
    if let Some(k) = key.key() {
        recovery::seal_on_start(&k);
    }
    if !paths::home_overridden() && launchagent::legacy_agent_loaded() {
        say!("{}", launchagent::legacy_agent_warning());
    }
    let cfg = config::init();
    store::start_capture();
    notes::init();
    // A note or JSON body left in a temp file by an editor Pluck handed
    // it to before it stopped (3.19.0).
    outside::sweep();
    ipc::serve();
    launchagent::sync_on_startup();
    // An Issei launch is the daemon's child: launchd's SIGTERM (logout,
    // `pluck daemon restart`) stops it first, so its .env files go back.
    if let Some(issei) = sources::issei::detect() {
        sources::issei::launch::install_term_handler();
        // What a killed launch left (Issei 1.6.0 knows which runs' issei
        // is gone), off the UI thread. A scratch, isolated daemon only
        // touches a store `ISSEI_HOME` names, never the user's.
        if store::isolated() && std::env::var_os("ISSEI_HOME").is_none_or(|v| v.is_empty()) {
            say!("issei: at start: isolated, no ISSEI_HOME: no restore");
        } else {
            sources::issei::restore::at_start(issei);
        }
    }
    // The synthesized paste keystroke needs the Accessibility grant. When
    // that mode is on, ask now (the system dialog) rather than silently
    // dropping the first paste.
    if !cfg.paste_on_select {
        say!("paste on select is off; items go to the clipboard, you press Cmd/Ctrl+v");
    } else if platform::accessibility_trusted(!store::isolated()) {
        // (A scratch, isolated daemon only checks: it must not put a
        // system prompt in front of the user.)
        say!("accessibility: trusted");
    } else {
        say!(
            "accessibility: NOT trusted — pastes will only reach the clipboard \
             until {} is enabled in System Settings → Privacy & Security → Accessibility",
            brand::APP_NAME
        );
    }

    let viewport = egui::ViewportBuilder::default()
        // A tiler rule can match this title (decision 16), and on X11 its
        // class (`pluck`): dwm's `{ "pluck", NULL, "Pluck panel", 0, 1, -1 }`.
        .with_title(brand::PANEL_TITLE)
        .with_app_id(brand::APP_ID)
        .with_inner_size([
            cfg.panel_width as f32,
            platform::panel_height(cfg.panel_rows) as f32,
        ])
        .with_decorations(false)
        .with_always_on_top()
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_visible(false);
    // X11 (3.38.0): a dialog, which dwm and other tilers float without a
    // rule (its size is the panel's own; it is never tiled).
    #[cfg(target_os = "linux")]
    let viewport = viewport.with_window_type(egui::X11WindowType::Dialog);
    let options = eframe::NativeOptions {
        viewport,
        // We place the window ourselves on every show; never restore a
        // saved position.
        persist_window: false,
        ..Default::default()
    };

    let result = eframe::run_native(
        brand::APP_NAME,
        options,
        Box::new(move |cc| {
            platform::init_app();
            let (tx, rx) = mpsc::channel();
            let _ = UI.set((tx, cc.egui_ctx.clone()));
            init_hotkeys(&cfg);
            Ok(Box::new(app::PluckApp::new(&cc.egui_ctx, rx)))
        }),
    );
    if let Err(e) = result {
        say!("event loop failed: {e}");
        // Linux: a failure exits nonzero, so the unit's `Restart=on-failure`
        // applies (an exit 0 left Pluck dead for the session). macOS is as
        // it was: launchd's KeepAlive restarts whatever the status.
        #[cfg(target_os = "linux")]
        {
            log::flush();
            std::process::exit(display::EVENT_LOOP_EXIT);
        }
    }
    // The log pump writes from a thread of its own: returning from here ends
    // the process at once, and the last lines - the reason above (no X
    // display, a refused connection) - were lost from pluck.log when the
    // window failed at once.
    log::flush();
}

/// Deliver an external event to the app. Called on the hotkey and socket
/// threads, so it must not touch UI state directly.
///
/// A hidden eframe window never runs a frame (see
/// `platform::present_window`; only `App::logic`, which handles no
/// events: Unreleased, the sweep, `app::keep`), so anything that must work while hidden
/// is done here, and anything that opens the panel first makes the
/// window visible natively (centred, sized for the rows it will show) so
/// that the repaint we ask for actually happens.
fn dispatch(tx: &mpsc::Sender<Event>, ctx: &egui::Context, event: Event) {
    let visible = app::VISIBLE.load(Ordering::Acquire);
    let focused = app::FOCUSED.load(Ordering::Acquire);
    match event {
        Event::Copy => {
            // Never needs the panel; the hotkey thread can do it directly.
            // The global-hotkey layer has already swallowed the chord, so
            // the modifiers the user is holding don't leak into the synth.
            thread::spawn(paste::synthesize_copy);
            return;
        }
        Event::PasteSlot(n) if !visible => {
            app::paste_slot_direct(n);
            return;
        }
        Event::ShowSettings => {
            open_settings();
            if !visible {
                return;
            }
            // Visible: the app hides the panel so the window is not
            // behind it.
        }
        _ => {}
    }
    match wake_for(event, visible, focused) {
        Wake::Present => {
            let cfg = config::get();
            let rows = app::rows_on_show(cfg.panel_rows, event);
            platform::present_window(cfg, rows);
        }
        Wake::Raise { send } => {
            // The event first: a frame that runs before the raise lands
            // still sees the panel as behind another app.
            if send && tx.send(event).is_ok() {
                ctx.request_repaint();
            }
            say!("{event:?} while the panel is behind another app: raised");
            platform::raise_window();
            ctx.request_repaint();
            return;
        }
        Wake::Send => {}
    }
    if tx.send(event).is_ok() {
        ctx.request_repaint();
    }
}

/// What a hotkey or `pluck show` does to the window before its event
/// reaches the app (3.22.1: the panel stays up when another app is
/// clicked, so it can be up and not focused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// Hidden (or tucked away): order the window front natively, sized
    /// for what it will show, then send the event.
    Present,
    /// Up behind another app: raise it where it is (not moved, not
    /// resized). `send`: the event then switches the view as it does on a
    /// visible panel; the toggle sends nothing, so the view, a run in it,
    /// stays as it was ("bring it back", not "close it").
    Raise { send: bool },
    /// Up and focused, or not a show: just send it (the toggle hides).
    Send,
}

fn wake_for(event: Event, visible: bool, focused: bool) -> Wake {
    let shows = matches!(
        event,
        Event::Toggle
            | Event::Show
            | Event::ShowMenu
            | Event::ShowProcesses
            | Event::NewNote
            | Event::ShowTatami
            | Event::ShowContainers
            | Event::ShowKludge
            | Event::ShowHttp
            | Event::ShowIssei
            | Event::ShowArtifactory
            | Event::ShowKeys
            | Event::ShowBrowser
            | Event::ShowPasswords
            | Event::ImportCurl
            | Event::Menu
            | Event::Untuck
    );
    match (shows, visible, focused) {
        (false, _, _) => Wake::Send,
        (true, false, _) => Wake::Present,
        (true, true, false) => Wake::Raise {
            send: event != Event::Toggle,
        },
        (true, true, true) => Wake::Send,
    }
}

/// The UI's event channel and context, for threads that were not handed
/// them (the socket server). Set once the event loop is up.
static UI: OnceLock<(mpsc::Sender<Event>, egui::Context)> = OnceLock::new();

/// `dispatch` from the socket server (`pluck show`, `pluck menu`).
/// Settings needs no panel, so it works before the event loop is up too.
pub fn dispatch_external(event: Event) -> ipc::Response {
    match UI.get() {
        None if event == Event::ShowSettings => {
            open_settings();
            ipc::Response::Ok
        }
        Some((tx, ctx)) => {
            dispatch(tx, ctx, event);
            ipc::Response::Ok
        }
        None => ipc::Response::Error("the panel is not ready yet; try again in a moment".into()),
    }
}

/// Open the Settings window: `pluck settings` as its own detached
/// process (a Regular app with a Dock icon, decision 2). A second one
/// brings the open window forward instead (`settings_app::run`).
pub fn open_settings() {
    match launchagent::spawn_detached(&["settings"]) {
        Ok(pid) => say!("settings: opened (pid {pid})"),
        Err(e) => say!("settings: could not open: {e}"),
    }
}

/// IPC `Reload`: re-read config.json (another process — the Settings
/// window — wrote it) and apply what changed. Most settings are read
/// where they are used (capture caps, pause, paste on select, trim) and
/// the panel re-reads theme and size through `config::generation`; the
/// rest needs a nudge: hotkeys are re-registered, a lower history size
/// evicts now, turning persistence off rewrites items.json.
pub fn reload_config() {
    let old = config::get();
    let new = config::reload();
    let changed = config::changed_fields(&old, &new);
    say!(
        "config reloaded ({})",
        if changed.is_empty() {
            "no changes".to_string()
        } else {
            changed.join(", ")
        }
    );
    let hotkeys_changed = old.toggle_hotkey != new.toggle_hotkey
        || old.menu_hotkey != new.menu_hotkey
        || old.processes_hotkey != new.processes_hotkey
        || old.notes_hotkey != new.notes_hotkey
        || old.tatami_hotkey != new.tatami_hotkey
        || old.containers_hotkey != new.containers_hotkey
        || old.kludge_hotkey != new.kludge_hotkey
        || old.http_hotkey != new.http_hotkey
        || old.issei_hotkey != new.issei_hotkey
        || old.artifactory_hotkey != new.artifactory_hotkey
        || old.keys_hotkey != new.keys_hotkey
        || old.browser_hotkey != new.browser_hotkey
        || old.passwords_hotkey != new.passwords_hotkey
        || old.copy_hotkey != new.copy_hotkey
        || old.slot_modifier != new.slot_modifier;
    // Also retry when registration had failed (another app held a chord).
    // An isolated daemon has none to register.
    if !store::isolated() && (hotkeys_changed || !hotkeys_ok()) {
        reload_hotkeys();
    }
    if new.history_size < old.history_size {
        store::apply_history_cap();
    }
    if old.persist_history && !new.persist_history {
        store::clear_persisted_history();
    }
    if let Some((_, ctx)) = UI.get() {
        // A visible panel picks up theme / size on its next frame.
        ctx.request_repaint();
    }
}

/// Whether the show hotkey is registered, for `pluck status`.
static HOTKEYS_OK: AtomicBool = AtomicBool::new(false);

pub fn hotkeys_ok() -> bool {
    HOTKEYS_OK.load(Ordering::Relaxed)
}

/// Log any panic with its location and a backtrace, then abort. A
/// half-dead process (a panicked capture thread, a poisoned lock) would
/// keep showing stale history; a clean abort lets launchd's KeepAlive
/// restart Pluck with its data intact. Release builds also set
/// `panic = "abort"`, so nothing unwinds past this hook.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(non-string payload)".into());
        // A panic message can quote a value (a slicing panic quotes the
        // string): quoted parts are left out of the log.
        let msg = sources::cli::redact_quoted(&msg);
        let at = info
            .location()
            .map(|l| l.to_string())
            .unwrap_or_else(|| "unknown location".into());
        let thread = std::thread::current();
        // `ERROR` first: the log keeps error records 24 hours (`log`).
        say!(
            "ERROR panic: {msg} at {at} (thread {})",
            thread.name().unwrap_or("unnamed")
        );
        eprintln!("{}", std::backtrace::Backtrace::force_capture());
        log::flush();
        std::process::abort();
    }));
}

/// Single-instance guard. Two copies of Pluck would both watch the
/// clipboard, both hold a history in memory, and fight over the global
/// hotkeys (the second one's registrations silently fail). Lock a file
/// under ~/.pluck/ for the lifetime of the process; the OS releases it
/// when we exit, however we exit (`_exit` included).
///
/// With `wait`, block until the other instance releases the lock instead
/// of giving up (the LaunchAgent copy, see `main`).
fn acquire_instance_lock(wait: bool) -> bool {
    use std::fs::{File, TryLockError};
    use std::sync::OnceLock;
    static LOCK: OnceLock<File> = OnceLock::new();

    let Some(path) = paths::file(brand::LOCK_FILE) else {
        return true; // no home dir — nothing to lock against, let it run
    };
    let file = match File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            say!("could not open {}: {e}", path.display());
            return true;
        }
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            true
        }
        Err(TryLockError::WouldBlock) if wait => {
            say!("another instance is running; standing by until it exits");
            match file.lock() {
                Ok(()) => {
                    say!("the other instance exited; taking over");
                    let _ = LOCK.set(file);
                    true
                }
                Err(e) => {
                    say!("waiting for the instance lock failed ({e})");
                    false
                }
            }
        }
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(e)) => {
            say!("instance lock failed ({e}); continuing");
            true
        }
    }
}

/// The registered global shortcuts. The manager lives for the whole run
/// (dropping it unregisters everything); `apply` swaps the registrations
/// for those in a new config without restarting.
pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, String)>,
    /// `app::TUCK_KEY` while something is tucked (3.25.3, `set_tuck`);
    /// `apply` leaves it registered.
    tuck: Option<HotKey>,
}

/// Hotkey id → what it does, read by the listener thread. Rebuilt by
/// `Hotkeys::apply`.
static HOTKEY_TABLE: RwLock<Vec<(u32, Event)>> = RwLock::new(Vec::new());

#[cfg(not(target_os = "linux"))]
thread_local! {
    /// The UI (main) thread's hotkeys. Registration happens on the main
    /// thread (AppKit's event target; the Win32 manager's hidden window),
    /// so the socket thread reaches it through `platform::on_main_thread`.
    static HOTKEYS: RefCell<Option<Hotkeys>> = const { RefCell::new(None) };
}

/// Linux (3.38.0): the X11 manager runs its own thread and takes calls
/// from any, and `platform::on_main_thread` is a plain call there, so the
/// hotkeys live behind a lock: a `Reload` from the socket thread reaches
/// the same manager the UI thread made (a thread-local made it look
/// "not set up yet").
#[cfg(target_os = "linux")]
static HOTKEYS_LOCK: std::sync::Mutex<Option<Hotkeys>> = std::sync::Mutex::new(None);

/// Run `f` on the hotkeys.
#[cfg(not(target_os = "linux"))]
fn with_hotkeys<R>(f: impl FnOnce(&mut Option<Hotkeys>) -> R) -> R {
    HOTKEYS.with(|h| f(&mut h.borrow_mut()))
}

#[cfg(target_os = "linux")]
fn with_hotkeys<R>(f: impl FnOnce(&mut Option<Hotkeys>) -> R) -> R {
    f(&mut HOTKEYS_LOCK.lock().unwrap_or_else(|p| p.into_inner()))
}

/// "CmdOrCtrl" is the Electron/Tauri spelling users expect in config.json;
/// global-hotkey only knows the concrete modifier.
fn normalize_accel(accel: &str) -> String {
    let platform_mod = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    let mut out = String::with_capacity(accel.len());
    for (i, part) in accel.split('+').enumerate() {
        if i > 0 {
            out.push('+');
        }
        let p = part.trim();
        if p.eq_ignore_ascii_case("CmdOrCtrl") || p.eq_ignore_ascii_case("CommandOrControl") {
            out.push_str(platform_mod);
        } else {
            out.push_str(p);
        }
    }
    out
}

/// A failed registration in words. On X11 (3.38.0) `AlreadyRegistered`
/// is another client's grab of the same chord (a window manager, a
/// terminal, another Pluck): said so, with where to change it, never
/// passed over silently.
fn grab_failure(e: &global_hotkey::Error) -> String {
    match e {
        global_hotkey::Error::AlreadyRegistered(_) => format!(
            "another program already holds this chord ({e}); \
             pick another in Settings › Hotkeys or config.json"
        ),
        other => other.to_string(),
    }
}

/// (accelerator, what it does) for every global shortcut in `cfg`.
fn bindings(cfg: &config::Config) -> Vec<(String, Event)> {
    let mut out: Vec<(String, Event)> = vec![
        (normalize_accel(&cfg.toggle_hotkey), Event::Toggle),
        (normalize_accel(&cfg.menu_hotkey), Event::ShowMenu),
        (normalize_accel(&cfg.processes_hotkey), Event::ShowProcesses),
        (normalize_accel(&cfg.notes_hotkey), Event::NewNote),
        (normalize_accel(&cfg.copy_hotkey), Event::Copy),
    ];
    // Off unless set; and only with a Tatami source to open.
    let tatami = cfg.tatami_hotkey.trim();
    if !tatami.is_empty() {
        if sources::tatami::detect().is_some() {
            out.push((normalize_accel(tatami), Event::ShowTatami));
        } else {
            say!("tatami_hotkey {tatami} not registered: no tatami CLI was found");
        }
    }
    // Off unless set; and only with Podman or Docker to list.
    let containers = cfg.containers_hotkey.trim();
    if !containers.is_empty() {
        if sources::containers::detect().any() {
            out.push((normalize_accel(containers), Event::ShowContainers));
        } else {
            say!("containers_hotkey {containers} not registered: no podman or docker was found");
        }
    }
    // Off unless set; and only with a Kludge CLI to run.
    let kludge = cfg.kludge_hotkey.trim();
    if !kludge.is_empty() {
        if sources::kludge::detect().is_some() {
            out.push((normalize_accel(kludge), Event::ShowKludge));
        } else {
            say!("kludge_hotkey {kludge} not registered: no kludge CLI was found");
        }
    }
    // HTTP's (3.18.0): off unless set; the same Kludge CLI.
    let http = cfg.http_hotkey.trim();
    if !http.is_empty() {
        if sources::kludge::detect().is_some() {
            out.push((normalize_accel(http), Event::ShowHttp));
        } else {
            say!("http_hotkey {http} not registered: no kludge CLI was found");
        }
    }
    // Off unless set; and only with an Issei CLI to run.
    let issei = cfg.issei_hotkey.trim();
    if !issei.is_empty() {
        if sources::issei::detect().is_some() {
            out.push((normalize_accel(issei), Event::ShowIssei));
        } else {
            say!("issei_hotkey {issei} not registered: no issei CLI was found");
        }
    }
    // Off unless set; and only with curl to call Artifactory through.
    let artifactory = cfg.artifactory_hotkey.trim();
    if !artifactory.is_empty() {
        if sources::artifactory::detect().is_some() {
            out.push((normalize_accel(artifactory), Event::ShowArtifactory));
        } else {
            say!("artifactory_hotkey {artifactory} not registered: no /usr/bin/curl was found");
        }
    }
    // Keys' (3.51.0): off unless set; always there (Pluck's own keys).
    let keys = cfg.keys_hotkey.trim();
    if !keys.is_empty() {
        out.push((normalize_accel(keys), Event::ShowKeys));
    }
    // The Browser's (3.22.0): off unless set; always there (without Ermine
    // it searches in the default browser).
    let browser = cfg.browser_hotkey.trim();
    if !browser.is_empty() {
        out.push((normalize_accel(browser), Event::ShowBrowser));
    }
    // Passwords' (3.35.0): set by default; only with a yoink CLI.
    let passwords = cfg.passwords_hotkey.trim();
    if !passwords.is_empty() {
        if sources::passwords::detect().is_some() {
            out.push((normalize_accel(passwords), Event::ShowPasswords));
        } else {
            say!("passwords_hotkey {passwords} not registered: no yoink CLI was found");
        }
    }
    let slot_mod = normalize_accel(&cfg.slot_modifier);
    for n in 1..=9usize {
        out.push((format!("{slot_mod}+{n}"), Event::PasteSlot(n - 1)));
    }
    out
}

impl Hotkeys {
    fn new() -> Self {
        if store::isolated() {
            say!("{} is set; no global hotkeys", brand::ISOLATED_ENV);
            return Hotkeys {
                manager: None,
                registered: Vec::new(),
                tuck: None,
            };
        }
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(e) => {
                // Keep running: `pluck show` still opens the panel.
                say!("FAILED to create global hotkey manager: {e}");
                None
            }
        };
        Hotkeys {
            manager,
            registered: Vec::new(),
            tuck: None,
        }
    }

    /// `app::TUCK_KEY` as a global hotkey, on or off (3.25.3). Each step
    /// is logged; a failure is the caller's to say.
    fn set_tuck(&mut self, on: bool) -> Result<(), String> {
        if store::isolated() {
            say!(
                "{} is set; {} stays the panel's own",
                brand::ISOLATED_ENV,
                app::TUCK_KEY
            );
            return Ok(());
        }
        let Some(manager) = &self.manager else {
            return Err("no global hotkey manager".into());
        };
        let accel = normalize_accel(app::TUCK_KEY);
        match (on, self.tuck) {
            (true, None) => {
                let hotkey = HotKey::from_str(&accel).map_err(|e| {
                    say!("FAILED to parse hotkey {accel:?}: {e}");
                    e.to_string()
                })?;
                if let Err(e) = manager.register(hotkey) {
                    say!(
                        "FAILED to register global shortcut {accel} (something is tucked): {}",
                        grab_failure(&e)
                    );
                    return Err(e.to_string());
                }
                say!("registered global shortcut {accel} (something is tucked)");
                self.tuck = Some(hotkey);
                HOTKEY_TABLE
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((hotkey.id(), Event::Untuck));
            }
            (false, Some(hotkey)) => {
                self.tuck = None;
                HOTKEY_TABLE
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .retain(|(id, _)| *id != hotkey.id());
                match manager.unregister(hotkey) {
                    Ok(()) => say!("unregistered global shortcut {accel} (nothing is tucked)"),
                    Err(e) => {
                        say!("FAILED to unregister global shortcut {accel}: {e}");
                        return Err(e.to_string());
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Unregister every shortcut, then register the ones in `cfg` and
    /// rebuild the id → event table. Each step is logged.
    fn apply(&mut self, cfg: &config::Config) {
        let Some(manager) = &self.manager else {
            HOTKEYS_OK.store(false, Ordering::Relaxed);
            return;
        };
        for (hotkey, accel) in self.registered.drain(..) {
            match manager.unregister(hotkey) {
                Ok(()) => say!("unregistered global shortcut {accel}"),
                Err(e) => say!("FAILED to unregister global shortcut {accel}: {e}"),
            }
        }
        let mut table: Vec<(u32, Event)> = Vec::new();
        for (accel, event) in bindings(cfg) {
            let (hotkey, accel) = match HotKey::from_str(&accel) {
                Ok(h) => (h, accel),
                Err(e) => {
                    say!("FAILED to parse hotkey {accel:?}: {e}");
                    if event != Event::Toggle {
                        continue;
                    }
                    let fallback = normalize_accel(&config::Config::default().toggle_hotkey);
                    say!("falling back to {fallback}");
                    match HotKey::from_str(&fallback) {
                        Ok(h) => (h, fallback),
                        Err(_) => continue,
                    }
                }
            };
            match manager.register(hotkey) {
                Ok(()) => {
                    say!("registered global shortcut {accel}");
                    table.push((hotkey.id(), event));
                    self.registered.push((hotkey, accel));
                }
                Err(e) => say!(
                    "FAILED to register global shortcut {accel}: {}",
                    grab_failure(&e)
                ),
            }
        }
        HOTKEYS_OK.store(
            table.iter().any(|(_, e)| *e == Event::Toggle),
            Ordering::Relaxed,
        );
        // The tuck key (3.25.3) is not the config's: it stays as it was.
        if let Some(t) = self.tuck {
            table.push((t.id(), Event::Untuck));
        }
        *HOTKEY_TABLE.write().unwrap_or_else(|p| p.into_inner()) = table;
    }
}

/// Create the hotkey manager on the UI thread, register `cfg`'s shortcuts
/// and start the listener thread. Call once `UI` is set.
fn init_hotkeys(cfg: &config::Config) {
    let mut hotkeys = Hotkeys::new();
    hotkeys.apply(cfg);
    let listening = hotkeys.manager.is_some();
    with_hotkeys(|h| *h = Some(hotkeys));
    if !listening {
        return;
    }
    thread::Builder::new()
        .name("hotkeys".into())
        .spawn(|| {
            for ev in GlobalHotKeyEvent::receiver().iter() {
                if ev.state() != HotKeyState::Pressed {
                    continue;
                }
                let event = HOTKEY_TABLE
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .find(|(id, _)| *id == ev.id())
                    .map(|(_, e)| *e);
                let (Some(event), Some((tx, ctx))) = (event, UI.get()) else {
                    continue;
                };
                say!("hotkey {event:?}");
                dispatch(tx, ctx, event);
            }
        })
        .expect("spawn hotkey thread");
}

/// Re-register the global hotkeys from the current config: IPC `Reload`
/// and a hotkey edit in Settings. Safe from any thread.
pub fn reload_hotkeys() {
    let cfg = config::get();
    say!("re-registering global hotkeys");
    platform::on_main_thread(move || {
        with_hotkeys(|h| match h.as_mut() {
            Some(hotkeys) => hotkeys.apply(&cfg),
            None => say!("hotkeys are not set up yet; nothing to re-register"),
        });
    });
}

/// `app::TUCK_KEY` as a global hotkey while something is tucked (3.25.3:
/// "the tuck away works great but when i bring it back its a new start i
/// have lost what i was tucking away", the user), off again once nothing
/// is, so other apps keep the chord the rest of the time. Called by the
/// panel on the UI thread; registration happens there (`HOTKEYS`).
pub fn tuck_hotkey(on: bool) -> Result<(), String> {
    let mut out = Err("the global hotkeys are not set up".to_string());
    platform::on_main_thread(|| {
        out = with_hotkeys(|h| match h.as_mut() {
            Some(hotkeys) => hotkeys.set_tuck(on),
            None => Err("the global hotkeys are not set up".into()),
        });
    });
    out
}

/// Terminate the process unconditionally.
pub fn quit_now() -> ! {
    say!("quit_now");
    // A running Issei launch tears down and puts its .env files back.
    sources::issei::launch::stop_all(sources::issei::launch::EXIT_GRACE);
    launchagent::before_quit();
    log::flush();
    platform::exit_now()
}

#[cfg(test)]
mod tests {
    use super::{Event, Wake, bindings, normalize_accel, wake_for};

    /// 3.22.1: hidden (tucked away too), a show orders the window front;
    /// up behind another app, it is raised where it is, the toggle
    /// sending nothing (the view stays) and the others switching; up and
    /// focused, the event alone (the toggle hides).
    #[test]
    fn a_hotkey_raises_a_panel_behind_another_app_and_toggles_a_focused_one() {
        let others = [
            Event::Show,
            Event::ShowMenu,
            Event::ShowProcesses,
            Event::NewNote,
            Event::ShowTatami,
            Event::ShowContainers,
            Event::ShowKludge,
            Event::ShowHttp,
            Event::ShowIssei,
            Event::ShowArtifactory,
            Event::ShowKeys,
            Event::ShowBrowser,
            Event::ShowPasswords,
            Event::ImportCurl,
            Event::Menu,
            // 3.25.3: the tuck key, global while something is tucked.
            Event::Untuck,
        ];
        // Hidden or tucked: FOCUSED is false whenever VISIBLE is.
        for focused in [false, true] {
            assert_eq!(wake_for(Event::Toggle, false, focused), Wake::Present);
            for e in others {
                assert_eq!(wake_for(e, false, focused), Wake::Present, "{e:?}");
            }
        }
        assert_eq!(
            wake_for(Event::Toggle, true, false),
            Wake::Raise { send: false },
            "behind another app: brought back as it is"
        );
        for e in others {
            assert_eq!(
                wake_for(e, true, false),
                Wake::Raise { send: true },
                "{e:?}"
            );
        }
        assert_eq!(wake_for(Event::Toggle, true, true), Wake::Send, "hides");
        for e in others {
            assert_eq!(wake_for(e, true, true), Wake::Send, "{e:?}");
        }
        // Not shows: as before.
        for e in [Event::ShowSettings, Event::PasteSlot(1), Event::Copy] {
            for (v, f) in [(false, false), (true, false), (true, true)] {
                assert_eq!(wake_for(e, v, f), Wake::Send, "{e:?}");
            }
        }
    }

    #[test]
    fn the_browser_hotkey_registers_only_when_set() {
        let mut cfg = crate::config::Config::default();
        let has = |cfg: &crate::config::Config| {
            bindings(cfg).iter().any(|(_, e)| *e == Event::ShowBrowser)
        };
        // 3.35.0: set by default.
        assert!(has(&cfg), "the default is registered");
        cfg.browser_hotkey = String::new();
        assert!(!has(&cfg), "unset: nothing registered");
        cfg.browser_hotkey = "  ".into();
        assert!(!has(&cfg), "blank: nothing registered");
        cfg.browser_hotkey = "Ctrl+Shift+b".into();
        let b = bindings(&cfg);
        assert!(
            b.contains(&("Ctrl+Shift+b".to_string(), Event::ShowBrowser)),
            "{b:?}"
        );
    }

    #[test]
    fn cmd_or_ctrl_is_resolved() {
        let want = if cfg!(target_os = "macos") {
            "Cmd+Shift+V"
        } else {
            "Ctrl+Shift+V"
        };
        assert_eq!(normalize_accel("CmdOrCtrl+Shift+V"), want);
        assert_eq!(
            normalize_accel("commandorcontrol+shift+v"),
            want.to_lowercase().replacen(
                if cfg!(target_os = "macos") {
                    "cmd"
                } else {
                    "ctrl"
                },
                if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                },
                1,
            )
        );
        assert_eq!(normalize_accel("Alt+Space"), "Alt+Space");
    }
}
