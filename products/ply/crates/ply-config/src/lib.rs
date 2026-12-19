// Plyterm user configuration.
//
// `config.toml` in ply's folder (`paths::config_path` says which file)
// optionally overrides any of the defaults below. Missing fields fall back
// to them. `config.toml` beside this file is the template that lists every
// option (`template`).

pub mod paths;
pub mod private;
pub mod template;

use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub font: Font,
    pub theme: Theme,
    pub cursor: Cursor,
    pub window: Window,
    pub mouse: Mouse,
    pub shell: Shell,
    pub bell: Bell,
    pub keys: Keys,
    pub clipboard: Clipboard,
    pub layout: Layout,
    pub notify: Notify,
    pub remote: Remote,
}

/// `[remote]`: other computers whose plyd a window can show (`ply attach
/// --host <name>`), through `ssh <dest> ply __bridge`. Read by the window
/// only; plyd never looks at it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Remote {
    /// Short names for hosts, in name order.
    pub hosts: std::collections::BTreeMap<String, RemoteHost>,
}

/// One `[remote] hosts` entry: `name = "dest"`, or `name = { dest =
/// "…", ply = "…" }` when `ply` isn't on that machine's PATH for a
/// command run over ssh (a non-interactive shell's, which on macOS often
/// lacks `~/.local/bin`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHost {
    /// What `ssh` is given: `host`, `user@host`, a `~/.ssh/config` alias.
    pub dest: String,
    /// The `ply` the remote side runs; `None` is `ply` on its PATH.
    pub ply: Option<String>,
}

/// `[notify]`: telling you when a command finishes, or a program wants
/// you, in a pane you aren't looking at. The daemon reads it (it decides
/// what gets a mark and what goes to the desktop); the window reads
/// `sound` and whether to show marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notify {
    /// Marks on tabs and sessions, and desktop notices. The palette's
    /// `notify on` / `notify off` set this.
    pub enabled: bool,
    /// A finished command goes to the desktop only if it ran at least
    /// this long; shorter ones still mark their tab. Also how long a
    /// program must keep printing to count as busy (`quiet_seconds`).
    pub min_seconds: u64,
    /// A program other than the shell at its prompt (Claude Code, a REPL,
    /// a TUI) that printed for at least `min_seconds` and then printed
    /// nothing for this long has finished: its tab is marked ✓ and the
    /// desktop told. 0 turns that off.
    pub quiet_seconds: u64,
    /// Desktop notices at all (marks stay).
    pub desktop: bool,
    /// The desktop notice plays the system's notification sound.
    pub sound: bool,
    /// The window's own toast for a notice, drawn top right over the
    /// panes: it stays until Esc, goes after a number of seconds, or
    /// isn't drawn.
    pub toast: ToastMode,
}

impl Notify {
    /// Does a notice go to a window at all: a desktop banner, a toast,
    /// or both. The daemon sends `ServerMsg::Notice` only when one of
    /// them will show it.
    pub fn notices(&self) -> bool {
        self.enabled && (self.desktop || self.toast != ToastMode::Off)
    }
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            enabled: true,
            min_seconds: 10,
            quiet_seconds: 5,
            desktop: true,
            sound: false,
            toast: ToastMode::Stay,
        }
    }
}

/// `[notify] toast`: how long the window's own toast for a notice stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastMode {
    /// Until Esc (one press, the newest toast), a click on it, or a
    /// visit to its pane's tab (`toast = "stay"`).
    #[default]
    Stay,
    /// As `Stay`, and also gone after this many seconds (`toast = 8`).
    Seconds(u64),
    /// No toasts (`toast = "off"`).
    Off,
}

impl ToastMode {
    /// The config value: `"stay"`, `"off"` (any case), or a number of
    /// seconds. `None` for anything else, a number under 1 included,
    /// which the loader warns about and treats as `Stay`.
    pub fn parse(v: &toml::Value) -> Option<Self> {
        match v {
            toml::Value::String(s) => match s.to_ascii_lowercase().as_str() {
                "stay" => Some(ToastMode::Stay),
                "off" => Some(ToastMode::Off),
                _ => None,
            },
            toml::Value::Integer(n) if *n > 0 => Some(ToastMode::Seconds(*n as u64)),
            _ => None,
        }
    }
}

/// `[layout]`: how dwm tiling (`layout master`) treats a tab. Read by
/// the daemon, per operation, so an edit applies to the next pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// How a new tab tiles: `Master` is dwm tiling from the first split
    /// (`layout master` toggles it per tab); `Manual` leaves panes where
    /// you split them, as before 2.4.0.
    pub tiling: Tiling,
    /// Where a new pane lands in a master-layout tab: `Stack` goes to
    /// the bottom of the stack and leaves the master alone (dwm's
    /// attachbottom patch, the default: the pane you are working in
    /// keeps its spot); `Master` takes the master spot and pushes the
    /// old master into the stack (dwm's default).
    pub new_pane: NewPane,
    /// How many master panes a tab starts with (dwm's nmaster), from
    /// its first split or from `layout master` turning the tiling on.
    /// `masters +` / `masters -` change it per tab afterwards.
    pub masters: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tiling {
    Master,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewPane {
    Master,
    Stack,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tiling: Tiling::Master,
            new_pane: NewPane::Stack,
            masters: 1,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clipboard {
    /// What an OSC 52 clipboard *query* (`ESC ] 52 ; c ; ?`) gets back.
    /// neovim's OSC 52 provider pastes over ssh this way, but any program
    /// in a pane, or the remote host behind an ssh, can read the whole
    /// clipboard the same way; `Ask` puts that in front of the user.
    pub osc52_read: Osc52Read,
}

/// `[clipboard] osc52_read`. The booleans of 2.8 still parse: `true` is
/// `allow`, `false` is `deny`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Osc52Read {
    /// The first query in a session opens a y / n prompt in the window;
    /// the answer holds for the rest of that session.
    #[default]
    Ask,
    /// Answer every query with the clipboard.
    Allow,
    /// Answer every query with an empty clipboard.
    Deny,
}

/// `[keys]`: a preset plus overrides. Chords and action names are kept as
/// strings here; the GUI parses them (it owns the key model) and logs
/// anything it can't understand.
/// `[(chord, actions)]` for one key mode.
pub type ModeBinds = Vec<(String, Vec<String>)>;

#[derive(Debug, Clone, Default, PartialEq)]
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
    /// `option_space = "escape"`: Option+Space (Alt+Space) sends xterm's
    /// `ESC SP`. The default, `"space"`, sends a plain space unless the
    /// program asked for the kitty keyboard protocol.
    pub option_space_escape: bool,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Bell {
    /// Flash a border round the window's edges on BEL.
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

#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    /// Program to run in new panes. `None` = `$SHELL`, then `/bin/sh`.
    pub program: Option<String>,
    /// Start it as a login shell (`-l`). Defaults on for macOS, where
    /// `/etc/zprofile` is what puts Homebrew and friends on PATH.
    pub login: bool,
    /// Load ply's shell hooks (OSC 7 cwd, OSC 133 prompt marks) through a
    /// ZDOTDIR shim. zsh only for now.
    pub integration: bool,
    /// Keep a log of the commands every pane runs (from those prompt
    /// marks) in the encrypted state, for the history and directory
    /// pickers. `false` records nothing and the pickers stay empty.
    pub history: bool,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            program: None,
            login: cfg!(target_os = "macos"),
            integration: true,
            history: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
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

/// The macOS title bar, when `decorations` is on. `Transparent` is the
/// Ghostty look: no title text, the traffic lights float over plyterm's
/// own canvas and the tab strip sits beside them. `Native` is the plain
/// system bar above the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Titlebar {
    Transparent,
    Native,
}

/// Where the tab bar (session, tabs, mode and status chips) goes.
/// `Sidebar` (the default) gives the grid the whole window, opens a
/// searchable sessions ▸ tabs list down the left edge while a ⌘t / ⌘s
/// group is open, and names the tabs in a popup when they change;
/// `Hidden` is the same without the sidebar (the ⌘t / ⌘s groups show
/// the popup over the which-key sheet); `Bottom` is the strip on the
/// bottom edge, out of the way of the prompt; `Top` is the strip as it
/// was before 3.8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBar {
    #[default]
    Sidebar,
    Hidden,
    Bottom,
    Top,
}

impl TabBar {
    /// The config spelling, case-insensitively. `None` for anything else,
    /// which the loader warns about and treats as the default.
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "sidebar" => Some(TabBar::Sidebar),
            "hidden" => Some(TabBar::Hidden),
            "bottom" => Some(TabBar::Bottom),
            "top" => Some(TabBar::Top),
            _ => None,
        }
    }

    /// A strip is drawn and takes grid rows. `Sidebar` and `Hidden`
    /// give the grid the whole window and stand in for the strip with
    /// overlays.
    pub fn strip(self) -> bool {
        matches!(self, TabBar::Top | TabBar::Bottom)
    }
}

/// What the fullscreen action (Control+Command+f) does on macOS.
/// `Native` (the default) is the green button's: a Space of its own,
/// which has only black behind a see-through window. `Overlay` covers
/// the whole screen, menu bar included, in the current Space, so the
/// desktop still shows through; it gives up the slide animation and the
/// Space to swipe to. Linux has only the one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fullscreen {
    #[default]
    Native,
    Overlay,
}

impl Fullscreen {
    /// The config spelling, case-insensitively; anything else is refused
    /// with the two choices named.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "native" => Ok(Fullscreen::Native),
            "overlay" => Ok(Fullscreen::Overlay),
            _ => Err(format!(
                "unknown window.fullscreen \"{s}\": use \"native\" or \"overlay\""
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Show the OS-level window decorations (title bar, traffic lights).
    /// Off by default: a tiler places the window, and the title bar is
    /// a band of nothing above the panes.
    pub decorations: bool,
    /// How the title bar looks when it is shown (macOS).
    pub titlebar: Titlebar,
    /// `[window] tab_bar`: sidebar (default), hidden, bottom or top.
    pub tab_bar: TabBar,
    /// `[window] fullscreen`: native (default) or overlay.
    pub fullscreen: Fullscreen,
    /// Open the window maximized (fills the available screen rect).
    pub maximized: bool,
    /// macOS background blur radius behind a translucent window
    /// (`bg_opacity < 1`). 0 = off. Ghostty's `background-blur = 20`
    /// is the look most people mean by "transparent terminal".
    pub blur: u32,
    /// Logical pixels between the window's side edges and the grid.
    pub padding: f32,
    /// Logical pixels between the window's top and bottom edges and the
    /// grid. 0 by default: rows are the scarce direction, and nothing
    /// is drawn along the window's edges that would need the room.
    pub padding_y: f32,
    /// Initial grid size when not maximized.
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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
                decorations: false,
                titlebar: Titlebar::Transparent,
                tab_bar: TabBar::Sidebar,
                fullscreen: Fullscreen::Native,
                maximized: false,
                blur: 0,
                padding: 4.0,
                padding_y: 0.0,
                cols: 100,
                rows: 32,
            },
            mouse: Mouse::default(),
            clipboard: Clipboard::default(),
            layout: Layout::default(),
            shell: Shell::default(),
            bell: Bell::default(),
            notify: Notify::default(),
            remote: Remote::default(),
            keys: Keys {
                preset: "ply".into(),
                direct: Vec::new(),
                modes: Vec::new(),
                which_key_delay_ms: WHICH_KEY_DELAY_MS,
                option_space_escape: false,
            },
        }
    }
}

/// A section or key not named here is passed over without a word:
/// `[ai]` is ply-ai's, and `[scrollback] lines`, a setting until Ply
/// took the row count for itself (`ply_term::SCROLLBACK_ROWS`), stays in
/// configs written before that and must not fail them.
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
    bell: RawBell,
    #[serde(default)]
    notify: RawNotify,
    #[serde(default)]
    keys: Option<toml::Value>,
    #[serde(default)]
    clipboard: RawClipboard,
    #[serde(default)]
    layout: RawLayout,
    #[serde(default)]
    remote: RawRemote,
}

#[derive(Debug, Deserialize, Default)]
struct RawRemote {
    /// Read by hand (`parse_remote_hosts`): one bad entry is passed over
    /// with a warning, not the whole file refused.
    hosts: Option<toml::Table>,
}

/// `[remote] hosts`: each entry a destination string or a `{ dest, ply }`
/// table. Anything else is warned about and left out.
fn parse_remote_hosts(t: &toml::Table) -> std::collections::BTreeMap<String, RemoteHost> {
    let mut out = std::collections::BTreeMap::new();
    for (name, v) in t {
        let host = match v {
            toml::Value::String(dest) => Some(RemoteHost {
                dest: dest.clone(),
                ply: None,
            }),
            toml::Value::Table(t) => {
                t.get("dest")
                    .and_then(|d| d.as_str())
                    .map(|dest| RemoteHost {
                        dest: dest.to_string(),
                        ply: t
                            .get("ply")
                            .and_then(|p| p.as_str())
                            .filter(|p| !p.trim().is_empty())
                            .map(str::to_string),
                    })
            }
            _ => None,
        };
        match host {
            Some(h) if !h.dest.trim().is_empty() => {
                out.insert(name.clone(), h);
            }
            _ => tracing::warn!(
                host = %name,
                "remote.hosts: an entry is \"dest\" or {{ dest = \"…\", ply = \"…\" }}; skipped"
            ),
        }
    }
    out
}

#[derive(Debug, Deserialize, Default)]
struct RawLayout {
    tiling: Option<String>,
    new_pane: Option<String>,
    masters: Option<u16>,
}

#[derive(Debug, Deserialize, Default)]
struct RawClipboard {
    /// A word, or the boolean of 2.8 so those configs keep loading.
    osc52_read: Option<toml::Value>,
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
        option_space_escape: false,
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
            "option_space" => match val.as_str() {
                Some("space") => keys.option_space_escape = false,
                Some("escape") => keys.option_space_escape = true,
                _ => tracing::warn!(r#"[keys] option_space must be "space" or "escape""#),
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
struct RawBell {
    visual: Option<bool>,
    audible: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawNotify {
    enabled: Option<bool>,
    min_seconds: Option<u64>,
    quiet_seconds: Option<u64>,
    desktop: Option<bool>,
    sound: Option<bool>,
    toast: Option<toml::Value>,
}

#[derive(Debug, Deserialize, Default)]
struct RawShell {
    program: Option<String>,
    login: Option<bool>,
    integration: Option<bool>,
    history: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMouse {
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct RawWindow {
    decorations: Option<bool>,
    titlebar: Option<String>,
    tab_bar: Option<String>,
    fullscreen: Option<String>,
    maximized: Option<bool>,
    blur: Option<u32>,
    padding: Option<f32>,
    padding_y: Option<f32>,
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
    /// Theme name ("ply" is the default look). Only the starting point:
    /// explicit colors and ansi0..ansi15 still apply on top.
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
    #[error("config edit: {0}")]
    Edit(String),
}

/// Standard config-file location. PLY_CONFIG overrides; otherwise prefers
/// `$XDG_CONFIG_HOME/ply/config.toml`, then `config.toml` in ply's folder
/// (`~/.klugutils/data/ply`): [`paths::config_path`].
pub fn default_path() -> PathBuf {
    paths::config_path()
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
    parse(&std::fs::read_to_string(path)?)
}

/// A config file's text, as [`load`] reads it (without the fallback to
/// defaults on an error).
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let raw: RawConfig = toml::from_str(text)?;
    let mut cfg = Config::default();
    if let Some(s) = raw.font.size {
        cfg.font.size = s;
        // `size = 16` alone used to keep the 18 px rows of the 14 pt
        // default: tall glyphs clipped. Keep the default proportion
        // unless the file sets a line height of its own.
        cfg.font.line_height = line_height_for(s);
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
    if let Some(h) = raw.shell.history {
        cfg.shell.history = h;
    }
    if let Some(b) = raw.window.blur {
        cfg.window.blur = b.min(64);
    }
    if let Some(p) = raw.window.padding {
        cfg.window.padding = p.clamp(0.0, 64.0);
    }
    if let Some(p) = raw.window.padding_y {
        cfg.window.padding_y = p.clamp(0.0, 64.0);
    }
    if let Some(c) = raw.window.cols {
        cfg.window.cols = c.clamp(20, 500);
    }
    if let Some(r) = raw.window.rows {
        cfg.window.rows = r.clamp(5, 200);
    }
    if let Some(v) = raw.clipboard.osc52_read {
        match &v {
            toml::Value::Boolean(true) => cfg.clipboard.osc52_read = Osc52Read::Allow,
            toml::Value::Boolean(false) => cfg.clipboard.osc52_read = Osc52Read::Deny,
            toml::Value::String(s) => match s.to_ascii_lowercase().as_str() {
                "ask" => cfg.clipboard.osc52_read = Osc52Read::Ask,
                "allow" => cfg.clipboard.osc52_read = Osc52Read::Allow,
                "deny" => cfg.clipboard.osc52_read = Osc52Read::Deny,
                other => tracing::warn!(osc52_read = other, "unknown clipboard.osc52_read; asking"),
            },
            other => tracing::warn!(%other, "clipboard.osc52_read is not a word; asking"),
        }
    }
    if let Some(s) = raw.layout.tiling.as_deref() {
        match s.to_ascii_lowercase().as_str() {
            "master" | "dwm" => cfg.layout.tiling = Tiling::Master,
            "manual" | "free" | "splits" => cfg.layout.tiling = Tiling::Manual,
            other => tracing::warn!(tiling = other, "unknown layout.tiling; keeping master"),
        }
    }
    if let Some(s) = raw.layout.new_pane.as_deref() {
        match s.to_ascii_lowercase().as_str() {
            "master" => cfg.layout.new_pane = NewPane::Master,
            "stack" | "bottom" => cfg.layout.new_pane = NewPane::Stack,
            other => tracing::warn!(new_pane = other, "unknown layout.new_pane; keeping stack"),
        }
    }
    if let Some(n) = raw.layout.masters {
        cfg.layout.masters = n.max(1);
    }
    if let Some(v) = raw.bell.visual {
        cfg.bell.visual = v;
    }
    if let Some(a) = raw.bell.audible {
        cfg.bell.audible = a;
    }
    let n = &raw.notify;
    cfg.notify = Notify {
        enabled: n.enabled.unwrap_or(cfg.notify.enabled),
        min_seconds: n.min_seconds.unwrap_or(cfg.notify.min_seconds),
        quiet_seconds: n.quiet_seconds.unwrap_or(cfg.notify.quiet_seconds),
        desktop: n.desktop.unwrap_or(cfg.notify.desktop),
        sound: n.sound.unwrap_or(cfg.notify.sound),
        toast: match &n.toast {
            None => cfg.notify.toast,
            Some(t) => ToastMode::parse(t).unwrap_or_else(|| {
                tracing::warn!(toast = %t, "unknown notify.toast; keeping stay");
                ToastMode::default()
            }),
        },
    };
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
        match resolve_theme(name) {
            // No theme carries an opacity; that stays the user's.
            Some(t) => {
                let opacity = cfg.theme.bg_opacity;
                cfg.theme = t;
                cfg.theme.bg_opacity = opacity;
            }
            None => tracing::warn!(preset = name, "unknown theme.preset; keeping defaults"),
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
    if let Some(t) = raw.window.titlebar.as_deref() {
        match t.to_ascii_lowercase().as_str() {
            "transparent" => cfg.window.titlebar = Titlebar::Transparent,
            "native" => cfg.window.titlebar = Titlebar::Native,
            other => tracing::warn!(
                titlebar = other,
                "unknown window.titlebar; keeping transparent"
            ),
        }
    }
    if let Some(t) = raw.window.tab_bar.as_deref() {
        match TabBar::parse(t) {
            Some(b) => cfg.window.tab_bar = b,
            None => tracing::warn!(tab_bar = t, "unknown window.tab_bar; keeping sidebar"),
        }
    }
    if let Some(f) = raw.window.fullscreen.as_deref() {
        match Fullscreen::parse(f) {
            Ok(f) => cfg.window.fullscreen = f,
            // Refused, and the rest of the file still loads.
            Err(e) => tracing::warn!("{e}; keeping native"),
        }
    }
    if let Some(m) = raw.window.maximized {
        cfg.window.maximized = m;
    }
    if let Some(e) = raw.mouse.enabled {
        cfg.mouse.enabled = e;
    }
    if let Some(t) = raw.remote.hosts.as_ref() {
        cfg.remote.hosts = parse_remote_hosts(t);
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

/// The hand-tuned presets: ply's own look and the two it started with.
pub const THEME_PRESETS: &[&str] = &["ply", "dracula", "one_dark"];

/// Ghostty-format themes compiled into the binary (`themes/README.md`
/// says where they come from), so the names people reach for work on a
/// machine with no Ghostty install. In the order the picker shows them.
const BUILTIN_THEMES: &[(&str, &str)] = &[
    ("Tokyo Night", include_str!("../themes/Tokyo Night")),
    (
        "Tokyo Night Storm",
        include_str!("../themes/Tokyo Night Storm"),
    ),
    (
        "Tokyo Night Moon",
        include_str!("../themes/Tokyo Night Moon"),
    ),
    ("Tokyo Night Day", include_str!("../themes/Tokyo Night Day")),
    (
        "Catppuccin Mocha",
        include_str!("../themes/Catppuccin Mocha"),
    ),
    (
        "Catppuccin Latte",
        include_str!("../themes/Catppuccin Latte"),
    ),
    ("Gruvbox Dark", include_str!("../themes/Gruvbox Dark")),
    ("Gruvbox Light", include_str!("../themes/Gruvbox Light")),
    ("Nord", include_str!("../themes/Nord")),
    ("Monokai Pro", include_str!("../themes/Monokai Pro")),
    ("Monokai Classic", include_str!("../themes/Monokai Classic")),
    ("Solarized Dark", include_str!("../themes/Solarized Dark")),
    ("Solarized Light", include_str!("../themes/Solarized Light")),
    ("Rose Pine", include_str!("../themes/Rose Pine")),
    ("Kanagawa Wave", include_str!("../themes/Kanagawa Wave")),
    ("Everforest Dark", include_str!("../themes/Everforest Dark")),
    ("GitHub Dark", include_str!("../themes/GitHub Dark")),
    ("GitHub Light", include_str!("../themes/GitHub Light")),
    ("Ayu Mirage", include_str!("../themes/Ayu Mirage")),
    ("Night Owl", include_str!("../themes/Night Owl")),
    ("Snazzy", include_str!("../themes/Snazzy")),
    ("Material Ocean", include_str!("../themes/Material Ocean")),
];

/// The one word people type for a family, and the variant it means.
const THEME_ALIASES: &[(&str, &str)] = &[
    ("tokyo", "Tokyo Night"),
    ("catppuccin", "Catppuccin Mocha"),
    ("gruvbox", "Gruvbox Dark"),
    ("monokai", "Monokai Pro"),
    ("solarized", "Solarized Dark"),
    ("rosepine", "Rose Pine"),
    ("kanagawa", "Kanagawa Wave"),
    ("everforest", "Everforest Dark"),
    ("github", "GitHub Dark"),
    ("ayu", "Ayu Mirage"),
    ("material", "Material Ocean"),
];

/// A theme name reduced to what matters: lowercase letters and digits.
/// `tokyo-night`, `TokyoNight` and `Tokyo Night` are one theme; the
/// spaces, hyphens and underscores are only how different tools spell it.
fn theme_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Every name the binary knows without looking at the disk: the presets,
/// then the embedded themes in picker order.
pub fn builtin_theme_names() -> Vec<&'static str> {
    THEME_PRESETS
        .iter()
        .copied()
        .chain(BUILTIN_THEMES.iter().map(|(n, _)| *n))
        .collect()
}

/// The full theme for a built-in name (defaults for everything else).
pub fn preset_theme(name: &str) -> Option<Theme> {
    let mut theme = Config::default().theme;
    let key = theme_key(name);
    match key.as_str() {
        "ply" | "pyre" | "plyterm" => apply_preset(&mut theme, &PLY_PRESET),
        "dracula" => apply_preset(&mut theme, &DRACULA_PRESET),
        "onedark" => apply_preset(&mut theme, &ONE_DARK_PRESET),
        _ => {
            let key = THEME_ALIASES
                .iter()
                .find(|(alias, _)| *alias == key)
                .map(|(_, full)| theme_key(full))
                .unwrap_or(key);
            let (_, text) = BUILTIN_THEMES.iter().find(|(n, _)| theme_key(n) == key)?;
            return parse_ghostty_theme(text).ok();
        }
    }
    Some(theme)
}

/// A theme by name: a path to a Ghostty-format file, a file in
/// `~/.ply/themes/` (which shadows a built-in of the same name), a
/// built-in, or a Ghostty theme from `~/.config/ghostty/themes` or the
/// Ghostty.app bundle.
pub fn resolve_theme(name: &str) -> Option<Theme> {
    let p = std::path::Path::new(name);
    if p.is_file() {
        return load_ghostty_theme(p).ok();
    }
    theme_in_dir(&themes_dir(), name)
        .or_else(|| preset_theme(name))
        .or_else(|| {
            ghostty_theme_dirs()
                .iter()
                .find_map(|dir| theme_in_dir(dir, name))
        })
}

/// `~/.ply/themes/` (beside `config.toml`): Ghostty-format files the
/// user dropped in, named by file name. No rebuild, no Ghostty needed.
pub fn themes_dir() -> PathBuf {
    default_path()
        .parent()
        .map(|p| p.join("themes"))
        .unwrap_or_else(|| PathBuf::from("themes"))
}

/// The theme in `dir` whose file name is `name`, by [`theme_key`].
fn theme_in_dir(dir: &std::path::Path, name: &str) -> Option<Theme> {
    let want = theme_key(name);
    if want.is_empty() {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .find(|e| theme_key(&theme_file_name(&e.file_name())) == want)
        .and_then(|e| load_ghostty_theme(&e.path()).ok())
}

/// A theme file's name as the picker shows it: the file name, minus an
/// extension people tend to give a colour file. Ghostty's have none.
fn theme_file_name(file: &std::ffi::OsStr) -> String {
    let s = file.to_string_lossy();
    for ext in [".conf", ".ghostty", ".theme", ".ini"] {
        if let Some(stem) = s.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    s.into_owned()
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

/// Names of every theme `resolve_theme` would accept: the built-ins in
/// picker order, then everything found on disk, sorted. A disk theme
/// spelled like a built-in is listed once, under the built-in's name.
pub fn theme_names() -> Vec<String> {
    let mut v: Vec<String> = builtin_theme_names()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut seen: std::collections::HashSet<String> = v.iter().map(|n| theme_key(n)).collect();
    let mut found = Vec::new();
    for dir in std::iter::once(themes_dir()).chain(ghostty_theme_dirs()) {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            if !e.path().is_file() {
                continue;
            }
            let name = theme_file_name(&e.file_name());
            if name.starts_with('.') || name.to_ascii_lowercase().starts_with("readme") {
                continue;
            }
            if seen.insert(theme_key(&name)) {
                found.push(name);
            }
        }
    }
    found.sort();
    v.extend(found);
    v
}

/// The line height that keeps the default 14 pt / 18 px proportion for
/// `size`, to the nearest half pixel.
pub fn line_height_for(size: f32) -> f32 {
    (size * (18.0 / 14.0) * 2.0).round() / 2.0
}

/// Rewrite one key of the config file in place, keeping every comment
/// and everything else as the user wrote it. A missing file or table is
/// created. The text goes to a sibling temp file and is renamed in, so
/// the reload watcher never reads half a file.
fn edit_config(
    path: &std::path::Path,
    table: &str,
    edit: impl FnOnce(&mut toml_edit::Table),
) -> Result<(), ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| ConfigError::Edit(e.to_string()))?;
    let item = doc.entry(table).or_insert(toml_edit::table());
    let Some(t) = item.as_table_mut() else {
        return Err(ConfigError::Edit(format!("[{table}] is not a table")));
    };
    edit(t);
    let tmp = path.with_extension("toml.tmp");
    private::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Set `key` in `t`, keeping the comment above a key that exists and
/// the one at the end of its line. Replacing the item would drop both.
fn set_value(t: &mut toml_edit::Table, key: &str, v: impl Into<toml_edit::Value>) {
    let mut v = v.into();
    match t.get_mut(key).and_then(|item| item.as_value_mut()) {
        Some(old) => {
            *v.decor_mut() = old.decor().clone();
            *old = v;
        }
        None => {
            t.insert(key, toml_edit::Item::Value(v));
        }
    }
}

/// `[theme] preset = "<name>"`.
pub fn save_theme_preset(path: &std::path::Path, name: &str) -> Result<(), ConfigError> {
    edit_config(path, "theme", |t| {
        set_value(t, "preset", name);
    })
}

/// `[notify] enabled = <on>` (`notify on` / `notify off`).
pub fn save_notify_enabled(path: &std::path::Path, on: bool) -> Result<(), ConfigError> {
    edit_config(path, "notify", |t| {
        set_value(t, "enabled", on);
    })
}

/// `[font] family = "<family>"`.
pub fn save_font_family(path: &std::path::Path, family: &str) -> Result<(), ConfigError> {
    edit_config(path, "font", |t| {
        set_value(t, "family", family);
    })
}

/// `[font] size = <size>`. A `line_height` the file sets by hand is
/// scaled by the same ratio, so rows stay proportioned the way the user
/// chose them; one it leaves out keeps following the size.
pub fn save_font_size(path: &std::path::Path, size: f32) -> Result<(), ConfigError> {
    edit_config(path, "font", |t| {
        let num = |item: &toml_edit::Item| {
            item.as_float()
                .or_else(|| item.as_integer().map(|n| n as f64))
                .map(|n| n as f32)
        };
        let old = t.get("size").and_then(num).unwrap_or(14.0);
        if let Some(lh) = t.get("line_height").and_then(num) {
            let scaled = (lh * size / old * 2.0).round() / 2.0;
            set_value(t, "line_height", scaled as f64);
        }
        set_value(t, "size", size as f64);
    })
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

    /// 3.29.2: two quick keys (`cmd+t y`, zellij's `ctrl+t s`) switched
    /// synchronized input on by accident and typing landed in every pane.
    /// It is a palette command only; no preset gives it a key.
    #[test]
    fn no_preset_binds_a_key_to_sync() {
        for name in ["ply", "zellij"] {
            let text = builtin_keymap(name).expect("a preset");
            for line in text.lines() {
                let code = line.split('#').next().unwrap_or("");
                assert!(!code.contains("\"sync\""), "{name}: {line}");
            }
        }
    }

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

    #[test]
    fn option_space_is_a_setting_not_a_chord() {
        // Its own folder: `tempfile_dir()` is shared, and the test that
        // removes it took this one's file with it.
        let dir = std::env::temp_dir().join(format!("ply-cfg-optspace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[keys]\noption_space = \"escape\"\n").unwrap();
        let cfg = load(&path);
        assert!(cfg.keys.option_space_escape);
        assert!(cfg.keys.direct.is_empty(), "not read as a key binding");
        std::fs::write(&path, "[keys]\noption_space = \"space\"\n").unwrap();
        assert!(!load(&path).keys.option_space_escape);
        // Unset, or a value it doesn't know: a plain space.
        std::fs::write(&path, "[keys]\noption_space = \"meta\"\n").unwrap();
        assert!(!load(&path).keys.option_space_escape);
        assert!(!Config::default().keys.option_space_escape);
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
    fn parses_layout_section() {
        let dir = std::env::temp_dir().join(format!("ply-cfg-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[layout]\ntiling = \"manual\"\nnew_pane = \"master\"\nmasters = 2\n",
        )
        .unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.layout.tiling, Tiling::Manual);
        assert_eq!(cfg.layout.new_pane, NewPane::Master);
        assert_eq!(cfg.layout.masters, 2);
        // Unknown words keep the default; zero masters is one.
        std::fs::write(
            &path,
            "[layout]\ntiling = \"loose\"\nnew_pane = \"sideways\"\nmasters = 0\n",
        )
        .unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.layout.tiling, Tiling::Master);
        assert_eq!(cfg.layout.new_pane, NewPane::Stack);
        assert_eq!(cfg.layout.masters, 1);
        std::fs::write(&path, "[font]\nsize = 15\n").unwrap();
        assert_eq!(load(&path).layout, Layout::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_history_defaults_on_and_can_be_turned_off() {
        let dir = std::env::temp_dir().join(format!("ply-cfg-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[shell]\nlogin = false\n").unwrap();
        assert!(load(&path).shell.history);
        std::fs::write(&path, "[shell]\nhistory = false\n").unwrap();
        let cfg = load(&path);
        assert!(!cfg.shell.history);
        assert!(
            cfg.shell.integration,
            "the rest of [shell] keeps its default"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `[remote] hosts`: a destination string or a `{ dest, ply }` table
    /// per name. A bad entry is left out with the rest of the file kept.
    #[test]
    fn parses_remote_hosts() {
        let cfg = parse(
            "[font]\nsize = 15\n[remote]\nhosts = { mini = \"me@mac-mini\", \
             work = { dest = \"work-mac\", ply = \"~/.local/bin/ply\" }, \
             bad = 3, nodest = { ply = \"/x\" }, blank = { dest = \"work\", ply = \" \" } }\n",
        )
        .unwrap();
        assert_eq!(cfg.font.size, 15.0);
        let hosts: Vec<(&str, &str, Option<&str>)> = cfg
            .remote
            .hosts
            .iter()
            .map(|(k, h)| (k.as_str(), h.dest.as_str(), h.ply.as_deref()))
            .collect();
        assert_eq!(
            hosts,
            [
                ("blank", "work", None),
                ("mini", "me@mac-mini", None),
                ("work", "work-mac", Some("~/.local/bin/ply")),
            ]
        );
        assert!(parse("").unwrap().remote.hosts.is_empty());
        assert!(
            parse("[remote]\nhosts = {}\n")
                .unwrap()
                .remote
                .hosts
                .is_empty()
        );
    }

    #[test]
    fn parses_osc52_read() {
        let dir = std::env::temp_dir().join(format!("ply-cfg-osc52-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // The font line proves the file was read: a failed parse would
        // fall back to every default, `Ask` among them.
        let read = |value: &str| {
            std::fs::write(
                &path,
                format!("[font]\nsize = 15\n[clipboard]\nosc52_read = {value}\n"),
            )
            .unwrap();
            let cfg = load(&path);
            assert_eq!(cfg.font.size, 15.0, "osc52_read = {value} failed the file");
            cfg.clipboard.osc52_read
        };
        assert_eq!(read("\"ask\""), Osc52Read::Ask);
        assert_eq!(read("\"allow\""), Osc52Read::Allow);
        assert_eq!(read("\"Deny\""), Osc52Read::Deny);
        // 2.8 configs said yes or no.
        assert_eq!(read("true"), Osc52Read::Allow);
        assert_eq!(read("false"), Osc52Read::Deny);
        // Nonsense asks rather than failing the whole file.
        assert_eq!(read("\"sometimes\""), Osc52Read::Ask);
        assert_eq!(read("3"), Osc52Read::Ask);
        std::fs::write(&path, "[font]\nsize = 15\n").unwrap();
        assert_eq!(load(&path).clipboard.osc52_read, Osc52Read::Ask);
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn titlebar_option_parses_and_defaults_to_transparent() {
        let dir = std::env::temp_dir().join(format!("ply-titlebar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[window]\ndecorations = true\n").unwrap();
        assert_eq!(load(&path).window.titlebar, Titlebar::Transparent);
        std::fs::write(&path, "[window]\ntitlebar = \"Native\"\n").unwrap();
        assert_eq!(load(&path).window.titlebar, Titlebar::Native);
        std::fs::write(&path, "[window]\ntitlebar = \"glass\"\n").unwrap();
        assert_eq!(load(&path).window.titlebar, Titlebar::Transparent);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_bar_option_parses_and_defaults_to_sidebar() {
        let dir = std::env::temp_dir().join(format!("ply-tabbar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert_eq!(Config::default().window.tab_bar, TabBar::Sidebar);
        std::fs::write(&path, "[window]\ndecorations = true\n").unwrap();
        assert_eq!(load(&path).window.tab_bar, TabBar::Sidebar);
        for (v, want) in [
            ("sidebar", TabBar::Sidebar),
            ("Sidebar", TabBar::Sidebar),
            ("hidden", TabBar::Hidden),
            ("bottom", TabBar::Bottom),
            ("top", TabBar::Top),
            ("Top", TabBar::Top),
        ] {
            std::fs::write(&path, format!("[window]\ntab_bar = \"{v}\"\n")).unwrap();
            assert_eq!(load(&path).window.tab_bar, want, "{v}");
        }
        // A typo warns (the parser refuses it) and keeps the default
        // rather than failing the whole file.
        assert_eq!(TabBar::parse("side"), None);
        std::fs::write(&path, "[window]\ntab_bar = \"side\"\npadding = 9.0\n").unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.window.tab_bar, TabBar::Sidebar);
        assert_eq!(cfg.window.padding, 9.0, "the rest of the file still loads");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fullscreen_option_parses_and_defaults_to_native() {
        let dir = std::env::temp_dir().join(format!("ply-fullscreen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert_eq!(Config::default().window.fullscreen, Fullscreen::Native);
        std::fs::write(&path, "[window]\ndecorations = true\n").unwrap();
        assert_eq!(load(&path).window.fullscreen, Fullscreen::Native);
        for (v, want) in [
            ("native", Fullscreen::Native),
            ("overlay", Fullscreen::Overlay),
            ("Overlay", Fullscreen::Overlay),
        ] {
            std::fs::write(&path, format!("[window]\nfullscreen = \"{v}\"\n")).unwrap();
            assert_eq!(load(&path).window.fullscreen, want, "{v}");
        }
        // Anything else is refused with the two choices named, and the
        // rest of the file still loads.
        let err = Fullscreen::parse("simple").unwrap_err();
        assert!(
            err.contains("\"native\"") && err.contains("\"overlay\""),
            "{err}"
        );
        std::fs::write(&path, "[window]\nfullscreen = \"simple\"\npadding = 9.0\n").unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.window.fullscreen, Fullscreen::Native);
        assert_eq!(cfg.window.padding, 9.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No band above or below the panes unless asked for: no title bar
    /// (a tiler places the window) and no top / bottom padding. The
    /// sides keep theirs.
    #[test]
    fn the_window_defaults_leave_no_bands() {
        let w = Config::default().window;
        assert!(!w.decorations);
        assert_eq!(w.titlebar, Titlebar::Transparent);
        assert_eq!(w.tab_bar, TabBar::Sidebar);
        assert_eq!(w.padding, 4.0);
        assert_eq!(w.padding_y, 0.0);
        let dir = std::env::temp_dir().join(format!("ply-bands-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // An empty [window] keeps them; asking for the title bar gets it.
        std::fs::write(&path, "[window]\n").unwrap();
        let w = load(&path).window;
        assert!(!w.decorations);
        assert_eq!((w.padding, w.padding_y), (4.0, 0.0));
        std::fs::write(&path, "[window]\ndecorations = true\n").unwrap();
        assert!(load(&path).window.decorations);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn padding_y_parses_and_is_clamped_like_padding() {
        let dir = std::env::temp_dir().join(format!("ply-padding-y-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        for (v, want) in [("6.0", 6.0), ("0", 0.0), ("-3.0", 0.0), ("500.0", 64.0)] {
            std::fs::write(&path, format!("[window]\npadding_y = {v}\npadding = {v}\n")).unwrap();
            let w = load(&path).window;
            assert_eq!(w.padding_y, want, "padding_y = {v}");
            assert_eq!(w.padding, w.padding_y, "clamped alike: {v}");
        }
        // One without the other: padding_y doesn't follow padding.
        std::fs::write(&path, "[window]\npadding = 12.0\n").unwrap();
        let w = load(&path).window;
        assert_eq!((w.padding, w.padding_y), (12.0, 0.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_themes_parse_and_match_loosely() {
        for (name, text) in BUILTIN_THEMES {
            let t = parse_ghostty_theme(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_ne!(t.bg, t.fg, "{name}");
        }
        // One theme, every spelling.
        let want = preset_theme("Tokyo Night").unwrap();
        for spelling in [
            "tokyo-night",
            "TokyoNight",
            "tokyo_night",
            "TOKYO NIGHT",
            "tokyo",
        ] {
            assert_eq!(preset_theme(spelling).unwrap().bg, want.bg, "{spelling}");
        }
        assert_eq!(want.bg, [0x1a, 0x1b, 0x26]);
        // A family word means its headline variant.
        assert_eq!(
            preset_theme("monokai").unwrap().bg,
            preset_theme("Monokai Pro").unwrap().bg
        );
        assert_eq!(
            preset_theme("one-dark").unwrap().bg,
            preset_theme("one_dark").unwrap().bg
        );
        assert!(preset_theme("no such theme").is_none());
        // The picker leads with the built-ins, in the order written.
        let names = theme_names();
        assert_eq!(&names[..3], &["ply", "dracula", "one_dark"]);
        assert_eq!(names[3], "Tokyo Night");
        assert!(names.iter().any(|n| n == "Catppuccin Mocha"));
        let mut keys: Vec<String> = names.iter().map(|n| theme_key(n)).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), names.len(), "a theme listed twice");
    }

    #[test]
    fn line_height_follows_size_unless_set() {
        let d = std::env::temp_dir().join(format!("ply-cfg-lh-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.toml");
        std::fs::write(&path, "[font]\nsize = 16\n").unwrap();
        let cfg = load(&path);
        assert_eq!(cfg.font.size, 16.0);
        assert_eq!(cfg.font.line_height, 20.5);
        std::fs::write(&path, "[font]\nsize = 16\nline_height = 24\n").unwrap();
        assert_eq!(load(&path).font.line_height, 24.0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn saving_a_choice_keeps_the_rest_of_the_file() {
        let d = std::env::temp_dir().join(format!("ply-cfg-save-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.toml");
        std::fs::write(
            &path,
            "# my config\n[font]\nsize = 14.0 # points\nline_height = 18.0\n\n[theme]\n# the look\npreset = \"dracula\"\nbg_opacity = 0.85\n\n[window]\nblur = 20\n",
        )
        .unwrap();

        save_theme_preset(&path, "Tokyo Night").unwrap();
        save_font_family(&path, "JetBrains Mono").unwrap();
        save_font_size(&path, 16.0).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my config"), "{text}");
        assert!(text.contains("# the look"), "{text}");
        assert!(text.contains("# points"), "{text}");
        assert!(text.contains("blur = 20"), "{text}");
        assert!(!text.contains("dracula"), "{text}");
        let cfg = load(&path);
        assert_eq!(cfg.theme.bg, [0x1a, 0x1b, 0x26]);
        assert_eq!(cfg.theme.bg_opacity, 0.85);
        assert_eq!(cfg.font.family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(cfg.font.size, 16.0);
        // The hand-set line height scaled with the size.
        assert_eq!(cfg.font.line_height, 20.5);
        assert!(!d.join("config.toml.tmp").exists());

        // No file at all: one is made with just the choice.
        let fresh = d.join("sub").join("config.toml");
        save_theme_preset(&fresh, "Nord").unwrap();
        assert_eq!(load(&fresh).theme.bg, [0x2e, 0x34, 0x40]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn notify_defaults_parse_and_the_palette_switch_saves() {
        assert_eq!(
            Config::default().notify,
            Notify {
                enabled: true,
                min_seconds: 10,
                quiet_seconds: 5,
                desktop: true,
                sound: false,
                toast: ToastMode::Stay,
            }
        );
        let d = std::env::temp_dir().join(format!("ply-cfg-notify-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.toml");
        std::fs::write(
            &path,
            "[notify]\nmin_seconds = 30 # long ones\nquiet_seconds = 0\nsound = true\n",
        )
        .unwrap();
        let n = load(&path).notify;
        assert_eq!(
            (
                n.enabled,
                n.min_seconds,
                n.quiet_seconds,
                n.desktop,
                n.sound
            ),
            (true, 30, 0, true, true)
        );
        save_notify_enabled(&path, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# long ones"), "{text}");
        let n = load(&path).notify;
        assert_eq!((n.enabled, n.min_seconds, n.quiet_seconds), (false, 30, 0));
        assert!(!n.notices(), "off is off, toasts too");
        save_notify_enabled(&path, true).unwrap();
        assert!(load(&path).notify.enabled);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// `toast` is one key: "stay" (the default), a number of seconds, or
    /// "off"; anything else is the default. Off with the desktop off
    /// means no notice goes to a window at all.
    #[test]
    fn the_toast_setting_is_stay_a_number_or_off() {
        let d = std::env::temp_dir().join(format!("ply-cfg-toast-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.toml");
        let toast = |line: &str| {
            std::fs::write(&path, format!("[notify]\n{line}\n")).unwrap();
            load(&path).notify.toast
        };
        assert_eq!(toast(""), ToastMode::Stay);
        assert_eq!(toast("toast = \"stay\""), ToastMode::Stay);
        assert_eq!(toast("toast = \"Off\""), ToastMode::Off);
        assert_eq!(toast("toast = 8"), ToastMode::Seconds(8));
        for bad in [
            "toast = 0",
            "toast = -3",
            "toast = \"later\"",
            "toast = true",
        ] {
            assert_eq!(toast(bad), ToastMode::Stay, "{bad}");
        }
        let mut n = Notify::default();
        assert!(n.notices());
        n.desktop = false;
        assert!(n.notices(), "toasts still want them");
        n.toast = ToastMode::Off;
        assert!(!n.notices());
        n.desktop = true;
        assert!(n.notices());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
