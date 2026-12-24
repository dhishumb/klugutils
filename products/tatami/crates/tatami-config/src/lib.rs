//! tatami's configuration: `config.toml` and the keymap presets.
//!
//! `~/.klugutils/data/tatami/config/config.toml` (or `$TATAMI_CONFIG`;
//! [`config_path`]) is read once at start and on `reload-config`. A
//! missing file is all defaults; a TOML error is a `ConfigError` naming
//! the file, so the daemon can keep the config it already has. Keys are
//! more forgiving still: a bad binding is a warning and is skipped, never
//! a failed load.
//!
//! The user's file is never rewritten to keep it complete: every option,
//! as this version knows them, is in `config.example.toml` beside it
//! ([`write_example`]), never read.

mod keys;
pub mod legacy;
pub mod rules;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tatami_keymap::{Keymap, Mods};
use tatami_protocol::{Action, Layout};

pub use keys::{
    BUILTIN_KEYMAPS, Binds, DEFAULT_PRESET, KeymapFile, Keys, build_keymap, builtin_keymap,
    command_words, describe, mode_action, parse_keymap_file, resolve_keymap,
};

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub gaps: Gaps,
    pub layout: LayoutConfig,
    pub workspaces: Workspaces,
    pub restore: Restore,
    pub desks: Desks,
    pub profiles: Profiles,
    pub info: Info,
    pub rules: Vec<Rule>,
    #[serde(deserialize_with = "keys::de_keys")]
    pub keys: Keys,
    /// Problems that didn't fail the load (a rule that matches nothing).
    /// Keymap warnings come from `keymap()`.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct General {
    /// What `edit-config` opens the file with (`code`, `zed`, `vim` in a
    /// terminal of your choosing); empty opens TextEdit via `open -t`.
    pub editor: String,
    /// How long a pending prefix (alt held alone, or a mode chord) waits
    /// before the which-key sheet opens. `0` opens it at once.
    pub which_key_delay_ms: u64,
    /// The held modifier that makes a chord a binding outside a mode.
    #[serde(deserialize_with = "de_leader")]
    pub leader: Mods,
    /// When a key moves focus to another monitor, move the pointer there
    /// too, so the next chord acts on that monitor.
    pub mouse_follows_focus: bool,
    /// Where the `alt+o` overview opens: `main` (the primary display),
    /// `pointer`, `focused`, a monitor number (left to right, from 1) or
    /// part of a monitor's name.
    pub overview_monitor: String,
}

/// Long enough that a practised `alt+w 3` never flashes the sheet, short
/// enough that a pause shows it before you start wondering.
pub const WHICH_KEY_DELAY_MS: u64 = 300;

/// The starter `config.toml`: every option at its default, commented. The
/// installer seeds a missing config with it and `edit-config` writes it
/// before opening the editor, so there is always something to edit.
/// Every key the parser accepts is in it (tested).
pub const CONFIG_TEMPLATE: &str = include_str!("../config.toml");

/// The file beside `config.toml` that keeps [`CONFIG_EXAMPLE`].
pub const EXAMPLE_FILE: &str = "config.example.toml";

/// `config.example.toml`: the template under a header that says whose
/// file it is. A config written by an older version lacks the options
/// added since; this one always has them all.
pub const CONFIG_EXAMPLE: &str = concat!(
    "# config.example.toml: every option of this Tatami, rewritten by Tatami whenever its\n",
    "# template changes. Edits here are lost: copy what you want into config.toml beside it.\n",
    "\n",
    include_str!("../config.toml")
);

impl Default for General {
    fn default() -> Self {
        General {
            editor: String::new(),
            which_key_delay_ms: WHICH_KEY_DELAY_MS,
            leader: Mods::ALT,
            mouse_follows_focus: true,
            overview_monitor: "main".into(),
        }
    }
}

impl General {
    pub fn which_key_delay(&self) -> Duration {
        Duration::from_millis(self.which_key_delay_ms)
    }
}

fn de_leader<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Mods, D::Error> {
    let s = String::deserialize(d)?;
    Mods::parse(&s).ok_or_else(|| {
        serde::de::Error::custom(format!(
            "unknown leader `{s}` (try \"alt\" or \"ctrl+alt\")"
        ))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Gaps {
    /// Between neighbouring windows.
    pub inner: u32,
    /// Between the windows and the screen edge.
    pub outer: Outer,
}

impl Default for Gaps {
    fn default() -> Self {
        Gaps {
            inner: DEFAULT_GAP,
            outer: Outer::default(),
        }
    }
}

const DEFAULT_GAP: u32 = 8;

/// `outer = 8` or `outer = { top = 8, bottom = 8, left = 8, right = 8 }`;
/// a side left out of the table keeps the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "OuterRaw")]
pub struct Outer {
    pub top: u32,
    pub bottom: u32,
    pub left: u32,
    pub right: u32,
}

impl Outer {
    pub const fn all(n: u32) -> Outer {
        Outer {
            top: n,
            bottom: n,
            left: n,
            right: n,
        }
    }
}

impl Default for Outer {
    fn default() -> Self {
        Outer::all(DEFAULT_GAP)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OuterRaw {
    All(u32),
    Sides {
        top: Option<u32>,
        bottom: Option<u32>,
        left: Option<u32>,
        right: Option<u32>,
    },
}

impl From<OuterRaw> for Outer {
    fn from(r: OuterRaw) -> Outer {
        match r {
            OuterRaw::All(n) => Outer::all(n),
            OuterRaw::Sides {
                top,
                bottom,
                left,
                right,
            } => Outer {
                top: top.unwrap_or(DEFAULT_GAP),
                bottom: bottom.unwrap_or(DEFAULT_GAP),
                left: left.unwrap_or(DEFAULT_GAP),
                right: right.unwrap_or(DEFAULT_GAP),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    /// Root layout of a new workspace.
    pub default: Layout,
    /// How much of each hidden accordion window peeks out, in points.
    pub accordion_padding: u32,
    /// The master window's share of a master layout until it is resized.
    pub master_ratio: f32,
    /// Where a new window goes in a master layout.
    pub attach: Attach,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        LayoutConfig {
            default: Layout::HMaster,
            accordion_padding: 30,
            master_ratio: 0.55,
            attach: Attach::default(),
        }
    }
}

/// Where a new window goes in a master layout. Elsewhere it opens after
/// the focused tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Attach {
    /// It becomes the master; the old master goes to the top of the
    /// stack (dwm's attach).
    Master,
    /// The top of the stack; the master stays (dwm's attachaside). The
    /// default: a window that appears on its own, a test opening a file,
    /// a link opening in the browser, must not take the master away.
    #[default]
    Stack,
}

/// Where a new window goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewWindow {
    /// A program's first window is placed as `own-workspace` places it,
    /// and a small chooser asks whether it stays there or goes into
    /// another workspace (as a tile) or a new one on another monitor;
    /// Esc, or no key for a few seconds, keeps it where it is. A later
    /// window of a program that has windows open joins the program's
    /// workspace, without asking. The default after 2.1.0.
    #[default]
    Ask,
    /// Its own workspace on the monitor in use, alone, so it fills the
    /// screen; tiling is a deliberate move into another workspace. The
    /// default in 2.0.0 and 2.1.0: each window in its own workspace.
    OwnWorkspace,
    /// Into the visible workspace, as dwm and i3 do (the default before
    /// 2.0.0).
    Tile,
}

/// The `new_window` line every starter config before 2.0.0 was written
/// with, word for word: a file that still has it never chose `tile`, it
/// took the default of the day, and gets today's (`Config::parse`).
const OLD_STARTER_NEW_WINDOW: &str = "new_window = \"tile\" # a new window joins the visible workspace; \"own-workspace\" gives it one of its own";

/// `text` has the old starter's `new_window` line, unedited (spacing
/// before the comment aside).
fn has_old_starter_new_window(text: &str) -> bool {
    text.lines().any(|l| {
        let words: Vec<&str> = l.split_whitespace().collect();
        words.join(" ") == OLD_STARTER_NEW_WINDOW
    })
}

/// When every new tiled window gets a workspace of its own, named after
/// its app (`chrome`, `chrome-2`), and focus goes there. A laptop screen
/// on its own is too small to tile a row of windows on; a big monitor
/// is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OneWindowEach {
    /// While the only monitor is the laptop's own panel.
    #[default]
    Laptop,
    /// On every monitor, whatever is connected.
    Always,
    /// Never: `new_window` decides.
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceModel {
    /// Each monitor has workspaces of its own, one to start with, each
    /// with a name no other workspace has.
    #[default]
    PerMonitor,
    /// One global set shown on whichever monitor, AeroSpace's model.
    Shared,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub model: WorkspaceModel,
    /// Names for the workspaces tatami makes on its own (a monitor's
    /// first, an unplug's spread, `own-workspace`), in this order, and
    /// the order lists show them in; past them, the lowest free number.
    /// Empty by default: workspaces are made and named by hand.
    pub names: Vec<String>,
    /// Kept when empty, as a workspace you made or named is.
    pub persistent: Vec<String>,
    /// `ask` (default), `own-workspace` or `tile`, when
    /// `one_window_each` is not in force.
    pub new_window: NewWindow,
    /// `laptop` (default), `always` or `never`: see [`OneWindowEach`].
    pub one_window_each: OneWindowEach,
    /// Apps by plain name (`["zoom", "chrome"]`), each with a workspace
    /// of its own named after the entry: the app's first new window makes
    /// it (kept, so no spread splits it), its later ones tile into it. A
    /// name matches the app's name as whole words in any case ([`app_matches`]);
    /// knowing an app's id was the obstacle to a rule. `[[rules]]` win.
    pub app_workspaces: Vec<String>,
    /// Shared model only, AeroSpace's syntax: `name = pattern` or
    /// `name = [patterns]`, a pattern being `main`, `secondary`, a 1-based
    /// index or a monitor-name regex. The first monitor present wins.
    #[serde(
        rename = "monitor-force-assignment",
        deserialize_with = "de_assignments"
    )]
    pub monitor_force_assignment: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Pattern {
    Text(String),
    Index(i64),
}

impl Pattern {
    fn into_string(self) -> String {
        match self {
            Pattern::Text(s) => s,
            Pattern::Index(n) => n.to_string(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(Pattern),
    Many(Vec<Pattern>),
}

fn de_assignments<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    let raw = BTreeMap::<String, OneOrMany>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(ws, v)| {
            let pats = match v {
                OneOrMany::One(p) => vec![p.into_string()],
                OneOrMany::Many(ps) => ps.into_iter().map(Pattern::into_string).collect(),
            };
            (ws, pats)
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Restore {
    /// Put windows back where they were after a restart or crash.
    pub enabled: bool,
    /// Relaunch apps that were running when the layout was saved.
    pub launch_apps: bool,
    /// Stop waiting for relaunched apps' windows after this long.
    pub timeout_s: u64,
    /// Bundle ids never relaunched.
    pub ignore: Vec<String>,
}

impl Default for Restore {
    fn default() -> Self {
        Restore {
            enabled: true,
            launch_apps: true,
            timeout_s: 60,
            ignore: Vec::new(),
        }
    }
}

/// `[desks]`: what happens when the set of monitors changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Desks {
    pub fewer_monitors: FewerMonitors,
}

/// What a monitor's leaving does to the windows it showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FewerMonitors {
    /// Its workspaces move, whole and hidden, to a remaining monitor, and
    /// the tiles of every workspace there that tatami made on its own go
    /// one per workspace (by app when there are more windows than
    /// workspaces); windows a saved desk does not know go to free
    /// workspaces too. A workspace you made or named stays whole.
    #[default]
    Spread,
    /// Move only: each workspace keeps its tiles together.
    Keep,
}

/// `[profiles]`: the automatic ones the daemon saves on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Profiles {
    /// Save the layout as an automatic profile this often, in minutes,
    /// when it changed since the last one (0: never).
    pub auto_every_min: u64,
    /// How many automatic profiles to keep; older ones are deleted. A
    /// profile you named is never touched.
    pub auto_keep: usize,
}

impl Default for Profiles {
    fn default() -> Self {
        Profiles {
            auto_every_min: 15,
            auto_keep: 8,
        }
    }
}

impl Profiles {
    /// `None` when automatic profiles are off.
    pub fn auto_every(&self) -> Option<Duration> {
        (self.auto_every_min > 0 && self.auto_keep > 0)
            .then(|| Duration::from_secs(self.auto_every_min.saturating_mul(60)))
    }
}

/// `[info]`: the on-demand sheet `info` opens.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Info {
    /// Run through `/bin/sh -c`; each line of its output is one row of
    /// the sheet, `label<TAB>value`. Empty: `info` says so and does
    /// nothing.
    pub command: String,
    /// Run it again this often while the sheet is open (0: only once).
    pub refresh_ms: u64,
}

impl Default for Info {
    fn default() -> Self {
        Info {
            command: String::new(),
            refresh_ms: 1000,
        }
    }
}

/// `[[rules]]`: AeroSpace's on-window-detected, flattened. Every matcher
/// given must match; the first matching rule wins. Regexes are kept as
/// text here and matched by [`text_match`]. `app` is a plain name
/// ([`app_matches`]); `app_id` is the bundle id on macOS and the
/// `WM_CLASS` class on X11. `workspace` names the workspace a new window
/// of the app goes to, quietly; the first such window makes it when no
/// workspace has the name (a window found by a scan at start does not).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// A plain app name (`chrome`, `zoom`), or an app's id.
    pub app: Option<String>,
    pub app_id: Option<String>,
    pub app_name_regex: Option<String>,
    pub title_regex: Option<String>,
    pub float: bool,
    pub workspace: Option<String>,
    /// When this rule puts a new window on its workspace, show that
    /// workspace and focus the window; off, you stay where you are.
    pub follow: bool,
    /// Leave the window entirely alone.
    pub ignore: bool,
}

impl Rule {
    fn has_matcher(&self) -> bool {
        self.app.is_some()
            || self.app_id.is_some()
            || self.app_name_regex.is_some()
            || self.title_regex.is_some()
    }

    /// Every matcher this rule has holds for the window.
    pub fn matches(&self, bundle: Option<&str>, app: &str, title: &str) -> bool {
        self.app
            .as_ref()
            .is_none_or(|n| app_matches(n, bundle, app))
            && self
                .app_id
                .as_ref()
                .is_none_or(|id| bundle == Some(id.as_str()))
            && self
                .app_name_regex
                .as_ref()
                .is_none_or(|p| text_match(p, app))
            && self
                .title_regex
                .as_ref()
                .is_none_or(|p| text_match(p, title))
    }

    fn has_effect(&self) -> bool {
        self.float || self.ignore || self.workspace.is_some()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}: {message}", path.display())]
    Parse { path: PathBuf, message: String },
}

impl Config {
    /// Parse config text. `path` only labels errors.
    pub fn parse(text: &str, path: &Path) -> Result<Config, ConfigError> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| ConfigError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        let mut warnings = Vec::new();
        // The old starter's line, never edited, was the default of the
        // day and not a choice: today's default holds, and the log says
        // so on every load. A `tile` written any other way is a choice
        // and is kept.
        if cfg.workspaces.new_window == NewWindow::Tile && has_old_starter_new_window(text) {
            cfg.workspaces.new_window = NewWindow::default();
            warnings.push(format!(
                "{}: `new_window = \"tile\"` is the line every starter config before 2.0.0 was \
                 written with, unedited: taken as the default, which is now \"ask\" (a \
                 program's first window gets a workspace of its own and a chooser offers \
                 another place). To keep tiling new windows into the visible workspace, \
                 write the line again without its old comment: new_window = \"tile\"",
                path.display()
            ));
        }
        cfg.rules.retain(|r| {
            let problem = match (r.has_matcher(), r.has_effect()) {
                (false, _) => "matches nothing (needs app, app_id, app_name_regex or title_regex)",
                (_, false) => "does nothing (needs float, workspace or ignore)",
                _ => return true,
            };
            warnings.push(format!(
                "{}: [[rules]] {r:?} {problem}; skipped",
                path.display()
            ));
            false
        });
        for r in &cfg.rules {
            if let Some(n) = &r.workspace
                && let Err(e) = tatami_protocol::check_workspace_name(n)
            {
                warnings.push(format!(
                    "{}: [[rules]] workspace {e}, so no workspace can have it",
                    path.display()
                ));
            }
        }
        let mut seen: Vec<String> = Vec::new();
        cfg.workspaces.app_workspaces.retain(|a| {
            let name = app_workspace_name(a);
            let problem = if a.trim().is_empty() {
                Some("is empty".to_string())
            } else if seen.contains(&name) {
                Some("is listed twice".to_string())
            } else {
                tatami_protocol::check_workspace_name(&name).err()
            };
            seen.push(name);
            let Some(p) = problem else { return true };
            warnings.push(format!(
                "{}: app_workspaces entry `{a}` {p}; skipped",
                path.display()
            ));
            false
        });
        for w in &warnings {
            tracing::warn!("{w}");
        }
        cfg.warnings = warnings;
        Ok(cfg)
    }

    /// The user's rules, then the built-in ones (so the user's win).
    /// `app_workspaces` is not here: see [`Config::rule_for`].
    pub fn rules_in_effect(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().chain(BUILTIN_RULES.iter())
    }

    /// The rule for a window: the first of the user's `[[rules]]`, then
    /// `[workspaces] app_workspaces` (as a rule sending the app to the
    /// workspace named after its entry), then the built-in rules.
    pub fn rule_for(&self, bundle: Option<&str>, app: &str, title: &str) -> Option<Cow<'_, Rule>> {
        if let Some(r) = self.rules.iter().find(|r| r.matches(bundle, app, title)) {
            return Some(Cow::Borrowed(r));
        }
        if let Some(entry) = self
            .workspaces
            .app_workspaces
            .iter()
            .find(|a| app_matches(a, bundle, app))
        {
            return Some(Cow::Owned(app_workspace_rule(entry)));
        }
        BUILTIN_RULES
            .iter()
            .find(|r| r.matches(bundle, app, title))
            .map(Cow::Borrowed)
    }

    /// The `app_workspaces` entries that match more than one of `apps`
    /// (`(bundle, name)` of the apps running), each with the names it
    /// matches: such an entry sends both apps' windows to one workspace.
    pub fn ambiguous_app_names<'a>(
        &'a self,
        apps: &[(Option<&str>, &str)],
    ) -> Vec<(&'a str, Vec<String>)> {
        let mut out = Vec::new();
        let named = self
            .rules
            .iter()
            .filter_map(|r| r.app.as_deref())
            .chain(self.workspaces.app_workspaces.iter().map(String::as_str));
        for entry in named {
            let mut hit: Vec<String> = apps
                .iter()
                .filter(|(b, n)| app_matches(entry, *b, n))
                .map(|(_, n)| n.to_string())
                .collect();
            hit.sort();
            hit.dedup();
            if hit.len() > 1 && !out.iter().any(|(e, _): &(&str, _)| *e == entry) {
                out.push((entry, hit));
            }
        }
        out
    }
}

/// The workspace an `app_workspaces` entry sends its app to: the entry,
/// trimmed and lowercased, a space as `-` (`Google Chrome` → `google-chrome`).
pub fn app_workspace_name(entry: &str) -> String {
    entry
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
}

/// An `app_workspaces` entry as the rule it stands for.
pub fn app_workspace_rule(entry: &str) -> Rule {
    Rule {
        app: Some(entry.to_string()),
        workspace: Some(app_workspace_name(entry)),
        ..Rule::default()
    }
}

/// Whether the plain name `name` (`chrome`, `zoom`, `google chrome`) is
/// this app: its words are words of the app's name, in order, in any
/// case (`chrome` is Google Chrome, `zoom` is zoom.us, `code` is Visual
/// Studio Code; `chrom` is nothing), or it is the app's id exactly (any
/// case). Words are runs of letters and digits, so a `.` or `-` splits
/// them on both sides.
pub fn app_matches(name: &str, bundle: Option<&str>, app: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if bundle.is_some_and(|b| b.eq_ignore_ascii_case(name)) {
        return true;
    }
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let want = words(name);
    let have = words(app);
    !want.is_empty() && have.windows(want.len()).any(|w| w == want.as_slice())
}

/// `^`/`$`-anchored, case-insensitive substring match: the regexes of
/// `[[rules]]` without a regex crate; anchors cover the common cases.
pub fn text_match(pat: &str, text: &str) -> bool {
    let pat = pat.to_lowercase();
    let text = text.to_lowercase();
    let (start, rest) = match pat.strip_prefix('^') {
        Some(r) => (true, r),
        None => (false, pat.as_str()),
    };
    let (end, core) = match rest.strip_suffix('$') {
        Some(c) => (true, c),
        None => (false, rest),
    };
    match (start, end) {
        (true, true) => text == core,
        (true, false) => text.starts_with(core),
        (false, true) => text.ends_with(core),
        (false, false) => text.contains(core),
    }
}

impl Config {
    /// The keymap this config describes, plus every warning met building
    /// it (also logged).
    pub fn keymap(&self) -> (Keymap<Action>, Vec<String>) {
        build_keymap(&self.keys, self.general.leader)
    }
}

/// Load `path`. A missing file is all defaults, not an error.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Config::parse(&text, path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(source) => Err(ConfigError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Apps whose main window has a fixed width or is a utility panel: tiling
/// them pins the row to their size, so they float. Consulted after the
/// user's rules, which therefore win (an `ignore` or a `workspace` rule for
/// the same app takes precedence). See `Config::rules_in_effect`.
pub static BUILTIN_RULES: std::sync::LazyLock<Vec<Rule>> = std::sync::LazyLock::new(builtin_rules);

fn builtin_rules() -> Vec<Rule> {
    let float = Rule {
        float: true,
        ..Rule::default()
    };
    let mut rules: Vec<Rule> = [
        "com.apple.systempreferences",
        "com.apple.calculator",
        "com.apple.archiveutility",
        "com.apple.installer",
        "com.apple.DigitalColorMeter",
    ]
    .into_iter()
    .map(|id| Rule {
        app_id: Some(id.to_string()),
        ..float.clone()
    })
    .collect();
    // Every Chromium browser's picture-in-picture window is a standard
    // window with this title; tiled, it took half a screen for a video.
    rules.push(Rule {
        title_regex: Some("^Picture in Picture$".to_string()),
        ..float
    });
    rules
}

/// `$TATAMI_CONFIG`, else `~/.klugutils/data/tatami/config/config.toml`,
/// whether or not it exists (klug-paths' `tatami_config_dir`). The old
/// `~/.config/tatami` / `~/.tatami` are never looked at to decide this.
pub fn config_path() -> PathBuf {
    config_path_in(&klug_paths::System)
}

fn config_path_in(env: &dyn klug_paths::Env) -> PathBuf {
    if let Some(p) = env.var_os("TATAMI_CONFIG").filter(|p| !p.is_empty()) {
        return p.into();
    }
    // No home and no XDG_CONFIG_HOME: the temp dir stands in for the home.
    klug_paths::tatami_config_dir_in(env)
        .unwrap_or_else(|| std::env::temp_dir().join(".config").join("tatami"))
        .join("config.toml")
}

/// Where [`write_example`] puts the example for the config at `config`.
pub fn example_path(config: &Path) -> PathBuf {
    config
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join(EXAMPLE_FILE)
}

/// Write [`CONFIG_EXAMPLE`] beside the config at `config` when the file
/// there is missing or differs; `Ok(true)` when it wrote. The config
/// itself is never opened for writing: an example path that is the config
/// (`TATAMI_CONFIG` naming a `config.example.toml`, or a link to it) is
/// refused. The write is a temporary file renamed over the old one, so a
/// link at the example's path is replaced, not followed.
pub fn write_example(config: &Path) -> std::io::Result<bool> {
    let path = example_path(config);
    let same = |a: &Path, b: &Path| {
        a == b
            || matches!(
                (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                (Ok(x), Ok(y)) if x == y
            )
    };
    if same(&path, config) {
        return Err(std::io::Error::other(format!(
            "{} is the config itself; not written",
            path.display()
        )));
    }
    if std::fs::read(&path).ok().as_deref() == Some(CONFIG_EXAMPLE.as_bytes()) {
        return Ok(false);
    }
    let tmp = path.with_file_name(format!(".{EXAMPLE_FILE}.{}", std::process::id()));
    let written = tatami_protocol::private::write(&tmp, CONFIG_EXAMPLE.as_bytes())
        .and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| true)
}

/// [`write_example`], said in the log and otherwise ignored: an example
/// that cannot be written costs nothing but the example.
pub fn refresh_example(config: &Path) {
    match write_example(config) {
        Ok(true) => tracing::info!("wrote {}", example_path(config).display()),
        Ok(false) => {}
        Err(e) => tracing::warn!(
            "{}: {e}; the example config is not updated",
            example_path(config).display()
        ),
    }
}

/// `keymaps/` beside `config.toml`, wherever that resolved to.
pub fn keymaps_dir() -> PathBuf {
    config_path()
        .parent()
        .map(|p| p.join("keymaps"))
        .unwrap_or_else(|| PathBuf::from("keymaps"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tatami_keymap::{KeyChord, Level};
    use tatami_protocol::action::ResizeDelta;
    use tatami_protocol::{Dir, MonitorTarget, ResizeDim, WorkspaceTarget};

    fn c(s: &str) -> KeyChord {
        KeyChord::parse(s).unwrap_or_else(|| panic!("chord {s}"))
    }

    fn parse(text: &str) -> Config {
        Config::parse(text, Path::new("test.toml")).unwrap_or_else(|e| panic!("{e}"))
    }

    fn ws(n: &str) -> Action {
        Action::Workspace {
            target: WorkspaceTarget::Name(n.into()),
            wrap: false,
        }
    }

    /// A scratch directory unique to this test.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tatami-config-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn preset() -> (Keymap<Action>, Vec<String>) {
        keys::build_keymap_in(&Keys::default(), Mods::ALT, None)
    }

    #[test]
    fn empty_text_is_all_defaults() {
        let cfg = parse("");
        assert_eq!(cfg, Config::default());
        assert_eq!(cfg.general.which_key_delay(), Duration::from_millis(300));
        assert_eq!(cfg.general.leader, Mods::ALT);
        assert_eq!(
            cfg.gaps,
            Gaps {
                inner: 8,
                outer: Outer::all(8)
            }
        );
        assert_eq!(cfg.layout.default, Layout::HMaster);
        assert_eq!(cfg.layout.attach, Attach::Stack);
        assert_eq!(cfg.workspaces.new_window, NewWindow::Ask);
        assert_eq!(cfg.workspaces.one_window_each, OneWindowEach::Laptop);
        assert_eq!(cfg.workspaces.model, WorkspaceModel::PerMonitor);
        assert!(
            cfg.workspaces.names.is_empty(),
            "no numbered set: one workspace per monitor, more by hand"
        );
        assert!(cfg.restore.enabled && cfg.restore.launch_apps);
        assert_eq!(cfg.desks.fewer_monitors, FewerMonitors::Spread);
        assert_eq!(
            cfg.profiles.auto_every(),
            Some(Duration::from_secs(15 * 60))
        );
        assert_eq!(cfg.profiles.auto_keep, 8);
        assert_eq!(cfg.keys.preset, "tatami");
    }

    #[test]
    fn desks_and_automatic_profiles_can_be_turned_off() {
        let cfg = parse("[desks]\nfewer_monitors = \"keep\"\n[profiles]\nauto_every_min = 0\n");
        assert_eq!(cfg.desks.fewer_monitors, FewerMonitors::Keep);
        assert_eq!(cfg.profiles.auto_every(), None);
        let cfg = parse("[profiles]\nauto_keep = 0\n");
        assert_eq!(
            cfg.profiles.auto_every(),
            None,
            "nothing kept, nothing saved"
        );
    }

    #[test]
    fn the_old_starter_s_new_window_line_is_the_default_and_a_chosen_tile_is_kept() {
        // A config written from the 1.14.0 starter and never edited took
        // the default of the day; it gets today's, and is told.
        let old = "[workspaces]\nnew_window = \"tile\"          # a new window joins the visible workspace; \"own-workspace\" gives it one of its own\n";
        let cfg = parse(old);
        assert_eq!(cfg.workspaces.new_window, NewWindow::Ask);
        assert_eq!(cfg.warnings.len(), 1, "{:?}", cfg.warnings);
        assert!(
            cfg.warnings[0].contains("now \"ask\""),
            "{:?}",
            cfg.warnings
        );
        // Written any other way, `tile` is a choice.
        for chosen in [
            "[workspaces]\nnew_window = \"tile\"\n",
            "[workspaces]\nnew_window = \"tile\"   # mine\n",
        ] {
            let cfg = parse(chosen);
            assert_eq!(cfg.workspaces.new_window, NewWindow::Tile, "{chosen}");
            assert!(cfg.warnings.is_empty());
        }
        // No line at all (a config from before the option): the default.
        assert_eq!(
            parse("[workspaces]\n").workspaces.new_window,
            NewWindow::Ask
        );
        // Each value written is honoured as written.
        for (line, want) in [
            ("new_window = \"ask\"", NewWindow::Ask),
            ("new_window = \"own-workspace\"", NewWindow::OwnWorkspace),
            ("new_window = \"tile\"", NewWindow::Tile),
        ] {
            let cfg = parse(&format!("[workspaces]\n{line}\n"));
            assert_eq!(cfg.workspaces.new_window, want, "{line}");
            assert!(cfg.warnings.is_empty(), "{line}");
        }
    }

    #[test]
    fn the_template_is_the_defaults_spelled_out() {
        // Every line in it is a default, so a fresh file changes nothing;
        // a default that drifts from the template fails here.
        let cfg = parse(CONFIG_TEMPLATE);
        assert_eq!(cfg, Config::default());
        assert!(cfg.warnings.is_empty());
    }

    /// The field names serde hands the deserializer for `T`, a
    /// `#[derive(Deserialize)]` struct: what its parser accepts, so a field
    /// added to the struct is in this list without anyone adding it.
    fn fields_of<T: serde::de::DeserializeOwned>() -> &'static [&'static str] {
        #[derive(Debug)]
        struct Stop;
        impl std::fmt::Display for Stop {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("stop")
            }
        }
        impl std::error::Error for Stop {}
        impl serde::de::Error for Stop {
            fn custom<M: std::fmt::Display>(_: M) -> Self {
                Stop
            }
        }
        struct Grab<'a>(&'a mut &'static [&'static str]);
        impl<'de> serde::Deserializer<'de> for Grab<'_> {
            type Error = Stop;
            fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
                Err(Stop)
            }
            fn deserialize_struct<V: serde::de::Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Stop> {
                *self.0 = fields;
                Err(Stop)
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf option unit unit_struct newtype_struct seq tuple
                tuple_struct map enum identifier ignored_any
            }
        }
        let mut fields: &'static [&'static str] = &[];
        let _ = T::deserialize(Grab(&mut fields));
        assert!(
            !fields.is_empty(),
            "{} is not a serde struct",
            std::any::type_name::<T>()
        );
        fields
    }

    /// The template's mentions: every `key = …` line, live or behind `#`,
    /// as (section, key), and every table header, live or behind `#`.
    fn template_mentions(text: &str) -> (Vec<(String, String)>, Vec<String>) {
        let is_key = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        let (mut keys, mut headers) = (Vec::new(), Vec::new());
        let mut section = String::new();
        for line in text.lines() {
            let t = line.trim_start();
            let t = t.strip_prefix('#').unwrap_or(t).trim_start();
            if let Some(rest) = t.strip_prefix('[') {
                // A header is `[a.b]` or `[[a]]` and nothing but a comment
                // after it; prose that opens with a bracket is not.
                let rest = rest.strip_prefix('[').unwrap_or(rest);
                if let Some(end) = rest.find(']') {
                    let name = &rest[..end];
                    let after = rest[end..].trim_start_matches(']').trim_start();
                    if !name.is_empty()
                        && name.chars().all(|c| is_key(c) || ".\"*".contains(c))
                        && (after.is_empty() || after.starts_with('#'))
                    {
                        section = name.to_string();
                        headers.push(section.clone());
                    }
                }
                continue;
            }
            let key: String = t.chars().take_while(|&c| is_key(c)).collect();
            if !key.is_empty() && t[key.len()..].trim_start().starts_with('=') {
                keys.push((section.clone(), key));
            }
        }
        (keys, headers)
    }

    /// The words `[keys]` reads as options rather than chords: the string
    /// patterns of `from_table`'s match arms in keys.rs, read from the
    /// source so an arm added there is an option the template must name.
    fn keys_table_words() -> Vec<String> {
        let src = include_str!("keys.rs");
        let body = &src[src.find("fn from_table(").expect("from_table in keys.rs")..];
        let body = &body[body.find("match k.as_str() {").expect("its match")..];
        let body = &body[..body.find("_ =>").expect("its catch-all arm")];
        let mut words = Vec::new();
        for line in body.lines() {
            let Some((pat, _)) = line.split_once("=>") else {
                continue;
            };
            let pat = pat.trim();
            if !pat.starts_with('"') {
                continue;
            }
            for alt in pat.split('|') {
                words.push(alt.trim().trim_matches('"').to_string());
            }
        }
        words
    }

    #[test]
    fn every_key_the_parser_takes_is_in_the_template() {
        // `[keys]` is read by hand (keys::from_table): its option words,
        // checked against the parser's match arms. Everything else is a
        // chord, which the template shows as commented examples.
        let keys_words = ["extends", "preset", "passthrough", "modes"];
        let mut arms = keys_table_words();
        arms.sort();
        let mut want: Vec<String> = keys_words.iter().map(|w| w.to_string()).collect();
        want.sort();
        assert_eq!(
            arms, want,
            "keys.rs from_table's match arms and this list disagree: add the new word here and to the template"
        );
        for w in keys_words {
            let f = keys::parse_keymap_file(&format!("{w} = []\n")).unwrap();
            assert!(f.direct.is_empty(), "`{w}` is read as a chord: {f:?}");
        }

        // Every section of Config, each with the keys its parser accepts.
        let sections: Vec<(&str, &[&str])> = vec![
            ("general", fields_of::<General>()),
            ("gaps", fields_of::<Gaps>()),
            ("layout", fields_of::<LayoutConfig>()),
            ("workspaces", fields_of::<Workspaces>()),
            ("restore", fields_of::<Restore>()),
            ("desks", fields_of::<Desks>()),
            ("profiles", fields_of::<Profiles>()),
            ("info", fields_of::<Info>()),
            ("rules", fields_of::<Rule>()),
            ("keys", &keys_words),
        ];
        for top in fields_of::<Config>() {
            assert!(
                sections.iter().any(|(s, _)| s == top),
                "Config has a section `{top}` this test does not know: add it, with its struct, to `sections`"
            );
        }

        let (mentioned, headers) = template_mentions(CONFIG_TEMPLATE);
        let mut missing = Vec::new();
        for (section, fields) in &sections {
            assert!(
                headers.iter().any(|h| h == section),
                "the template has no [{section}] (nor # [{section}])"
            );
            for key in *fields {
                let dotted = format!("{section}.{key}");
                let named = mentioned.iter().any(|(s, k)| s == section && k == key)
                    || headers
                        .iter()
                        .any(|h| *h == dotted || h.starts_with(&format!("{dotted}.")));
                if !named {
                    missing.push(dotted);
                }
            }
        }
        assert!(
            missing.is_empty(),
            "accepted by the parser but not a line in config.toml (live, or behind # when a live line would change something): {missing:?}"
        );

        // `outer`'s sides (an untagged enum, not a struct) and the every-mode
        // table are named by hand.
        for side in ["top", "bottom", "left", "right"] {
            let cfg = parse(&format!("[gaps]\nouter = {{ {side} = 1 }}\n"));
            assert_ne!(cfg.gaps.outer, Outer::default(), "{side}");
            assert!(
                CONFIG_TEMPLATE.contains(&format!("{side} = 8")),
                "outer's side `{side}` is not in the template"
            );
        }
        assert!(
            headers.iter().any(|h| h == "keys.modes.\"*\""),
            "[keys.modes.\"*\"] is not in the template"
        );
    }

    #[test]
    fn the_example_file_is_the_template_and_only_it_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("example");
        let config = dir.join("config.toml");
        let example = dir.join(EXAMPLE_FILE);
        let mine = "[gaps]\ninner = 3   # mine\n";
        std::fs::write(&config, mine).unwrap();
        let config_bytes = || std::fs::read(&config).unwrap();

        // Missing: written, the template under its two-line header.
        assert!(write_example(&config).unwrap());
        let text = std::fs::read_to_string(&example).unwrap();
        assert_eq!(text, CONFIG_EXAMPLE);
        let (head, rest) = text.split_at(text.find("\n\n").unwrap() + 2);
        assert_eq!(head.trim_end().lines().count(), 2, "{head}");
        assert!(head.contains("rewritten by Tatami") && head.contains("config.toml"));
        assert_eq!(rest, CONFIG_TEMPLATE);
        assert_eq!(parse(&text), Config::default(), "the example parses too");
        assert_eq!(
            std::fs::metadata(&example).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Equal: untouched (not even rewritten with the same bytes).
        let before = std::fs::metadata(&example).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(!write_example(&config).unwrap());
        assert_eq!(
            std::fs::metadata(&example).unwrap().modified().unwrap(),
            before
        );

        // Stale (an older version's, or edited): rewritten.
        std::fs::write(&example, "# an older template\n[gaps]\ninner = 8\n").unwrap();
        assert!(write_example(&config).unwrap());
        assert_eq!(std::fs::read_to_string(&example).unwrap(), CONFIG_EXAMPLE);

        // A link at the example's path is replaced, not written through.
        let elsewhere = dir.join("elsewhere.toml");
        std::fs::write(&elsewhere, "keep").unwrap();
        std::fs::remove_file(&example).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &example).unwrap();
        assert!(write_example(&config).unwrap());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(&example).unwrap().is_symlink());
        assert_eq!(config_bytes(), mine.as_bytes());

        // A config that is the example's path, or a link to it: refused,
        // and the file is untouched.
        let odd = dir.join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        let odd_config = odd.join(EXAMPLE_FILE);
        std::fs::write(&odd_config, mine).unwrap();
        assert!(write_example(&odd_config).is_err());
        assert_eq!(std::fs::read(&odd_config).unwrap(), mine.as_bytes());
        std::os::unix::fs::symlink(&odd_config, odd.join("config.toml")).unwrap();
        assert!(
            write_example(&odd.join("config.toml")).is_err(),
            "config.toml a link to config.example.toml"
        );
        assert_eq!(std::fs::read(&odd_config).unwrap(), mine.as_bytes());

        // An unwritable folder: an error from write_example, a log line from
        // refresh_example, nothing else; no stray temporary file.
        let ro = dir.join("ro");
        std::fs::create_dir_all(&ro).unwrap();
        std::fs::write(ro.join("config.toml"), mine).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(write_example(&ro.join("config.toml")).is_err());
        refresh_example(&ro.join("config.toml"));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
        let names: Vec<_> = std::fs::read_dir(&ro)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.toml"]);
        assert_eq!(
            std::fs::read(ro.join("config.toml")).unwrap(),
            mine.as_bytes()
        );

        // A config named with no folder (a bare TATAMI_CONFIG): beside it.
        assert_eq!(
            example_path(Path::new("t.toml")),
            Path::new(".").join(EXAMPLE_FILE)
        );
        assert_eq!(config_bytes(), mine.as_bytes());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_installers_new_window_migration_ends_on_a_line_that_means_it() {
        // install.sh's migrate_config moves the 2.0/2.1 starter line
        // (`own-workspace`, the default of those days, unedited) to today's
        // default. The line it writes must say that default and parse
        // without the old starter's warning on every load after.
        let script = include_str!("../../../scripts/install.sh");
        let sed = script
            .lines()
            .find(|l| l.contains("s|^new_window = \"own-workspace\""))
            .expect("migrate_config's new_window rewrite");
        let replacement = sed.split('|').nth(2).expect("s|pattern|replacement|");
        assert!(
            replacement.starts_with("new_window = \"ask\""),
            "{replacement}"
        );
        let cfg = parse(&format!("[workspaces]\n{replacement}\n"));
        assert_eq!(cfg.workspaces.new_window, NewWindow::Ask, "{replacement}");
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
    }

    #[test]
    fn the_documented_sample_parses() {
        let cfg = parse(
            r#"
[general]
editor = "code"
which_key_delay_ms = 250
leader = "alt"
[gaps]
inner = 6
outer = { top = 10, bottom = 8, left = 8, right = 8 }
[layout]
default = "v_accordion"
accordion_padding = 20
master_ratio = 0.6
attach = "master"
[workspaces]
model = "shared"
names = ["1","2","3","web"]
persistent = ["web"]
[workspaces.monitor-force-assignment]
"1" = "main"
"2" = ["secondary", "dell"]
"3" = 2
[restore]
enabled = true
launch_apps = false
timeout_s = 30
ignore = ["com.apple.Terminal"]
[[rules]]
app_id = "com.apple.systempreferences"
float = true
[[rules]]
title_regex = "Picture in Picture"
ignore = true
[[rules]]
app_name_regex = "^Slack$"
workspace = "3"
[keys]
preset = "tatami"
"alt+d" = "exec-and-forget open -a Terminal"
[keys.modes.resize]
"x" = "balance-sizes"
"#,
        );
        assert_eq!(cfg.general.which_key_delay_ms, 250);
        assert_eq!(cfg.gaps.inner, 6);
        assert_eq!(cfg.gaps.outer.top, 10);
        assert_eq!(cfg.layout.default, Layout::VAccordion);
        assert_eq!(cfg.layout.accordion_padding, 20);
        assert_eq!(cfg.layout.master_ratio, 0.6);
        assert_eq!(cfg.layout.attach, Attach::Master);
        assert_eq!(cfg.workspaces.model, WorkspaceModel::Shared);
        assert_eq!(cfg.workspaces.persistent, ["web"]);
        let fa = &cfg.workspaces.monitor_force_assignment;
        assert_eq!(fa["1"], ["main"]);
        assert_eq!(fa["2"], ["secondary", "dell"]);
        assert_eq!(fa["3"], ["2"]);
        assert!(!cfg.restore.launch_apps);
        assert_eq!(cfg.restore.timeout_s, 30);
        assert_eq!(cfg.rules.len(), 3);
        assert!(cfg.rules[0].float);
        assert_eq!(cfg.rules[2].workspace.as_deref(), Some("3"));
        assert!(cfg.warnings.is_empty());
        assert_eq!(cfg.keys.preset, "tatami");
        assert_eq!(cfg.keys.overrides.direct.len(), 1);
    }

    #[test]
    fn outer_gap_takes_a_single_number_or_partial_sides() {
        assert_eq!(parse("[gaps]\nouter = 12").gaps.outer, Outer::all(12));
        let o = parse("[gaps]\nouter = { left = 0 }").gaps.outer;
        assert_eq!(
            o,
            Outer {
                left: 0,
                ..Outer::all(8)
            }
        );
    }

    #[test]
    fn errors_name_the_file() {
        let e = Config::parse("[general]\nleader = \"hyper\"", Path::new("/x/config.toml"))
            .unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.starts_with("/x/config.toml: ") && msg.contains("unknown leader"),
            "{msg}"
        );
        let e = Config::parse("[gaps\ninner = 1", Path::new("/x/config.toml")).unwrap_err();
        assert!(matches!(e, ConfigError::Parse { .. }));
        let e = Config::parse("[layout]\ndefault = \"spiral\"", Path::new("c.toml")).unwrap_err();
        assert!(e.to_string().contains("spiral"), "{e}");
    }

    #[test]
    fn a_missing_file_is_all_defaults() {
        let dir = scratch("missing");
        assert_eq!(load(&dir.join("config.toml")).unwrap(), Config::default());
        std::fs::write(dir.join("config.toml"), "[gaps]\ninner = 3").unwrap();
        assert_eq!(load(&dir.join("config.toml")).unwrap().gaps.inner, 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rules_without_a_matcher_or_effect_are_dropped_with_a_warning() {
        let cfg = parse(
            "[[rules]]\nfloat = true\n[[rules]]\napp_id = \"x\"\n[[rules]]\napp_id = \"y\"\nfloat = true",
        );
        assert_eq!(cfg.rules.len(), 1);
        assert_eq!(cfg.rules[0].app_id.as_deref(), Some("y"));
        assert_eq!(cfg.warnings.len(), 2);
    }

    #[test]
    fn a_rule_ties_an_app_to_a_workspace_by_name() {
        let cfg = parse(
            "[[rules]]\napp_id = \"com.google.Chrome\"\nworkspace = \"web\"\n\
             [[rules]]\napp_id = \"google-chrome\"\nworkspace = \"my web\"\n",
        );
        assert_eq!(
            cfg.rules.len(),
            2,
            "a rule with a bad name is kept, and said"
        );
        assert_eq!(cfg.rules[0].workspace.as_deref(), Some("web"));
        assert_eq!(cfg.warnings.len(), 1, "{:#?}", cfg.warnings);
        assert!(cfg.warnings[0].contains("no spaces"), "{:#?}", cfg.warnings);
    }

    #[test]
    fn the_preset_loads_clean_and_every_mode_it_names_exists() {
        let (km, warnings) = preset();
        assert!(warnings.is_empty(), "{warnings:#?}");
        let mut entered = 0;
        for (_, chord, actions) in km.bindings() {
            assert!(!actions.is_empty(), "{chord}");
            for a in actions {
                if let Action::Mode(m) = a {
                    assert!(km.has_mode(m), "`{chord}` enters missing mode {m}");
                    entered += 1;
                }
            }
        }
        assert_eq!(entered, 4);
        for m in ["workspaces", "move", "resize", "service"] {
            assert!(km.has_mode(m));
            // Esc / Enter leave every mode.
            assert_eq!(
                km.lookup_mode(m, &c("esc")),
                Some(&[Action::Normal][..]),
                "{m}"
            );
            assert_eq!(
                km.lookup_mode(m, &c("enter")),
                Some(&[Action::Normal][..]),
                "{m}"
            );
        }
    }

    #[test]
    fn the_preset_binds_what_the_docs_say() {
        let (km, _) = preset();
        assert_eq!(
            km.lookup_direct(&c("alt+h")),
            Some(
                &[Action::Focus {
                    dir: Dir::Left,
                    wrap: false
                }][..]
            )
        );
        assert_eq!(
            km.lookup_direct(&c("alt+shift+l")),
            Some(&[Action::Move { dir: Dir::Right }][..])
        );
        // Named workspaces: no numbered chords; the overview and Pluck
        // switch, alt+shift+n makes one.
        for n in 1..=9 {
            for chord in [format!("alt+{n}"), format!("alt+shift+{n}")] {
                assert!(km.lookup_direct(&c(&chord)).is_none(), "{chord}");
            }
            let key = n.to_string();
            assert!(km.lookup_mode("workspaces", &c(&key)).is_none(), "w {n}");
            assert!(km.lookup_mode("move", &c(&key)).is_none(), "m {n}");
        }
        assert_eq!(
            km.lookup_direct(&c("alt+shift+n")),
            Some(&[Action::WorkspaceNew(None)][..])
        );
        assert_eq!(
            km.lookup_direct(&c("alt+shift+m")),
            Some(
                &[Action::MoveNodeToWorkspaceCreate {
                    name: None,
                    focus_follows: true
                }][..]
            )
        );
        // One press: the window alone on a workspace named after its app
        // (alt+w is the workspaces mode; shift does it at once, as
        // alt+shift+m beside alt+m).
        assert_eq!(
            km.lookup_direct(&c("alt+shift+w")),
            Some(&[Action::MoveNodeToOwnWorkspace][..])
        );
        // Bound once only, so no other chord is shadowed or doubled.
        let own = km
            .direct()
            .iter()
            .filter(|(_, a)| a.contains(&Action::MoveNodeToOwnWorkspace))
            .count();
        assert_eq!(own, 1);
        assert_eq!(
            km.lookup_mode("workspaces", &c("s")),
            Some(&[Action::SpreadWorkspaces, Action::Normal][..])
        );
        assert_eq!(
            km.lookup_mode("workspaces", &c("c")),
            Some(&[Action::WorkspaceNew(None), Action::Normal][..])
        );
        assert_eq!(
            km.lookup_mode("workspaces", &c("r")),
            Some(
                &[
                    Action::RenameWorkspace {
                        from: None,
                        to: None
                    },
                    Action::Normal
                ][..]
            )
        );
        assert_eq!(
            km.lookup_mode("workspaces", &c("d")),
            Some(&[Action::DeleteWorkspace(None), Action::Normal][..])
        );
        assert_eq!(km.lookup_direct(&c("alt+/")), Some(&[Action::Help][..]));
        assert!(
            km.lookup_direct(&c("alt+enter")).is_none(),
            "apps keep alt+enter"
        );
        assert_eq!(
            km.lookup_mode("workspaces", &c("l")),
            Some(
                &[
                    Action::Workspace {
                        target: WorkspaceTarget::Next,
                        wrap: false
                    },
                    Action::Normal
                ][..]
            )
        );
        assert_eq!(
            km.lookup_mode("move", &c("shift+h")),
            Some(
                &[Action::MoveNodeToMonitor {
                    target: MonitorTarget::Dir(Dir::Left),
                    focus_follows: true,
                    wrap: false
                }][..]
            )
        );
        // `+` is shift+= on the keycode the tap reports.
        assert_eq!(
            km.lookup_mode(
                "resize",
                &KeyChord::new(tatami_keymap::KeyName::Char('='), Mods::SHIFT)
            ),
            Some(
                &[Action::Resize {
                    dim: ResizeDim::Smart,
                    delta: ResizeDelta::Add(50.0)
                }][..]
            )
        );
        assert_eq!(
            km.lookup_mode("resize", &c("=")),
            Some(&[Action::BalanceSizes][..])
        );
        assert_eq!(
            km.lookup_mode("service", &c("q")),
            Some(&[Action::Quit, Action::Normal][..])
        );
        // alt+w and an arrow: the workspace shown here to the monitor that way.
        for (k, d) in [
            ("left", Dir::Left),
            ("right", Dir::Right),
            ("up", Dir::Up),
            ("down", Dir::Down),
        ] {
            assert_eq!(
                km.lookup_mode("workspaces", &c(k)),
                Some(
                    &[
                        Action::MoveWorkspaceToMonitor {
                            target: MonitorTarget::Dir(d),
                            wrap: false
                        },
                        Action::Normal
                    ][..]
                ),
                "{k}"
            );
        }
        assert_eq!(
            km.lookup_mode("workspaces", &c("m")),
            Some(
                &[
                    Action::MoveWorkspaceToMonitor {
                        target: MonitorTarget::Next,
                        wrap: false
                    },
                    Action::Normal
                ][..]
            ),
            "m is still the next monitor"
        );
    }

    #[test]
    fn a_plain_name_is_an_app_by_its_words() {
        let chrome = (Some("com.google.Chrome"), "Google Chrome");
        for (name, app, yes) in [
            ("chrome", chrome, true),
            ("Chrome", chrome, true),
            ("google chrome", chrome, true),
            ("com.google.chrome", chrome, true),
            ("chrom", chrome, false),
            ("google", chrome, true),
            ("zoom", (Some("us.zoom.xos"), "zoom.us"), true),
            ("zoom", (None, "Zoom Workplace"), true),
            ("ermine", (Some("dev.ermine"), "Ermine"), true),
            ("code", (None, "Visual Studio Code"), true),
            ("teams", (None, "Microsoft Teams (work or school)"), true),
            ("outlook", (None, "Microsoft Outlook"), true),
            ("bruno", (None, "Bruno"), true),
            ("chrome", (None, "Google-chrome"), true),
            ("", chrome, false),
            ("  ", chrome, false),
            ("studio code", (None, "Visual Studio Code"), true),
            ("code studio", (None, "Visual Studio Code"), false),
        ] {
            assert_eq!(app_matches(name, app.0, app.1), yes, "{name} ~ {app:?}");
        }
        assert_eq!(app_workspace_name(" Google  Chrome "), "google-chrome");
    }

    #[test]
    fn app_workspaces_place_apps_after_the_users_rules_and_before_the_built_ins() {
        let cfg = parse(
            "[workspaces]\napp_workspaces = [\"zoom\", \"chrome\", \"calculator\"]\n\
             [[rules]]\napp = \"zoom\"\nworkspace = \"calls\"\nfollow = true\n",
        );
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        let r = cfg
            .rule_for(Some("us.zoom.xos"), "zoom.us", "Meeting")
            .unwrap();
        assert_eq!(r.workspace.as_deref(), Some("calls"), "[[rules]] win");
        assert!(r.follow);
        let r = cfg
            .rule_for(Some("com.google.Chrome"), "Google Chrome", "x")
            .unwrap();
        assert_eq!(r.workspace.as_deref(), Some("chrome"));
        assert!(!r.follow && !r.float);
        // Your list beats a built-in float.
        let r = cfg
            .rule_for(Some("com.apple.calculator"), "Calculator", "")
            .unwrap();
        assert_eq!(r.workspace.as_deref(), Some("calculator"));
        assert!(cfg.rule_for(Some("com.x"), "X", "").is_none());
        assert!(
            cfg.rule_for(Some("com.apple.systempreferences"), "System Settings", "")
                .unwrap()
                .float
        );
        // An entry that cannot be a workspace, or twice: said and skipped.
        let cfg = parse("[workspaces]\napp_workspaces = [\"zoom\", \"next\", \"\", \"Zoom\"]\n");
        assert_eq!(cfg.workspaces.app_workspaces, ["zoom"]);
        assert_eq!(cfg.warnings.len(), 3, "{:#?}", cfg.warnings);
        // A name that matches two running apps.
        let cfg = parse("[workspaces]\napp_workspaces = [\"zoom\", \"chrome\"]\n");
        let amb = cfg.ambiguous_app_names(&[
            (Some("us.zoom.xos"), "zoom.us"),
            (Some("us.zoom.rooms"), "Zoom Rooms"),
            (Some("com.google.Chrome"), "Google Chrome"),
        ]);
        assert_eq!(
            amb,
            vec![(
                "zoom",
                vec!["Zoom Rooms".to_string(), "zoom.us".to_string()]
            )]
        );
    }

    #[test]
    fn builtin_float_rules_apply_after_the_users() {
        let cfg = Config::parse("", Path::new("x")).unwrap();
        assert!(
            cfg.rules.is_empty(),
            "built-ins are not stored in the config"
        );
        let settings = cfg
            .rules_in_effect()
            .find(|r| r.app_id.as_deref() == Some("com.apple.systempreferences"))
            .expect("System Settings floats by default");
        assert!(settings.float && !settings.ignore);
        let cfg = Config::parse(
            "[[rules]]\napp_id = \"com.apple.systempreferences\"\nignore = true\n",
            Path::new("x"),
        )
        .unwrap();
        let first = cfg
            .rules_in_effect()
            .find(|r| r.app_id.as_deref() == Some("com.apple.systempreferences"))
            .unwrap();
        assert!(first.ignore, "the user's rule comes first and wins");
    }

    #[test]
    fn the_preset_sheet_reads_well() {
        let (km, _) = preset();
        let top = km.which_key(&Level::Top);
        let row = |k: &str| {
            top.iter()
                .find(|e| e.key == k)
                .unwrap_or_else(|| panic!("{k} in {top:#?}"))
        };
        assert_eq!(row("h").desc, "focus left");
        assert!(top.iter().all(|e| !e.key.contains("1-9")), "{top:#?}");
        assert_eq!(row("N").desc, "workspace-new");
        assert_eq!(
            (row("w").desc.as_str(), row("w").prefix),
            ("+workspaces", true)
        );
        assert_eq!(row("e").desc, "flip");
        assert_eq!(row("E").desc, "layout tiles horizontal vertical");
        let resize = km.which_key(&Level::Mode("resize".into()));
        assert!(
            resize
                .iter()
                .any(|e| e.key == "+" && e.desc == "resize smart +50")
        );
        assert!(resize.iter().all(|e| e.key != "esc" && e.key != "enter"));
        assert_eq!(km.mode_path("move"), vec![c("alt+m")]);
    }

    #[test]
    fn keys_overrides_replace_and_add() {
        let cfg = parse(
            r#"
[keys]
"alt+h" = "focus right"
"alt-d" = "exec-and-forget open -a Terminal"
"alt+f" = []
[keys.modes.resize]
"x" = ["balance-sizes", "normal"]
[keys.modes.launch]
"t" = ["exec-and-forget open -a Terminal", "normal"]
"#,
        );
        let (km, warnings) = keys::build_keymap_in(&cfg.keys, cfg.general.leader, None);
        assert!(warnings.is_empty(), "{warnings:#?}");
        assert_eq!(
            km.lookup_direct(&c("alt+h")),
            Some(
                &[Action::Focus {
                    dir: Dir::Right,
                    wrap: false
                }][..]
            )
        );
        assert_eq!(
            km.lookup_direct(&c("alt+d")),
            Some(&[Action::Exec("open -a Terminal".into())][..])
        );
        assert!(km.lookup_direct(&c("alt+f")).is_none(), "[] unbinds");
        assert_eq!(
            km.lookup_mode("resize", &c("x")),
            Some(&[Action::BalanceSizes, Action::Normal][..])
        );
        // The preset's resize keys are still there.
        assert!(km.lookup_mode("resize", &c("h")).is_some());
        // A mode first declared in [keys] still gets the preset's Esc.
        assert_eq!(
            km.lookup_mode("launch", &c("esc")),
            Some(&[Action::Normal][..])
        );
    }

    #[test]
    fn bad_bindings_are_skipped_not_fatal() {
        let cfg = parse(
            r#"
[keys]
"hyper+x" = "close"
"alt+y" = "frobnicate"
"alt+u" = 5
"cmd+x" = "close"
"alt+z" = "mode nowhere"
"alt+o" = "close"
"#,
        );
        let (km, warnings) = keys::build_keymap_in(&cfg.keys, cfg.general.leader, None);
        assert_eq!(warnings.len(), 5, "{warnings:#?}");
        assert!(km.lookup_direct(&c("alt+y")).is_none());
        assert_eq!(km.lookup_direct(&c("alt+o")), Some(&[Action::Close][..]));
        assert!(
            km.lookup_direct(&c("alt+h")).is_some(),
            "the preset survived"
        );
    }

    #[test]
    fn user_presets_extend_builtins_and_cycles_stop() {
        let dir = scratch("presets");
        std::fs::write(
            dir.join("mine.toml"),
            "extends = \"tatami\"\n\"alt+h\" = \"focus right\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("a.toml"),
            "extends = \"b\"\n\"alt+x\" = \"close\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.toml"), "extends = \"a\"\n").unwrap();
        let keys = |p: &str| Keys {
            preset: p.into(),
            overrides: KeymapFile::default(),
        };
        let (km, w) = keys::build_keymap_in(&keys("mine"), Mods::ALT, Some(&dir));
        assert!(w.is_empty(), "{w:#?}");
        assert_eq!(
            km.lookup_direct(&c("alt+h")),
            Some(
                &[Action::Focus {
                    dir: Dir::Right,
                    wrap: false
                }][..]
            )
        );
        assert!(km.lookup_direct(&c("alt+l")).is_some());
        let (km, w) = keys::build_keymap_in(&keys("a"), Mods::ALT, Some(&dir));
        assert!(w.iter().any(|w| w.contains("too deep")), "{w:#?}");
        assert_eq!(km.lookup_direct(&c("alt+x")), Some(&[Action::Close][..]));
        // An unknown preset falls back to the built-in.
        let (km, w) = keys::build_keymap_in(&keys("nope"), Mods::ALT, Some(&dir));
        assert_eq!(w.len(), 1);
        assert!(km.lookup_direct(&c("alt+h")).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn describe_renders_command_words() {
        assert_eq!(
            describe(&[Action::Mode("workspaces".into())]),
            "+workspaces"
        );
        assert_eq!(describe(&[ws("3"), Action::Normal]), "workspace 3");
        assert_eq!(describe(&[Action::Help]), "help");
        assert_eq!(describe(&[Action::Normal]), "normal");
        assert_eq!(describe(&[]), "");
        for line in [
            "focus left",
            "move-node-to-workspace 3",
            "resize width -50",
            "resize smart +50",
            "layout floating tiling",
            "fullscreen",
            "enable toggle",
            "focus-monitor next",
            "profile save",
            "swap dfs-next",
            "move-node-to-own-workspace",
            "exec-and-forget open -a Terminal",
        ] {
            assert_eq!(describe(&Action::parse_chain(line).unwrap()), line);
        }
        // Flags are dropped for display.
        assert_eq!(
            describe(
                &Action::parse_chain("move-node-to-monitor left --focus-follows-window").unwrap()
            ),
            "move-node-to-monitor left"
        );
    }

    #[test]
    fn config_path_resolution() {
        use klug_paths::MapEnv;
        let dir = scratch("paths");
        let home = dir.join("home");
        let env = MapEnv::new().with_var("HOME", &home);
        assert_eq!(
            config_path_in(&env.clone().with_var("TATAMI_CONFIG", "/etc/t.toml")),
            PathBuf::from("/etc/t.toml")
        );
        let new = home.join(".klugutils/data/tatami");
        // Nothing there: the new folder, made or not.
        assert_eq!(config_path_in(&env), new.join("config/config.toml"));
        // The old files there, the new folder not: still the new one.
        std::fs::create_dir_all(home.join(".tatami")).unwrap();
        std::fs::write(home.join(".tatami/config.toml"), "").unwrap();
        std::fs::create_dir_all(home.join(".config/tatami")).unwrap();
        std::fs::write(home.join(".config/tatami/config.toml"), "").unwrap();
        assert_eq!(config_path_in(&env), new.join("config/config.toml"));
        // Migrated: data/tatami/config, whatever XDG_CONFIG_HOME says;
        // TATAMI_CONFIG still wins.
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(config_path_in(&env), new.join("config/config.toml"));
        assert_eq!(
            config_path_in(&env.clone().with_var("XDG_CONFIG_HOME", "/xdg")),
            new.join("config/config.toml")
        );
        assert_eq!(
            config_path_in(&env.clone().with_var("TATAMI_CONFIG", "/etc/t.toml")),
            PathBuf::from("/etc/t.toml")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
