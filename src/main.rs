mod app;
mod autostart;
mod cli;
mod color;
mod config;
mod crypto;
mod focus;
mod ipc;
mod log;
mod paste;
mod paths;
mod platform;
mod secrets;
mod settings;
mod store;

use std::str::FromStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

/// Everything that can wake the (usually hidden) popup from outside the
/// UI thread: hotkeys, tray clicks, tray menu items. Delivered over an
/// mpsc channel and followed by `Context::request_repaint`, which is what
/// gets eframe to run a frame on a hidden window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Toggle,
    Show,
    ShowSettings,
    PasteSlot(usize),
    /// Perform the OS copy in the frontmost app (global copy chord).
    Copy,
    Quit,
}

fn main() {
    // Parse first: the installer smoke-tests with `--version`, and no
    // client command may spin up a window, a clipboard watcher, or touch
    // the store files. A bare `hoarder` reads stdin only when something is
    // piped in.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bare = args.iter().all(|a| a.starts_with("-psn_"));
    let cmd = match cli::parse(&args, bare && cli::stdin_is_data()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hoarder: {e}\n\n{}", cli::USAGE);
            std::process::exit(cli::USAGE_EXIT);
        }
    };
    match cmd {
        cli::Command::Daemon => run_daemon(),
        other => std::process::exit(cli::run(other)),
    }
}

/// The long-lived process: store, clipboard watcher, socket server,
/// hotkeys, tray and the (usually hidden) popup.
fn run_daemon() {
    install_panic_hook();
    // A copy started by our LaunchAgent must not exit when another copy
    // holds the lock: with KeepAlive, launchd would start it again every
    // 5 s. It waits and takes over if the other copy goes away.
    if !acquire_instance_lock(autostart::launched_by_agent()) {
        eprintln!("hoarder: another instance is already running; exiting");
        return;
    }
    // Only now, holding the lock: a second launch must never touch the
    // running instance's log.
    log::install();
    eprintln!(
        "hoarder: starting (build {}, pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    paths::migrate_legacy();
    let cfg = config::init();

    secrets::init();
    store::start_capture();
    ipc::serve();
    autostart::sync_on_startup();
    // The synthesized paste keystroke needs the Accessibility grant. When
    // that mode is on, ask now (the system dialog) rather than silently
    // dropping the first paste.
    if !cfg.paste_on_select {
        eprintln!(
            "hoarder: paste on select is off; items go to the clipboard, you press Cmd/Ctrl+v"
        );
    } else if platform::accessibility_trusted(true) {
        eprintln!("hoarder: accessibility: trusted");
    } else {
        eprintln!(
            "hoarder: accessibility: NOT trusted — pastes will only reach the clipboard \
             until Hoarder is enabled in System Settings → Privacy & Security → Accessibility"
        );
    }

    let viewport = egui::ViewportBuilder::default()
        .with_title("Hoarder")
        .with_app_id("hoarder")
        .with_inner_size([cfg.popup_width as f32, cfg.popup_height as f32])
        .with_decorations(false)
        .with_always_on_top()
        .with_transparent(true)
        .with_resizable(false)
        .with_taskbar(false)
        .with_visible(false);
    let options = eframe::NativeOptions {
        viewport,
        // We place the window ourselves on every show; never restore a
        // saved position.
        persist_window: false,
        ..Default::default()
    };

    let result = eframe::run_native(
        "Hoarder",
        options,
        Box::new(move |cc| {
            platform::init_app();
            let (tx, rx) = mpsc::channel();
            let _ = UI.set((tx.clone(), cc.egui_ctx.clone()));
            let hotkeys = register_hotkeys(&cfg, tx.clone(), &cc.egui_ctx);
            let tray = build_tray(tx, &cc.egui_ctx);
            Ok(Box::new(app::HoarderApp::new(
                &cc.egui_ctx,
                rx,
                hotkeys,
                tray,
            )))
        }),
    );
    if let Err(e) = result {
        eprintln!("hoarder: event loop failed: {e}");
    }
}

/// Deliver an external event to the app. Called on the hotkey / tray
/// threads, so it must not touch UI state directly.
///
/// A hidden eframe window never runs a frame (see
/// `platform::present_window`), so anything that must work while hidden
/// is done here, and anything that opens the popup first makes the
/// window visible natively so that the repaint we ask for actually
/// happens.
fn dispatch(tx: &mpsc::Sender<Event>, ctx: &egui::Context, event: Event) {
    let visible = app::VISIBLE.load(Ordering::Acquire);
    match event {
        Event::Quit => quit_now(),
        Event::Copy => {
            // Never needs the popup; the hotkey thread can do it directly.
            // The global-hotkey layer has already swallowed the chord, so
            // the modifiers the user is holding don't leak into the synth.
            thread::spawn(paste::synthesize_copy);
            return;
        }
        Event::PasteSlot(n) if !visible => {
            app::paste_slot_direct(n);
            return;
        }
        Event::Toggle | Event::Show | Event::ShowSettings if !visible => {
            platform::present_window(config::get());
        }
        _ => {}
    }
    if tx.send(event).is_ok() {
        ctx.request_repaint();
    }
}

/// The UI's event channel and context, for threads that were not handed
/// them (the socket server). Set once the event loop is up.
static UI: OnceLock<(mpsc::Sender<Event>, egui::Context)> = OnceLock::new();

/// `dispatch` from the socket server (`hoarder show`).
pub fn dispatch_external(event: Event) -> ipc::Response {
    match UI.get() {
        Some((tx, ctx)) => {
            dispatch(tx, ctx, event);
            ipc::Response::Ok
        }
        None => ipc::Response::Error("the panel is not ready yet; try again in a moment".into()),
    }
}

/// Whether the show hotkey is registered, for `hoarder status`.
static HOTKEYS_OK: AtomicBool = AtomicBool::new(false);

pub fn hotkeys_ok() -> bool {
    HOTKEYS_OK.load(Ordering::Relaxed)
}

/// Log any panic with its location and a backtrace, then abort. A
/// half-dead process (a panicked capture thread, a poisoned lock) would
/// keep showing stale history; a clean abort lets launchd's KeepAlive
/// restart Hoarder with its data intact. Release builds also set
/// `panic = "abort"`, so nothing unwinds past this hook.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(non-string payload)".into());
        let at = info
            .location()
            .map(|l| l.to_string())
            .unwrap_or_else(|| "unknown location".into());
        let thread = std::thread::current();
        eprintln!(
            "hoarder: panic: {msg} at {at} (thread {})",
            thread.name().unwrap_or("unnamed")
        );
        eprintln!("{}", std::backtrace::Backtrace::force_capture());
        log::flush();
        std::process::abort();
    }));
}

/// Single-instance guard. Two copies of Hoarder would both watch the
/// clipboard, both hold a history in memory, and fight over the global
/// hotkeys (the second one's registrations silently fail). Lock a file
/// under ~/.hoarder/ for the lifetime of the process; the OS releases it
/// when we exit, however we exit (`_exit` included).
///
/// With `wait`, block until the other instance releases the lock instead
/// of giving up (the LaunchAgent copy, see `main`).
fn acquire_instance_lock(wait: bool) -> bool {
    use std::fs::{File, TryLockError};
    use std::sync::OnceLock;
    static LOCK: OnceLock<File> = OnceLock::new();

    let Some(path) = paths::file("hoarder.lock") else {
        return true; // no home dir — nothing to lock against, let it run
    };
    let file = match File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("hoarder: could not open {}: {e}", path.display());
            return true;
        }
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            true
        }
        Err(TryLockError::WouldBlock) if wait => {
            eprintln!("hoarder: another instance is running; standing by until it exits");
            match file.lock() {
                Ok(()) => {
                    eprintln!("hoarder: the other instance exited; taking over");
                    let _ = LOCK.set(file);
                    true
                }
                Err(e) => {
                    eprintln!("hoarder: waiting for the instance lock failed ({e})");
                    false
                }
            }
        }
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(e)) => {
            eprintln!("hoarder: instance lock failed ({e}); continuing");
            true
        }
    }
}

/// The registered global shortcuts. Dropping the manager unregisters
/// them, so the app keeps it alive for the whole run.
pub struct Hotkeys {
    _manager: Option<GlobalHotKeyManager>,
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

fn register_hotkeys(cfg: &config::Config, tx: mpsc::Sender<Event>, ctx: &egui::Context) -> Hotkeys {
    if store::isolated() {
        eprintln!("hoarder: {} is set; no global hotkeys", store::ISOLATED_ENV);
        return Hotkeys { _manager: None };
    }
    let manager = match GlobalHotKeyManager::new() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("hoarder: FAILED to create global hotkey manager: {e}");
            // Keep running: the tray icon still opens the popup.
            return Hotkeys { _manager: None };
        }
    };

    // (accelerator, what it does). All three come from config.json so the
    // user can pick modifiers that don't need Shift.
    let mut bindings: Vec<(String, Event)> = vec![
        (normalize_accel(&cfg.toggle_hotkey), Event::Toggle),
        (normalize_accel(&cfg.copy_hotkey), Event::Copy),
    ];
    let slot_mod = normalize_accel(&cfg.slot_modifier);
    for n in 1..=9usize {
        bindings.push((format!("{slot_mod}+{n}"), Event::PasteSlot(n - 1)));
    }
    bindings.push((normalize_accel(&cfg.quit_hotkey), Event::Quit));

    let mut by_id: Vec<(u32, Event)> = Vec::new();
    for (accel, event) in bindings {
        let hotkey = match HotKey::from_str(&accel) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("hoarder: FAILED to parse hotkey {accel:?}: {e}");
                if event == Event::Toggle {
                    let fallback = normalize_accel(&config::Config::default().toggle_hotkey);
                    eprintln!("hoarder: falling back to {fallback}");
                    if let Ok(h) = HotKey::from_str(&fallback) {
                        register_one(&manager, h, &fallback, event, &mut by_id);
                    }
                }
                continue;
            }
        };
        register_one(&manager, hotkey, &accel, event, &mut by_id);
    }

    HOTKEYS_OK.store(
        by_id.iter().any(|(_, e)| *e == Event::Toggle),
        Ordering::Relaxed,
    );
    let ctx = ctx.clone();
    thread::Builder::new()
        .name("hotkeys".into())
        .spawn(move || {
            for ev in GlobalHotKeyEvent::receiver().iter() {
                if ev.state() != HotKeyState::Pressed {
                    continue;
                }
                let Some((_, event)) = by_id.iter().find(|(id, _)| *id == ev.id()) else {
                    continue;
                };
                eprintln!("hoarder: hotkey {event:?}");
                dispatch(&tx, &ctx, *event);
            }
        })
        .expect("spawn hotkey thread");

    Hotkeys {
        _manager: Some(manager),
    }
}

fn register_one(
    manager: &GlobalHotKeyManager,
    hotkey: HotKey,
    accel: &str,
    event: Event,
    by_id: &mut Vec<(u32, Event)>,
) {
    match manager.register(hotkey) {
        Ok(()) => {
            eprintln!("hoarder: registered global shortcut {accel}");
            by_id.push((hotkey.id(), event));
        }
        Err(e) => eprintln!("hoarder: FAILED to register global shortcut {accel}: {e}"),
    }
}

fn build_tray(tx: mpsc::Sender<Event>, ctx: &egui::Context) -> Option<tray_icon::TrayIcon> {
    const TRAY_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray.rgba"));
    const TRAY_SIZE: u32 = 64;

    // build.rs draws the glyph black-on-transparent for macOS template
    // tinting. Windows and Linux trays don't tint, and their bars are
    // usually dark, so flip the glyph to white there.
    let mut rgba = TRAY_RGBA.to_vec();
    if !cfg!(target_os = "macos") {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[0] = 255;
            px[1] = 255;
            px[2] = 255;
        }
    }
    let icon = match tray_icon::Icon::from_rgba(rgba, TRAY_SIZE, TRAY_SIZE) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("hoarder: tray icon decode failed: {e}");
            return None;
        }
    };

    let menu = Menu::new();
    let show = MenuItem::new("Show Hoarder", true, None);
    let settings = MenuItem::new("Settings…", true, None);
    let quit = MenuItem::new("Quit Hoarder", true, None);
    let _ = menu.append_items(&[&show, &settings, &PredefinedMenuItem::separator(), &quit]);
    let (show_id, settings_id, quit_id) =
        (show.id().clone(), settings.id().clone(), quit.id().clone());

    let builder = TrayIconBuilder::new()
        .with_tooltip("Hoarder")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false);
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    let tray = match builder.build() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("hoarder: tray icon failed: {e}");
            return None;
        }
    };

    {
        let (tx, ctx) = (tx.clone(), ctx.clone());
        thread::Builder::new()
            .name("tray-events".into())
            .spawn(move || {
                for ev in TrayIconEvent::receiver().iter() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        eprintln!("hoarder: tray click");
                        dispatch(&tx, &ctx, Event::Toggle);
                    }
                }
            })
            .expect("spawn tray thread");
    }
    {
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("tray-menu".into())
            .spawn(move || {
                for ev in MenuEvent::receiver().iter() {
                    let event = if ev.id() == &show_id {
                        Event::Show
                    } else if ev.id() == &settings_id {
                        Event::ShowSettings
                    } else if ev.id() == &quit_id {
                        Event::Quit
                    } else {
                        continue;
                    };
                    eprintln!("hoarder: tray menu {event:?}");
                    dispatch(&tx, &ctx, event);
                }
            })
            .expect("spawn menu thread");
    }

    Some(tray)
}

/// Terminate the process unconditionally.
pub fn quit_now() -> ! {
    eprintln!("hoarder: quit_now");
    autostart::before_quit();
    log::flush();
    platform::exit_now()
}

#[cfg(test)]
mod tests {
    use super::normalize_accel;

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
