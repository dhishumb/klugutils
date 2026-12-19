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

use klug_help::{Common, Help, Hint, Row, Section, join_keys};

use crate::app::{EXPAND_KEY, TUCK_KEY};
use crate::config::Config;

/// The help's topics for Pluck's own keys (its groups, `Place::In`): one
/// per view, named as the main menu names the view (the product behind it
/// in brackets), so the help's "Here" is the view you are in
/// (`app::PluckApp::help_here`).
pub mod topic {
    pub const MAIN: &str = "Main menu";
    pub const CLIPBOARD: &str = "Clipboard";
    pub const NOTES: &str = "Notes";
    pub const NOTE_EDITOR: &str = "Note editor";
    pub const PASSWORDS: &str = "Passwords (Yoink)";
    pub const BROWSER: &str = "Browser (Ermine)";
    pub const REPOS: &str = "Repos";
    pub const FOLDERS: &str = "Folders (git)";
    pub const KLUDGE: &str = "Code, data and HTTP (Kludge)";
    pub const ISSEI: &str = "Projects (Issei)";
    pub const CONTAINERS: &str = "Containers";
    pub const ARTIFACTORY: &str = "Artifacts (Artifactory)";
    pub const WINDOWS: &str = "Windows (Tatami)";
    pub const PROCESSES: &str = "Processes";
    pub const APPS: &str = "Apps";
    pub const KEYS: &str = "Keys (every product)";
    pub const MENU: &str = "pluck menu";
    pub const LEVELS: &str = "A source's levels";
    pub const DETAIL: &str = "Reading a detail";
    pub const JSON: &str = "JSON and code";
    pub const CURL_FORM: &str = "Import curl form";
    pub const EDIT_SEND: &str = "Edit and send";
    pub const HELP: &str = "This help";
}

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
        self.entry().text()
    }

    /// The hint as a hint line's entry (`klug_help::one_line`).
    pub fn entry(&self) -> Hint {
        Hint::new(self.keys.first().copied().unwrap_or_default(), self.hint)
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
/// 3.51.0: the tail of every footer, `Ctrl+/ keys` (`klug_help::one_line`).
pub const HELP: Binding = Binding {
    keys: &["Ctrl+/", "Ctrl+Shift+/"],
    what: "",
    place: Place::Common(Common::Help, ""),
    hint: "keys",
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
    keys: &["Space", "Shift+Space"],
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
        "type to filter every topic (each hit names its topic); Esc clears, then closes",
        Place::Type,
    ),
    row(
        &["(Keys)"],
        "System › Keys, then a word: every installed product's keys that hold it",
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
        Place::In(topic::MAIN),
    ),
    row(&["Esc"], "jump mode: leave it", Place::In(topic::MAIN)),
    row(
        &["Enter"],
        "paste the item (copy, with paste on select off)",
        Place::In(topic::CLIPBOARD),
    ),
    row(&["Ctrl+p"], "pin or unpin", Place::In(topic::CLIPBOARD)),
    row(
        &["Ctrl+s"],
        "save a text item as a Secret (name it, then Enter)",
        Place::In(topic::CLIPBOARD),
    ),
    row(
        &["Ctrl+n"],
        "name the item (a secret: rename)",
        Place::In(topic::CLIPBOARD),
    ),
    row(
        &[
            "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8",
            "Ctrl+9",
        ],
        "bind the item to slot 1-9 (pinned first)",
        Place::In(topic::CLIPBOARD),
    ),
    row(
        &["Ctrl+o"],
        "view a secret (masked) or a text item read-only, JSON formatted",
        Place::In(topic::CLIPBOARD),
    ),
    row(
        &["Ctrl+i"],
        "a curl command: the Import curl form, on it",
        Place::In(topic::CLIPBOARD),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "delete the item",
        Place::In(topic::CLIPBOARD),
    ),
    row(&["Enter"], "open the note", Place::In(topic::NOTES)),
    row(
        &["Ctrl+Enter"],
        "paste the note's text",
        Place::In(topic::NOTES),
    ),
    row(&["Ctrl+n"], "a new note", Place::In(topic::NOTES)),
    row(
        &["Ctrl+o"],
        "view it read-only, JSON formatted",
        Place::In(topic::NOTES),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "delete the note",
        Place::In(topic::NOTES),
    ),
    row(
        &["Enter", "Tab"],
        "the label: on to the body",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+l"],
        "back to the label",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Enter", "Ctrl+Shift+n"],
        "save and close",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Esc"],
        "save and back (the keys sheet, the find bar close first)",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+/"],
        "the editing keys sheet (in the editor, in place of this help)",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(&["Ctrl+f"], "find", Place::In(topic::NOTE_EDITOR)),
    row(&["Ctrl+h"], "replace", Place::In(topic::NOTE_EDITOR)),
    // 3.51.0: the find bar's own keys (its footer said them; the help
    // did not).
    row(
        &["Enter", "Shift+Enter"],
        "the find bar: next / previous match",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Enter", "Alt+Enter"],
        "the replace bar: replace this one / replace all",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Tab", "Shift+Tab"],
        "the find bar: find ↔ replace",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+g", "Ctrl+Shift+g"],
        "next / previous match",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+d"],
        "duplicate the line (or the lines selected)",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Shift+k"],
        "delete the line",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Alt+Up", "Alt+Down"],
        "move the line up / down",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Shift+l", "Ctrl+Shift+x"],
        "a - bullet / a - [ ] box (again: ticks it)",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Shift+f"],
        "format JSON (the selection, or the whole note)",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Shift+m", "Ctrl+Shift+w"],
        "monospace (this note) / wrap long lines",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Ctrl+Shift+e"],
        "open in Kludge, or in $VISUAL / $EDITOR",
        Place::In(topic::NOTE_EDITOR),
    ),
    row(
        &["Enter"],
        "SIGTERM the process",
        Place::In(topic::PROCESSES),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "SIGKILL the process",
        Place::In(topic::PROCESSES),
    ),
    row(
        &["Enter"],
        "show the workspace, or focus the window",
        Place::In(topic::WINDOWS),
    ),
    row(
        &["Ctrl+m"],
        "a window: move it to a workspace picked by name (a new name makes one)",
        Place::In(topic::WINDOWS),
    ),
    row(
        &["Ctrl+n"],
        "a new workspace, named here (on the monitor Tatami calls current)",
        Place::In(topic::WINDOWS),
    ),
    row(
        &["Ctrl+r"],
        "a workspace: rename it",
        Place::In(topic::WINDOWS),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "a window: close it; a workspace: delete it (press twice; only an empty one)",
        Place::In(topic::WINDOWS),
    ),
    row(
        &["Enter"],
        "a shell in the container (stopped: start it; the machine: ssh)",
        Place::In(topic::CONTAINERS),
    ),
    row(&["Ctrl+l"], "follow its logs", Place::In(topic::CONTAINERS)),
    row(&["Ctrl+s"], "stop it", Place::In(topic::CONTAINERS)),
    row(
        &["Ctrl+a"],
        "show stopped containers too, or running only",
        Place::In(topic::CONTAINERS),
    ),
    row(
        &["Ctrl+r"],
        "load the level again",
        Place::In(topic::LEVELS),
    ),
    row(
        &["Ctrl+e"],
        "a level of keys (Kludge profiles, Issei env): reveal or hide the values",
        Place::In(topic::LEVELS),
    ),
    row(
        &["Ctrl+n"],
        "a level of keys: a new key (name, Enter, then its value)",
        Place::In(topic::LEVELS),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "a key: delete it (press twice)",
        Place::In(topic::LEVELS),
    ),
    row(
        &["Ctrl+s", "Ctrl+e"],
        "typing a key's value: secret on / off, show / hide it",
        Place::In(topic::LEVELS),
    ),
    row(
        &["Ctrl+Enter"],
        "send or run at once, in the panel (a collection or folder: run it)",
        Place::In(topic::KLUDGE),
    ),
    row(&["Ctrl+o"], "the row's last run", Place::In(topic::KLUDGE)),
    row(
        &["Ctrl+c", "Ctrl+t"],
        "copy (a request: as curl) / copy its token",
        Place::In(topic::KLUDGE),
    ),
    row(
        &["Ctrl+p"],
        "a code hit: copy repo/path:line",
        Place::In(topic::KLUDGE),
    ),
    row(
        &["Ctrl+Shift+Enter"],
        "a request: Edit and send",
        Place::In(topic::KLUDGE),
    ),
    row(
        &["Shift+Enter"],
        "a flow: Edit and send, filled from it",
        Place::In(topic::KLUDGE),
    ),
    row(
        &["Ctrl+Shift+e"],
        "a request: open it in Kludge",
        Place::In(topic::KLUDGE),
    ),
    row(
        &["Ctrl+Enter"],
        "launch (--force after pre-flight warnings); a story: its branch",
        Place::In(topic::ISSEI),
    ),
    row(&["Ctrl+o"], "the row's last run", Place::In(topic::ISSEI)),
    row(
        &["Ctrl+c"],
        "copy (a project's root, a story's URL, a value)",
        Place::In(topic::ISSEI),
    ),
    row(
        &["Ctrl+g", "Ctrl+k"],
        "Running in Ply: go to its pane / stop it",
        Place::In(topic::ISSEI),
    ),
    row(&["Ctrl+t"], "a Run row: test it", Place::In(topic::ISSEI)),
    row(
        &["Ctrl+p"],
        "a Run row: a one-off env policy for the next launch",
        Place::In(topic::ISSEI),
    ),
    row(
        &["Shift+Enter"],
        "a Run row: debug it (python + rust for an app with a Rust extension)",
        Place::In(topic::ISSEI),
    ),
    // 3.52.0: Enter runs a make target in the panel; this, in Ply.
    row(
        &["Shift+Enter"],
        "a make row: run it in a Ply tab (a terminal, for input) instead of the panel",
        Place::In(topic::ISSEI),
    ),
    row(
        &["Left", "Right"],
        "a Run row, nothing typed: its env",
        Place::In(topic::ISSEI),
    ),
    row(
        &["Space"],
        "the debug chooser: debug or run the app",
        Place::In(topic::ISSEI),
    ),
    row(
        &["Ctrl+Enter"],
        "a deleted version: restore it (press twice)",
        Place::In(topic::ARTIFACTORY),
    ),
    row(
        &["Ctrl+u"],
        "a login: copy the username",
        Place::In(topic::PASSWORDS),
    ),
    row(
        &["Ctrl+o"],
        "a login: open the site, then copy the password",
        Place::In(topic::PASSWORDS),
    ),
    row(
        &["Ctrl+e"],
        "a field of an open login: show or hide it",
        Place::In(topic::PASSWORDS),
    ),
    row(
        &["Shift+Enter"],
        "open in a pane, not a tab",
        Place::In(topic::BROWSER),
    ),
    row(&["Ctrl+Enter"], "open private", Place::In(topic::BROWSER)),
    row(
        &["Ctrl+g"],
        "a pull request: its code, in Repos",
        Place::In(topic::BROWSER),
    ),
    row(
        &["Ctrl+c"],
        "text results: copy the answer (or the block highlighted)",
        Place::In(topic::BROWSER),
    ),
    row(
        &["Space"],
        "nothing typed: mark a file or folder",
        Place::In(topic::REPOS),
    ),
    row(
        &["Ctrl+s"],
        "save what is marked (or the row)",
        Place::In(topic::REPOS),
    ),
    row(
        &["Ctrl+c"],
        "copy the file's contents",
        Place::In(topic::REPOS),
    ),
    row(&["Ctrl+p"], "copy the raw link", Place::In(topic::REPOS)),
    row(
        &["Shift+Enter"],
        "the row's page, in a pane of the browser",
        Place::In(topic::REPOS),
    ),
    row(
        &["Backspace"],
        "nothing typed, in a repository: up a level",
        Place::In(topic::REPOS),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "the list: forget a repository",
        Place::In(topic::REPOS),
    ),
    row(
        &["Left", "Right"],
        "the save form: its choices",
        Place::In(topic::REPOS),
    ),
    row(
        &["Ctrl+Enter"],
        "the save form: overwrite",
        Place::In(topic::REPOS),
    ),
    // Unreleased: Folders, your terminal tabs' folders and their git.
    row(
        &["Enter"],
        "a repository: its view; a folder outside git: go to its tab",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+g"],
        "go to the folder's tab in Ply",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+Shift+e"],
        "open the folder in Kludge (a new tab of its session)",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+c"],
        "copy the folder's path (a file's, on a file)",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+r"],
        "read the tabs (the list) or the repository again",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+Enter"],
        "a repository: commit what is staged (the message, then Enter); a stash: pop it",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+a"],
        "a repository: stage everything",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+u"],
        "a repository: unstage everything (the files stay as they are)",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+o"],
        "a repository: the last run's output",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+n"],
        "Branches: a new branch from HEAD, switched to",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "a stash: drop it (press twice)",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Ctrl+k"],
        "a run (push, pull, commit…): stop it",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Esc"],
        "typing a message or a name: cancel",
        Place::In(topic::FOLDERS),
    ),
    row(
        &["Up", "Down", "PageUp", "PageDown", "Home", "End"],
        "scroll (End in a run: follow its output)",
        Place::In(topic::DETAIL),
    ),
    row(&["Left", "Esc"], "back", Place::In(topic::DETAIL)),
    row(
        &["Ctrl+c"],
        "copy the text (the real values)",
        Place::In(topic::DETAIL),
    ),
    row(
        &["Ctrl+e"],
        "reveal or hide its secrets",
        Place::In(topic::DETAIL),
    ),
    row(
        &["Ctrl+j"],
        "copy a JSON body pretty-printed",
        Place::In(topic::DETAIL),
    ),
    row(&["Ctrl+k"], "stop a running run", Place::In(topic::DETAIL)),
    row(
        &["Ctrl+Enter"],
        "what Ctrl+Enter does on its row (run, launch, restore)",
        Place::In(topic::DETAIL),
    ),
    row(
        &["Left", "Right"],
        "fold or go up / unfold or go in",
        Place::In(topic::JSON),
    ),
    row(&["Enter"], "fold or unfold", Place::In(topic::JSON)),
    row(
        &["Ctrl+-", "Ctrl+=", "Ctrl++", "Ctrl+0"],
        "fold all (-) / unfold all (=, + or 0)",
        Place::In(topic::JSON),
    ),
    row(
        &["Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4"],
        "fold to depth 1-4",
        Place::In(topic::JSON),
    ),
    row(&["Ctrl+f"], "find", Place::In(topic::JSON)),
    row(
        &["Ctrl+g", "Ctrl+Shift+g"],
        "next / previous match",
        Place::In(topic::JSON),
    ),
    row(
        &["Ctrl+y", "Ctrl+p"],
        "copy the value (code: the lines) / its path",
        Place::In(topic::JSON),
    ),
    row(
        &["Ctrl+Shift+e"],
        "open it in Kludge (code: at the line)",
        Place::In(topic::JSON),
    ),
    row(
        &[
            "Shift+Up",
            "Shift+Down",
            "Shift+PageUp",
            "Shift+PageDown",
            "Shift+Home",
            "Shift+End",
        ],
        "code: select lines",
        Place::In(topic::JSON),
    ),
    row(
        &["Alt+Down", "Alt+Up"],
        "code: the next / previous hit",
        Place::In(topic::JSON),
    ),
    row(
        &["Tab", "Shift+Tab"],
        "next / previous field",
        Place::In(topic::CURL_FORM),
    ),
    row(
        &["Up", "Down"],
        "a suggestion (Tab picks it)",
        Place::In(topic::CURL_FORM),
    ),
    row(&["Ctrl+Enter"], "import", Place::In(topic::CURL_FORM)),
    row(&["Esc"], "cancel", Place::In(topic::CURL_FORM)),
    row(
        &["Ctrl+Enter"],
        "send once (nothing saved)",
        Place::In(topic::EDIT_SEND),
    ),
    row(
        &["Ctrl+d"],
        "the request as sent (again, Esc or Left: the form)",
        Place::In(topic::EDIT_SEND),
    ),
    row(
        &["Ctrl+s"],
        "a provider's form: save the body as its entry",
        Place::In(topic::EDIT_SEND),
    ),
    row(&["Ctrl+n"], "add a header", Place::In(topic::EDIT_SEND)),
    row(
        &["Ctrl+Backspace", "Ctrl+Delete"],
        "remove the header",
        Place::In(topic::EDIT_SEND),
    ),
    row(
        &["Left", "Right"],
        "the Auth row: its choice",
        Place::In(topic::EDIT_SEND),
    ),
    row(&["Esc"], "back", Place::In(topic::EDIT_SEND)),
    // 3.51.0: the views that had no rows.
    row(&["Enter"], "start the app", Place::In(topic::APPS)),
    row(
        &["Enter"],
        "pick the line (`pluck menu` prints it)",
        Place::In(topic::MENU),
    ),
    row(
        &["Enter"],
        "copy the keys (a product or a topic: open it)",
        Place::In(topic::KEYS),
    ),
    row(
        &["Right"],
        "a product or a topic: open it",
        Place::In(topic::KEYS),
    ),
    row(
        &["Ctrl+r"],
        "ask every product again (a new build is asked on its own)",
        Place::In(topic::KEYS),
    ),
    // 3.51.0: the help itself, a drill-down (Kludge's).
    row(
        &["Left", "Right", "Tab", "Shift+Tab"],
        "the previous / next topic (wraps; the filter goes)",
        Place::In(topic::HELP),
    ),
    row(
        &["Up", "Down", "PageUp", "PageDown", "Home", "End"],
        "move in the topic's keys",
        Place::In(topic::HELP),
    ),
    row(
        &["Esc"],
        "clear the filter; with none, close",
        Place::In(topic::HELP),
    ),
    row(&["Ctrl+/"], "close", Place::In(topic::HELP)),
];

/// The order of Pluck's topics in the help: the main menu's order, then
/// what several views share, then the help itself (rows of a topic keep
/// their table order).
const TOPIC_ORDER: &[&str] = &[
    topic::MAIN,
    topic::CLIPBOARD,
    topic::NOTES,
    topic::NOTE_EDITOR,
    topic::PASSWORDS,
    topic::BROWSER,
    topic::REPOS,
    topic::FOLDERS,
    topic::KLUDGE,
    topic::ISSEI,
    topic::CONTAINERS,
    topic::ARTIFACTORY,
    topic::WINDOWS,
    topic::PROCESSES,
    topic::APPS,
    topic::KEYS,
    topic::MENU,
    topic::LEVELS,
    topic::DETAIL,
    topic::JSON,
    topic::CURL_FORM,
    topic::EDIT_SEND,
    topic::HELP,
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
        (&cfg.keys_hotkey, "Keys: every product's keys"),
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
    let at = |b: &Binding| match b.place {
        Place::In(t) => TOPIC_ORDER
            .iter()
            .position(|x| *x == t)
            .unwrap_or(TOPIC_ORDER.len()),
        _ => 0,
    };
    let mut keys: Vec<&Binding> = KEYS.iter().collect();
    keys.sort_by_key(|b| at(b));
    for b in keys {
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

/// The named keys a footer entry can start with (`Enter open`,
/// `Ctrl+Shift+Enter edit and send`, `Up Down scroll`, `Left/Right env`).
#[cfg(test)]
const NAMED: &[&str] = &[
    "Enter",
    "Esc",
    "Tab",
    "Space",
    "Backspace",
    "Delete",
    "Up",
    "Down",
    "Left",
    "Right",
    "PageUp",
    "PageDown",
    "Home",
    "End",
];

/// One word of a footer entry as the keys it names: `Ctrl+p`,
/// `Shift+Enter`, `Up`, `Left/Right` (two), `Arrows` (four); none for a
/// word that is no key (`open`, `3 marked`, a bare letter).
#[cfg(test)]
fn key_word(w: &str) -> Vec<String> {
    if w == "Arrows" {
        return ["Up", "Down", "Left", "Right"].map(String::from).to_vec();
    }
    // `Ctrl+/`: the slash is the key, not a separator.
    let (mods, name) = match w.rfind('+') {
        Some(i) if i + 1 < w.len() => w.split_at(i + 1),
        _ => ("", w),
    };
    let mods_ok = mods
        .split('+')
        .filter(|m| !m.is_empty())
        .all(|m| matches!(m, "Ctrl" | "Shift" | "Alt" | "Cmd"));
    if !mods_ok {
        return Vec::new();
    }
    if NAMED.contains(&name) {
        return vec![w.to_string()];
    }
    if mods.is_empty() {
        // `Left/Right`: named keys only (a bare letter is a word).
        let parts: Vec<&str> = name.split('/').collect();
        if parts.len() > 1 && parts.iter().all(|p| NAMED.contains(p)) {
            return parts.iter().map(|p| p.to_string()).collect();
        }
        return Vec::new();
    }
    // A modifier and one character (`Ctrl+p`, `Ctrl+/`, `Ctrl+,`).
    if name.chars().count() == 1 {
        return vec![w.to_string()];
    }
    Vec::new()
}

/// The keys a footer entry names: its leading words while they are keys
/// (`Up Down Home End scroll` is four; `Enter open` one; `3 marked`
/// none).
#[cfg(test)]
pub fn entry_keys(entry: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in entry.split_whitespace() {
        let k = key_word(w);
        if k.is_empty() {
            break;
        }
        out.extend(k);
    }
    out
}

/// The keys of footer `entries` that no row of `topics` (nor the Type and
/// Shared sections) has: a key the footer shows that the help, and so
/// `pluck keys`, cannot find. Each as `key (entry)`.
#[cfg(test)]
pub fn missing_rows(help: &Help, topics: &[&str], entries: &[String]) -> Vec<String> {
    let rows: Vec<&Row> = help
        .rows()
        .into_iter()
        .filter(|r| r.section != Section::Product || topics.contains(&r.group.as_str()))
        .collect();
    let covered = |k: &str| {
        rows.iter()
            .any(|r| klug_help::expand_keys(&r.keys).iter().any(|x| x == k))
    };
    let mut out = Vec::new();
    for e in entries {
        for k in entry_keys(e) {
            if !covered(&k) {
                out.push(format!("{k} ({e})"));
            }
        }
    }
    out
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
        assert_eq!(HELP.hint(), "Ctrl+/ keys");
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

    // ───────── 3.51.0: the User Guide's table is the help's ─────────

    const DOC_BEGIN: &str =
        "<!-- keys:begin (generated from src/keys.rs; PLUCK_WRITE_DOCS=1 cargo test keys_doc) -->";
    const DOC_END: &str = "<!-- keys:end -->";

    /// The help as Markdown: a table per topic, in the help's order.
    fn doc_table(h: &klug_help::Help) -> String {
        let cell = |s: &str| s.replace('|', "\\|");
        let mut out = String::new();
        for t in h.topics(None) {
            out.push_str(&format!(
                "\n#### {}\n\n| Keys | What |\n| --- | --- |\n",
                t.title
            ));
            for r in h.topic_rows(&t.name) {
                let keys = if r.keys.starts_with('(') {
                    cell(&r.keys)
                } else {
                    format!("`{}`", r.keys.replace(", ", "` `"))
                };
                out.push_str(&format!("| {} | {} |\n", keys, cell(&r.what)));
            }
        }
        out
    }

    /// `docs/USER_GUIDE.md`'s key table is `keys::help` (the default
    /// settings' hotkeys), so the guide never says a key the panel does not
    /// take, nor leaves one out. `PLUCK_WRITE_DOCS=1` writes it.
    #[test]
    fn keys_doc_table_is_the_help() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/USER_GUIDE.md");
        let guide = std::fs::read_to_string(&path).unwrap();
        let (Some(b), Some(e)) = (guide.find(DOC_BEGIN), guide.find(DOC_END)) else {
            panic!("no {DOC_BEGIN} … {DOC_END} in the guide");
        };
        let want = doc_table(&help(&Config::default()));
        let have = &guide[b + DOC_BEGIN.len()..e];
        if have.trim() == want.trim() {
            return;
        }
        if std::env::var_os("PLUCK_WRITE_DOCS").is_some() {
            let new = format!(
                "{}{DOC_BEGIN}\n{}\n{}",
                &guide[..b],
                want.trim(),
                &guide[e..]
            );
            std::fs::write(&path, new).unwrap();
            return;
        }
        panic!("the guide's key table is out of date: PLUCK_WRITE_DOCS=1 cargo test keys_doc");
    }

    // ───────── 3.51.0: the table and the handlers agree ─────────

    /// The panel's key handlers, without their tests.
    fn handler_sources() -> Vec<(&'static str, &'static str)> {
        let cut = |s: &'static str| match s.find("#[cfg(test)]\nmod tests") {
            Some(i) => &s[..i],
            None => s,
        };
        vec![
            ("app.rs", cut(include_str!("app.rs"))),
            ("app/editor.rs", cut(include_str!("app/editor.rs"))),
            ("app/help.rs", cut(include_str!("app/help.rs"))),
            ("app/jsonui.rs", cut(include_str!("app/jsonui.rs"))),
            ("app/repos.rs", cut(include_str!("app/repos.rs"))),
            ("app/folders.rs", cut(include_str!("app/folders.rs"))),
            ("app/preview.rs", cut(include_str!("app/preview.rs"))),
            ("app/textsearch.rs", cut(include_str!("app/textsearch.rs"))),
        ]
    }

    /// egui's `Key::X` as the table spells it.
    fn key_name(k: &str) -> String {
        match k {
            "Escape" => "Esc".into(),
            "ArrowUp" => "Up".into(),
            "ArrowDown" => "Down".into(),
            "ArrowLeft" => "Left".into(),
            "ArrowRight" => "Right".into(),
            "Slash" => "/".into(),
            "Comma" => ",".into(),
            "Minus" => "-".into(),
            "Equals" => "=".into(),
            "Plus" => "+".into(),
            n if n.len() == 4 && n.starts_with("Num") => n[3..].into(),
            n if n.len() == 1 => n.to_lowercase(),
            n => n.into(),
        }
    }

    /// The word after `Key::` at `at` (an identifier).
    fn ident(s: &str, at: usize) -> &str {
        let rest = &s[at..];
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        &rest[..end]
    }

    /// `Modifiers::CTRL | Modifiers::SHIFT` as the table's prefix.
    fn mods(m: &str) -> String {
        let mut out = String::new();
        if m.contains("CTRL") || m.contains("COMMAND") {
            out.push_str("Ctrl+");
        }
        if m.contains("SHIFT") {
            out.push_str("Shift+");
        }
        if m.contains("ALT") {
            out.push_str("Alt+");
        }
        out
    }

    /// Every key a handler takes by name, with the function it is in:
    /// `chord(Key::P)` (Ctrl+p), `shift_chord(Key::Enter)`,
    /// `chord(Key::G, true)` and `lead_key(ctx, Key::H, true)`
    /// (Ctrl+Shift), `consume(Modifiers::SHIFT, Key::Enter)`,
    /// `consume_key(…)`, `key_pressed(Key::Escape)`.
    fn handled() -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (file, src) in handler_sources() {
            let fn_at = |at: usize| -> String {
                let head = &src[..at];
                match head.rfind("fn ") {
                    Some(i) => format!("{file}:{}", ident(src, i + 3)),
                    None => file.to_string(),
                }
            };
            let mut push = |at: usize, key: String| out.push((key, fn_at(at)));
            for (i, _) in src.match_indices("chord(Key::") {
                let k = ident(src, i + "chord(Key::".len());
                let after = &src[i + "chord(Key::".len() + k.len()..];
                let shifted = src[..i].ends_with("shift_") || after.starts_with(", true");
                let p = if shifted { "Ctrl+Shift+" } else { "Ctrl+" };
                push(i, format!("{p}{}", key_name(k)));
            }
            for (i, _) in src.match_indices("lead_key(ctx, Key::") {
                let k = ident(src, i + "lead_key(ctx, Key::".len());
                let after = &src[i + "lead_key(ctx, Key::".len() + k.len()..];
                let p = if after.starts_with(", true") {
                    "Ctrl+Shift+"
                } else {
                    "Ctrl+"
                };
                push(i, format!("{p}{}", key_name(k)));
            }
            // `chord(Modifiers::SHIFT, Key::N)`: the note editor's chord
            // adds Ctrl itself.
            for pat in [
                "consume(Modifiers::",
                "consume_key(Modifiers::",
                "chord(Modifiers::",
            ] {
                for (i, _) in src.match_indices(pat) {
                    let rest = &src[i + pat.len() - "Modifiers::".len()..];
                    let Some(k) = rest.find("Key::") else {
                        continue;
                    };
                    let m = &rest[..k];
                    if m.contains(')') {
                        continue;
                    }
                    let key = ident(rest, k + "Key::".len());
                    let lead = if pat.starts_with("chord") && !m.contains("CTRL") {
                        "Ctrl+"
                    } else {
                        ""
                    };
                    push(i, format!("{lead}{}{}", mods(m), key_name(key)));
                }
            }
            // `only(Key::ArrowDown, true)`: exactly Alt (false: Shift).
            for (i, _) in src.match_indices("only(Key::") {
                let k = ident(src, i + "only(Key::".len());
                let after = &src[i + "only(Key::".len() + k.len()..];
                let p = if after.starts_with(", true") {
                    "Alt+"
                } else {
                    "Shift+"
                };
                push(i, format!("{p}{}", key_name(k)));
            }
            for (i, _) in src.match_indices("key_pressed(Key::") {
                let k = ident(src, i + "key_pressed(Key::".len());
                push(i, key_name(k));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The handlers take no key the help leaves out: every key taken by
    /// name in `app.rs` and `app/` is a row (`Help::covers`). The ones a
    /// handler takes through a loop or a table are listed in
    /// `the_table_has_no_key_no_handler_takes`.
    #[test]
    fn every_key_a_handler_takes_is_in_the_table() {
        let h = help(&Config::default());
        let taken = handled();
        assert!(taken.len() > 60, "{}", taken.len());
        // Taken, but not keys a person presses for a feature: the note
        // editor's Ctrl+v on macOS (egui pastes on Cmd+v only), the
        // expanded view's Cmd+Shift+m spelled Ctrl+Shift+m (in the table).
        let not_features = ["Ctrl+v"];
        let missing: Vec<String> = taken
            .iter()
            .filter(|(k, _)| !h.covers(k) && !not_features.contains(&k.as_str()))
            .map(|(k, f)| format!("{k} in {f}"))
            .collect();
        assert!(
            missing.is_empty(),
            "keys taken with no row:\n{}",
            missing.join("\n")
        );
    }

    /// The other way: every key of a row is taken by a handler by name, or
    /// through a table or loop named here (the note editor's `ed_key`, the
    /// digit loops, the jump letters, text typed in a field).
    #[test]
    fn the_table_has_no_key_no_handler_takes() {
        let taken: Vec<String> = handled().into_iter().map(|(k, _)| k).collect();
        // Taken elsewhere: the note body's keys (`editor.rs`'s `ed_key`,
        // matched there by `Key::X if lead && m.shift`), the digit chords
        // (a loop over `Key::Num1..`), JSON's Shift+move (a loop), the
        // jump letters and Repos' `/` (text typed in the field), the
        // placeholders (`(search field)`).
        let elsewhere = |k: &str| -> bool {
            let ed = include_str!("app/editor.rs");
            let body = ed.find("fn ed_key").map_or("", |i| &ed[i..i + 2000]);
            let letter = k.rsplit('+').next().unwrap_or_default().to_uppercase();
            (k.starts_with("Ctrl+") && body.contains(&format!("Key::{letter} if lead")))
                || (k.starts_with("Alt+") && body.contains("if m.alt"))
                // JSON and code: Shift with a move, a loop over the moves.
                || (k.starts_with("Shift+")
                    && include_str!("app/jsonui.rs").contains("Shift with a move selects lines"))
                || (k.starts_with("Ctrl+") && k[5..].parse::<u8>().is_ok())
                || k.starts_with('(')
                || matches!(k, "a-z" | "/")
        };
        let mut not_taken = Vec::new();
        for b in KEYS {
            for k in b.keys {
                if !taken.iter().any(|t| t == k) && !elsewhere(k) {
                    not_taken.push(format!("{k} ({}: {})", b.label(), b.what));
                }
            }
        }
        assert!(
            not_taken.is_empty(),
            "rows whose key no handler takes by name:\n{}",
            not_taken.join("\n")
        );
    }
}
