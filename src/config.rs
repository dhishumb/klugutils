use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    /// Follow the OS appearance (light / dark) via CSS prefers-color-scheme.
    #[default]
    Auto,
    /// Use `background_color` and `text_color` verbatim.
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: Theme,
    pub background_color: String,
    pub text_color: String,
    pub popup_width: u32,
    pub popup_height: u32,
    pub margin_top: i32,
    pub margin_right: i32,
    pub history_size: usize,
    pub capture_paused: bool,
    pub autostart: bool,
    pub persist_history: bool,
    pub skip_sensitive_clipboard: bool,
    pub toggle_hotkey: String,
    /// Global "copy" chord: sends the OS copy keystroke (⌘c / Ctrl+c) to
    /// the frontmost app so the whole workflow stays on Control.
    pub copy_hotkey: String,
    /// Modifier(s) for the slot hotkeys: `<slot_modifier>+1` … `+9`.
    pub slot_modifier: String,
    pub quit_hotkey: String,
    /// Clipboard payloads larger than this (in bytes) are not captured.
    /// Bounds memory: history is `history_size × max_entry_bytes` at worst.
    pub max_entry_bytes: usize,
    /// Clipboard images whose PNG encoding is larger than this (in bytes)
    /// are not captured. Image bytes live encrypted in `blobs/<id>.png`.
    pub max_image_bytes: usize,
    /// Selecting an item (Enter / click / slot hotkey) also sends the OS
    /// paste keystroke into the previous app. Off by default: the item
    /// goes to the clipboard, focus returns to your app, you press ⌘v /
    /// Ctrl+v. On macOS the keystroke needs the Accessibility grant.
    pub paste_on_select: bool,
    /// Drop line breaks at the start and end of a clip. A whole-line
    /// terminal selection otherwise carries a newline that pastes as an
    /// extra Enter. Applied at capture and again when an item is selected
    /// (so older history benefits too). Inner lines are untouched.
    pub trim_newlines: bool,
    /// Path last registered as the login item, so `autostart::sync_on_startup`
    /// can re-register when the binary moves (e.g. ~/.cargo/bin → /Applications).
    pub autostart_path: String,
}

/// 1 MiB. Plenty for any text you'd want to paste; keeps a stray 200 MB
/// copy of a log file from living in RAM (and on disk, encrypted) forever.
pub const DEFAULT_MAX_ENTRY_BYTES: usize = 1024 * 1024;
/// 20 MiB: a full-screen Retina screenshot as PNG fits comfortably.
pub const DEFAULT_MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            background_color: "rgba(28, 28, 30, 0.85)".into(),
            text_color: "#f0f0f0".into(),
            popup_width: 460,
            popup_height: 340,
            margin_top: 36,
            margin_right: 8,
            history_size: 100,
            capture_paused: false,
            autostart: false,
            persist_history: true,
            skip_sensitive_clipboard: true,
            toggle_hotkey: "Ctrl+Shift+v".into(),
            copy_hotkey: "Ctrl+Shift+c".into(),
            slot_modifier: "Ctrl+Shift".into(),
            quit_hotkey: "Ctrl+Shift+q".into(),
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            max_image_bytes: DEFAULT_MAX_IMAGE_BYTES,
            paste_on_select: false,
            trim_newlines: true,
            autostart_path: String::new(),
        }
    }
}

static STATE: OnceLock<RwLock<Config>> = OnceLock::new();
/// Bumped on every `update`. The UI polls this (one atomic load) instead
/// of cloning the whole `Config` on a timer.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub fn init() -> Config {
    let cfg = load_or_default();
    let _ = STATE.set(RwLock::new(cfg.clone()));
    cfg
}

pub fn get() -> Config {
    STATE
        .get()
        .expect("config not initialized")
        .read()
        .unwrap()
        .clone()
}

/// Re-read `config.json` (after another process edited it) and make it
/// current. Keeps the in-memory config when the file is missing or
/// unreadable.
pub fn reload() -> Config {
    let state = STATE.get().expect("config not initialized");
    match try_load() {
        Some(cfg) => {
            *state.write().unwrap() = cfg.clone();
            GENERATION.fetch_add(1, Ordering::Release);
            cfg
        }
        None => {
            eprintln!("hoarder: config reload: config.json unreadable; keeping the current config");
            get()
        }
    }
}

pub fn update<F: FnOnce(&mut Config)>(f: F) {
    let state = STATE.get().expect("config not initialized");
    let to_save = {
        let mut cfg = state.write().unwrap();
        f(&mut cfg);
        cfg.clone()
    };
    GENERATION.fetch_add(1, Ordering::Release);
    if let Err(e) = save(&to_save) {
        eprintln!("hoarder: config save failed: {e}");
    }
}

pub fn path() -> Option<PathBuf> {
    crate::paths::file("config.json")
}

fn load_or_default() -> Config {
    match try_load() {
        Some(c) => c,
        None => {
            let d = Config::default();
            let _ = save(&d);
            d
        }
    }
}

fn try_load() -> Option<Config> {
    let p = path()?;
    let s = std::fs::read_to_string(&p).ok()?;
    let mut cfg: Config = serde_json::from_str(&s).ok()?;
    let as_loaded = cfg.clone();
    cfg.sanitize();
    if cfg != as_loaded {
        // Clamped or migrated values: write them back so config.json
        // shows what is actually in effect.
        let _ = save(&cfg);
    }
    Some(cfg)
}

impl Config {
    /// Clamp hand-edited values into the ranges the Settings panel enforces,
    /// so a `history_size` of 0 or a 4 GB `max_entry_bytes` can't slip in
    /// through config.json.
    pub fn sanitize(&mut self) {
        self.history_size = self.history_size.clamp(1, 1000);
        self.max_entry_bytes = self.max_entry_bytes.clamp(1024, 64 * 1024 * 1024);
        self.max_image_bytes = self.max_image_bytes.clamp(64 * 1024, 256 * 1024 * 1024);
        self.popup_width = self.popup_width.clamp(240, 2000);
        self.popup_height = self.popup_height.clamp(200, 2000);
        self.margin_top = self.margin_top.clamp(0, 200);
        self.margin_right = self.margin_right.clamp(0, 200);
        let d = Config::default();
        // Every former default (1.x ⌘⇧, the brief 2.2.x Alt chords, the
        // 2.2.2 ⌘⇧ spelling) moves to the current one; a custom chord the
        // user typed is kept. 2.3.0 switched to Control so Hoarder stops
        // stealing ⌘-chords from apps like plyterm that use ⌘ as a leader.
        let t = self.toggle_hotkey.trim();
        if t.is_empty()
            || [
                "CmdOrCtrl+Shift+V",
                "CmdOrCtrl+Shift+v",
                "Alt+V",
                "CmdOrCtrl+Alt+v",
            ]
            .contains(&t)
        {
            self.toggle_hotkey = d.toggle_hotkey;
        }
        if self.copy_hotkey.trim().is_empty() {
            self.copy_hotkey = d.copy_hotkey;
        }
        let m = self.slot_modifier.trim();
        if m.is_empty() || ["Alt", "CmdOrCtrl+Alt", "CmdOrCtrl+Shift"].contains(&m) {
            self.slot_modifier = d.slot_modifier;
        }
        let q = self.quit_hotkey.trim();
        if q.is_empty() || ["Alt+Q", "CmdOrCtrl+Alt+q", "CmdOrCtrl+Shift+q"].contains(&q) {
            self.quit_hotkey = d.quit_hotkey;
        }
    }
}

fn save(cfg: &Config) -> std::io::Result<()> {
    let p =
        path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config dir"))?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = serde_json::to_string_pretty(cfg).expect("config serialize");
    crate::paths::atomic_write(&p, s.as_bytes())
}
