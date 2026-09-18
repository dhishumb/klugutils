// Plyterm user configuration.
//
// `~/.ply/config.toml` (or `$XDG_CONFIG_HOME/ply/config.toml`) optionally
// overrides font dimensions and theme colors. Missing fields fall back to
// hardcoded defaults that match the historical look.

use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Config {
    pub font: Font,
    pub theme: Theme,
    pub cursor: Cursor,
    pub window: Window,
    pub mouse: Mouse,
    pub shell: Shell,
    pub scrollback: Scrollback,
    pub bell: Bell,
    pub keys: Keys,
    pub clipboard: Clipboard,
}

#[derive(Debug, Clone)]
pub struct Clipboard {
    /// Answer OSC 52 clipboard *queries* (`ESC ] 52 ; c ; ?`) with the
    /// clipboard contents. neovim's OSC 52 provider uses this for paste
    /// over ssh. Any program in a pane can read your clipboard while this
    /// is on; turn it off if that worries you.
    pub osc52_read: bool,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self { osc52_read: true }
    }
}

/// `[keys]`: a preset plus overrides. Chords and action names are kept as
/// strings here; the GUI parses them (it owns the key model) and logs
/// anything it can't understand.
/// `[(chord, actions)]` for one key mode.
pub type ModeBinds = Vec<(String, Vec<String>)>;

#[derive(Debug, Clone, Default)]
pub struct Keys {
    /// `"ply"` (⌘ chords, default) or `"zellij"` (Ctrl-p/t/n/… modes).
    pub preset: String,
    /// Direct bindings: `("cmd+d", ["split right"])`.
    pub direct: Vec<(String, Vec<String>)>,
    /// Per-mode bindings: `("pane", [("d", ["split down", "normal"])])`.
    pub modes: Vec<(String, ModeBinds)>,
    /// How long a prefix (⌘ held, or a group chord) waits before the
    /// which-key panel opens. `0` opens it at once.
    pub which_key_delay_ms: u64,
}

/// A keymap preset file (`~/.ply/keymaps/<name>.toml` or one of the
/// built-ins). Same shape as `[keys]` minus `preset`, plus a header:
/// `extends`, `ctrl_shift_alias`, `passthrough`, and a `[modes."*"]`
/// table applied to every non-passthrough mode.
#[derive(Debug, Clone, Default)]
pub struct KeymapFile {
    /// Preset to load first; this file's bindings go on top.
    pub extends: Option<String>,
    /// Bind `ctrl+shift+<key>` beside every unshifted `cmd+<key>` chord.
    pub ctrl_shift_alias: bool,
    /// Modes whose unbound keys reach the terminal (zellij's "locked").
    pub passthrough: Vec<String>,
    /// `[modes."*"]`: bound into every non-passthrough mode, before the
    /// mode's own table so specific entries win.
    pub every_mode: ModeBinds,
    pub direct: Vec<(String, Vec<String>)>,
    pub modes: Vec<(String, ModeBinds)>,
}

/// Built-in presets, embedded so a bare binary still has them. Names are
/// case-insensitive; `plyterm` and `pyre` are aliases of `ply`.
pub fn builtin_keymap(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "ply" | "plyterm" | "pyre" => Some(include_str!("../keymaps/ply.toml")),
        "zellij" => Some(include_str!("../keymaps/zellij.toml")),
        _ => None,
    }
}

/// Names of the built-in presets, for `ply keymaps`.
pub const BUILTIN_KEYMAPS: &[&str] = &["ply", "zellij"];

/// `~/.ply/keymaps/` (beside `config.toml`, wherever that resolved to).
pub fn keymaps_dir() -> PathBuf {
    default_path()
        .parent()
        .map(|p| p.join("keymaps"))
        .unwrap_or_else(|| PathBuf::from("keymaps"))
}

/// Find the text of a keymap preset: a user file in [`keymaps_dir`]
/// shadows a built-in of the same name; otherwise `name` may be a path
/// (`~` expands). Returns `(where it came from, text)`.
pub fn resolve_keymap(name: &str) -> Option<(String, String)> {
    let user = keymaps_dir().join(format!("{name}.toml"));
    if let Ok(text) = std::fs::read_to_string(&user) {
        return Some((user.display().to_string(), text));
    }
    if let Some(text) = builtin_keymap(name) {
        return Some((format!("built-in {name}"), text.to_string()));
    }
    let path = if let Some(rest) = name.strip_prefix("~/") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest))?
    } else {
        PathBuf::from(name)
    };
    if (path.extension().is_some() || path.is_absolute() || name.contains('/'))
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        return Some((path.display().to_string(), text));
    }
    None
}

/// Parse a keymap preset file. Chords and actions stay as strings; the
/// GUI validates them and logs anything it can't understand.
pub fn parse_keymap_file(text: &str) -> Result<KeymapFile, ConfigError> {
    let v: toml::Value = toml::from_str(text)?;
    let mut f = KeymapFile::default();
    let Some(table) = v.as_table() else {
        return Ok(f);
    };
    for (k, val) in table {
        match k.as_str() {
            "extends" => f.extends = val.as_str().map(|s| s.to_string()),
            "ctrl_shift_alias" => f.ctrl_shift_alias = val.as_bool().unwrap_or(false),
            "passthrough" => {
                f.passthrough = val
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
            }
            "modes" => {
                let Some(modes) = val.as_table() else {
                    tracing::warn!("keymap: [modes] must be a table; ignoring");
                    continue;
                };
                for (mode, binds) in modes {
                    let Some(bt) = binds.as_table() else {
                        continue;
                    };
                    let list: ModeBinds = bt
                        .iter()
                        .filter_map(|(chord, a)| action_list(a).map(|l| (chord.clone(), l)))
                        .collect();
                    if mode == "*" {
                        f.every_mode = list;
                    } else {
                        f.modes.push((mode.clone(), list));
                    }
                }
            }
            chord => match action_list(val) {
                Some(l) => f.direct.push((chord.to_string(), l)),
                None => tracing::warn!(chord, "keymap: value must be a string or list"),
            },
        }
    }
    Ok(f)
}

#[derive(Debug, Clone)]
pub struct Scrollback {
    /// Rows of history kept per pane (in the GUI parser).
    pub lines: usize,
}

impl Default for Scrollback {
    fn default() -> Self {
        Self { lines: 10_000 }
    }
}

#[derive(Debug, Clone)]
pub struct Bell {
    /// Flash the focus border on BEL.
    pub visual: bool,
    /// Play the system alert sound on BEL.
    pub audible: bool,
}

impl Default for Bell {
    fn default() -> Self {
        Self {
            visual: true,
            audible: false,
        }
    }
}

/// Default cursor look until an application sets its own via DECSCUSR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

#[derive(Debug, Clone)]
pub struct Shell {
    /// Program to run in new panes. `None` = `$SHELL`, then `/bin/sh`.
    pub program: Option<String>,
    /// Start it as a login shell (`-l`). Defaults on for macOS, where
    /// `/etc/zprofile` is what puts Homebrew and friends on PATH.
    pub login: bool,
    /// Load ply's shell hooks (OSC 7 cwd, OSC 133 prompt marks) through a
    /// ZDOTDIR shim. zsh only for now.
    pub integration: bool,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            program: None,
            login: cfg!(target_os = "macos"),
            integration: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Mouse {
    /// Master toggle for mouse-driven UI: drag-select + copy-on-release,
    /// double/triple-click word/line, click-to-focus pane, drag pane
    /// dividers to resize. When `false`, all of the above are inert and
    /// ply behaves like it did pre-v0.1.3. Scroll wheel and SGR mouse
    /// forwarding to TUI apps (vim/htop) are unaffected — those are
    /// always-on per-pane based on the app's own DECSET requests.
    pub enabled: bool,
}

impl Default for Mouse {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone)]
pub struct Window {
    /// Show the OS-level window decorations (title bar, traffic lights).
    pub decorations: bool,
    /// Open the window maximized (fills the available screen rect).
    pub maximized: bool,
    /// macOS background blur radius behind a translucent window
    /// (`bg_opacity < 1`). 0 = off. Ghostty's `background-blur = 20`
    /// is the look most people mean by "transparent terminal".
    pub blur: u32,
    /// Logical pixels between the window edge and the grid.
    pub padding: f32,
    /// Initial grid size when not maximized.
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone)]
pub struct Font {
    pub size: f32,
    pub line_height: f32,
    /// Font family name as fontdb knows it (e.g. "MesloLGS NF",
    /// "JetBrains Mono"). `None` = the platform's default monospace face.
    /// Matters for speed as much as looks: glyphs the primary font lacks
    /// (Nerd Font icons, powerline) send cosmic-text through a system-wide
    /// fallback scan on every reshape.
    pub family: Option<String>,
    /// Shape every row with HarfBuzz so ligatures (`=>`, `!=`) and other
    /// font features apply. Off = only rows with non-ASCII text.
    pub ligatures: bool,
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    pub cursor: [u8; 3],
    pub selection: [u8; 3],
    pub border_active: [u8; 3],
    pub border_inactive: [u8; 3],
    /// Background opacity: 0.0 (fully transparent) .. 1.0 (opaque). Anything
    /// below 1.0 puts the window into transparent compositing mode.
    pub bg_opacity: f32,
    /// 16-entry ANSI palette (0..7 normal, 8..15 bright). Used to resolve
    /// `Color::Named` and the low end of `Color::Indexed`.
    pub ansi: [[u8; 3]; 16],
}

#[derive(Debug, Clone)]
pub struct Cursor {
    pub blink_ms: u64,
    pub shape: CursorShape,
    /// Whether the default cursor blinks (DECSCUSR can override).
    pub blink: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font: Font {
                size: 14.0,
                line_height: 18.0,
                family: None,
                ligatures: true,
            },
            theme: Theme {
                // Plyterm signature: keep in sync with PLY_PRESET below.
                bg: [0x21, 0x22, 0x2c],
                fg: [0xf8, 0xf8, 0xf2],
                cursor: [0xff, 0x9e, 0x64],
                selection: [0xff, 0x9e, 0x64],
                border_active: [0xff, 0x9e, 0x64],
                border_inactive: [0x29, 0x2e, 0x42],
                bg_opacity: 0.92,
                ansi: PLY_ANSI,
            },
            cursor: Cursor {
                blink_ms: 500,
                shape: CursorShape::Block,
                blink: true,
            },
            window: Window {
                decorations: true,
                maximized: false,
                blur: 0,
                padding: 4.0,
                cols: 100,
                rows: 32,
            },
            mouse: Mouse::default(),
            clipboard: Clipboard::default(),
            shell: Shell::default(),
            scrollback: Scrollback::default(),
            bell: Bell::default(),
            keys: Keys {
                preset: "ply".into(),
                direct: Vec::new(),
                modes: Vec::new(),
                which_key_delay_ms: WHICH_KEY_DELAY_MS,
            },
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawConfig {
    #[serde(default)]
    font: RawFont,
    #[serde(default)]
    theme: RawTheme,
    #[serde(default)]
    cursor: RawCursor,
    #[serde(default)]
    window: RawWindow,
    #[serde(default)]
    mouse: RawMouse,
    #[serde(default)]
    shell: RawShell,
    #[serde(default)]
    scrollback: RawScrollback,
    #[serde(default)]
    bell: RawBell,
    #[serde(default)]
    keys: Option<toml::Value>,
    #[serde(default)]
    clipboard: RawClipboard,
}

#[derive(Debug, Deserialize, Default)]
struct RawClipboard {
    osc52_read: Option<bool>,
}

/// `"action"` or `["action", "action"]` → list.
fn action_list(v: &toml::Value) -> Option<Vec<String>> {
    match v {
        toml::Value::String(s) => Some(vec![s.clone()]),
        toml::Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().map(|s| s.to_string()))
            .collect(),
        _ => None,
    }
}

/// Default which-key idle delay. Long enough that a practised `⌘t n`
/// never flashes the panel, short enough that a pause shows it before
/// you start wondering.
pub const WHICH_KEY_DELAY_MS: u64 = 300;

fn parse_keys(v: &toml::Value) -> Keys {
    let mut keys = Keys {
        preset: "ply".into(),
        direct: Vec::new(),
        modes: Vec::new(),
        which_key_delay_ms: WHICH_KEY_DELAY_MS,
    };
    let Some(table) = v.as_table() else {
        tracing::warn!("[keys] must be a table; ignoring");
        return keys;
    };
    for (k, val) in table {
        match k.as_str() {
            "preset" => {
                if let Some(p) = val.as_str() {
                    keys.preset = p.to_string();
                }
            }
            "which_key_delay_ms" => match val.as_integer() {
                Some(ms) if ms >= 0 => keys.which_key_delay_ms = ms as u64,
                _ => tracing::warn!("[keys] which_key_delay_ms must be a non-negative integer"),
            },
            "modes" => {
                let Some(modes) = val.as_table() else {
                    tracing::warn!("[keys.modes] must be a table; ignoring");
                    continue;
                };
                for (mode, binds) in modes {
                    let Some(bt) = binds.as_table() else {
                        continue;
                    };
                    let list: ModeBinds = bt
                        .iter()
                        .filter_map(|(chord, a)| action_list(a).map(|l| (chord.clone(), l)))
                        .collect();
                    keys.modes.push((mode.clone(), list));
                }
            }
            chord => match action_list(val) {
                Some(l) => keys.direct.push((chord.to_string(), l)),
                None => tracing::warn!(chord, "[keys] value must be a string or list"),
            },
        }
    }
    keys
}

#[derive(Debug, Deserialize, Default)]
struct RawScrollback {
    lines: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
struct RawBell {
    visual: Option<bool>,
    audible: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawShell {
    program: Option<String>,
    login: Option<bool>,
    integration: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMouse {
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawWindow {
    decorations: Option<bool>,
    maximized: Option<bool>,
    blur: Option<u32>,
    padding: Option<f32>,
    cols: Option<u16>,
    rows: Option<u16>,
}

#[derive(Debug, Deserialize, Default)]
struct RawFont {
    size: Option<f32>,
    line_height: Option<f32>,
    family: Option<String>,
    ligatures: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawTheme {
    bg: Option<String>,
    fg: Option<String>,
    cursor: Option<String>,
    selection: Option<String>,
    border_active: Option<String>,
    border_inactive: Option<String>,
    bg_opacity: Option<f32>,
    /// Preset name: "dracula" (default), "one_dark". Wins over individual
    /// ansi0..ansi15 entries only as the starting point — explicit overrides
    /// still apply on top.
    preset: Option<String>,
    ansi0: Option<String>,
    ansi1: Option<String>,
    ansi2: Option<String>,
    ansi3: Option<String>,
    ansi4: Option<String>,
    ansi5: Option<String>,
    ansi6: Option<String>,
    ansi7: Option<String>,
    ansi8: Option<String>,
    ansi9: Option<String>,
    ansi10: Option<String>,
    ansi11: Option<String>,
    ansi12: Option<String>,
    ansi13: Option<String>,
    ansi14: Option<String>,
    ansi15: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawCursor {
    blink_ms: Option<u64>,
    shape: Option<String>,
    blink: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("parse: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid color {0:?}: expected #rrggbb")]
    BadColor(String),
}

/// One-time move of `~/.pyre` (the pre-1.2 name) to `~/.ply`, done by
/// the first `ply` / `plyd` that starts. The old daemon still holds the
/// state file, so it is stopped too; sessions come back from disk with
/// fresh shells, exactly like an upgrade restart.
pub fn migrate_legacy_home() {
    // Test harnesses and custom layouts point the state elsewhere.
    if std::env::var_os("PLY_STATE_DIR").is_some() || std::env::var_os("PLY_CONFIG").is_some() {
        return;
    }
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let home = std::path::Path::new(&home);
    let (old, new) = (home.join(".pyre"), home.join(".ply"));
    if new.exists() || !old.is_dir() || old.is_symlink() {
        return;
    }
    let _ = std::process::Command::new("pkill")
        .args(["-x", "pyred"])
        .status();
    match std::fs::rename(&old, &new) {
        Ok(()) => tracing::info!("moved ~/.pyre to ~/.ply (plyterm rename)"),
        Err(e) => tracing::warn!(error = %e, "could not move ~/.pyre to ~/.ply"),
    }
}

/// Standard config-file location. PLY_CONFIG overrides; otherwise prefers
/// `$XDG_CONFIG_HOME/ply/config.toml`, then `$HOME/.ply/config.toml`.
pub fn default_path() -> PathBuf {
    if let Ok(p) = std::env::var("PLY_CONFIG") {
        return PathBuf::from(p);
    }
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("ply").join("config.toml");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".ply").join("config.toml");
    }
    PathBuf::from("/tmp").join(format!(
        "ply-{}-config.toml",
        std::env::var("USER").unwrap_or_else(|_| "anon".into())
    ))
}

/// Load config from `path`. Missing file = `Ok(Config::default())`. Parse
/// errors log and fall back to defaults so a typo doesn't lock you out.
pub fn load(path: &std::path::Path) -> Config {
    match try_load(path) {
        Ok(cfg) => cfg,
        Err(e) => {
            tracing::warn!(error = %e, ?path, "config load failed; using defaults");
            Config::default()
        }
    }
}

fn try_load(path: &std::path::Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        return Ok(Config::default());
    }
    let text = std::fs::read_to_string(path)?;
    let raw: RawConfig = toml::from_str(&text)?;
    let mut cfg = Config::default();
    if let Some(s) = raw.font.size {
        cfg.font.size = s;
    }
    if let Some(s) = raw.font.line_height {
        cfg.font.line_height = s;
    }
    if let Some(f) = raw.font.family.filter(|f| !f.trim().is_empty()) {
        cfg.font.family = Some(f);
    }
    if let Some(l) = raw.font.ligatures {
        cfg.font.ligatures = l;
    }
    if let Some(p) = raw.shell.program.filter(|p| !p.trim().is_empty()) {
        cfg.shell.program = Some(p);
    }
    if let Some(l) = raw.shell.login {
        cfg.shell.login = l;
    }
    if let Some(i) = raw.shell.integration {
        cfg.shell.integration = i;
    }
    if let Some(b) = raw.window.blur {
        cfg.window.blur = b.min(64);
    }
    if let Some(p) = raw.window.padding {
        cfg.window.padding = p.clamp(0.0, 64.0);
    }
    if let Some(c) = raw.window.cols {
        cfg.window.cols = c.clamp(20, 500);
    }
    if let Some(r) = raw.window.rows {
        cfg.window.rows = r.clamp(5, 200);
    }
    if let Some(b) = raw.clipboard.osc52_read {
        cfg.clipboard.osc52_read = b;
    }
    if let Some(n) = raw.scrollback.lines {
        cfg.scrollback.lines = n.clamp(100, 200_000);
    }
    if let Some(v) = raw.bell.visual {
        cfg.bell.visual = v;
    }
    if let Some(a) = raw.bell.audible {
        cfg.bell.audible = a;
    }
    if let Some(s) = raw.cursor.shape.as_deref() {
        match s.to_ascii_lowercase().as_str() {
            "block" => cfg.cursor.shape = CursorShape::Block,
            "bar" | "beam" => cfg.cursor.shape = CursorShape::Bar,
            "underline" => cfg.cursor.shape = CursorShape::Underline,
            other => tracing::warn!(shape = other, "unknown cursor.shape; keeping block"),
        }
    }
    if let Some(b) = raw.cursor.blink {
        cfg.cursor.blink = b;
    }
    if let Some(k) = raw.keys.as_ref() {
        cfg.keys = parse_keys(k);
    }
    // Preset first: it's the starting point. Apply BEFORE per-color overrides
    // so explicit `bg = "..."` in user config still wins. A preset swaps the
    // whole theme (bg/fg/cursor/selection/borders + ANSI 16), which is what
    // someone setting `preset = "dracula"` actually wants — otherwise the
    // Dracula palette lands on Plyterm's near-black bg and any Dracula-themed
    // TUI (LazyVim, etc.) sees a clashing terminal canvas.
    if let Some(name) = raw.theme.preset.as_deref() {
        match name.to_ascii_lowercase().as_str() {
            "ply" | "pyre" => apply_preset(&mut cfg.theme, &PLY_PRESET),
            "dracula" => apply_preset(&mut cfg.theme, &DRACULA_PRESET),
            "one_dark" | "onedark" | "one-dark" => apply_preset(&mut cfg.theme, &ONE_DARK_PRESET),
            other => match import_theme(other) {
                // A Ghostty theme name or file. Opacity stays the user's.
                Some(t) => {
                    let opacity = cfg.theme.bg_opacity;
                    cfg.theme = t;
                    cfg.theme.bg_opacity = opacity;
                }
                None => tracing::warn!(preset = other, "unknown theme.preset; keeping defaults"),
            },
        }
    }
    if let Some(s) = raw.theme.bg {
        cfg.theme.bg = parse_hex(&s)?;
    }
    if let Some(s) = raw.theme.fg {
        cfg.theme.fg = parse_hex(&s)?;
    }
    if let Some(s) = raw.theme.cursor {
        cfg.theme.cursor = parse_hex(&s)?;
    }
    if let Some(s) = raw.theme.selection {
        cfg.theme.selection = parse_hex(&s)?;
    }
    if let Some(s) = raw.theme.border_active {
        cfg.theme.border_active = parse_hex(&s)?;
    }
    if let Some(s) = raw.theme.border_inactive {
        cfg.theme.border_inactive = parse_hex(&s)?;
    }
    if let Some(o) = raw.theme.bg_opacity {
        cfg.theme.bg_opacity = o.clamp(0.0, 1.0);
    }
    let slots: [(&Option<String>, usize); 16] = [
        (&raw.theme.ansi0, 0),
        (&raw.theme.ansi1, 1),
        (&raw.theme.ansi2, 2),
        (&raw.theme.ansi3, 3),
        (&raw.theme.ansi4, 4),
        (&raw.theme.ansi5, 5),
        (&raw.theme.ansi6, 6),
        (&raw.theme.ansi7, 7),
        (&raw.theme.ansi8, 8),
        (&raw.theme.ansi9, 9),
        (&raw.theme.ansi10, 10),
        (&raw.theme.ansi11, 11),
        (&raw.theme.ansi12, 12),
        (&raw.theme.ansi13, 13),
        (&raw.theme.ansi14, 14),
        (&raw.theme.ansi15, 15),
    ];
    for (slot, idx) in slots {
        if let Some(s) = slot {
            cfg.theme.ansi[idx] = parse_hex(s)?;
        }
    }
    if let Some(ms) = raw.cursor.blink_ms {
        cfg.cursor.blink_ms = ms;
    }
    if let Some(d) = raw.window.decorations {
        cfg.window.decorations = d;
    }
    if let Some(m) = raw.window.maximized {
        cfg.window.maximized = m;
    }
    if let Some(e) = raw.mouse.enabled {
        cfg.mouse.enabled = e;
    }
    Ok(cfg)
}

/// Plyterm signature ANSI palette: Tokyo-Night / Zellij family — modern,
/// balanced, easy on the eyes against the dark blue-gray canvas. Reds and
/// yellows lean slightly warmer than vanilla Tokyo Night so they tie back
/// to ply's ember-orange cursor/border accent.
pub const PLY_ANSI: [[u8; 3]; 16] = [
    [0x15, 0x16, 0x1e], // 0  black — deeper than bg, for contrast
    [0xf7, 0x76, 0x8e], // 1  red — coral
    [0x9e, 0xce, 0x6a], // 2  green — sage
    [0xe0, 0xaf, 0x68], // 3  yellow — amber
    [0x7a, 0xa2, 0xf7], // 4  blue — soft cobalt
    [0xbb, 0x9a, 0xf7], // 5  magenta — lavender
    [0x7d, 0xcf, 0xff], // 6  cyan — sky
    [0xa9, 0xb1, 0xd6], // 7  white — soft blue-cream
    [0x41, 0x48, 0x68], // 8  bright black — muted blue-gray
    [0xff, 0x9e, 0x64], // 9  bright red — warm orange (ply accent tie-in)
    [0xb9, 0xe7, 0x88], // 10 bright green
    [0xff, 0xd9, 0x8c], // 11 bright yellow
    [0x9e, 0xc5, 0xfa], // 12 bright blue
    [0xd7, 0xb8, 0xff], // 13 bright magenta
    [0xa5, 0xe8, 0xff], // 14 bright cyan
    [0xf5, 0xef, 0xdf], // 15 bright white
];

pub const DRACULA_ANSI: [[u8; 3]; 16] = [
    [0x21, 0x22, 0x2c], // 0  black
    [0xff, 0x55, 0x55], // 1  red
    [0x50, 0xfa, 0x7b], // 2  green
    [0xf1, 0xfa, 0x8c], // 3  yellow
    [0xbd, 0x93, 0xf9], // 4  blue
    [0xff, 0x79, 0xc6], // 5  magenta
    [0x8b, 0xe9, 0xfd], // 6  cyan
    [0xf8, 0xf8, 0xf2], // 7  white
    [0x62, 0x72, 0xa4], // 8  bright black
    [0xff, 0x6e, 0x6e], // 9  bright red
    [0x69, 0xff, 0x94], // 10 bright green
    [0xff, 0xff, 0xa5], // 11 bright yellow
    [0xd6, 0xac, 0xff], // 12 bright blue
    [0xff, 0x92, 0xdf], // 13 bright magenta
    [0xa4, 0xff, 0xff], // 14 bright cyan
    [0xff, 0xff, 0xff], // 15 bright white
];

/// A full theme bundle. `preset = "name"` in user config applies all of this
/// at once. Per-color overrides (`bg = "..."`) still override the preset's
/// pick.
struct ThemePreset {
    bg: [u8; 3],
    fg: [u8; 3],
    cursor: [u8; 3],
    selection: [u8; 3],
    border_active: [u8; 3],
    border_inactive: [u8; 3],
    ansi: [[u8; 3]; 16],
}

/// Names accepted by `[theme] preset` and the `theme` palette command.
pub const THEME_PRESETS: &[&str] = &["ply", "dracula", "one_dark"];

/// The full theme for a preset name (defaults for everything else).
pub fn preset_theme(name: &str) -> Option<Theme> {
    let mut theme = Config::default().theme;
    match name.to_ascii_lowercase().as_str() {
        "ply" | "pyre" => apply_preset(&mut theme, &PLY_PRESET),
        "dracula" => apply_preset(&mut theme, &DRACULA_PRESET),
        "one_dark" | "onedark" | "one-dark" => apply_preset(&mut theme, &ONE_DARK_PRESET),
        _ => return None,
    }
    Some(theme)
}

/// A theme by name: a built-in preset, a Ghostty theme name (looked up
/// in `~/.config/ghostty/themes` and the Ghostty.app bundle), or a path
/// to a Ghostty-format theme file.
pub fn resolve_theme(name: &str) -> Option<Theme> {
    preset_theme(name).or_else(|| import_theme(name))
}

/// Ghostty theme by file path or by name in the known theme dirs.
fn import_theme(name: &str) -> Option<Theme> {
    let p = std::path::Path::new(name);
    if p.is_file() {
        return load_ghostty_theme(p).ok();
    }
    let want = name.trim();
    for dir in ghostty_theme_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().eq_ignore_ascii_case(want) {
                return load_ghostty_theme(&e.path()).ok();
            }
        }
    }
    None
}

/// Where Ghostty keeps themes on this machine.
pub fn ghostty_theme_dirs() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        v.push(home.join(".config/ghostty/themes"));
        v.push(home.join("Applications/Ghostty.app/Contents/Resources/ghostty/themes"));
    }
    v.push("/Applications/Ghostty.app/Contents/Resources/ghostty/themes".into());
    v
}

/// Names of every theme `resolve_theme` would accept.
pub fn theme_names() -> Vec<String> {
    let mut v: Vec<String> = THEME_PRESETS.iter().map(|s| s.to_string()).collect();
    for dir in ghostty_theme_dirs() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            v.extend(
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
        }
    }
    v.sort();
    v.dedup();
    v
}

/// Parse a Ghostty theme file (`palette = N=#rrggbb`, `background`,
/// `foreground`, `cursor-color`, `selection-background`). Everything
/// else keeps ply's defaults; opacity is left to the user's config.
pub fn load_ghostty_theme(path: &std::path::Path) -> Result<Theme, ConfigError> {
    let text = std::fs::read_to_string(path)?;
    parse_ghostty_theme(&text)
}

pub fn parse_ghostty_theme(text: &str) -> Result<Theme, ConfigError> {
    let mut theme = Config::default().theme;
    let mut any = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        match k {
            "palette" => {
                let Some((i, c)) = v.split_once('=') else {
                    continue;
                };
                if let Ok(i) = i.trim().parse::<usize>()
                    && i < 16
                {
                    theme.ansi[i] = parse_hex(c.trim())?;
                    any = true;
                }
            }
            "background" => {
                theme.bg = parse_hex(v)?;
                any = true;
            }
            "foreground" => {
                theme.fg = parse_hex(v)?;
                any = true;
            }
            "cursor-color" => theme.cursor = parse_hex(v)?,
            "selection-background" => theme.selection = parse_hex(v)?,
            _ => {}
        }
    }
    if !any {
        return Err(ConfigError::BadColor("not a Ghostty theme file".into()));
    }
    // Borders: blue for the focused pane, bright black for the rest.
    theme.border_active = theme.ansi[4];
    theme.border_inactive = theme.ansi[8];
    Ok(theme)
}

fn apply_preset(theme: &mut Theme, p: &ThemePreset) {
    theme.bg = p.bg;
    theme.fg = p.fg;
    theme.cursor = p.cursor;
    theme.selection = p.selection;
    theme.border_active = p.border_active;
    theme.border_inactive = p.border_inactive;
    theme.ansi = p.ansi;
}

const PLY_PRESET: ThemePreset = ThemePreset {
    // Canvas tuned to match the popup card look the user signed off on —
    // a touch darker than Dracula bg so the orange ember accents (cursor
    // + focus border + selection highlight) pop harder. Popup card uses a
    // slightly lighter shade for visual elevation (see `ThemeColors` in
    // ply-gui/src/palette.rs).
    bg: [0x21, 0x22, 0x2c],            // sunken dark slate
    fg: [0xf8, 0xf8, 0xf2],            // cream-white
    cursor: [0xff, 0x9e, 0x64],        // warm orange — ply signature
    selection: [0xff, 0x9e, 0x64],     // orange ember (matches popup selected row)
    border_active: [0xff, 0x9e, 0x64], // warm orange border on focus
    border_inactive: [0x29, 0x2e, 0x42],
    ansi: PLY_ANSI,
};

const DRACULA_PRESET: ThemePreset = ThemePreset {
    bg: [0x28, 0x2a, 0x36],            // Dracula background
    fg: [0xf8, 0xf8, 0xf2],            // Dracula foreground
    cursor: [0xf8, 0xf8, 0xf2],        // Dracula cursor (mirrors fg)
    selection: [0x44, 0x47, 0x5a],     // Dracula selection
    border_active: [0xbd, 0x93, 0xf9], // Dracula purple
    border_inactive: [0x44, 0x47, 0x5a],
    ansi: DRACULA_ANSI,
};

const ONE_DARK_PRESET: ThemePreset = ThemePreset {
    bg: [0x28, 0x2c, 0x34],
    fg: [0xab, 0xb2, 0xbf],
    cursor: [0x52, 0x8b, 0xff],
    selection: [0x3e, 0x44, 0x51],
    border_active: [0x61, 0xaf, 0xef],
    border_inactive: [0x3e, 0x44, 0x51],
    ansi: ONE_DARK_ANSI,
};

pub const ONE_DARK_ANSI: [[u8; 3]; 16] = [
    [0, 0, 0],
    [224, 108, 117],
    [152, 195, 121],
    [229, 192, 123],
    [97, 175, 239],
    [198, 120, 221],
    [86, 182, 194],
    [171, 178, 191],
    [92, 99, 112],
    [240, 130, 140],
    [180, 220, 145],
    [240, 210, 145],
    [120, 195, 240],
    [220, 145, 240],
    [110, 210, 220],
    [220, 230, 240],
];

fn parse_hex(s: &str) -> Result<[u8; 3], ConfigError> {
    let rest = s.strip_prefix('#').unwrap_or(s);
    if rest.len() != 6 {
        return Err(ConfigError::BadColor(s.to_string()));
    }
    let r = u8::from_str_radix(&rest[0..2], 16).map_err(|_| ConfigError::BadColor(s.into()))?;
    let g = u8::from_str_radix(&rest[2..4], 16).map_err(|_| ConfigError::BadColor(s.into()))?;
    let b = u8::from_str_radix(&rest[4..6], 16).map_err(|_| ConfigError::BadColor(s.into()))?;
    Ok([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_ply_signature() {
        // Plyterm's signature: dark canvas that doesn't clash with common
        // app themes (Dracula bg #282a36) + warm orange cursor/border as
        // the ember accent. Should match PLY_PRESET — change together.
        let cfg = Config::default();
        assert_eq!(cfg.theme.bg, [0x21, 0x22, 0x2c]);
        assert_eq!(cfg.theme.fg, [0xf8, 0xf8, 0xf2]);
        assert_eq!(cfg.theme.cursor, [0xff, 0x9e, 0x64]);
        assert_eq!(cfg.theme.selection, [0xff, 0x9e, 0x64]);
        assert_eq!(cfg.theme.border_active, [0xff, 0x9e, 0x64]);
        assert_eq!(cfg.theme.bg_opacity, 0.92);
        // ANSI palette is the Tokyo-Night-family PLY_ANSI.
        assert_eq!(cfg.theme.ansi[1], [0xf7, 0x76, 0x8e]); // coral red
        assert_eq!(cfg.theme.ansi[4], [0x7a, 0xa2, 0xf7]); // cobalt blue
        assert_eq!(cfg.theme.ansi[9], [0xff, 0x9e, 0x64]); // bright red = ply accent
        assert_eq!(cfg.font.size, 14.0);
    }

    #[test]
    fn parses_keys_section() {
        let dir = tempfile_dir();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"
[keys]
preset = "zellij"
"cmd+d" = "split down"
"cmd+y" = ["zoom", "normal"]
[keys.modes.pane]
"z" = ["zoom", "normal"]
"#,
        )
        .unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.keys.preset, "zellij");
        assert_eq!(cfg.keys.direct.len(), 2);
        assert_eq!(cfg.keys.modes[0].0, "pane");
        assert_eq!(
            cfg.keys.modes[0].1[0].1,
            vec!["zoom".to_string(), "normal".to_string()]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn tempfile_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ply-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_overrides() {
        let toml_text = r##"
            [font]
            size = 16.0

            [theme]
            bg = "#101010"
            fg = "#eeeeee"
        "##;
        let raw: RawConfig = toml::from_str(toml_text).unwrap();
        let mut cfg = Config::default();
        if let Some(s) = raw.font.size {
            cfg.font.size = s;
        }
        if let Some(s) = raw.theme.bg {
            cfg.theme.bg = parse_hex(&s).unwrap();
        }
        if let Some(s) = raw.theme.fg {
            cfg.theme.fg = parse_hex(&s).unwrap();
        }
        assert_eq!(cfg.font.size, 16.0);
        assert_eq!(cfg.theme.bg, [0x10, 0x10, 0x10]);
        assert_eq!(cfg.theme.fg, [0xee, 0xee, 0xee]);
    }

    #[test]
    fn parses_hex_with_or_without_hash() {
        assert_eq!(parse_hex("#abcdef").unwrap(), [0xab, 0xcd, 0xef]);
        assert_eq!(parse_hex("abcdef").unwrap(), [0xab, 0xcd, 0xef]);
    }

    #[test]
    fn rejects_short_hex() {
        assert!(parse_hex("#abc").is_err());
    }

    #[test]
    fn ghostty_theme_parses_palette_and_colors() {
        let t = parse_ghostty_theme(
            "palette = 0=#21222c\npalette = 4=#bd93f9\npalette = 15=#ffffff\n\
             background = #282a36\nforeground = f8f8f2\ncursor-color = #f8f8f2\n\
             selection-background = #44475a\nbackground-opacity = 0.75\n",
        )
        .unwrap();
        assert_eq!(t.bg, [0x28, 0x2a, 0x36]);
        assert_eq!(t.fg, [0xf8, 0xf8, 0xf2]);
        assert_eq!(t.ansi[4], [0xbd, 0x93, 0xf9]);
        assert_eq!(t.ansi[15], [0xff, 0xff, 0xff]);
        assert_eq!(t.selection, [0x44, 0x47, 0x5a]);
        assert_eq!(t.border_active, t.ansi[4]);
        assert_eq!(t.bg_opacity, Config::default().theme.bg_opacity);
        assert!(parse_ghostty_theme("term = xterm\n").is_err());
    }
}
