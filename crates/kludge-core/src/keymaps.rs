//! User-customisable global keymaps, loaded from `~/.kludge/keymaps.toml`.
//!
//! ## Semantics
//!
//! **Additive only.** Every key kludge has hardcoded keeps working; this
//! file only lets the user *add* extra keys that map to the same actions.
//! If a user binding clashes with a built-in, the built-in runs first
//! and the user binding never fires for that key — kludge always wins.
//!
//! ## Format
//!
//! ```toml
//! [global]
//! "F2"      = "chat.focus"
//! "F6"      = "tab.prev"
//! "F7"      = "tab.next"
//! ```
//!
//! kludge itself ships no Ctrl or Alt bindings (zellij and the window
//! manager own those) and the parser still accepts `Ctrl+` / `Alt+` for
//! *your* bindings. Prefer F-keys: they fire even from input-capturing
//! tabs. Avoid F5 and F8–F11 — the editor's debugger owns them.
//!
//! Keys: `A-Z`, `0-9`, `F1`-`F12`, `Enter`/`Tab`/`Esc`/`Space`/`Backspace`,
//! `Up`/`Down`/`Left`/`Right`, `Home`/`End`, `PgUp`/`PgDn`, `Insert`/`Delete`,
//! plus single punctuation chars (`/`, `\`, `,`, etc.). Modifiers `Ctrl`,
//! `Alt`, `Shift` are joined with `+` and may appear in any order /
//! casing. Letter keys are case-insensitive (kludge lower-cases internally).

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

/// Every action a user binding can target. Kept narrow on purpose: only
/// the *globally addressable* operations are here. Per-tab keys (vim
/// motions, ex commands, file-tab `e`/`E`, …) are intentionally NOT in
/// scope for v1 — those live inside each tab's own dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    Process,
    Quit,
    ChatFocus,
    ChatCycle,
    TerminalCycle,
    ShellSuspend,
    TabNext,
    TabPrev,
    Tab(u8),
    /// Open the cross-app command palette (F4 built-in). User
    /// keymaps can bind this with `"palette"` so a remap to another
    /// F-key works without losing the default.
    Palette,
    /// Pin the which-key sheet for the level that's pending (or the
    /// `<leader>` sheet when nothing is). Pressing it again closes it.
    /// Bound as `"which_key.pin"`; also the palette word `keys`.
    WhichKey,
    /// Open the workspace search modal in Files mode (F3 built-in).
    /// Bound as `"search"`.
    Search,
    /// End this session for good — not just detach. Asks for
    /// confirmation in the palette first. Bound as `"session.end"`.
    EndSession,
}

/// Loaded keymap. Lookups are by `(KeyCode, KeyModifiers)` — we strip
/// `KeyEventKind` and the OS-specific `state` field so it doesn't matter
/// whether the terminal sent `Press` vs `Repeat`.
#[derive(Default, Clone)]
pub struct KeyMap {
    pub global: HashMap<(KeyCode, KeyModifiers), Action>,
}

impl KeyMap {
    /// Match an incoming `KeyEvent` against the user's global bindings.
    /// Letter keys are normalised to lowercase to spare the user from
    /// having to think about whether terminals send Shift+L as `'L'` or
    /// `'l'+SHIFT`.
    pub fn lookup_global(&self, key: &KeyEvent) -> Option<Action> {
        let (code, mods) = normalise(key.code, key.modifiers);
        self.global.get(&(code, mods)).copied()
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct File {
    global: BTreeMap<String, String>,
}

/// Read `~/.kludge/keymaps.toml`. If the file doesn't exist yet, write
/// the [`DEFAULT_KEYMAPS_TOML`] template (a documented stub with every
/// kludge built-in listed as a commented-out reference) and return an
/// empty map. Parse errors and individual unparseable bindings come
/// back in the `warnings` vector so the chat pane can surface them on
/// startup.
pub fn load() -> (KeyMap, Vec<String>) {
    let path = path();
    let mut warnings = Vec::new();
    let map = match fs::read_to_string(&path) {
        Ok(text) => parse(&text, &mut warnings),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(e) = write_default(&path) {
                warnings.push(format!(
                    "could not write default keymaps {}: {e}",
                    path.display()
                ));
            }
            KeyMap::default()
        }
        Err(e) => {
            warnings.push(format!("could not read {}: {e}", path.display()));
            KeyMap::default()
        }
    };
    (map, warnings)
}

fn path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".kludge").join("keymaps.toml");
    }
    PathBuf::from(".kludge/keymaps.toml")
}

fn write_default(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, DEFAULT_KEYMAPS_TOML)?;
    Ok(())
}

/// Stub written to `~/.kludge/keymaps.toml` on first run. The active
/// `[global]` table is empty — every kludge built-in is shown
/// commented-out as a reference, so the user can see what's already
/// bound and copy lines into the live section when they want to add
/// aliases.
const DEFAULT_KEYMAPS_TOML: &str = r#"# kludge keymaps - additive overlay on top of the hardcoded defaults.
# Lives at ~/.kludge/keymaps.toml. Reload requires restart (for now).
#
# ── Semantics ──
# Every key kludge has built-in keeps working. Entries here ADD extra
# keys for the same actions. If a user binding clashes with a built-in,
# the built-in wins - the user binding silently never fires for that
# key. To genuinely override a default you'd have to change kludge's
# source. By design.
#
# ── Format ──
# "<key>" = "<action>"
#
# Keys (case-insensitive):
#   A-Z, 0-9, F1-F12,
#   Enter, Tab, Esc, Space, Backspace, Delete, Insert,
#   Up, Down, Left, Right, Home, End, PgUp, PgDn,
#   plus any single punctuation char (/, \, ,, ;, ., etc.)
# Modifiers joined with `+`: Ctrl, Alt, Shift  (any order, any case)
#
# kludge ships no Ctrl / Alt bindings - zellij owns Ctrl and the window
# manager (AeroSpace) owns Alt. Prefer F-keys: they fire even from tabs
# that capture input (an editor buffer, an HTTP field). Avoid F5 and
# F8-F11: the editor's debugger owns them.
#
# Actions:
#   help              - toggle the `?` help overlay
#   process           - toggle the `~` system / process popup
#   quit              - quit kludge
#   chat.focus        - focus the chat input
#   chat.cycle        - cycle chat pane:  Collapsed -> Normal -> Maximized
#   terminal.cycle    - cycle terminal:   Hidden    -> Normal -> Maximized
#   shell.suspend     - suspend to $SHELL (exit shell to return)
#   tab.next          - next kludge tab
#   tab.prev          - previous kludge tab
#   tab.1 .. tab.9    - jump to tab N
#   palette           - open the cross-app command palette (F4 built-in)
#   which_key.pin     - pin the which-key chord sheet (palette word `keys`)
#   search            - workspace search modal, Files mode (F3 built-in)
#   session.end       - end this session for good (asks to confirm)
#
# Per-tab keys (vim motions, `:wq`, fold chords, the diff pane's `za`,
# the editor's `<leader> e`, etc.) are NOT remappable from this file -
# they live inside each tab's own dispatch.

# ── kludge defaults (already active - listed here for reference) ──
#
# "?"         = "help"
# "~"         = "process"
# "q"         = "quit"
# "i"         = "chat.focus"
# "\\"        = "chat.cycle"
# "`"         = "terminal.cycle"
# "!"         = "shell.suspend"
# "Tab"       = "tab.next"
# "Shift+Tab" = "tab.prev"
# "1"         = "tab.1"
# "2"         = "tab.2"
# "3"         = "tab.3"
# "4"         = "tab.4"
# "5"         = "tab.5"
# "6"         = "tab.6"
# "7"         = "tab.7"
# "8"         = "tab.8"
# "9"         = "tab.9"
# "F1"        = "help"
# "F3"        = "search"
# "F4"        = "palette"
#
# Not remappable here, but built in: `<leader> 1..9` jumps to tab N,
# `<leader> c` / `<leader> s` cycle chat / terminal, `<leader> ?` help.

# ── Common additions (uncomment / edit to enable) ──
#
# F2 to focus chat from anywhere, even inside an editor buffer:
# "F2"     = "chat.focus"
#
# F6 / F7 to step through tabs from anywhere:
# "F6"     = "tab.prev"
# "F7"     = "tab.next"
#
# F12 for the system / process popup:
# "F12"    = "process"

[global]
"#;


fn parse(text: &str, warnings: &mut Vec<String>) -> KeyMap {
    let file: File = match toml::from_str(text) {
        Ok(f) => f,
        Err(e) => {
            warnings.push(format!("parse error: {e}"));
            return KeyMap::default();
        }
    };
    let mut map = KeyMap::default();
    for (k, v) in file.global {
        let key = match parse_key(&k) {
            Ok(k) => k,
            Err(e) => {
                warnings.push(format!("[global] `{k}`: {e}"));
                continue;
            }
        };
        let action = match parse_action(&v) {
            Ok(a) => a,
            Err(e) => {
                warnings.push(format!("[global] `{k}` -> `{v}`: {e}"));
                continue;
            }
        };
        map.global.insert(key, action);
    }
    map
}

/// Parse "Ctrl+P" / "Alt+Shift+F1" / "F12" / "Up" / "Tab" / etc. into a
/// `(KeyCode, KeyModifiers)` pair we can match against incoming events.
fn parse_key(s: &str) -> Result<(KeyCode, KeyModifiers), String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty key".into());
    }
    let mut mods = KeyModifiers::NONE;
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    let (key_token, mod_tokens) = parts.split_last().unwrap();
    for m in mod_tokens {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "c" => mods |= KeyModifiers::CONTROL,
            "alt" | "meta" | "m" => mods |= KeyModifiers::ALT,
            "shift" | "s" => mods |= KeyModifiers::SHIFT,
            other => return Err(format!("unknown modifier `{other}`")),
        }
    }
    let code = parse_keycode(key_token)?;
    Ok(normalise(code, mods))
}

fn parse_keycode(token: &str) -> Result<KeyCode, String> {
    if token.is_empty() {
        return Err("empty key token".into());
    }
    let lower = token.to_ascii_lowercase();
    // Function keys: f1..f12 (case-insensitive).
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u8>() {
            if (1..=12).contains(&n) {
                return Ok(KeyCode::F(n));
            }
        }
    }
    Ok(match lower.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backtab" | "shift+tab" => KeyCode::BackTab,
        "esc" | "escape" => KeyCode::Esc,
        "space" => KeyCode::Char(' '),
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        _ if token.chars().count() == 1 => KeyCode::Char(token.chars().next().unwrap()),
        other => return Err(format!("unknown key `{other}`")),
    })
}

fn parse_action(s: &str) -> Result<Action, String> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("tab.") {
        if let Ok(n) = rest.parse::<u8>() {
            if (1..=9).contains(&n) {
                return Ok(Action::Tab(n));
            }
        }
        return Err(format!("`tab.<n>` needs n in 1..=9 (got `{rest}`)"));
    }
    Ok(match s {
        "help" => Action::Help,
        "process" => Action::Process,
        "quit" => Action::Quit,
        "chat.focus" => Action::ChatFocus,
        "chat.cycle" => Action::ChatCycle,
        "terminal.cycle" => Action::TerminalCycle,
        "shell.suspend" => Action::ShellSuspend,
        "tab.next" => Action::TabNext,
        "tab.prev" => Action::TabPrev,
        "palette" => Action::Palette,
        "which_key.pin" => Action::WhichKey,
        "search" => Action::Search,
        "session.end" => Action::EndSession,
        other => {
            return Err(format!(
                "unknown action `{other}` (try help / process / quit / chat.focus / chat.cycle / terminal.cycle / shell.suspend / tab.next / tab.prev / tab.<1..9> / palette / which_key.pin / search / session.end)"
            ));
        }
    })
}

/// Normalise a `(KeyCode, KeyModifiers)` so user-written `"Ctrl+A"` and
/// terminal-emitted `KeyCode::Char('a') + CONTROL` end up as the same
/// lookup key. We:
///
/// 1. Lowercase ASCII letters in `KeyCode::Char` (terminals send `'a'`
///    for plain `a` and `'A'` for `Shift+a`, both with `SHIFT` stripped
///    from `mods` when the letter case already encodes it).
/// 2. Drop the `SHIFT` flag from modifiers when the key is a single
///    `Char`, since the case of the char already conveys it.
fn normalise(code: KeyCode, mods: KeyModifiers) -> (KeyCode, KeyModifiers) {
    match code {
        KeyCode::Char(c) if c.is_ascii_alphabetic() => {
            let lower = c.to_ascii_lowercase();
            let stripped = mods - KeyModifiers::SHIFT;
            (KeyCode::Char(lower), stripped)
        }
        _ => (code, mods),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_simple() {
        assert_eq!(
            parse_key("F1").unwrap(),
            (KeyCode::F(1), KeyModifiers::NONE)
        );
        assert_eq!(
            parse_key("Ctrl+P").unwrap(),
            (KeyCode::Char('p'), KeyModifiers::CONTROL)
        );
        assert_eq!(
            parse_key("alt+1").unwrap(),
            (KeyCode::Char('1'), KeyModifiers::ALT)
        );
        assert_eq!(
            parse_key("Shift+Tab").unwrap(),
            (KeyCode::Tab, KeyModifiers::SHIFT)
        );
    }

    #[test]
    fn lookup_normalises_letter_case() {
        let mut km = KeyMap::default();
        km.global.insert(
            normalise(KeyCode::Char('a'), KeyModifiers::CONTROL),
            Action::Help,
        );
        // Terminal sends Ctrl+Shift+A as Char('A') with CONTROL+SHIFT —
        // our normaliser collapses both forms onto the same lookup key,
        // so a binding for "Ctrl+A" matches either way.
        let ev = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        assert_eq!(km.lookup_global(&ev), Some(Action::Help));
    }

    #[test]
    fn action_tab_n() {
        assert_eq!(parse_action("tab.3").unwrap(), Action::Tab(3));
        assert!(parse_action("tab.0").is_err());
        assert!(parse_action("tab.10").is_err());
    }

    #[test]
    fn session_end_is_a_bindable_action() {
        assert_eq!(parse_action("session.end").unwrap(), Action::EndSession);
    }

    #[test]
    fn default_template_parses_clean() {
        // The stub we ship to ~/.kludge/keymaps.toml on first run must
        // round-trip through our own parser without warnings — every
        // active line in it has to be a valid `<key> = <action>` pair.
        let mut w = Vec::new();
        let map = parse(super::DEFAULT_KEYMAPS_TOML, &mut w);
        assert!(w.is_empty(), "default template emitted warnings: {w:?}");
        // The stub's `[global]` table is intentionally empty (everything
        // is commented out); if someone uncomments lines here they
        // should still parse, but the shipped state should be 0.
        assert_eq!(map.global.len(), 0);
    }

    #[test]
    fn warnings_collected() {
        let mut w = Vec::new();
        let map = parse(
            r#"
            [global]
            "F1" = "help"
            "Bogus+X" = "help"
            "Ctrl+Q" = "fly.away"
            "#,
            &mut w,
        );
        assert_eq!(map.global.len(), 1);
        assert_eq!(w.len(), 2);
    }
}
