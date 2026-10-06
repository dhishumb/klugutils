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
  --hoarder-bg: rgba(40, 40, 42, 0.80);
  --hoarder-fg: rgba(255, 255, 255, 0.92);
  --hoarder-fg-secondary: rgba(255, 255, 255, 0.55);
  --hoarder-fg-tertiary: rgba(255, 255, 255, 0.35);
  --hoarder-border: rgba(255, 255, 255, 0.10);
  --hoarder-hover: rgba(255, 255, 255, 0.06);
  --hoarder-input-bg: rgba(255, 255, 255, 0.06);
  --hoarder-input-border: rgba(255, 255, 255, 0.12);
  --hoarder-accent: rgba(10, 132, 255, 0.32);
  --hoarder-accent-border: rgba(10, 132, 255, 0.60);
  --hoarder-badge-bg: rgba(255, 255, 255, 0.08);
  --hoarder-badge-border: rgba(255, 255, 255, 0.10);
}
@media (prefers-color-scheme: light) {
  :root {
    --hoarder-bg: rgba(248, 248, 250, 0.85);
    --hoarder-fg: rgba(0, 0, 0, 0.85);
    --hoarder-fg-secondary: rgba(0, 0, 0, 0.55);
    --hoarder-fg-tertiary: rgba(0, 0, 0, 0.40);
    --hoarder-border: rgba(0, 0, 0, 0.10);
    --hoarder-hover: rgba(0, 0, 0, 0.04);
    --hoarder-input-bg: rgba(255, 255, 255, 0.75);
    --hoarder-input-border: rgba(0, 0, 0, 0.12);
    --hoarder-accent: rgba(0, 110, 230, 0.18);
    --hoarder-accent-border: rgba(0, 110, 230, 0.45);
    --hoarder-badge-bg: rgba(0, 0, 0, 0.04);
    --hoarder-badge-border: rgba(0, 0, 0, 0.10);
  }
}
html, body { margin:0; padding:0; height:100%; overflow:hidden; background:transparent !important; }
input::placeholder { color: var(--hoarder-fg-tertiary); }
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

#[derive(Clone, PartialEq)]
enum FilteredItem {
    Entry {
        entry: Entry,
        kind: EntryKind,
        orig_idx: usize,
    },
    Secret {
        secret: SecretRef,
        orig_idx: usize,
    },
}

impl FilteredItem {
    fn orig_idx(&self) -> usize {
        match self {
            FilteredItem::Entry { orig_idx, .. } => *orig_idx,
            FilteredItem::Secret { orig_idx, .. } => *orig_idx,
        }
    }
    fn key(&self) -> u64 {
        match self {
            FilteredItem::Entry { entry, .. } => entry.id,
            FilteredItem::Secret { secret, .. } => secret.id,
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
        .with_transparent(true);

    let dx_cfg = DxConfig::new()
        .with_window(window)
        .with_background_color((0, 0, 0, 0))
        .with_tray_icon_show_window_on_click(false)
        .with_exits_when_last_window_closes(false)
        .with_custom_head(THEME_CSS.to_string())
        .with_on_window(|window, _vdom| {
            set_accessory_activation_policy();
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
        let _ = use_global_shortcut(accel, move |state| {
            if matches!(state, HotKeyState::Pressed) {
                toggle_popup(&window);
            }
        });
    }

    for (slot, accel) in SLOT_ACCELS.iter().enumerate() {
        let window = window.clone();
        let _ = use_global_shortcut(*accel, move |state| {
            if matches!(state, HotKeyState::Pressed) {
                paste_slot(slot, &window);
            }
        });
    }

    // Global Cmd/Ctrl+Shift+Q to quit, as a third escape hatch.
    let _ = use_global_shortcut("CmdOrCtrl+Shift+Q", move |state| {
        if matches!(state, HotKeyState::Pressed) {
            eprintln!("hoarder: quit (hotkey)");
            quit_now();
        }
    });

    {
        let window = window.clone();
        use_wry_event_handler(move |event, _| {
            if let Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } = event
            {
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
    drop(cfg_read);
    let root_style = format!(
        "font-family: -apple-system, system-ui, sans-serif; padding: 14px 16px; \
         color: {fg}; background: {bg}; height: 100vh; box-sizing: border-box; \
         outline: none; border-radius: 12px; display: flex; flex-direction: column; \
         -webkit-backdrop-filter: blur(22px) saturate(180%); backdrop-filter: blur(22px) saturate(180%);"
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
    let input_str = input.read().clone();
    let q_trim: String = if matches!(current_mode, Mode::Search) {
        input_str.trim().to_lowercase()
    } else {
        String::new()
    };
    let matches_text = |t: &str| q_trim.is_empty() || t.to_lowercase().contains(&q_trim);

    let snap_read = snap.read();
    let total_count = snap_read.len();
    let mut filtered: Vec<FilteredItem> = Vec::new();
    {
        let mut orig = 0usize;
        for e in snap_read.permanent.iter() {
            if matches_text(&e.text) {
                filtered.push(FilteredItem::Entry {
                    entry: e.clone(),
                    kind: EntryKind::Pinned,
                    orig_idx: orig,
                });
            }
            orig += 1;
        }
        for e in snap_read.history.iter() {
            if matches_text(&e.text) {
                filtered.push(FilteredItem::Entry {
                    entry: e.clone(),
                    kind: EntryKind::Recent,
                    orig_idx: orig,
                });
            }
            orig += 1;
        }
        for s in snap_read.secrets.iter() {
            if matches_text(&s.label) {
                filtered.push(FilteredItem::Secret {
                    secret: s.clone(),
                    orig_idx: orig,
                });
            }
            orig += 1;
        }
    }
    drop(snap_read);
    let filtered_count = filtered.len();
    // One shared list for the four keybind closures below. Each used to
    // take its own `Vec` clone per render.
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
                    FilteredItem::Secret { secret, .. } => match secrets::fetch(secret.id) {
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
            mode.set(Mode::SaveSecret {
                entry_id: entry.id,
            });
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
            let Some(FilteredItem::Secret { secret, .. }) = filtered.get(idx) else {
                return;
            };
            clipboard::delete_secret(secret.id);
        }
    };

    // Section-start indices in `filtered`. Used for Tab / Shift+Tab.
    let section_starts: Vec<usize> = {
        let mut v = Vec::new();
        let mut last_kind: Option<u8> = None;
        for (i, item) in filtered.iter().enumerate() {
            let k = match item {
                FilteredItem::Entry {
                    kind: EntryKind::Pinned,
                    ..
                } => 0u8,
                FilteredItem::Entry {
                    kind: EntryKind::Recent,
                    ..
                } => 1u8,
                FilteredItem::Secret { .. } => 2u8,
            };
            if last_kind != Some(k) {
                v.push(i);
                last_kind = Some(k);
            }
        }
        v
    };

    let sel = *selected.read();

    let pause_label = if cfg_sig.read().capture_paused { "paused" } else { "" };
    let (placeholder, header_label): (String, String) = match current_mode {
        Mode::Search => (
            "↑↓ row · Tab section · ⏎ paste · ⌘P pin · ⌘E secret · ⌘⌫ delete · ⌘, settings · Esc hide".into(),
            "Hoarder".into(),
        ),
        Mode::SaveSecret { .. } => (
            "Label for new secret (⏎ save · Esc cancel)".into(),
            "New Secret".into(),
        ),
    };

    let current_view = *view.read();

    if current_view == View::Settings {
        return rsx! {
            div {
                style: "{root_style}",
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

    rsx! {
        div {
            style: "{root_style}",
            div {
                style: "display:flex; align-items:baseline; justify-content:space-between; \
                        padding-bottom:8px; border-bottom:1px solid var(--hoarder-border);",
                h1 { style: "margin:0; font-size:13px; font-weight:600; letter-spacing:0.04em; \
                             text-transform:uppercase; opacity:0.7;", "{header_label}" }
                div { style: "display:flex; gap:10px; align-items:center;",
                    span { style: "font-size:11px; opacity:0.5; font-variant-numeric:tabular-nums;",
                           if !pause_label.is_empty() {
                               "{filtered_count} of {total_count} · {pause_label}"
                           } else if filtered_count != total_count {
                               "{filtered_count} of {total_count}"
                           } else {
                               "{total_count} items"
                           }
                    }
                    button {
                        r#type: "button",
                        title: "Settings (⌘,)",
                        style: "background:var(--hoarder-input-bg); border:1px solid var(--hoarder-input-border); \
                                color:inherit; cursor:pointer; font-size:13px; \
                                padding:3px 10px; border-radius:5px; line-height:1; \
                                font-family:inherit; user-select:none;",
                        onmousedown: move |_| view.set(View::Settings),
                        "Settings"
                    }
                }
            }
            input {
                id: "hoarder-search",
                r#type: "text",
                autofocus: true,
                value: "{input_str}",
                placeholder: "{placeholder}",
                style: "width:100%; padding:8px 4px; background:transparent; border:none; \
                        color:inherit; outline:none; font-size:13px; font-family:inherit; \
                        box-sizing:border-box; margin-top:4px;",
                oninput: move |e| input.set(e.value()),
                onkeydown: move |e: KeyboardEvent| {
                    let m = e.modifiers();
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
                        Key::Tab if !in_save && !section_starts.is_empty() => {
                            e.prevent_default();
                            let curr = *selected.peek();
                            let next = if m.contains(Modifiers::SHIFT) {
                                section_starts.iter().rev().find(|&&s| s < curr).copied()
                                    .unwrap_or_else(|| *section_starts.last().unwrap())
                            } else {
                                section_starts.iter().find(|&&s| s > curr).copied()
                                    .unwrap_or_else(|| section_starts[0])
                            };
                            selected.set(next);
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
                        Key::Backspace | Key::Delete
                            if (m.contains(Modifiers::META) || m.contains(Modifiers::CONTROL))
                                && !in_save =>
                        {
                            e.prevent_default();
                            delete_secret_selected();
                        }
                        Key::Character(ref c)
                            if c.eq_ignore_ascii_case("p")
                                && (m.contains(Modifiers::META) || m.contains(Modifiers::CONTROL))
                                && !in_save =>
                        {
                            e.prevent_default();
                            toggle_pin_selected();
                        }
                        // ⌘, toggles Settings view (in-popup, no second window)
                        Key::Character(ref c)
                            if c == ","
                                && (m.contains(Modifiers::META) || m.contains(Modifiers::CONTROL))
                                && !in_save =>
                        {
                            e.prevent_default();
                            view.set(View::Settings);
                        }
                        // Save-as-secret: ⌘E (E = encrypt). Less commonly bound globally
                        // than ⌘⇧K and uses no Shift modifier so the popup intercepts cleanly.
                        Key::Character(ref c)
                            if c.eq_ignore_ascii_case("e")
                                && (m.contains(Modifiers::META) || m.contains(Modifiers::CONTROL))
                                && !in_save =>
                        {
                            e.prevent_default();
                            enter_save_mode();
                        }
                        _ => {}
                    }
                },
            }
            div {
                style: "flex:1; overflow-y:auto; margin-top:6px; padding-right:4px;",
                if filtered_count == 0 {
                    div { style: "padding:24px 8px; opacity:0.45; font-size:13px; text-align:center;",
                        if total_count == 0 {
                            "Clipboard history is empty. Copy something."
                        } else {
                            "No matches."
                        }
                    }
                }
                {
                    let pinned: Vec<(usize, FilteredItem)> = filtered.iter().enumerate()
                        .filter(|(_, i)| matches!(i, FilteredItem::Entry { kind: EntryKind::Pinned, .. }))
                        .map(|(i, it)| (i, it.clone())).collect();
                    let recent: Vec<(usize, FilteredItem)> = filtered.iter().enumerate()
                        .filter(|(_, i)| matches!(i, FilteredItem::Entry { kind: EntryKind::Recent, .. }))
                        .map(|(i, it)| (i, it.clone())).collect();
                    let secret_rows: Vec<(usize, FilteredItem)> = filtered.iter().enumerate()
                        .filter(|(_, i)| matches!(i, FilteredItem::Secret { .. }))
                        .map(|(i, it)| (i, it.clone())).collect();
                    rsx! {
                        if !pinned.is_empty() {
                            SectionHeader { label: "Pinned" }
                            for (flat_idx, item) in pinned.iter() {
                                Row { key: "{item.key()}", item: item.clone(), selected: *flat_idx == sel, flat_idx: *flat_idx }
                            }
                        }
                        if !recent.is_empty() {
                            SectionHeader { label: "Recent" }
                            for (flat_idx, item) in recent.iter() {
                                Row { key: "{item.key()}", item: item.clone(), selected: *flat_idx == sel, flat_idx: *flat_idx }
                            }
                        }
                        if !secret_rows.is_empty() {
                            SectionHeader { label: "Secrets" }
                            for (flat_idx, item) in secret_rows.iter() {
                                Row { key: "{item.key()}", item: item.clone(), selected: *flat_idx == sel, flat_idx: *flat_idx }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SectionHeader(label: String) -> Element {
    rsx! {
        div {
            style: "padding:8px 8px 4px; font-size:10px; font-weight:600; \
                    letter-spacing:0.08em; text-transform:uppercase; opacity:0.4;",
            "{label}"
        }
    }
}

#[component]
fn Row(item: FilteredItem, selected: bool, flat_idx: usize) -> Element {
    let orig = item.orig_idx();
    let slot = if orig < 9 { Some(orig as u8 + 1) } else { None };
    match item {
        FilteredItem::Entry { entry, kind, .. } => rsx! {
            HistoryRow {
                entry: entry,
                selected: selected,
                slot: slot,
                pinned: matches!(kind, EntryKind::Pinned),
                flat_idx: flat_idx,
            }
        },
        FilteredItem::Secret { secret, .. } => rsx! {
            SecretRow { secret: secret, selected: selected, slot: slot, flat_idx: flat_idx }
        },
    }
}

#[component]
fn SecretRow(secret: SecretRef, selected: bool, slot: Option<u8>, flat_idx: usize) -> Element {
    let bg = if selected {
        "background:var(--hoarder-accent); box-shadow:inset 0 0 0 1px var(--hoarder-accent-border);"
    } else {
        ""
    };

    #[cfg(target_os = "macos")]
    let mod_prefix = "⌘⇧";
    #[cfg(not(target_os = "macos"))]
    let mod_prefix = "^⇧";

    rsx! {
        div {
            id: "hoarder-row-{flat_idx}",
            style: "display:flex; gap:8px; align-items:baseline; padding:6px 8px; \
                    border-radius:6px; font-size:13px; line-height:1.3; \
                    white-space:nowrap; overflow:hidden; {bg}",
            if let Some(n) = slot {
                span {
                    style: "opacity:0.55; font-variant-numeric:tabular-nums; \
                            font-family: ui-monospace, SFMono-Regular, monospace; font-size:10px; \
                            flex-shrink:0; padding:1px 5px; border-radius:4px; \
                            background:var(--hoarder-badge-bg); border:1px solid var(--hoarder-badge-border);",
                    "{mod_prefix}{n}"
                }
            } else {
                span { style: "opacity:0.35; font-variant-numeric:tabular-nums; \
                               font-family: ui-monospace, SFMono-Regular, monospace; font-size:11px; flex-shrink:0;",
                       "#{secret.id}" }
            }
            span { style:"flex-shrink:0;", "🔒" }
            span { style: "overflow:hidden; text-overflow:ellipsis; flex:1; font-weight:500;", "{secret.label}" }
            span { style: "opacity:0.4; font-size:11px; flex-shrink:0;", "(hidden)" }
        }
    }
}

#[component]
fn HistoryRow(entry: Entry, selected: bool, slot: Option<u8>, pinned: bool, flat_idx: usize) -> Element {
    let preview: String = entry
        .text
        .replace(['\n', '\t', '\r'], " ")
        .chars()
        .take(160)
        .collect();
    let len = entry.text.chars().count();
    let bg = if selected {
        "background:var(--hoarder-accent); box-shadow:inset 0 0 0 1px var(--hoarder-accent-border);"
    } else {
        ""
    };

    #[cfg(target_os = "macos")]
    let mod_prefix = "⌘⇧";
    #[cfg(not(target_os = "macos"))]
    let mod_prefix = "^⇧";

    rsx! {
        div {
            id: "hoarder-row-{flat_idx}",
            style: "display:flex; gap:8px; align-items:baseline; padding:6px 8px; \
                    border-radius:6px; font-size:13px; line-height:1.3; \
                    white-space:nowrap; overflow:hidden; {bg}",
            if let Some(n) = slot {
                span {
                    style: "opacity:0.55; font-variant-numeric:tabular-nums; \
                            font-family: ui-monospace, SFMono-Regular, monospace; font-size:10px; \
                            flex-shrink:0; padding:1px 5px; border-radius:4px; \
                            background:var(--hoarder-badge-bg); border:1px solid var(--hoarder-badge-border);",
                    "{mod_prefix}{n}"
                }
            } else {
                span { style: "opacity:0.35; font-variant-numeric:tabular-nums; \
                               font-family: ui-monospace, SFMono-Regular, monospace; font-size:11px; flex-shrink:0;",
                       "#{entry.id}" }
            }
            span { style: "overflow:hidden; text-overflow:ellipsis; flex:1;", "{preview}" }
            if pinned {
                span { style: "opacity:0.55; font-size:11px; flex-shrink:0;", "📌" }
            }
            span { style: "opacity:0.35; font-size:11px; flex-shrink:0; \
                           font-variant-numeric:tabular-nums;", "{len}" }
        }
    }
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
        ctx.set_visible(false);
    } else {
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

fn position_top_right(window: &Window) {
    let cfg = config::get();
    let Some(monitor) = window.primary_monitor() else {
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

    window.set_outer_position(LogicalPosition::new(x, y));
}
