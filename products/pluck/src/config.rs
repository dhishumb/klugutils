use std::collections::BTreeMap;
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
    /// Panel width in points (360–1200).
    pub panel_width: u32,
    /// Most list rows the panel shows before it scrolls (3–20); with
    /// fewer matches it shrinks to fit them.
    pub panel_rows: usize,
    pub history_size: usize,
    pub capture_paused: bool,
    pub autostart: bool,
    pub persist_history: bool,
    pub skip_sensitive_clipboard: bool,
    pub toggle_hotkey: String,
    /// Global chord for the launcher: the panel's root, which lists the
    /// sources (Clipboard, Processes, …). `toggle_hotkey` opens the
    /// clipboard directly.
    pub menu_hotkey: String,
    /// Opens the panel straight into Processes.
    pub processes_hotkey: String,
    /// Opens the panel as a blank note (the note editor).
    pub notes_hotkey: String,
    /// Opens the panel straight into the Tatami source. Empty (the
    /// default) means off, and a blank value stays blank: Tatami owns
    /// `Alt+o` until its own overview binding is removed.
    pub tatami_hotkey: String,
    /// Opens the panel straight into the Containers source. Empty (the
    /// default) means off, and a blank value stays blank.
    pub containers_hotkey: String,
    /// Opens the panel straight into the Kludge source. Empty (the
    /// default) means off, and a blank value stays blank.
    pub kludge_hotkey: String,
    /// The Kludge profile the Cloud menu passes as `--profile`; empty
    /// (the default) follows Kludge's own `[profiles] active`. Picked in
    /// the panel (Kludge › Profile) or set here.
    pub kludge_profile: String,
    /// Opens the panel straight into the HTTP source (3.18.0). Empty (the
    /// default) means off, and a blank value stays blank.
    pub http_hotkey: String,
    /// The Kludge profile HTTP passes as `--profile` (3.18.0, picked at
    /// HTTP › Profile); empty follows Kludge's `[profiles] active`. A
    /// config from before 3.18.0 has none: it starts as `kludge_profile`.
    pub http_profile: String,
    /// The runprovider request HTTP's Providers sends (3.18.0), by
    /// profile (`""`: Kludge's active one), when there is more than one.
    pub http_runprovider: BTreeMap<String, String>,
    /// Opens the panel straight into the Issei source (3.12.0). Empty (the
    /// default) means off, and a blank value stays blank.
    pub issei_hotkey: String,
    /// The PATH an Issei launch gets (`a:b:c`). Empty (the default): the
    /// usual tool directories that exist (`~/.local/bin`, `~/.cargo/bin`,
    /// nvm's node, Homebrew, `/usr/local/bin`) before the daemon's own,
    /// which under launchd is only `/usr/bin:/bin:/usr/sbin:/sbin`.
    pub issei_path: String,
    /// Artifactory's base URL (3.15.0), e.g. `artifactory.example.com` or
    /// `https://artifactory.example.com/artifactory`; empty: the
    /// Artifactory source says to set it. `https://` is added when it
    /// names no scheme (3.17.4), a trailing `/` dropped; `/artifactory`
    /// is never added here (the source asks the server, `api::resolve`).
    pub artifactory_url: String,
    /// The repositories the Artifactory source looks in (3.17.4): the
    /// repository keys files were deleted from (`pypi-prereleases-local`),
    /// a comma-separated list for more than one; only
    /// `auto-trashcan/<repo>/` is read. Empty: the whole trash can.
    pub artifactory_repo: String,
    /// The package-name prefixes the Artifactory source lists from the
    /// trash can (`xxx-xxxxxxx-`; Settings calls them Package prefixes); a
    /// comma-separated list for more than one. `-`, `_` and `.` count as
    /// the same, case is ignored.
    pub artifactory_alias: String,
    /// Opens the panel straight into the Artifactory source. Empty (the
    /// default) means off, and a blank value stays blank.
    pub artifactory_hotkey: String,
    /// Opens the panel straight into Keys (3.51.0): every installed
    /// product's keys, searched. Empty (the default) means off, and a
    /// blank value stays blank.
    pub keys_hotkey: String,
    /// Where a run went last (3.16.0), by what it was for: `issei:<slug>`,
    /// `issei-profile:<name>`, `issei:open`, `kludge:<root>` (`kludge:`
    /// for Open Kludge) → `ply:<session>` or `here`. The picker highlights
    /// it, so Enter twice runs it there again. Written by the panel.
    pub run_places: BTreeMap<String, String>,
    /// The env on each Run row of Issei (3.24.0), by what it is for:
    /// `issei:<slug>`, `issei-profile:<name>` → `local`, `dev`, `qa` or
    /// `prod`. Left and Right on the row change it. None: `local` (a
    /// profile: its own env). Written by the panel.
    pub run_envs: BTreeMap<String, String>,
    /// The apps a debug launch debugs (3.25.0), by Run row (the
    /// `run_envs` keys) → app ids as Issei plans them; the others run.
    /// None for a row: every app with a debugger. Written by the panel
    /// (the debug chooser's Space).
    pub debug_apps: BTreeMap<String, Vec<String>>,
    /// What Debug attaches from (3.47.0): `auto` (the default: Kludge,
    /// unless Issei's `editor-command` names another editor, which is
    /// then told where to attach and Kludge is not opened), `kludge`
    /// (always Kludge; Issei is not asked) or `editor` (never Kludge).
    /// Anything else is `auto`.
    pub debug_editor: String,
    /// The collection the Import curl form (3.11.0) last imported into:
    /// what it offers next time. Empty: none yet (the form asks). Before
    /// 3.18.0 `kludge_import_collection`, which still loads.
    pub http_import_collection: String,
    /// The Containers source lists stopped containers too (`Ctrl+a` in
    /// the panel flips it; it sticks across opens and restarts).
    pub containers_show_all: bool,
    /// The note editor wraps long lines (3.19.0; `Ctrl+Shift+w` in the
    /// editor flips it, for every note). Off: a line runs on and the body
    /// scrolls sideways.
    pub note_wrap: bool,
    /// Where a container's shell, logs or the Podman machine's ssh open:
    /// `auto` (the first installed of Plyterm, Ghostty, kitty, Terminal),
    /// `plyterm`, `ghostty`, `kitty` or `terminal`.
    pub terminal: String,
    /// Global "copy" chord: sends the OS copy keystroke (⌘c / Ctrl+c) to
    /// the frontmost app so the whole workflow stays on Control.
    pub copy_hotkey: String,
    /// Modifier(s) for the slot hotkeys: `<slot_modifier>+1` … `+9`.
    pub slot_modifier: String,
    /// Clipboard payloads larger than this (in bytes) are not captured.
    /// Bounds memory: history is `history_size × max_entry_bytes` at worst.
    pub max_entry_bytes: usize,
    /// Clipboard images whose PNG encoding is larger than this (in bytes)
    /// are not captured. Image bytes live encrypted in `blobs/<id>.png`.
    pub max_image_bytes: usize,
    /// Selecting an item (Enter / click / slot hotkey) also sends the OS
    /// paste keystroke into the previous app. On by default. On macOS the
    /// keystroke needs the Accessibility grant; without it the item goes
    /// to the clipboard, focus returns to your app, and the panel footer
    /// says to press ⌘v.
    pub paste_on_select: bool,
    /// Drop line breaks at the start and end of a clip. A whole-line
    /// terminal selection otherwise carries a newline that pastes as an
    /// extra Enter. Applied at capture and again when an item is selected
    /// (so older history benefits too). Inner lines are untouched.
    pub trim_newlines: bool,
    /// Path last registered as the login item, so `autostart::sync_on_startup`
    /// can re-register when the binary moves (e.g. ~/.cargo/bin → /Applications).
    pub autostart_path: String,
    /// Opens the panel straight into Browser (3.22.0), on its first
    /// search row. 3.35.0: `SHORTCUT_DEFAULTS`' chord by default (a config
    /// that had it empty gets it once, `seen_shortcuts_335`); a blank
    /// value is off.
    pub browser_hotkey: String,
    /// Opens the panel straight into Passwords (3.35.0), when `yoink` is
    /// found. `SHORTCUT_DEFAULTS`' chord by default; a blank value is off.
    pub passwords_hotkey: String,
    /// The main menu's jump keys (3.35.0, `sources::root::JUMPS`): a
    /// jump's name → the letter that opens it, for the ones changed from
    /// the table's. One letter or digit each.
    pub jump_keys: BTreeMap<String, String>,
    /// 3.35.0's shortcut defaults were filled into this config's empty
    /// `browser_hotkey`, `http_hotkey` and `passwords_hotkey`, once.
    /// Missing (a config from before): false, so the step runs.
    #[serde(default)]
    pub seen_shortcuts_335: bool,
    /// The Browser's search engines (3.22.0): a `Search <name>…` row each,
    /// and a `Search <name>: <query>` row at the root. Each `url` is an
    /// `https://` template with `{}` once, where the query goes
    /// (percent-encoded by Pluck, `sources::browser::search_url`).
    pub browser_engines: Vec<Engine>,
    /// What Enter on a Google search row does (3.41.0): `text` (the
    /// default) shows the results and Google's AI Overview as text in the
    /// panel, read by Ermine out of sight (`sources::browser::text`);
    /// `page` opens the results page in Ermine, as before. Anything else
    /// is `text`.
    pub browser_search: String,
    /// The Jira address the Browser opens a typed key or `@person` at
    /// (3.26.0: `https://jira.work.example`). Empty (the default) means
    /// Issei's `jira-url`, read once per run.
    pub browser_jira: String,
    /// The GitHub host Browser › Pull requests asks (3.28.0:
    /// `github.work.example`). Empty (the default) means Ermine's
    /// `~/.ermine/extras.toml` `[github] host`, else `github.com`.
    pub browser_github_host: String,
    /// Where Pull requests › My repos looks for clones (3.28.0, `~` for
    /// home). Empty (the default) means extras.toml's `[repos] roots`,
    /// else `~/source`.
    pub browser_repo_roots: Vec<String>,
    /// The orgs Pull requests › Orgs lists (3.28.0). Empty: that row says
    /// to set them.
    pub browser_pr_orgs: Vec<String>,
    /// Repos' recent list (3.29.0): the last repositories browsed,
    /// `owner/repo`, newest first, at most 10. Written by the panel
    /// (Ctrl+Backspace on a row forgets it).
    pub repos_recent: Vec<String>,
    /// The folder Repos last saved into (3.29.0, `~` for home): one of
    /// the save form's choices. Written by the panel.
    pub repos_last_dest: String,
    /// The root said once (3.22.0) that the menu is grouped now.
    pub seen_menu_322: bool,
    /// The expanded viewer's size (3.22.0) as fractions of the visible
    /// frame of the screen the panel is on (0.3–1.0), clamped to at least
    /// the compact panel and at most 1400 × 1000 pt.
    pub viewer_width: Frac,
    pub viewer_height: Frac,
    /// Per kind of reading view (`json`, `code`, `run`, `ask`, `preview`,
    /// `text`, `detail`, `edit`): whether it opens expanded. Missing:
    /// `EXPANDED_KINDS` only (3.25.3; every kind before).
    /// `Ctrl+Shift+m` in the view flips and saves it.
    pub viewer_expand: BTreeMap<String, bool>,
}

/// 3.35.0's global shortcuts (plan `docs/plans/yoink-2.0.md`, Design
/// 9b). The plan asked for Ctrl+Shift+b, Ctrl+Shift+k and Ctrl+Shift+h,
/// "unless they clash"; all three do: Ply's default keymap aliases every
/// `cmd+<key>` to `ctrl+shift+<key>` (`ctrl_shift_alias = true`: b
/// borders, k focus up, h focus left), and Ctrl+Shift+h is Pluck's own
/// `TUCK_KEY`. The only Ctrl+Shift letters free in Ply, Ermine, Tatami
/// and Pluck's panel are a and y: Browser takes a (next to b), Passwords
/// y (Yoink), and HTTP has none left, so it stays off until the user
/// picks one.
#[cfg(not(target_os = "linux"))]
pub const SHORTCUT_BROWSER: &str = "Ctrl+Shift+a";
#[cfg(not(target_os = "linux"))]
pub const SHORTCUT_PASSWORDS: &str = "Ctrl+Shift+y";
pub const SHORTCUT_HTTP: &str = "";

/// The global shortcuts' defaults on macOS (and Windows): Control and
/// Shift, as since 2.3.0.
#[cfg(not(target_os = "linux"))]
pub mod keys {
    pub const TOGGLE: &str = "Ctrl+Shift+v";
    pub const MENU: &str = "Ctrl+Shift+Space";
    pub const PROCESSES: &str = "Ctrl+Shift+p";
    pub const NOTES: &str = "Ctrl+Shift+n";
    pub const COPY: &str = "Ctrl+Shift+c";
    pub const SLOT: &str = "Ctrl+Shift";
}

/// Linux (3.38.0, plan `docs/plans/linux-wave-1.md`, Design 6): on Super.
/// An X11 grab takes the chord from every other program, and the others
/// are taken: Alt is dwm's MODKEY, Ctrl+Shift+c and v are the terminals'
/// copy and paste (st, alacritty, kitty, Ply), and Ply's Linux keymap
/// mirrors each of its Super+letter chords onto Ctrl+Shift+letter
/// (`ctrl_shift_alias`). Ply binds Super with every letter but a, c, m,
/// q, v and y, Super+1…9 (tabs) and Super+Shift with p and the arrows,
/// so: Super+v the clipboard, Super+Space the main menu, Super+y
/// Passwords, Super+a Browser, Super+c copy, Super+Shift+n a note
/// (Super+n is Ply's focus next), Super+Shift+k Processes (Super+p and
/// Super+Shift+p are Ply's) and Super+Shift+1…9 the slots.
#[cfg(target_os = "linux")]
pub mod keys {
    pub const TOGGLE: &str = "Super+v";
    pub const MENU: &str = "Super+Space";
    pub const PROCESSES: &str = "Super+Shift+k";
    pub const NOTES: &str = "Super+Shift+n";
    pub const COPY: &str = "Super+c";
    pub const SLOT: &str = "Super+Shift";
}
#[cfg(target_os = "linux")]
pub const SHORTCUT_BROWSER: &str = "Super+a";
#[cfg(target_os = "linux")]
pub const SHORTCUT_PASSWORDS: &str = "Super+y";

/// The reading views that open expanded until `Ctrl+Shift+m` says
/// otherwise (3.25.3): code search's, a code hit's lines (`code`) and the
/// hit list with its preview (`preview`). "the pane that opens for
/// response is really large. i think it might be too large for most
/// things that require pluck. code search yes but rest of them its too
/// much" (the user): `ask`, `run`, `json`, `text`, `detail` and `edit`
/// open compact.
pub const EXPANDED_KINDS: [&str; 2] = ["code", "preview"];

/// `browser_search`'s values (3.41.0): text results in the panel, or the
/// results page in Ermine.
pub const BROWSER_SEARCH_TEXT: &str = "text";
pub const BROWSER_SEARCH_PAGE: &str = "page";

/// A search engine of the Browser entry (3.22.0): its row's name and its
/// URL template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Engine {
    pub name: String,
    pub url: String,
}

impl Engine {
    pub fn google() -> Engine {
        Engine {
            name: "Google".into(),
            url: "https://www.google.com/search?q={}".into(),
        }
    }
}

/// A fraction kept in config.json as a plain number (`0.72`). Compared by
/// its bits, so `Config` stays `Eq`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Frac(pub f32);

impl PartialEq for Frac {
    fn eq(&self, other: &Frac) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Frac {}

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
            panel_width: 640,
            panel_rows: 8,
            history_size: 100,
            capture_paused: false,
            autostart: false,
            persist_history: true,
            skip_sensitive_clipboard: true,
            toggle_hotkey: keys::TOGGLE.into(),
            menu_hotkey: keys::MENU.into(),
            processes_hotkey: keys::PROCESSES.into(),
            notes_hotkey: keys::NOTES.into(),
            tatami_hotkey: String::new(),
            containers_hotkey: String::new(),
            kludge_hotkey: String::new(),
            kludge_profile: String::new(),
            http_hotkey: SHORTCUT_HTTP.into(),
            http_profile: String::new(),
            http_runprovider: BTreeMap::new(),
            http_import_collection: String::new(),
            run_places: BTreeMap::new(),
            run_envs: BTreeMap::new(),
            debug_apps: BTreeMap::new(),
            debug_editor: "kludge".into(),
            issei_hotkey: String::new(),
            issei_path: String::new(),
            artifactory_url: String::new(),
            artifactory_repo: String::new(),
            artifactory_alias: String::new(),
            artifactory_hotkey: String::new(),
            keys_hotkey: String::new(),
            containers_show_all: false,
            note_wrap: true,
            terminal: "auto".into(),
            copy_hotkey: keys::COPY.into(),
            slot_modifier: keys::SLOT.into(),
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            max_image_bytes: DEFAULT_MAX_IMAGE_BYTES,
            paste_on_select: true,
            trim_newlines: true,
            autostart_path: String::new(),
            browser_hotkey: SHORTCUT_BROWSER.into(),
            passwords_hotkey: SHORTCUT_PASSWORDS.into(),
            jump_keys: BTreeMap::new(),
            // A new config has the defaults already.
            seen_shortcuts_335: true,
            browser_engines: vec![Engine::google()],
            browser_search: BROWSER_SEARCH_TEXT.into(),
            browser_jira: String::new(),
            browser_github_host: String::new(),
            browser_repo_roots: Vec::new(),
            browser_pr_orgs: Vec::new(),
            repos_recent: Vec::new(),
            repos_last_dest: String::new(),
            seen_menu_322: false,
            viewer_width: Frac(0.72),
            viewer_height: Frac(0.78),
            viewer_expand: BTreeMap::new(),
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

/// Whether `init` has run in this process (the CLI never loads the config
/// unless a command needs it).
pub fn is_initialized() -> bool {
    STATE.get().is_some()
}

/// The `config.json` keys whose values differ between `old` and `new`
/// (sorted), for the daemon's `Reload` log line.
pub fn changed_fields(old: &Config, new: &Config) -> Vec<String> {
    let (Ok(serde_json::Value::Object(a)), Ok(serde_json::Value::Object(b))) =
        (serde_json::to_value(old), serde_json::to_value(new))
    else {
        return Vec::new();
    };
    a.iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect()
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
            say!("config reload: config.json unreadable; keeping the current config");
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
        say!("config save failed: {e}");
    }
}

/// `update`, when the config is loaded (the daemon); nothing otherwise
/// (a unit test's panel has none, and never writes `config.json`).
pub fn try_update<F: FnOnce(&mut Config)>(f: F) {
    if STATE.get().is_some() {
        update(f);
    }
}

pub const FILE: &str = "config.json";

pub fn path() -> Option<PathBuf> {
    crate::paths::file(FILE)
}

/// What config.json says now, for a client that must not create or
/// rewrite it (`pluck menu` sizing its request); defaults when it is
/// missing or unreadable.
pub fn peek() -> Config {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| parse(&s))
        .map(|(c, _)| c)
        .unwrap_or_default()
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
    load_from(&path()?)
}

/// Keys earlier versions wrote that no longer mean anything: the corner
/// popup's size and margins (2.8.0: `panel_width` / `panel_rows`) and the
/// quit hotkey (2.8.0: quitting is Settings → Quit or `Quit` over IPC);
/// 3.18.0's `kludge_import_collection` (`MOVED` carries it over).
const LEGACY_KEYS: [&str; 6] = [
    "popup_width",
    "popup_height",
    "margin_top",
    "margin_right",
    "quit_hotkey",
    "kludge_import_collection",
];

/// Keys 3.18.0 gave HTTP (the new key ← the old one it starts from when
/// the file has no new key yet): what was Kludge's follows HTTP.
const MOVED: [(&str, &str); 2] = [
    ("http_profile", "kludge_profile"),
    ("http_import_collection", "kludge_import_collection"),
];

/// Parse a config.json body: the sanitized config, and whether the file
/// should be rewritten (values were clamped or migrated, or it still
/// holds keys this version dropped).
pub(crate) fn parse(s: &str) -> Option<(Config, bool)> {
    let mut raw: serde_json::Value = serde_json::from_str(s).ok()?;
    let stale = raw
        .as_object()
        .is_some_and(|o| LEGACY_KEYS.iter().any(|k| o.contains_key(*k)));
    let mut moved = false;
    if let Some(o) = raw.as_object_mut() {
        for (new, old) in MOVED {
            if !o.contains_key(new)
                && let Some(v) = o.get(old).cloned()
            {
                o.insert(new.to_string(), v);
                moved = true;
            }
        }
    }
    let mut cfg: Config = serde_json::from_value(raw).ok()?;
    let as_loaded = cfg.clone();
    cfg.sanitize();
    let rewrite = stale || moved || cfg != as_loaded;
    Some((cfg, rewrite))
}

fn load_from(p: &std::path::Path) -> Option<Config> {
    let s = std::fs::read_to_string(p).ok()?;
    let (cfg, rewrite) = parse(&s)?;
    if rewrite {
        // Clamped or migrated values, or dropped keys: write it back so
        // config.json shows what is actually in effect.
        say!("config.json rewritten (sanitized / legacy keys dropped)");
        let _ = save_to(p, &cfg);
    }
    Some(cfg)
}

impl Config {
    /// Whether a reading view of `kind` opens expanded: the user's choice
    /// for it (`viewer_expand`), else `EXPANDED_KINDS`.
    pub fn expands(&self, kind: &str) -> bool {
        self.viewer_expand
            .get(kind)
            .copied()
            .unwrap_or(EXPANDED_KINDS.contains(&kind))
    }

    /// Clamp hand-edited values into the ranges the Settings panel enforces,
    /// so a `history_size` of 0 or a 4 GB `max_entry_bytes` can't slip in
    /// through config.json.
    pub fn sanitize(&mut self) {
        self.history_size = self.history_size.clamp(1, 1000);
        self.max_entry_bytes = self.max_entry_bytes.clamp(1024, 64 * 1024 * 1024);
        self.max_image_bytes = self.max_image_bytes.clamp(64 * 1024, 256 * 1024 * 1024);
        self.panel_width = self.panel_width.clamp(360, 1200);
        self.panel_rows = self.panel_rows.clamp(3, 20);
        let d = Config::default();
        // Every former default (1.x ⌘⇧, the brief 2.2.x Alt chords, the
        // 2.2.2 ⌘⇧ spelling) moves to the current one; a custom chord the
        // user typed is kept. 2.3.0 switched to Control so the app stops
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
        if self.menu_hotkey.trim().is_empty() {
            self.menu_hotkey = d.menu_hotkey;
        }
        if self.processes_hotkey.trim().is_empty() {
            self.processes_hotkey = d.processes_hotkey;
        }
        if self.notes_hotkey.trim().is_empty() {
            self.notes_hotkey = d.notes_hotkey;
        }
        self.kludge_profile = self.kludge_profile.trim().to_string();
        self.http_profile = self.http_profile.trim().to_string();
        self.http_import_collection = self.http_import_collection.trim().to_string();
        self.issei_path = self.issei_path.trim().to_string();
        let de = self.debug_editor.trim().to_lowercase();
        self.debug_editor = if crate::sources::issei::editor::CONFIG_VALUES.contains(&de.as_str()) {
            de
        } else {
            d.debug_editor
        };
        self.artifactory_url =
            crate::sources::artifactory::api::normalize_base(&self.artifactory_url);
        self.artifactory_repo = self.artifactory_repo.trim().to_string();
        self.artifactory_alias = self.artifactory_alias.trim().to_string();
        let term = self.terminal.trim().to_lowercase();
        self.terminal = if crate::terminal::CONFIG_VALUES.contains(&term.as_str()) {
            term
        } else {
            d.terminal
        };
        let m = self.slot_modifier.trim();
        if m.is_empty() || ["Alt", "CmdOrCtrl+Alt", "CmdOrCtrl+Shift"].contains(&m) {
            self.slot_modifier = d.slot_modifier;
        }
        // An engine the Browser could not use (not `https://`, `{}` not
        // there exactly once) is dropped, with a log line.
        self.browser_engines.retain(|e| {
            let ok = crate::sources::browser::check_template(&e.url).is_ok()
                && !e.name.trim().is_empty();
            if !ok {
                say!(
                    "browser_engines: {} dropped (not an https:// template with {{}} once)",
                    e.name
                );
            }
            ok
        });
        for e in &mut self.browser_engines {
            e.name = e.name.trim().to_string();
        }
        // 3.41.0: `text` or `page`; anything else is the default.
        let search = self.browser_search.trim().to_lowercase();
        self.browser_search = if search == BROWSER_SEARCH_PAGE {
            search
        } else {
            BROWSER_SEARCH_TEXT.into()
        };
        // A Jira address the Browser could not open: dropped (Issei's is
        // used then), with a log line.
        self.browser_jira = match crate::sources::browser::jira_address(&self.browser_jira) {
            Ok(a) => a,
            Err(why) => {
                say!("browser_jira dropped ({why}); Issei's jira-url is used");
                String::new()
            }
        };
        // 3.28.0: a GitHub host Pull requests could not ask is dropped
        // (extras.toml's is used then); roots and orgs trimmed, each once.
        self.browser_github_host =
            match crate::sources::github::clean_host(&self.browser_github_host) {
                Ok(h) => h,
                Err(why) => {
                    say!("browser_github_host dropped ({why}); extras.toml's is used");
                    String::new()
                }
            };
        self.browser_repo_roots = crate::sources::github::each_once(&self.browser_repo_roots);
        self.browser_pr_orgs = crate::sources::github::each_once(&self.browser_pr_orgs);
        let frac = |f: Frac, d: Frac| {
            if f.0.is_finite() {
                Frac(f.0.clamp(0.3, 1.0))
            } else {
                d
            }
        };
        self.viewer_width = frac(self.viewer_width, d.viewer_width);
        self.viewer_height = frac(self.viewer_height, d.viewer_height);
        // 3.35.0: a jump key that names no jump, or is not one letter or
        // digit, is dropped, with a log line.
        self.jump_keys.retain(|name, v| {
            let known = crate::sources::root::JUMPS.iter().any(|j| j.name == name);
            let ok = known && crate::sources::root::jump_letter(v).is_some();
            if !ok {
                say!("jump_keys: {name} = {v:?} dropped (not a jump, or not one letter)");
            }
            ok
        });
        for v in self.jump_keys.values_mut() {
            if let Some(c) = crate::sources::root::jump_letter(v) {
                *v = c.to_string();
            }
        }
        self.fill_shortcuts_335();
    }

    /// 3.35.0's upgrade step, once (`seen_shortcuts_335`): an empty
    /// `browser_hotkey`, `http_hotkey` or `passwords_hotkey` gets its
    /// default, unless another of this config's shortcuts already uses
    /// that chord. A value the user set is kept; one cleared after the
    /// step stays clear.
    fn fill_shortcuts_335(&mut self) {
        if self.seen_shortcuts_335 {
            return;
        }
        self.seen_shortcuts_335 = true;
        let used: Vec<String> = [
            &self.toggle_hotkey,
            &self.menu_hotkey,
            &self.processes_hotkey,
            &self.notes_hotkey,
            &self.tatami_hotkey,
            &self.containers_hotkey,
            &self.kludge_hotkey,
            &self.http_hotkey,
            &self.issei_hotkey,
            &self.artifactory_hotkey,
            &self.keys_hotkey,
            &self.browser_hotkey,
            &self.passwords_hotkey,
            &self.copy_hotkey,
        ]
        .iter()
        .map(|h| h.trim().to_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
        for (field, default) in [
            (&mut self.browser_hotkey, SHORTCUT_BROWSER),
            (&mut self.http_hotkey, SHORTCUT_HTTP),
            (&mut self.passwords_hotkey, SHORTCUT_PASSWORDS),
        ] {
            if field.trim().is_empty()
                && !default.is_empty()
                && !used.contains(&default.to_lowercase())
            {
                *field = default.to_string();
            }
        }
    }
}

fn save(cfg: &Config) -> std::io::Result<()> {
    let p =
        path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no config dir"))?;
    save_to(&p, cfg)
}

pub(crate) fn save_to(p: &std::path::Path, cfg: &Config) -> std::io::Result<()> {
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = serde_json::to_string_pretty(cfg).expect("config serialize");
    crate::paths::atomic_write(p, s.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every default global shortcut parses as global-hotkey reads it, and
    /// none repeats another. Linux (3.38.0): none on Alt (dwm's MODKEY),
    /// none Ctrl+Shift+c or v (the terminals' copy and paste), all on Super.
    #[test]
    fn the_default_shortcuts_parse_and_never_repeat() {
        use std::str::FromStr;
        let d = Config::default();
        let mut all = vec![
            d.toggle_hotkey.clone(),
            d.menu_hotkey.clone(),
            d.processes_hotkey.clone(),
            d.notes_hotkey.clone(),
            d.copy_hotkey.clone(),
            d.browser_hotkey.clone(),
            d.passwords_hotkey.clone(),
        ];
        all.extend((1..=9).map(|n| format!("{}+{n}", d.slot_modifier)));
        let mut seen = std::collections::BTreeSet::new();
        for a in &all {
            global_hotkey::hotkey::HotKey::from_str(a).unwrap_or_else(|e| panic!("{a}: {e}"));
            assert!(seen.insert(a.to_lowercase()), "{a} twice");
            if cfg!(target_os = "linux") {
                let l = a.to_lowercase();
                assert!(l.starts_with("super+"), "{a}");
                assert!(!l.contains("alt"), "{a}");
                assert!(
                    !["ctrl+shift+c", "ctrl+shift+v"].contains(&l.as_str()),
                    "{a}"
                );
            }
        }
    }

    #[test]
    fn defaults_paste_on_select_and_size_the_panel() {
        let d = Config::default();
        assert!(d.paste_on_select);
        assert_eq!((d.panel_width, d.panel_rows), (640, 8));
        let mut s = d.clone();
        s.sanitize();
        assert_eq!(s, d, "defaults are already sane");
    }

    #[test]
    fn changed_fields_names_what_moved() {
        let a = Config::default();
        let b = Config {
            panel_width: 800,
            theme: Theme::Custom,
            ..a.clone()
        };
        let mut got = changed_fields(&a, &b);
        got.sort();
        assert_eq!(got, ["panel_width", "theme"]);
        assert!(changed_fields(&a, &a).is_empty());
    }

    #[test]
    fn a_config_without_menu_hotkey_gets_the_default() {
        let (cfg, _) =
            parse(r#"{"toggle_hotkey": "Ctrl+Shift+v", "copy_hotkey": "Alt+c"}"#).expect("parses");
        assert_eq!(cfg.menu_hotkey, keys::MENU);
        assert_eq!(cfg.processes_hotkey, keys::PROCESSES);
        assert_eq!(cfg.notes_hotkey, keys::NOTES, "missing → default");
        assert_eq!(cfg.copy_hotkey, "Alt+c", "the others are kept");
        let (blank, _) = parse(r#"{"menu_hotkey": "  "}"#).unwrap();
        assert_eq!(blank.menu_hotkey, keys::MENU, "blank → default");
        let (blank, _) = parse(r#"{"notes_hotkey": ""}"#).unwrap();
        assert_eq!(blank.notes_hotkey, keys::NOTES, "blank → default");
        // The Tatami hotkey is off unless set, and blank stays blank.
        assert_eq!(cfg.tatami_hotkey, "", "missing → off");
        let (blank, _) = parse(r#"{"tatami_hotkey": "  "}"#).unwrap();
        assert_eq!(blank.tatami_hotkey.trim(), "", "blank → still off");
        let (set, _) = parse(r#"{"tatami_hotkey": "Alt+o"}"#).unwrap();
        assert_eq!(set.tatami_hotkey, "Alt+o");
    }

    /// 3.51.0: Show Keys is off until set, kept when set.
    #[test]
    fn the_keys_hotkey_is_off_by_default() {
        assert_eq!(Config::default().keys_hotkey, "");
        let (cfg, rewrite) =
            parse(r#"{"seen_shortcuts_335": true, "toggle_hotkey": "Ctrl+Shift+v"}"#).unwrap();
        assert_eq!(cfg.keys_hotkey, "", "missing → off");
        assert!(!rewrite);
        let (set, _) =
            parse(r#"{"seen_shortcuts_335": true, "keys_hotkey": "Ctrl+Shift+k"}"#).unwrap();
        assert_eq!(set.keys_hotkey, "Ctrl+Shift+k");
    }

    #[test]
    fn containers_settings_default_and_sanitize() {
        let (cfg, rewrite) =
            parse(r#"{"seen_shortcuts_335": true, "toggle_hotkey": "Ctrl+Shift+v"}"#).unwrap();
        assert_eq!(cfg.terminal, "auto", "missing → auto");
        assert!(
            !cfg.containers_show_all,
            "running containers only by default"
        );
        assert_eq!(cfg.containers_hotkey, "", "missing → off");
        assert!(!rewrite);
        let (blank, _) =
            parse(r#"{"seen_shortcuts_335": true, "containers_hotkey": "   "}"#).unwrap();
        assert_eq!(blank.containers_hotkey.trim(), "", "blank → still off");
        let (set, _) = parse(r#"{"seen_shortcuts_335": true, "containers_hotkey": "Ctrl+Shift+d", "containers_show_all": true, "terminal": "Ghostty"}"#,
        )
        .unwrap();
        assert_eq!(set.containers_hotkey, "Ctrl+Shift+d");
        assert!(set.containers_show_all);
        assert_eq!(set.terminal, "ghostty", "case is normalised");
        let (odd, rewrite) = parse(r#"{"seen_shortcuts_335": true, "terminal": "xterm"}"#).unwrap();
        assert_eq!(odd.terminal, "auto", "unknown → auto");
        assert!(rewrite, "and config.json is rewritten to say so");
    }

    #[test]
    fn the_issei_hotkey_is_off_unless_set_and_its_path_is_built_unless_set() {
        let (cfg, _) = parse("{}").unwrap();
        assert_eq!(cfg.issei_hotkey, "", "missing → off");
        assert_eq!(cfg.issei_path, "", "missing → built from the tool dirs");
        let (set, _) =
            parse(r#"{"issei_hotkey": "Ctrl+Shift+i", "issei_path": " /a/bin:/b "}"#).unwrap();
        assert_eq!(set.issei_hotkey, "Ctrl+Shift+i");
        assert_eq!(set.issei_path, "/a/bin:/b", "trimmed");
    }

    #[test]
    fn debug_editor_is_kludge_unless_auto_or_editor() {
        let (cfg, _) = parse("{}").unwrap();
        assert_eq!(
            cfg.debug_editor, "kludge",
            "missing: Kludge, the prime case"
        );
        for (v, want) in [
            (" Kludge ", "kludge"),
            ("editor", "editor"),
            ("auto", "auto"),
            ("vscode", "kludge"),
            ("", "kludge"),
        ] {
            let (c, _) = parse(&serde_json::json!({ "debug_editor": v }).to_string()).unwrap();
            assert_eq!(c.debug_editor, want, "{v:?}");
        }
    }

    #[test]
    fn the_artifactory_keys_are_empty_unless_set_and_trimmed() {
        let (cfg, rewrite) = parse(r#"{"seen_shortcuts_335": true}"#).unwrap();
        assert_eq!(
            (
                cfg.artifactory_url.as_str(),
                cfg.artifactory_repo.as_str(),
                cfg.artifactory_alias.as_str(),
                cfg.artifactory_hotkey.as_str()
            ),
            ("", "", "", ""),
            "missing → unset, and the hotkey off"
        );
        assert!(!rewrite);
        let (set, rewrite) = parse(r#"{"seen_shortcuts_335": true, "artifactory_url": " https://artifactory.example.com/artifactory/ ",
                "artifactory_repo": " pypi-prereleases-local, pypi-local ",
                "artifactory_alias": " xxx-xxxxxxx-, yyy- ", "artifactory_hotkey": "Ctrl+Shift+a"}"#,
        )
        .unwrap();
        assert_eq!(
            set.artifactory_url,
            "https://artifactory.example.com/artifactory"
        );
        assert_eq!(set.artifactory_repo, "pypi-prereleases-local, pypi-local");
        assert_eq!(set.artifactory_alias, "xxx-xxxxxxx-, yyy-");
        assert_eq!(set.artifactory_hotkey, "Ctrl+Shift+a");
        assert!(rewrite, "trimmed: config.json says what is in effect");
        // Saved and read back, the three keep their values.
        let json = serde_json::to_string(&set).unwrap();
        let (back, rewrite) = parse(&json).unwrap();
        assert_eq!(
            (
                back.artifactory_url.as_str(),
                back.artifactory_repo.as_str(),
                back.artifactory_alias.as_str()
            ),
            (
                "https://artifactory.example.com/artifactory",
                "pypi-prereleases-local, pypi-local",
                "xxx-xxxxxxx-, yyy-"
            )
        );
        assert!(!rewrite, "nothing left to trim");
    }

    #[test]
    fn an_artifactory_host_alone_gets_https_and_keeps_its_path() {
        // As the user typed it: a host only.
        let (cfg, rewrite) = parse(r#"{"seen_shortcuts_335": true, "artifactory_url": "artifactor.xyz.com", "artifactory_repo": "pypi-prereleases-local",
                "artifactory_alias": "xxx-xxxx"}"#,
        )
        .unwrap();
        assert_eq!(cfg.artifactory_url, "https://artifactor.xyz.com");
        assert!(rewrite, "config.json says the https:// in effect");
        // A config from 3.15 (no repository) still loads, unchanged.
        let (old, rewrite) = parse(r#"{"seen_shortcuts_335": true, "artifactory_url": "https://a.example.com/artifactory", "artifactory_alias": "xxx-"}"#,
        )
        .unwrap();
        assert_eq!(old.artifactory_url, "https://a.example.com/artifactory");
        assert_eq!(old.artifactory_repo, "");
        assert_eq!(old.artifactory_alias, "xxx-");
        assert!(!rewrite);
    }

    #[test]
    fn http_keeps_what_was_kludges_and_its_hotkey_is_off_unless_set() {
        // A 3.17 config: HTTP starts from Kludge's profile and the
        // collection the form used last; the file is rewritten with them.
        let (cfg, rewrite) = parse(r#"{"seen_shortcuts_335": true, "kludge_profile": "dev", "kludge_import_collection": "Orders",
                "run_places": {"kludge:": "ply:main"}}"#,
        )
        .unwrap();
        assert_eq!(cfg.http_profile, "dev");
        assert_eq!(cfg.kludge_profile, "dev", "Kludge keeps its own");
        assert_eq!(cfg.http_import_collection, "Orders");
        assert_eq!(
            cfg.run_places.get("kludge:").map(String::as_str),
            Some("ply:main")
        );
        assert_eq!(cfg.http_hotkey, "", "missing → off");
        assert!(cfg.http_runprovider.is_empty());
        assert!(rewrite);
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("kludge_import_collection"));
        // Once HTTP has its own, Kludge's does not move it.
        let (cfg, rewrite) = parse(r#"{"seen_shortcuts_335": true, "kludge_profile": "dev", "http_profile": "", "http_hotkey": "Ctrl+Shift+h",
                "http_runprovider": {"dev": "providers/runprovider"}}"#,
        )
        .unwrap();
        assert_eq!(cfg.http_profile, "", "Kludge's active one, as chosen");
        assert_eq!(cfg.http_hotkey, "Ctrl+Shift+h");
        assert_eq!(
            cfg.http_runprovider.get("dev").map(String::as_str),
            Some("providers/runprovider")
        );
        assert!(!rewrite);
    }

    #[test]
    fn the_kludge_hotkey_is_off_unless_set() {
        let (cfg, rewrite) =
            parse(r#"{"seen_shortcuts_335": true, "toggle_hotkey": "Ctrl+Shift+v"}"#).unwrap();
        assert_eq!(cfg.kludge_hotkey, "", "missing → off");
        assert_eq!(cfg.kludge_profile, "", "missing → Kludge's active profile");
        assert_eq!(cfg.http_import_collection, "", "missing → none yet");
        assert!(!rewrite);
        let (blank, _) = parse(r#"{"seen_shortcuts_335": true, "kludge_hotkey": "  "}"#).unwrap();
        assert_eq!(blank.kludge_hotkey.trim(), "", "blank → still off");
        let (set, _) =
            parse(r#"{"seen_shortcuts_335": true, "kludge_hotkey": "Ctrl+Shift+k", "kludge_profile": " dev "}"#).unwrap();
        assert_eq!(set.kludge_hotkey, "Ctrl+Shift+k");
        assert_eq!(set.kludge_profile, "dev", "trimmed");
        let (last, _) =
            parse(r#"{"seen_shortcuts_335": true, "http_import_collection": " Orders "}"#).unwrap();
        assert_eq!(last.http_import_collection, "Orders", "trimmed");
    }

    /// 3.35.0: a config from before has `browser_hotkey` and
    /// `http_hotkey` as "" and no `passwords_hotkey`: the step fills only
    /// what is empty, once, and never a chord another shortcut has.
    #[test]
    fn the_335_step_fills_only_empty_shortcuts_once() {
        let old = r#"{"browser_hotkey": "", "http_hotkey": "", "kludge_hotkey": "Ctrl+Shift+k"}"#;
        let (cfg, rewrite) = parse(old).unwrap();
        assert!(rewrite, "written back with the defaults");
        assert!(cfg.seen_shortcuts_335);
        assert_eq!(cfg.browser_hotkey, SHORTCUT_BROWSER);
        assert_eq!(cfg.passwords_hotkey, SHORTCUT_PASSWORDS);
        assert_eq!(cfg.http_hotkey, SHORTCUT_HTTP, "no free chord: off");
        // Set ones are kept.
        let (cfg, _) = parse(
            r#"{"browser_hotkey": "Alt+b", "passwords_hotkey": "Alt+p", "http_hotkey": "Alt+h"}"#,
        )
        .unwrap();
        assert_eq!(
            (
                cfg.browser_hotkey.as_str(),
                cfg.passwords_hotkey.as_str(),
                cfg.http_hotkey.as_str()
            ),
            ("Alt+b", "Alt+p", "Alt+h")
        );
        // A chord another shortcut already has is not given again.
        // (Its default in another case: `ctrl+shift+A`, `super+A` on Linux.)
        let taken = SHORTCUT_BROWSER.to_lowercase().replace("+a", "+A");
        let (cfg, _) = parse(&format!(
            r#"{{"browser_hotkey": "", "artifactory_hotkey": "{taken}"}}"#
        ))
        .unwrap();
        assert_eq!(cfg.browser_hotkey, "", "Artifacts has it");
        // Once: cleared after the step, it stays clear, and nothing is
        // rewritten for it.
        let (mut cfg, _) = parse(old).unwrap();
        cfg.browser_hotkey = String::new();
        cfg.passwords_hotkey = String::new();
        let text = serde_json::to_string(&cfg).unwrap();
        let (again, rewrite) = parse(&text).unwrap();
        assert!(!rewrite);
        assert_eq!(
            (
                again.browser_hotkey.as_str(),
                again.passwords_hotkey.as_str()
            ),
            ("", "")
        );
        // A new config: the defaults, the step already done.
        let d = Config::default();
        assert!(d.seen_shortcuts_335);
        assert_eq!(d.browser_hotkey, SHORTCUT_BROWSER);
    }

    #[test]
    fn jump_keys_keep_one_letter_for_a_known_jump() {
        let (cfg, rewrite) =
            parse(r#"{"jump_keys": {"dynamodb": "Y", "nope": "z", "s3": "ss"}}"#).unwrap();
        assert!(rewrite);
        assert_eq!(
            cfg.jump_keys,
            [("dynamodb".to_string(), "y".to_string())].into()
        );
    }

    #[test]
    fn a_3_21_config_loads_with_google_and_the_new_keys_round_trip() {
        // 3.21.0 wrote none of the 3.22.0 keys: they take their defaults
        // and the file is not rewritten for it.
        let (cfg, rewrite) =
            parse(r#"{"toggle_hotkey": "Ctrl+Shift+v", "kludge_hotkey": "Ctrl+Shift+k"}"#).unwrap();
        // 3.35.0: rewritten once, for the shortcut defaults it now has.
        assert!(rewrite);
        assert!(cfg.seen_shortcuts_335);
        assert_eq!(cfg.browser_engines, [Engine::google()], "Google, only");
        assert_eq!(cfg.browser_hotkey, SHORTCUT_BROWSER, "3.35.0's default");
        assert!(!cfg.seen_menu_322);
        assert_eq!(
            (cfg.viewer_width, cfg.viewer_height),
            (Frac(0.72), Frac(0.78))
        );
        assert!(cfg.viewer_expand.is_empty(), "nothing set: the defaults");
        // With them: kept as written, and the same after a save.
        let mut set = cfg.clone();
        set.browser_hotkey = "Ctrl+Shift+b".into();
        set.browser_engines.push(Engine {
            name: "Confluence".into(),
            url: "https://wiki.work.example/dosearchsite.action?queryString={}".into(),
        });
        set.seen_menu_322 = true;
        set.viewer_width = Frac(0.6);
        set.viewer_expand.insert("json".into(), false);
        let text = serde_json::to_string_pretty(&set).unwrap();
        assert!(text.contains("\"viewer_width\": 0.6"), "{text}");
        let (again, rewrite) = parse(&text).unwrap();
        assert_eq!(again, set);
        assert!(!rewrite);
        // A template Pluck could not use is dropped; fractions clamped.
        let (bad, rewrite) = parse(
            r#"{"browser_engines": [{"name": "Plain", "url": "http://x.example/?q={}"},
                {"name": "Two", "url": "https://x.example/{}?q={}"},
                {"name": "Ok", "url": "https://x.example/?q={}"}],
                "viewer_width": 7, "viewer_height": 0.1}"#,
        )
        .unwrap();
        assert!(rewrite);
        let names: Vec<&str> = bad
            .browser_engines
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, ["Ok"]);
        assert_eq!(
            (bad.viewer_width, bad.viewer_height),
            (Frac(1.0), Frac(0.3))
        );
    }

    #[test]
    fn the_3_28_github_keys_default_empty_and_are_cleaned() {
        // 3.27.1 wrote none: empty (extras.toml's, else github.com and
        // ~/source; no orgs), and the file is not rewritten for it.
        let (cfg, rewrite) = parse(r#"{"seen_shortcuts_335": true, "browser_jira": ""}"#).unwrap();
        assert!(!rewrite);
        assert_eq!(cfg.browser_github_host, "");
        assert!(cfg.browser_repo_roots.is_empty() && cfg.browser_pr_orgs.is_empty());
        let (cfg, rewrite) = parse(
            r#"{"seen_shortcuts_335": true, "browser_github_host": " HTTPS://GHE.Work.Example/ ",
                "browser_repo_roots": [" ~/source ", "", "~/My Projects", "~/source"],
                "browser_pr_orgs": ["acme", " acme ", "octo"]}"#,
        )
        .unwrap();
        assert!(rewrite);
        assert_eq!(cfg.browser_github_host, "ghe.work.example");
        assert_eq!(cfg.browser_repo_roots, ["~/source", "~/My Projects"]);
        assert_eq!(cfg.browser_pr_orgs, ["acme", "octo"]);
        // A host Pull requests could not ask: dropped.
        let (cfg, _) =
            parse(r#"{"seen_shortcuts_335": true, "browser_github_host": "github.com/acme"}"#)
                .unwrap();
        assert_eq!(cfg.browser_github_host, "");
    }

    #[test]
    fn browser_search_is_text_unless_it_says_page() {
        assert_eq!(Config::default().browser_search, BROWSER_SEARCH_TEXT);
        let (cfg, _) = parse(r#"{"seen_shortcuts_335": true}"#).unwrap();
        assert_eq!(cfg.browser_search, "text", "a config from before: text");
        let (cfg, _) =
            parse(r#"{"seen_shortcuts_335": true, "browser_search": " Page "}"#).unwrap();
        assert_eq!(cfg.browser_search, "page");
        let (cfg, _) = parse(r#"{"seen_shortcuts_335": true, "browser_search": "lynx"}"#).unwrap();
        assert_eq!(cfg.browser_search, "text");
    }

    #[test]
    fn panel_size_is_clamped() {
        let mut c = Config {
            panel_width: 100,
            panel_rows: 99,
            ..Config::default()
        };
        c.sanitize();
        assert_eq!((c.panel_width, c.panel_rows), (360, 20));
        c.panel_width = 5000;
        c.panel_rows = 0;
        c.sanitize();
        assert_eq!((c.panel_width, c.panel_rows), (1200, 3));
    }

    #[test]
    fn legacy_keys_load_and_are_gone_after_save() {
        let dir = std::env::temp_dir().join(format!("pluck-test-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        std::fs::write(
            &p,
            r#"{
  "popup_width": 460,
  "popup_height": 340,
  "margin_top": 36,
  "margin_right": 8,
  "quit_hotkey": "Ctrl+Shift+q",
  "history_size": 42,
  "paste_on_select": false,
  "toggle_hotkey": "Ctrl+Shift+v"
}"#,
        )
        .unwrap();

        let cfg = load_from(&p).expect("a config with legacy keys still loads");
        assert_eq!(cfg.history_size, 42, "known keys are kept");
        assert!(!cfg.paste_on_select, "an explicit choice is kept");
        assert_eq!(cfg.panel_width, 640, "missing new keys take defaults");

        let saved = std::fs::read_to_string(&p).unwrap();
        for k in LEGACY_KEYS {
            assert!(!saved.contains(k), "{k} still in {saved}");
        }
        assert!(saved.contains("\"panel_rows\""));
        assert!(saved.contains(&format!("\"menu_hotkey\": \"{}\"", keys::MENU)));
        assert!(saved.contains(&format!("\"processes_hotkey\": \"{}\"", keys::PROCESSES)));
        assert!(saved.contains(&format!("\"notes_hotkey\": \"{}\"", keys::NOTES)));
        let (again, rewrite) = parse(&saved).unwrap();
        assert_eq!(again, cfg);
        assert!(!rewrite, "a clean file is not rewritten again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 3.25.3: a fresh config opens only code search expanded; a kind the
    /// user set with Ctrl+Shift+m keeps the user's value, either way, and
    /// a 3.22 config that set some kinds keeps them.
    #[test]
    fn only_code_search_opens_expanded_and_a_kind_set_keeps_its_value() {
        let cfg = Config::default();
        for k in ["json", "run", "text", "detail", "ask", "edit"] {
            assert!(!cfg.expands(k), "{k} opens compact");
        }
        assert!(cfg.expands("code"), "a code hit's lines open expanded");
        assert!(cfg.expands("preview"), "code search's hit list too");
        let (set, rewrite) =
            parse(r#"{"seen_shortcuts_335": true, "viewer_expand": {"json": true, "code": false, "run": true}}"#).unwrap();
        assert!(!rewrite);
        assert!(
            set.expands("json") && set.expands("run"),
            "set expanded: kept"
        );
        assert!(!set.expands("code"), "set compact: kept");
        assert!(
            !set.expands("ask") && set.expands("preview"),
            "the rest: defaults"
        );
    }
}
