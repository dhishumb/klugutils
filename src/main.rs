mod autostart;
mod clipboard;
mod config;
mod crypto;
mod focus;
mod paste;
mod paths;
mod secrets;
mod settings;

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use clipboard::{Entry, EntryKind};
use secrets::SecretRef;
use dioxus::desktop::{
    Config as DxConfig, DesktopContext, HotKeyState, WindowBuilder, WindowEvent,
    muda::{Menu, PredefinedMenuItem},
    tao::{
        dpi::{LogicalPosition, LogicalSize},
        event::Event,
        window::Window,
    },
    trayicon::{self, init_tray_icon},
    use_global_shortcut, use_tray_icon_event_handler, use_window, use_wry_event_handler,
};
use dioxus::prelude::*;


const THEME_CSS: &str = r#"<style>
:root {
  --hoarder-bg: rgba(30, 30, 32, 0.97);
  --hoarder-fg: rgba(255, 255, 255, 0.90);
  --hoarder-fg-secondary: rgba(255, 255, 255, 0.50);
  --hoarder-fg-tertiary: rgba(255, 255, 255, 0.30);
  --hoarder-border: rgba(255, 255, 255, 0.10);
  --hoarder-hover: rgba(255, 255, 255, 0.05);
  --hoarder-input-bg: rgba(255, 255, 255, 0.06);
  --hoarder-input-border: rgba(255, 255, 255, 0.12);
  --hoarder-accent: rgba(10, 132, 255, 0.28);
  --hoarder-accent-border: rgba(10, 132, 255, 0.90);
  --hoarder-badge-bg: rgba(255, 255, 255, 0.08);
  --hoarder-badge-border: rgba(255, 255, 255, 0.10);
}
@media (prefers-color-scheme: light) {
  :root {
    --hoarder-bg: rgba(250, 250, 250, 0.98);
    --hoarder-fg: rgba(0, 0, 0, 0.86);
    --hoarder-fg-secondary: rgba(0, 0, 0, 0.50);
    --hoarder-fg-tertiary: rgba(0, 0, 0, 0.32);
    --hoarder-border: rgba(0, 0, 0, 0.10);
    --hoarder-hover: rgba(0, 0, 0, 0.04);
    --hoarder-input-bg: rgba(0, 0, 0, 0.04);
    --hoarder-input-border: rgba(0, 0, 0, 0.12);
    --hoarder-accent: rgba(10, 132, 255, 0.16);
    --hoarder-accent-border: rgba(10, 132, 255, 0.90);
    --hoarder-badge-bg: rgba(0, 0, 0, 0.05);
    --hoarder-badge-border: rgba(0, 0, 0, 0.10);
  }
}
html, body { margin:0; padding:0; height:100%; overflow:hidden; background:transparent !important; }
input::placeholder { color: var(--hoarder-fg-tertiary); }
::-webkit-scrollbar { width: 6px; }
::-webkit-scrollbar-thumb { background: var(--hoarder-border); border-radius: 3px; }
</style>"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Search,
    SaveSecret { entry_id: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Clipboard,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Clips,
    Secrets,
}

impl Tab {
    fn other(self) -> Tab {
        match self {
            Tab::Clips => Tab::Secrets,
            Tab::Secrets => Tab::Clips,
        }
    }
}

#[derive(Clone, PartialEq)]
enum FilteredItem {
    Entry { entry: Entry, kind: EntryKind },
    Secret { secret: SecretRef },
}

impl FilteredItem {
    fn key(&self) -> u64 {
        match self {
            FilteredItem::Entry { entry, .. } => entry.id,
            FilteredItem::Secret { secret } => secret.id,
        }
    }
}

const SLOT_ACCELS: [&str; 9] = [
    "CmdOrCtrl+Shift+1",
    "CmdOrCtrl+Shift+2",
    "CmdOrCtrl+Shift+3",
    "CmdOrCtrl+Shift+4",
    "CmdOrCtrl+Shift+5",
    "CmdOrCtrl+Shift+6",
    "CmdOrCtrl+Shift+7",
    "CmdOrCtrl+Shift+8",
    "CmdOrCtrl+Shift+9",
];

const USAGE: &str = "\
Usage: hoarder [--version | --help]

Tray-resident clipboard manager. Runs until quit (⌘⇧Q, Settings → Quit
Hoarder, or right-click the tray icon). Data lives in ~/.hoarder/.
Keybinds and settings: docs/USER_GUIDE.md.";

fn main() {
    // Cheap flags first: the installer smoke-tests with `--version`, and
    // neither flag should spin up a webview, a clipboard watcher, or touch
    // ~/.hoarder/. LaunchServices may still pass `-psn_…` on some macOS
    // versions when launched from Finder — ignore it.
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("hoarder {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            a if a.starts_with("-psn") => {}
            other => {
                eprintln!("hoarder: ignoring unknown argument {other:?}");
            }
        }
    }

    eprintln!("hoarder: starting (build {})", env!("CARGO_PKG_VERSION"));
    paths::migrate_legacy();
    if !acquire_instance_lock() {
        eprintln!("hoarder: another instance is already running; exiting");
        return;
    }
    let cfg = config::init();
    let (w, h) = (cfg.popup_width, cfg.popup_height);

    secrets::init();
    clipboard::start_capture();
    autostart::sync_on_startup();

    let window = WindowBuilder::new()
        .with_title("Hoarder")
        .with_inner_size(LogicalSize::new(w as f64, h as f64))
        .with_position(LogicalPosition::new(0.0, 0.0))
        .with_decorations(false)
        .with_always_on_top(true)
        .with_visible(false)
        .with_resizable(false)
        .with_transparent(true)
        // The popup is summoned by a global hotkey from whatever Space the
        // user is on. Without this it lives on the Space that was active
        // when Hoarder launched (at login: usually Desktop 1) and ⌘⇧V on
        // any other Space shows nothing.
        .with_visible_on_all_workspaces(true);

    let dx_cfg = DxConfig::new()
        .with_window(window)
        .with_background_color((0, 0, 0, 0))
        .with_tray_icon_show_window_on_click(false)
        .with_exits_when_last_window_closes(false)
        .with_custom_head(THEME_CSS.to_string())
        .with_on_window(|window, _vdom| {
            set_accessory_activation_policy();
            allow_over_fullscreen(&window);
            position_top_right(&window);
        });

    dioxus::LaunchBuilder::desktop().with_cfg(dx_cfg).launch(App);
}

/// Single-instance guard. Two copies of Hoarder would both watch the
/// clipboard, both hold a history in memory, and fight over the global
/// hotkeys (the second one's registrations silently fail). Lock a file
/// under ~/.hoarder/ for the lifetime of the process; the OS releases it
/// when we exit, however we exit (`libc::_exit` included).
fn acquire_instance_lock() -> bool {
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
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(e)) => {
            eprintln!("hoarder: instance lock failed ({e}); continuing");
            true
        }
    }
}

#[cfg(target_os = "macos")]
fn set_accessory_activation_policy() {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::MainThreadMarker;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

#[cfg(not(target_os = "macos"))]
fn set_accessory_activation_policy() {}

/// `with_visible_on_all_workspaces` only sets `CanJoinAllSpaces`. A window
/// summoned while a full-screen app is frontmost additionally needs
/// `FullScreenAuxiliary`, or AppKit refuses to show it over that app.
#[cfg(target_os = "macos")]
fn allow_over_fullscreen(window: &Window) {
    use dioxus::desktop::tao::platform::macos::WindowExtMacOS;
    use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};

    let ptr = window.ns_window() as *const NSWindow;
    if ptr.is_null() {
        return;
    }
    // SAFETY: tao hands back the live NSWindow it owns; we only read and
    // set a flag on it from the main thread (on_window runs there).
    let ns_window = unsafe { &*ptr };
    let behavior = ns_window.collectionBehavior()
        | NSWindowCollectionBehavior::CanJoinAllSpaces
        | NSWindowCollectionBehavior::FullScreenAuxiliary;
    ns_window.setCollectionBehavior(behavior);
    eprintln!("hoarder: window collection behavior {:?}", ns_window.collectionBehavior());
}

#[cfg(not(target_os = "macos"))]
fn allow_over_fullscreen(_window: &Window) {}

#[component]
fn App() -> Element {
    use_hook(|| {
        // Only Quit lives in the right-click tray menu. Custom MenuItem::with_id
        // entries (Show, Settings) silently failed to fire MenuEvents through
        // muda → dioxus on macOS, while predefined items (which dispatch via
        // NSApplication.terminate: under the hood) work. Rather than ship
        // broken menu items, surface those actions elsewhere:
        //   • Show: left-click the tray icon, or press ⌘⇧V.
        //   • Settings: in-popup Settings button, or press ⌘,.
        let menu = Menu::new();
        let quit = PredefinedMenuItem::quit(Some("Quit Hoarder"));
        let _ = menu.append_items(&[&quit]);
        const TRAY_RGBA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray.rgba"));
        const TRAY_SIZE: u32 = 64;
        let icon = trayicon::Icon::from_rgba(TRAY_RGBA.to_vec(), TRAY_SIZE, TRAY_SIZE).ok();
        init_tray_icon(menu, icon);
    });

    let window = use_window();
    let mut cfg_sig = use_signal(config::get);
    use_future(move || async move {
        // Poll the generation counter (one atomic load), not the config
        // itself — cloning a `Config` with several Strings every 400 ms
        // for the lifetime of a tray app is pointless allocator churn.
        let mut seen = config::generation();
        loop {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let now = config::generation();
            if now != seen {
                seen = now;
                let c = config::get();
                if *cfg_sig.peek() != c {
                    cfg_sig.set(c);
                }
            }
        }
    });

    // No use_tray_menu_event_handler — the only menu item left is the
    // predefined Quit, which dispatches via NSApplication.terminate: and
    // doesn't route through our handler.

    {
        let window = window.clone();
        use_tray_icon_event_handler(move |event| {
            if let trayicon::TrayIconEvent::Click {
                button: trayicon::MouseButton::Left,
                button_state: trayicon::MouseButtonState::Up,
                ..
            } = event
            {
                toggle_popup(&window);
            }
        });
    }

    {
        let window = window.clone();
        // toggle_hotkey is a runtime String from config; use_global_shortcut needs &'static str.
        // Leak once at startup — the binding is fixed for the app lifetime (rebinding requires restart).
        let accel: &'static str =
            Box::leak(config::get().toggle_hotkey.clone().into_boxed_str());
        let res = use_global_shortcut(accel, move |state| {
            if matches!(state, HotKeyState::Pressed) {
                eprintln!("hoarder: toggle hotkey pressed");
                toggle_popup(&window);
            }
        });
        report_shortcut(accel, res.is_err().then(|| format!("{:?}", res.as_ref().err())));
    }

    for (slot, accel) in SLOT_ACCELS.iter().enumerate() {
        let window = window.clone();
        let res = use_global_shortcut(*accel, move |state| {
            if matches!(state, HotKeyState::Pressed) {
                paste_slot(slot, &window);
            }
        });
        report_shortcut(accel, res.is_err().then(|| format!("{:?}", res.as_ref().err())));
    }

    // Global Cmd/Ctrl+Shift+Q to quit, as a third escape hatch.
    let res = use_global_shortcut("CmdOrCtrl+Shift+Q", move |state| {
        if matches!(state, HotKeyState::Pressed) {
            eprintln!("hoarder: quit (hotkey)");
            quit_now();
        }
    });
    report_shortcut("CmdOrCtrl+Shift+Q", res.is_err().then(|| format!("{:?}", res.as_ref().err())));

    {
        let window = window.clone();
        use_wry_event_handler(move |event, _| {
            if let Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } = event
            {
                eprintln!("hoarder: window focused={focused}");
                if *focused {
                    focus_search_input();
                } else {
                    window.set_visible(false);
                }
            }
        });
    }

    let mut snap = use_signal(clipboard::Snapshot::default);
    let mut selected = use_signal(|| 0usize);
    let mut input = use_signal(String::new);
    let mut mode = use_signal(|| Mode::Search);
    let mut view = use_signal(|| View::Clipboard);
    let mut tab = use_signal(|| Tab::Clips);

    use_future(move || async move {
        // Same trick as the config poller: `snapshot()` clones every entry
        // (cheap now that text is Arc<str>, but still O(n)), so only take
        // one when the clipboard state's generation counter has moved.
        let mut seen = u64::MAX; // force an initial snapshot
        loop {
            let now = clipboard::generation();
            if now != seen {
                seen = now;
                let s = clipboard::snapshot();
                if *snap.peek() != s {
                    snap.set(s);
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });

    // Reset selection when the search query changes (Search mode only)
    use_effect(move || {
        let _ = input.read();
        if matches!(*mode.peek(), Mode::Search) && *selected.peek() != 0 {
            selected.set(0);
        }
    });

    // Auto-scroll the selected row into view whenever selection changes.
    use_effect(move || {
        let idx = *selected.read();
        let _ = dioxus::document::eval(&format!(
            "document.getElementById('hoarder-row-{idx}')?.scrollIntoView({{block:'nearest'}});"
        ));
    });

    // Live-resize: react to width/height changes in config. We track the last
    // applied size in a non-reactive Cell so this effect only triggers a window
    // resize when the dimensions actually change — every other cfg edit (color,
    // toggle, etc.) re-runs the effect but is a no-op. Without this guard each
    // keystroke in *any* settings field triggers set_inner_size mid-typing,
    // which on macOS bounces input focus out of the field.
    {
        let window = window.clone();
        let last_size = use_hook(|| std::cell::Cell::new((0u32, 0u32)));
        use_effect(move || {
            let cfg = cfg_sig.read();
            let (w, h) = (cfg.popup_width, cfg.popup_height);
            drop(cfg);
            if last_size.get() != (w, h) {
                last_size.set((w, h));
                window.window.set_inner_size(LogicalSize::new(w as f64, h as f64));
                position_top_right(&window);
            }
        });
    }

    let cfg_read = cfg_sig.read();
    let (bg, fg) = match cfg_read.theme {
        config::Theme::Auto => (
            "var(--hoarder-bg)".to_string(),
            "var(--hoarder-fg)".to_string(),
        ),
        config::Theme::Custom => (
            cfg_read.background_color.clone(),
            cfg_read.text_color.clone(),
        ),
    };
    let capture_paused = cfg_read.capture_paused;
    drop(cfg_read);
    // Flat, solid, hairline-bordered. No blur, no header: the popup is a
    // search field over a list and nothing else.
    let root_style = format!(
        "font-family: -apple-system, system-ui, sans-serif; font-size: 12px; padding: 6px 8px 8px; \
         color: {fg}; background: {bg}; height: 100vh; box-sizing: border-box; \
         outline: none; border-radius: 8px; border: 1px solid var(--hoarder-border); \
         display: flex; flex-direction: column;"
    );

    let hide_window = {
        let window = window.clone();
        move || {
            window.set_visible(false);
            // Send focus back to the previously-frontmost app so the launching
            // terminal doesn't end up as the default frontmost target.
            focus::restore_prev_app();
        }
    };

    // Filter (Search mode) — in SaveSecret mode the input is the label, not a filter.
    let current_mode = *mode.read();
    let current_tab = *tab.read();
    let input_str = input.read().clone();
    let q_trim: String = if matches!(current_mode, Mode::Search) {
        input_str.trim().to_lowercase()
    } else {
        String::new()
    };
    let matches_text = |t: &str| q_trim.is_empty() || t.to_lowercase().contains(&q_trim);

    // The visible list for the active tab. Clips: pinned first, then recent.
    // Secrets: labels only.
    let snap_read = snap.read();
    let total_count = match current_tab {
        Tab::Clips => snap_read.permanent.len() + snap_read.history.len(),
        Tab::Secrets => snap_read.secrets.len(),
    };
    let mut filtered: Vec<FilteredItem> = Vec::new();
    match current_tab {
        Tab::Clips => {
            for e in snap_read.permanent.iter().filter(|e| matches_text(&e.text)) {
                filtered.push(FilteredItem::Entry {
                    entry: e.clone(),
                    kind: EntryKind::Pinned,
                });
            }
            for e in snap_read.history.iter().filter(|e| matches_text(&e.text)) {
                filtered.push(FilteredItem::Entry {
                    entry: e.clone(),
                    kind: EntryKind::Recent,
                });
            }
        }
        Tab::Secrets => {
            for s in snap_read.secrets.iter().filter(|s| matches_text(&s.label)) {
                filtered.push(FilteredItem::Secret { secret: s.clone() });
            }
        }
    }
    drop(snap_read);
    let filtered_count = filtered.len();
    let pinned_count = filtered
        .iter()
        .filter(|i| matches!(i, FilteredItem::Entry { kind: EntryKind::Pinned, .. }))
        .count();
    // One shared list for the keybind closures below.
    let filtered = Rc::new(filtered);

    let paste_selected = {
        let window = window.clone();
        let filtered = Rc::clone(&filtered);
        move || {
            let idx = *selected.peek();
            let Some(item) = filtered.get(idx).cloned() else {
                return;
            };
            window.set_visible(false);
            spawn(async move {
                match item {
                    FilteredItem::Entry { entry, .. } => {
                        paste::paste_text(entry.text.to_string()).await;
                    }
                    FilteredItem::Secret { secret } => match secrets::fetch(secret.id) {
                        Ok(value) => paste::paste_text(value).await,
                        Err(e) => eprintln!("hoarder: secret fetch failed: {e}"),
                    },
                }
            });
        }
    };

    let toggle_pin_selected = {
        let filtered = Rc::clone(&filtered);
        move || {
            let idx = *selected.peek();
            let Some(FilteredItem::Entry { entry, .. }) = filtered.get(idx) else {
                return;
            };
            clipboard::toggle_pin(entry.id);
        }
    };

    let mut enter_save_mode = {
        let filtered = Rc::clone(&filtered);
        move || {
            let idx = *selected.peek();
            let Some(FilteredItem::Entry { entry, .. }) = filtered.get(idx) else {
                eprintln!("hoarder: nothing to save as secret");
                return;
            };
            mode.set(Mode::SaveSecret { entry_id: entry.id });
            input.set(String::new());
        }
    };

    let mut commit_save = {
        let window = window.clone();
        move |entry_id: u64| {
            let label = input.peek().trim().to_string();
            if label.is_empty() {
                return;
            }
            if clipboard::save_as_secret(entry_id, label) {
                mode.set(Mode::Search);
                input.set(String::new());
                window.set_visible(false);
            }
        }
    };

    let delete_secret_selected = {
        let filtered = Rc::clone(&filtered);
        move || {
            let idx = *selected.peek();
            let Some(FilteredItem::Secret { secret }) = filtered.get(idx) else {
                return;
            };
            clipboard::delete_secret(secret.id);
        }
    };

    let mut switch_tab = move || {
        let next = tab.peek().other();
        tab.set(next);
        selected.set(0);
    };

    let sel = *selected.read();

    let placeholder: &str = match current_mode {
        Mode::Search => "Search",
        Mode::SaveSecret { .. } => "Name this secret, then ⏎",
    };

    let current_view = *view.read();

    if current_view == View::Settings {
        return rsx! {
            div {
                style: "{root_style} padding: 12px 14px;",
                tabindex: "0",
                autofocus: true,
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Escape {
                        view.set(View::Clipboard);
                    }
                },
                settings::SettingsPanel { on_close: move |_| view.set(View::Clipboard) }
            }
        };
    }

    let tab_style = |t: Tab| {
        if t == current_tab {
            "color: var(--hoarder-fg); border-bottom: 1px solid var(--hoarder-accent-border);"
        } else {
            "color: var(--hoarder-fg-tertiary); border-bottom: 1px solid transparent;"
        }
    };

    rsx! {
        div {
            style: "{root_style}",
            // Search field + tab switch on one line.
            div {
                style: "display:flex; align-items:center; gap:10px; \
                        border-bottom:1px solid var(--hoarder-border); padding-bottom:4px;",
                input {
                    id: "hoarder-search",
                    r#type: "text",
                    autofocus: true,
                    value: "{input_str}",
                    placeholder: "{placeholder}",
                    style: "flex:1; min-width:0; padding:4px 2px; background:transparent; border:none; \
                            color:inherit; outline:none; font-size:12px; font-family:inherit;",
                    oninput: move |e| input.set(e.value()),
                    onkeydown: move |e: KeyboardEvent| {
                        let m = e.modifiers();
                        let cmd = m.contains(Modifiers::META) || m.contains(Modifiers::CONTROL);
                        let in_save = matches!(*mode.peek(), Mode::SaveSecret { .. });
                        match e.key() {
                            Key::Escape => {
                                if in_save {
                                    mode.set(Mode::Search);
                                    input.set(String::new());
                                } else {
                                    hide_window();
                                }
                            }
                            Key::ArrowDown if !in_save => {
                                e.prevent_default();
                                let max = filtered_count.saturating_sub(1);
                                let curr = *selected.peek();
                                if curr < max { selected.set(curr + 1); }
                            }
                            Key::ArrowUp if !in_save => {
                                e.prevent_default();
                                let curr = *selected.peek();
                                if curr > 0 { selected.set(curr - 1); }
                            }
                            // Tab / ⇧Tab: Clips ⇄ Secrets.
                            Key::Tab if !in_save => {
                                e.prevent_default();
                                switch_tab();
                            }
                            Key::Enter => {
                                e.prevent_default();
                                // Copy mode out into a local so the peek() guard drops
                                // BEFORE commit_save calls mode.set(...) — otherwise
                                // generational_box panics with AlreadyBorrowed.
                                let m_now = *mode.peek();
                                match m_now {
                                    Mode::Search => paste_selected(),
                                    Mode::SaveSecret { entry_id } => commit_save(entry_id),
                                }
                            }
                            Key::Backspace | Key::Delete if cmd && !in_save => {
                                e.prevent_default();
                                delete_secret_selected();
                            }
                            Key::Character(ref c) if cmd && !in_save && c.eq_ignore_ascii_case("p") => {
                                e.prevent_default();
                                toggle_pin_selected();
                            }
                            // ⌘, toggles Settings view (in-popup, no second window)
                            Key::Character(ref c) if cmd && !in_save && c == "," => {
                                e.prevent_default();
                                view.set(View::Settings);
                            }
                            // Save-as-secret: ⌘E (E = encrypt).
                            Key::Character(ref c) if cmd && !in_save && c.eq_ignore_ascii_case("e") => {
                                e.prevent_default();
                                enter_save_mode();
                            }
                            _ => {}
                        }
                    },
                }
                div {
                    style: "display:flex; gap:8px; font-size:10px; letter-spacing:0.04em; \
                            text-transform:uppercase; flex-shrink:0; user-select:none; padding-right:2px;",
                    span { style: "cursor:pointer; padding-bottom:1px; {tab_style(Tab::Clips)}",
                           onmousedown: move |_| { if *tab.peek() != Tab::Clips { switch_tab(); } },
                           "clips" }
                    span { style: "cursor:pointer; padding-bottom:1px; {tab_style(Tab::Secrets)}",
                           onmousedown: move |_| { if *tab.peek() != Tab::Secrets { switch_tab(); } },
                           "secrets" }
                    if capture_paused {
                        span { style: "color: var(--hoarder-fg-tertiary);", "paused" }
                    }
                }
            }
            // The list.
            div {
                style: "flex:1; overflow-y:auto; margin-top:4px;",
                if filtered_count == 0 {
                    div { style: "padding:18px 6px; color: var(--hoarder-fg-tertiary); text-align:center;",
                        match (current_tab, total_count) {
                            (Tab::Clips, 0) => "Nothing copied yet.",
                            (Tab::Secrets, 0) => "No secrets. Select a clip and press ⌘E.",
                            _ => "No matches.",
                        }
                    }
                }
                for (flat_idx, item) in filtered.iter().enumerate() {
                    // Hairline between the pinned block and the rest.
                    if flat_idx == pinned_count && pinned_count > 0 {
                        div { style: "border-top:1px solid var(--hoarder-border); margin:3px 4px;" }
                    }
                    match item {
                        FilteredItem::Entry { entry, kind } => rsx! {
                            ClipRow {
                                key: "{item.key()}",
                                text: Arc::clone(&entry.text),
                                pinned: matches!(kind, EntryKind::Pinned),
                                selected: flat_idx == sel,
                                flat_idx: flat_idx,
                            }
                        },
                        FilteredItem::Secret { secret } => rsx! {
                            SecretRow {
                                key: "{item.key()}",
                                label: secret.label.clone(),
                                selected: flat_idx == sel,
                                flat_idx: flat_idx,
                            }
                        },
                    }
                }
            }
        }
    }
}

/// Shared row chrome: one line, ellipsised, accent background when selected.
fn row_style(selected: bool, pinned: bool) -> String {
    let bg = if selected {
        "background: var(--hoarder-accent);"
    } else {
        ""
    };
    // Pinned rows get a 2px accent bar on the left instead of an icon.
    let bar = if pinned {
        "border-left: 2px solid var(--hoarder-accent-border); padding-left: 6px;"
    } else {
        "border-left: 2px solid transparent; padding-left: 6px;"
    };
    format!(
        "display:block; padding:3px 6px; border-radius:4px; line-height:1.45; \
         white-space:nowrap; overflow:hidden; text-overflow:ellipsis; {bar} {bg}"
    )
}

#[component]
fn ClipRow(text: Arc<str>, pinned: bool, selected: bool, flat_idx: usize) -> Element {
    // One line: newlines and tabs collapse to a space, long text is cut by CSS.
    let preview: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .take(200)
        .collect();
    rsx! {
        div {
            id: "hoarder-row-{flat_idx}",
            style: "{row_style(selected, pinned)}",
            title: "{preview}",
            "{preview}"
        }
    }
}

#[component]
fn SecretRow(label: String, selected: bool, flat_idx: usize) -> Element {
    rsx! {
        div {
            id: "hoarder-row-{flat_idx}",
            style: "{row_style(selected, false)}",
            "{label}"
        }
    }
}
/// Log a global-shortcut registration result once (first render only).
/// Registration errors used to be discarded with `let _ =`, which made a
/// silently dead hotkey impossible to diagnose from the log.
fn report_shortcut(accel: &str, err: Option<String>) {
    let accel = accel.to_string();
    use_hook(move || match err {
        Some(e) => eprintln!("hoarder: FAILED to register global shortcut {accel}: {e}"),
        None => eprintln!("hoarder: registered global shortcut {accel}"),
    });
}

/// Terminate the process unconditionally. Uses `libc::_exit` on Unix so we
/// skip the C-runtime `atexit` chain (some background threads / autorelease
/// pools can hold up `std::process::exit` on macOS). Always returns `!`.
pub fn quit_now() -> ! {
    eprintln!("hoarder: quit_now");
    #[cfg(target_os = "macos")]
    unsafe {
        libc::_exit(0)
    }
    #[cfg(not(target_os = "macos"))]
    std::process::exit(0)
}

fn paste_slot(slot: usize, window: &DesktopContext) {
    let Some(item) = clipboard::snapshot().nth(slot) else {
        eprintln!("hoarder: slot {} is empty", slot + 1);
        return;
    };
    window.set_visible(false);
    spawn(async move {
        match item {
            clipboard::SlotItem::Entry(entry) => paste::paste_text(entry.text.to_string()).await,
            clipboard::SlotItem::Secret(secret) => match secrets::fetch(secret.id) {
                Ok(v) => paste::paste_text(v).await,
                Err(e) => eprintln!("hoarder: slot secret fetch failed: {e}"),
            },
        }
    });
}

fn toggle_popup(ctx: &DesktopContext) {
    if ctx.is_visible() {
        eprintln!("hoarder: popup hide");
        ctx.set_visible(false);
    } else {
        eprintln!("hoarder: popup show");
        // Snapshot the currently-focused app BEFORE we steal focus, so we can
        // restore it before pasting. Must happen before set_focus.
        focus::capture_prev_app();
        position_top_right(ctx);
        ctx.set_visible(true);
        position_top_right(ctx);
        ctx.set_focus();
        focus_search_input();
    }
}

fn focus_search_input() {
    // `autofocus` on the <input> only fires on first mount. After hide/show the
    // input loses focus and our onkeydown handler never sees arrow/Enter
    // events. We chain two rAF + a setTimeout fallback so we hit a frame after
    // macOS has finished assigning key-window status.
    let _ = dioxus::document::eval(
        r#"
        (function(){
          function go() {
            try { window.focus(); } catch(_){}
            var el = document.getElementById('hoarder-search');
            if (el) { el.focus(); el.select(); }
          }
          requestAnimationFrame(() => requestAnimationFrame(go));
          setTimeout(go, 80);
          setTimeout(go, 200);
        })();
        "#,
    );
}

/// The monitor the mouse cursor is on, in tao's monitor model. The popup is
/// summoned by a hotkey or a tray click, so "where the cursor is" is where
/// the user is looking — on a multi-display desk the primary monitor is
/// often the laptop screen off to one side.
#[cfg(target_os = "macos")]
fn cursor_monitor(window: &Window) -> Option<dioxus::desktop::tao::monitor::MonitorHandle> {
    use objc2_app_kit::{NSEvent, NSScreen};
    use objc2_foundation::MainThreadMarker;

    let mtm = MainThreadMarker::new()?;
    // AppKit's mouseLocation has its origin at the bottom-left of the
    // screen that owns the menu bar; tao's monitor_from_point wants
    // CoreGraphics coordinates (top-left origin of that same screen).
    let loc = NSEvent::mouseLocation();
    let origin_screen = NSScreen::screens(mtm).firstObject()?;
    let flipped_y = origin_screen.frame().size.height - loc.y;
    window.monitor_from_point(loc.x, flipped_y)
}

#[cfg(not(target_os = "macos"))]
fn cursor_monitor(window: &Window) -> Option<dioxus::desktop::tao::monitor::MonitorHandle> {
    let pos = window.cursor_position().ok()?;
    window.monitor_from_point(pos.x, pos.y)
}

fn position_top_right(window: &Window) {
    let cfg = config::get();
    let Some(monitor) = cursor_monitor(window).or_else(|| window.primary_monitor()) else {
        return;
    };
    let mon_pos = monitor.position();
    let mon_size = monitor.size();
    let scale = monitor.scale_factor();

    let mon_x = mon_pos.x as f64 / scale;
    let mon_w = mon_size.width as f64 / scale;
    let mon_y = mon_pos.y as f64 / scale;

    let x = mon_x + mon_w - (cfg.popup_width as f64) - (cfg.margin_right as f64);
    let y = mon_y + (cfg.margin_top as f64);

    eprintln!(
        "hoarder: position popup at ({x:.0}, {y:.0}) size {}x{} on monitor {:?} origin ({mon_x:.0}, {mon_y:.0}) {mon_w:.0}w scale {scale}",
        cfg.popup_width,
        cfg.popup_height,
        monitor.name()
    );
    window.set_outer_position(LogicalPosition::new(x, y));
}
