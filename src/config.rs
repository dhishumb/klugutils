use std::path::PathBuf;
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
}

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
            toggle_hotkey: "CmdOrCtrl+Shift+V".into(),
        }
    }
}

static STATE: OnceLock<RwLock<Config>> = OnceLock::new();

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

pub fn update<F: FnOnce(&mut Config)>(f: F) {
    let state = STATE.get().expect("config not initialized");
    let to_save = {
        let mut cfg = state.write().unwrap();
        f(&mut cfg);
        cfg.clone()
    };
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
    serde_json::from_str(&s).ok()
}

fn save(cfg: &Config) -> std::io::Result<()> {
    let p = path()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config dir"))?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = serde_json::to_string_pretty(cfg).expect("config serialize");
    std::fs::write(p, s)
}
