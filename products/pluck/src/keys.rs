//! Pluck's panel keys, in one table (plan `docs/plans/help-across-products.md`
//! at the klugutils root): the Help view (`Ctrl+/`, `app/help.rs`),
//! Settings › Help and the footer's panel-wide hints all read [`KEYS`], so
//! what they say cannot drift apart.
//!
//! The keys themselves are still taken where each view handles them
//! (`app.rs`'s `handle_keys` and the views' handlers): this table is what
//! they are called, one row per key (or keys folded: `Ctrl+1-9`), placed in
//! the shared layout's sections ([`klug_help::Section`]): what you can type
//! into first, the keys every klugutils product has (`Ctrl` is Pluck's
//! leader; `Cmd` works too on macOS, unlabelled), then Pluck's own, by view.

use klug_help::{Common, Help, Row, Section, join_keys};

use crate::app::{EXPAND_KEY, TUCK_KEY};
use crate::config::Config;

/// Where a row of [`KEYS`] goes in the help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The Type section: a text surface, or how to get one.
    Type,
    /// The shared section, in `Common`'s wording (`noun`: the thing).
    Common(Common, &'static str),
    /// The shared section, in this row's own wording.
    Shared,
    /// Pluck's section, under this view's name.
    In(&'static str),
}

/// One row of the table: its keys (folded by `klug_help::join_keys`), what
/// they do, and where the help puts them. `hint` is the footer's word for
/// it (empty: the key alone, as `Esc`); only the panel-wide keys have one.
#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub keys: &'static [&'static str],
    pub what: &'static str,
    pub place: Place,
    pub hint: &'static str,
}

impl Binding {
    /// The keys as the help shows them (`Ctrl+Backspace/Delete`).
    pub fn label(&self) -> String {
        join_keys(self.keys)
    }

    /// The footer's hint: `Ctrl+, settings`, `Esc`.
    pub fn hint(&self) -> String {
        let key = self.keys.first().copied().unwrap_or_default();
        if self.hint.is_empty() {
            key.to_string()
        } else {
            format!("{key} {}", self.hint)
        }
    }
}

const fn row(keys: &'static [&'static str], what: &'static str, place: Place) -> Binding {
    Binding {
        keys,
        what,
        place,
        hint: "",
    }
}

// The panel-wide keys the footers name (`app::view_footer_text`).

/// `Ctrl+/`: this help (the note editor keeps it for its own keys sheet).
pub const HELP: Binding = Binding {
    keys: &["Ctrl+/"],
    what: "",
    place: Place::Common(Common::Help, ""),
    hint: "help",
};
pub const SETTINGS: Binding = Binding {
    keys: &["Ctrl+,"],
    what: "Settings (its own window)",
    place: Place::Shared,
    hint: "settings",
};
pub const OPEN: Binding = Binding {
    keys: &["Enter"],
    what: "open, paste or run the highlighted row",
    place: Place::Shared,
    hint: "open",
};
pub const BACK: Binding = Binding {
    keys: &["Left"],
    what: "back up a level (with nothing typed)",
    place: Place::Shared,
    hint: "back",
};
pub const ESC: Binding = Binding {
    keys: &["Esc"],
    what: "back; at the top, close the panel",
    place: Place::Shared,
    hint: "",
};
pub const TUCK: Binding = Binding {
    keys: &[TUCK_KEY],
    what: "in every view: tuck the panel away, everything kept (a run keeps going); again, from any app: back",
    place: Place::Shared,
    hint: "tuck away",
};
/// `Space` on the main menu (or a group) with nothing typed: jump mode
/// (3.35.0). 3.47.0: the menu's footer names it while nothing is typed;
/// typed text takes a space as a space, so the hint goes then.
pub const JUMP: Binding = Binding {
    keys: &["Space"],
    what: "on an empty main-menu search: jump keys, one letter per entry",
    place: Place::Type,
    hint: "jump keys",
};

/// Every key of the panel, in the order the help lists them (within a
/// section, groups in the order they first appear).
pub const KEYS: &[Binding] = &[
    // ── Type ──
    row(
        &["(search field)"],
        "at the main menu: search every source; in a source: narrow its list",
        Place::Type,
    ),
    JUMP,
    // `/` alone: a fold would read `/words` as two keys.
    row(
        &["/"],
        "in Repos, then words: search the code (Enter searches now, Esc leaves)",
        Place::Type,
    ),
    row(
        &["(this help)"],
        "type to filter it; Esc clears, then closes",
        Place::Type,
    ),
    // ── Shared ──
    HELP,
    // 3.50.0: second, so it is seen ("its just not mentioned anywhere").
    TUCK,
    row(
        &["Up", "Down"],
        "move the highlight (a reading view: scroll)",
        Place::Shared,
    ),
    OPEN,
    row(
        &["Right"],
        "open the highlighted source or group",
        Place::Shared,
    ),
    BACK,
    ESC,
    row(
        &["Tab", "Shift+Tab"],
        "",
        Place::Common(Common::NextPrev, "section"),
    ),
    SETTINGS,
    row(
        &[EXPAND_KEY],
        "a reading view: more room, or compact again",
        Place::Shared,
    ),
    // ── Pluck: by view ──
    row(
        &["a-z"],
        "jump mode: open the entry of that letter",
        Place::In("Main menu"),
    ),
    row(&["Esc"], "jump mode: leave it", Place::In("Main menu")),
    row(
        &["Enter"],
        "paste the item (copy, with paste on select off)",
        Place::In("Clipboard"),
    ),
    row(&["Ctrl+p"], "pin or unpin", Place::In("Clipboard")),
    row(
        &["Ctrl+s"],
        "save a text item as a Secret (name it, then Enter)",
        Place::In("Clipboard"),
    ),
    row(
        &["Ctrl+n"],
        "name the item (a secret: rename)",
        Place::In("Clipboard"),
    ),
    row(
        &[
            "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8",
            "Ctrl+9",
        ],
        "bind the item to slot 1-9 (pinned first)",
        Place::In("Clipboard"),
    ),
    row(
        &["Ctrl+o"],
        "view a secret (masked) or a text item read-only, JSON formatted",
        Place::In("Clipboard"),
    ),
    row(
        &["Ctrl+i"],
        "a curl command: the Import curl form, on it",
        Place::In("Clipboard"),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "delete the item",
        Place::In("Clipboard"),
    ),
    row(&["Enter"], "open the note", Place::In("Notes")),
    row(&["Ctrl+Enter"], "paste the note's text", Place::In("Notes")),
    row(&["Ctrl+n"], "a new note", Place::In("Notes")),
    row(
        &["Ctrl+o"],
        "view it read-only, JSON formatted",
        Place::In("Notes"),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "delete the note",
        Place::In("Notes"),
    ),
    row(
        &["Enter", "Tab"],
        "the label: on to the body",
        Place::In("Note editor"),
    ),
    row(&["Ctrl+l"], "back to the label", Place::In("Note editor")),
    row(
        &["Ctrl+Enter", "Ctrl+Shift+n"],
        "save and close",
        Place::In("Note editor"),
    ),
    row(
        &["Esc"],
        "save and back (the keys sheet, the find bar close first)",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+/"],
        "the editing keys sheet (in the editor, in place of this help)",
        Place::In("Note editor"),
    ),
    row(&["Ctrl+f"], "find", Place::In("Note editor")),
    row(&["Ctrl+h"], "replace", Place::In("Note editor")),
    row(
        &["Ctrl+g", "Ctrl+Shift+g"],
        "next / previous match",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+d"],
        "duplicate the line (or the lines selected)",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+Shift+k"],
        "delete the line",
        Place::In("Note editor"),
    ),
    row(
        &["Alt+Up", "Alt+Down"],
        "move the line up / down",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+Shift+l", "Ctrl+Shift+x"],
        "a - bullet / a - [ ] box (again: ticks it)",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+Shift+f"],
        "format JSON (the selection, or the whole note)",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+Shift+m", "Ctrl+Shift+w"],
        "monospace (this note) / wrap long lines",
        Place::In("Note editor"),
    ),
    row(
        &["Ctrl+Shift+e"],
        "open in Kludge, or in $VISUAL / $EDITOR",
        Place::In("Note editor"),
    ),
    row(&["Enter"], "SIGTERM the process", Place::In("Processes")),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "SIGKILL the process",
        Place::In("Processes"),
    ),
    row(
        &["Enter"],
        "show the workspace, or focus the window",
        Place::In("Windows (Tatami)"),
    ),
    row(
        &["Ctrl+m"],
        "a window: move it to a workspace picked by name (a new name makes one)",
        Place::In("Windows (Tatami)"),
    ),
    row(
        &["Ctrl+n"],
        "a new workspace, named here (on the monitor Tatami calls current)",
        Place::In("Windows (Tatami)"),
    ),
    row(
        &["Ctrl+r"],
        "a workspace: rename it",
        Place::In("Windows (Tatami)"),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "a window: close it; a workspace: delete it (press twice; only an empty one)",
        Place::In("Windows (Tatami)"),
    ),
    row(
        &["Enter"],
        "a shell in the container (stopped: start it; the machine: ssh)",
        Place::In("Containers"),
    ),
    row(&["Ctrl+l"], "follow its logs", Place::In("Containers")),
    row(&["Ctrl+s"], "stop it", Place::In("Containers")),
    row(
        &["Ctrl+a"],
        "show stopped containers too, or running only",
        Place::In("Containers"),
    ),
    row(
        &["Ctrl+r"],
        "load the level again",
        Place::In("A source's levels"),
    ),
    row(
        &["Ctrl+e"],
        "a level of keys (Kludge profiles, Issei env): reveal or hide the values",
        Place::In("A source's levels"),
    ),
    row(
        &["Ctrl+n"],
        "a level of keys: a new key (name, Enter, then its value)",
        Place::In("A source's levels"),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "a key: delete it (press twice)",
        Place::In("A source's levels"),
    ),
    row(
        &["Ctrl+s", "Ctrl+e"],
        "typing a key's value: secret on / off, show / hide it",
        Place::In("A source's levels"),
    ),
    row(
        &["Ctrl+Enter"],
        "send or run at once, in the panel (a collection or folder: run it)",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+o"],
        "the row's last run",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+c", "Ctrl+t"],
        "copy (a request: as curl) / copy its token",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+p"],
        "a code hit: copy repo/path:line",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+Shift+Enter"],
        "a request: Edit and send",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Shift+Enter"],
        "a flow: Edit and send, filled from it",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+Shift+e"],
        "a request: open it in Kludge",
        Place::In("Kludge and HTTP"),
    ),
    row(
        &["Ctrl+Enter"],
        "launch (--force after pre-flight warnings); a story: its branch",
        Place::In("Issei"),
    ),
    row(&["Ctrl+o"], "the row's last run", Place::In("Issei")),
    row(
        &["Ctrl+c"],
        "copy (a project's root, a story's URL, a value)",
        Place::In("Issei"),
    ),
    row(
        &["Ctrl+g", "Ctrl+k"],
        "Running in Ply: go to its pane / stop it",
        Place::In("Issei"),
    ),
    row(&["Ctrl+t"], "a Run row: test it", Place::In("Issei")),
    row(
        &["Ctrl+p"],
        "a Run row: a one-off env policy for the next launch",
        Place::In("Issei"),
    ),
    row(&["Shift+Enter"], "a Run row: debug it", Place::In("Issei")),
    row(
        &["Left", "Right"],
        "a Run row, nothing typed: its env",
        Place::In("Issei"),
    ),
    row(
        &["Space"],
        "the debug chooser: debug or run the app",
        Place::In("Issei"),
    ),
    row(
        &["Ctrl+Enter"],
        "a deleted version: restore it (press twice)",
        Place::In("Artifactory"),
    ),
    row(
        &["Ctrl+u"],
        "a login: copy the username",
        Place::In("Passwords"),
    ),
    row(
        &["Ctrl+o"],
        "a login: open the site, then copy the password",
        Place::In("Passwords"),
    ),
    row(
        &["Ctrl+e"],
        "a field of an open login: show or hide it",
        Place::In("Passwords"),
    ),
    row(
        &["Shift+Enter"],
        "open in a pane, not a tab",
        Place::In("Browser"),
    ),
    row(&["Ctrl+Enter"], "open private", Place::In("Browser")),
    row(
        &["Ctrl+g"],
        "a pull request: its code, in Repos",
        Place::In("Browser"),
    ),
    row(
        &["Ctrl+c"],
        "text results: copy the answer (or the block highlighted)",
        Place::In("Browser"),
    ),
    row(
        &["Space"],
        "nothing typed: mark a file or folder",
        Place::In("Repos"),
    ),
    row(
        &["Ctrl+s"],
        "save what is marked (or the row)",
        Place::In("Repos"),
    ),
    row(&["Ctrl+c"], "copy the file's contents", Place::In("Repos")),
    row(&["Ctrl+p"], "copy the raw link", Place::In("Repos")),
    row(
        &["Shift+Enter"],
        "the row's page, in a pane of the browser",
        Place::In("Repos"),
    ),
    row(
        &["Backspace"],
        "nothing typed, in a repository: up a level",
        Place::In("Repos"),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "the list: forget a repository",
        Place::In("Repos"),
    ),
    row(
        &["Left", "Right"],
        "the save form: its choices",
        Place::In("Repos"),
    ),
    row(
        &["Ctrl+Enter"],
        "the save form: overwrite",
        Place::In("Repos"),
    ),
    row(
        &["Up", "Down", "PageUp", "PageDown", "Home", "End"],
        "scroll (End in a run: follow its output)",
        Place::In("Reading a detail"),
    ),
    row(&["Left", "Esc"], "back", Place::In("Reading a detail")),
    row(
        &["Ctrl+c"],
        "copy the text (the real values)",
        Place::In("Reading a detail"),
    ),
    row(
        &["Ctrl+e"],
        "reveal or hide its secrets",
        Place::In("Reading a detail"),
    ),
    row(
        &["Ctrl+j"],
        "copy a JSON body pretty-printed",
        Place::In("Reading a detail"),
    ),
    row(
        &["Ctrl+k"],
        "stop a running run",
        Place::In("Reading a detail"),
    ),
    row(
        &["Ctrl+Enter"],
        "what Ctrl+Enter does on its row (run, launch, restore)",
        Place::In("Reading a detail"),
    ),
    row(
        &["Left", "Right"],
        "fold or go up / unfold or go in",
        Place::In("JSON and code"),
    ),
    row(&["Enter"], "fold or unfold", Place::In("JSON and code")),
    row(
        &["Ctrl+-", "Ctrl+=", "Ctrl+0"],
        "fold all / unfold all",
        Place::In("JSON and code"),
    ),
    row(
        &["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4"],
        "fold to depth 1-4",
        Place::In("JSON and code"),
    ),
    row(&["Ctrl+f"], "find", Place::In("JSON and code")),
    row(
        &["Ctrl+g", "Ctrl+Shift+g"],
        "next / previous match",
        Place::In("JSON and code"),
    ),
    row(
        &["Ctrl+y", "Ctrl+p"],
        "copy the value (code: the lines) / its path",
        Place::In("JSON and code"),
    ),
    row(
        &["Ctrl+Shift+e"],
        "open it in Kludge (code: at the line)",
        Place::In("JSON and code"),
    ),
    row(
        &["Shift+Up", "Shift+Down"],
        "code: select lines",
        Place::In("JSON and code"),
    ),
    row(
        &["Alt+Down", "Alt+Up"],
        "code: the next / previous hit",
        Place::In("JSON and code"),
    ),
    row(
        &["Tab", "Shift+Tab"],
        "next / previous field",
        Place::In("Import curl form"),
    ),
    row(
        &["Up", "Down"],
        "a suggestion (Tab picks it)",
        Place::In("Import curl form"),
    ),
    row(&["Ctrl+Enter"], "import", Place::In("Import curl form")),
    row(&["Esc"], "cancel", Place::In("Import curl form")),
    row(
        &["Ctrl+Enter"],
        "send once (nothing saved)",
        Place::In("Edit and send"),
    ),
    row(
        &["Ctrl+d"],
        "the request as sent (again, Esc or Left: the form)",
        Place::In("Edit and send"),
    ),
    row(
        &["Ctrl+s"],
        "a provider's form: save the body as its entry",
        Place::In("Edit and send"),
    ),
    row(&["Ctrl+n"], "add a header", Place::In("Edit and send")),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "remove the header",
        Place::In("Edit and send"),
    ),
    row(
        &["Left", "Right"],
        "the Auth row: its choice",
        Place::In("Edit and send"),
    ),
    row(&["Esc"], "back", Place::In("Edit and send")),
];

/// The global hotkeys set in Settings › Hotkeys (empty: off), in the
/// order Settings lists them.
fn hotkeys(cfg: &Config) -> Vec<(String, &'static str)> {
    let mut v: Vec<(String, &'static str)> = [
        (&cfg.toggle_hotkey, "the panel, on Clipboard (toggle)"),
        (&cfg.menu_hotkey, "the main menu (again: jump keys)"),
        (&cfg.notes_hotkey, "a new note"),
        (&cfg.processes_hotkey, "Processes"),
        (&cfg.browser_hotkey, "Browser"),
        (&cfg.passwords_hotkey, "Passwords"),
        (&cfg.tatami_hotkey, "Windows (Tatami)"),
        (&cfg.containers_hotkey, "Containers"),
        (&cfg.kludge_hotkey, "Kludge"),
        (&cfg.http_hotkey, "HTTP"),
        (&cfg.issei_hotkey, "Issei"),
        (&cfg.artifactory_hotkey, "Artifactory"),
        (&cfg.copy_hotkey, "copy in the app you are in"),
    ]
    .into_iter()
    .filter(|(k, _)| !k.trim().is_empty())
    .map(|(k, what)| (k.trim().to_string(), what))
    .collect();
    let slot = cfg.slot_modifier.trim();
    if !slot.is_empty() {
        v.push((format!("{slot}+1-9"), "paste slot 1-9, no panel"));
    }
    v
}

/// The group the global hotkeys go under.
pub const HOTKEYS_GROUP: &str = "Anywhere (Settings › Hotkeys)";

/// Pluck's help: [`KEYS`], then the global hotkeys `cfg` sets.
pub fn help(cfg: &Config) -> Help {
    let mut h = Help::new(crate::brand::APP_NAME, "Ctrl");
    for b in KEYS {
        match b.place {
            Place::Type => h.typed(&b.label(), b.what),
            Place::Common(c, noun) => h.shared(c, noun, b.keys),
            Place::Shared => h.push(Row {
                section: Section::Shared,
                group: String::new(),
                keys: b.label(),
                what: b.what.to_string(),
            }),
            Place::In(group) => h.product(group, &b.label(), b.what),
        }
    }
    for (keys, what) in hotkeys(cfg) {
        h.product(HOTKEYS_GROUP, &keys, what);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_help::{Line, expand_keys};

    fn sample() -> Help {
        help(&Config::default())
    }

    /// Test 1 of the plan: the sections in `Section::ORDER`, Type first.
    #[test]
    fn the_sections_come_in_the_shared_order_type_first() {
        let h = sample();
        assert_eq!(h.sections(), Section::ORDER.to_vec());
        assert_eq!(h.sections()[0], Section::Type);
        let headings: Vec<String> = h
            .lines()
            .into_iter()
            .filter_map(|l| match l {
                Line::Heading(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            [
                "Type".to_string(),
                "Shared keys (leader: Ctrl)".to_string(),
                format!("{} keys", crate::brand::APP_NAME),
            ]
        );
    }

    /// Test 2: every key of every row of the table is in the help.
    #[test]
    fn every_binding_of_the_table_is_in_the_help() {
        let h = sample();
        let mut n = 0;
        for b in KEYS {
            for k in b.keys {
                assert!(h.covers(k), "{k} ({}) is not in the help", b.what);
                n += 1;
            }
            // The fold reads back to the same keys.
            assert_eq!(expand_keys(&b.label()), b.keys.to_vec(), "{:?}", b.keys);
        }
        assert!(n > 100, "{n}");
        // And the global hotkeys Settings sets.
        let cfg = Config::default();
        assert!(h.covers(&cfg.toggle_hotkey), "{}", cfg.toggle_hotkey);
        assert!(h.covers(&cfg.menu_hotkey));
    }

    /// The footers' panel-wide hints are the table's rows.
    #[test]
    fn the_footer_hints_come_from_the_table() {
        assert_eq!(SETTINGS.hint(), "Ctrl+, settings");
        assert_eq!(HELP.hint(), "Ctrl+/ help");
        assert_eq!(BACK.hint(), "Left back");
        assert_eq!(ESC.hint(), "Esc");
        assert_eq!(TUCK.hint(), "Ctrl+Shift+h tuck away");
        assert_eq!(OPEN.hint(), "Enter open");
        assert_eq!(JUMP.hint(), "Space jump keys");
        for b in [HELP, SETTINGS, OPEN, BACK, ESC, TUCK, JUMP] {
            assert!(
                KEYS.iter().any(|k| k.keys == b.keys && k.place == b.place),
                "{:?} is not in KEYS",
                b.keys
            );
        }
        // Pluck's leader as the footers spell it.
        assert_eq!(crate::platform::MOD_LABEL, "Ctrl+");
    }

    /// 3.50.0, "its just not mentioned anywhere": the tuck key is the
    /// shared keys' second row (every view's help has it, right after
    /// Ctrl+/), and Settings › Hotkeys names it with the others.
    #[test]
    fn the_tuck_key_is_near_the_top_of_the_shared_keys_and_in_settings() {
        let shared: Vec<&Binding> = KEYS
            .iter()
            .filter(|b| matches!(b.place, Place::Common(..) | Place::Shared))
            .collect();
        assert_eq!(shared[1].keys, [TUCK_KEY]);
        assert!(shared[1].what.starts_with("in every view: "));
        assert!(sample().covers(TUCK_KEY));
        let (name, what) = crate::settings::TUCK_ROW;
        assert_eq!(name, "Tuck away");
        assert!(what.starts_with("Ctrl+Shift+h in any view"), "{what}");
    }

    /// Tatami's workspace keys (Unreleased) are in the help, under the
    /// Windows view; the numbered `Ctrl+1-9` that went with numbered
    /// workspaces is not.
    #[test]
    fn the_tatami_workspace_keys_are_in_the_help() {
        let h = sample().filter("workspace");
        let text = h.render(200);
        for (key, what) in [
            (
                "Ctrl+n",
                "a new workspace, named here (on the monitor Tatami calls current)",
            ),
            ("Ctrl+r", "a workspace: rename it"),
            (
                "Ctrl+Backspace/Delete",
                "a window: close it; a workspace: delete it (press twice; only an empty one)",
            ),
            (
                "Ctrl+m",
                "a window: move it to a workspace picked by name (a new name makes one)",
            ),
        ] {
            assert!(h.covers(key.split('/').next().unwrap()), "{key}");
            assert!(
                text.lines().any(|l| l.contains(key) && l.contains(what)),
                "{key} {what}\n{text}"
            );
        }
        assert!(text.contains("Windows (Tatami)"));
        assert!(!text.contains("send the window to workspace 1-9"));
    }

    /// A hotkey left empty in Settings is off: no row.
    #[test]
    fn an_empty_hotkey_has_no_row() {
        let cfg = Config {
            tatami_hotkey: String::new(),
            containers_hotkey: "Ctrl+Shift+d".into(),
            ..Config::default()
        };
        let h = help(&cfg).filter("anywhere");
        assert!(h.covers("Ctrl+Shift+d"));
        assert!(!h.render(100).contains("Windows (Tatami)"));
    }
}
