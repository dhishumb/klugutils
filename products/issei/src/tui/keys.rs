//! issei's key help in the one klugutils layout
//! (docs/plans/help-across-products.md, crate `klug-help`).
//!
//! Two tables live here: [`SHELL_KEYS`], the keys every tab answers (the
//! shell's `global_key`, Ctrl-C and the `views::nav` vocabulary), which the
//! `?` overlay and the status bar both read; and [`TYPED`], the places you
//! can type into and the key that opens each. [`help`] builds the
//! [`klug_help::Help`] the `?` overlay shows from them and the view's own
//! `hints()`, every time it opens, so the help cannot drift from the keys.

use klug_help::{Common, Help, Row, Section};

/// The product's name as the help's third section shows it.
pub const PRODUCT: &str = "Issei";

/// The group the shell's keys that are not shared ones go under.
pub const EVERY_TAB: &str = "Every tab";

/// Who answers a key of [`SHELL_KEYS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The shell: `App::global_key` (Esc only with a popup open), or
    /// Ctrl-C before anything else.
    Shell,
    /// Every list and pane, through `views::nav`.
    Nav,
}

/// A key every tab answers.
#[derive(Clone, Copy, Debug)]
pub struct ShellKey {
    /// As the help shows them; `klug_help::expand_keys` reads them back.
    pub keys: &'static str,
    /// The shared wording and its noun, for a key every product has.
    pub common: Option<(Common, &'static str)>,
    /// issei's own text (a key that is not a shared one), or the word the
    /// status bar shows for a shared one.
    pub what: &'static str,
    /// The key the status bar shows with `what`, when it shows one.
    pub status: Option<&'static str>,
    pub by: By,
}

const fn shared(
    keys: &'static str,
    common: Common,
    noun: &'static str,
    what: &'static str,
    status: Option<&'static str>,
) -> ShellKey {
    ShellKey {
        keys,
        common: Some((common, noun)),
        what,
        status,
        by: By::Shell,
    }
}

const fn own(keys: &'static str, what: &'static str, by: By) -> ShellKey {
    ShellKey {
        keys,
        common: None,
        what,
        status: None,
        by,
    }
}

/// The shell's keys: the shared ones first, in `Common::ALL`'s order.
pub const SHELL_KEYS: &[ShellKey] = &[
    shared("?", Common::Help, "", "help", Some("?")),
    shared("1-7", Common::Number, "tab", "tab", None),
    shared("[, ]", Common::NextPrev, "tab", "tab", None),
    shared("q, ctrl+c", Common::Quit, "", "quit", Some("q")),
    own("h/j/k/l", "move; h goes back, l goes in", By::Nav),
    own("Left/Down/Up/Right", "move, as h/j/k/l", By::Nav),
    own("g, Home", "top", By::Nav),
    own("G, End", "bottom", By::Nav),
    own("K, PgUp", "page up", By::Nav),
    own("J, PgDn", "page down", By::Nav),
    own("Esc", "back; closes a popup", By::Shell),
];

/// A place to type into and the key that opens it.
#[derive(Clone, Copy, Debug)]
pub struct Typed {
    pub keys: &'static str,
    pub what: &'static str,
    /// The titles of the views it is reached from; empty = everywhere.
    pub on: &'static [&'static str],
}

/// The tabs with the projects list or tree beside them.
const PROJECT_TABS: &[&str] = &["projects", "env"];

const fn typed(keys: &'static str, what: &'static str, on: &'static [&'static str]) -> Typed {
    Typed { keys, what, on }
}

/// What can be typed, by the view it is reached from. The help lists the
/// rows of the view it was opened from, then the ones of every view.
pub const TYPED: &[Typed] = &[
    typed(
        "a",
        "add a project (list or tree): browse to its repo, / filters, p types a path",
        PROJECT_TABS,
    ),
    typed(
        "e",
        "a project's alias (on the list, or a project row of the tree)",
        PROJECT_TABS,
    ),
    typed("/", "filter the projects as you type", &["projects"]),
    typed(
        "Enter",
        "edit an app's field (Apps, after Enter on an app)",
        &["projects"],
    ),
    typed("Enter", "edit the value under the cursor", &["env"]),
    typed(
        "a",
        "a new key (in the grid), blank in all four envs",
        &["env"],
    ),
    typed(
        "S",
        "set one key across apps (project face or master)",
        &["env"],
    ),
    typed("/", "filter the keys (project face or master)", &["env"]),
    typed("a", "a new run profile: its name, then its apps", &["run"]),
    typed("e", "rename the run profile", &["run"]),
    typed("/", "filter the running app's log", &["run"]),
    typed("a", "add a story: its Jira key or issue URL", &["stories"]),
    typed("n", "a new story: a key for it", &["stories"]),
    typed(
        "e",
        "edit the story text in place (Esc saves; Work pane)",
        &["stories"],
    ),
    typed(
        "p",
        "pick repos, or clone one by its git URL (Work pane)",
        &["stories"],
    ),
    typed(
        "i, Enter",
        "write to the agent; while picking up, the repos and answers (Agent pane)",
        &["stories"],
    ),
    typed(
        "e",
        "edit the plan in place (Esc saves; Agent pane)",
        &["stories"],
    ),
    typed("e, Enter", "edit a setting", &["settings"]),
    typed("/", "filter the list", &["browse"]),
    typed("p", "type a path", &["browse"]),
    typed(
        "(this help)",
        "type to filter: every word must match; Backspace edits, Esc clears",
        &[],
    ),
];

/// A hint's keys in the help's form: `l / Enter` reads `l, Enter`, so
/// `klug_help::expand_keys` sees two keys.
pub fn hint_keys(keys: &str) -> String {
    keys.replace(" / ", ", ")
}

/// The group a view's keys go under: its title, capitalised.
pub fn group(view: &str) -> String {
    let mut c = view.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The help of the view titled `view` with these `hints`: Type (what can
/// be typed from it), Shared keys, then its own keys and, with `shell`,
/// the shell's other keys. Without `shell` (a popup's own `?`, e.g.
/// Browse) the shared section is `?` alone: the tab keys do not reach
/// under a popup. A hint for `?` is left to the shared row.
pub fn help(view: &str, hints: &[(&str, &str)], shell: bool) -> Help {
    let mut h = Help::new(PRODUCT, "");
    for t in TYPED
        .iter()
        .filter(|t| t.on.is_empty() || t.on.contains(&view))
    {
        h.typed(t.keys, t.what);
    }
    let shell_keys = SHELL_KEYS
        .iter()
        .filter(|k| shell || k.common.is_some_and(|(c, _)| c == Common::Help));
    for k in shell_keys.clone() {
        if let Some((c, noun)) = k.common {
            h.push(Row {
                section: Section::Shared,
                group: String::new(),
                keys: k.keys.to_string(),
                what: c.what(noun),
            });
        }
    }
    let g = group(view);
    for (k, what) in hints.iter().filter(|(k, _)| *k != "?") {
        h.product(&g, &hint_keys(k), what);
    }
    for k in shell_keys.filter(|k| k.common.is_none()) {
        h.product(EVERY_TAB, k.keys, k.what);
    }
    h
}

/// The status bar's shell hints (`? help`, `q quit`), from [`SHELL_KEYS`].
pub fn status() -> impl Iterator<Item = (&'static str, &'static str)> {
    SHELL_KEYS
        .iter()
        .filter_map(|k| k.status.map(|s| (s, k.what)))
}

#[cfg(test)]
/// A key name of the tables as the terminal sends it.
pub(crate) fn event(name: &str) -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let code = match name {
        "Left" => KeyCode::Left,
        "Down" => KeyCode::Down,
        "Up" => KeyCode::Up,
        "Right" => KeyCode::Right,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PgUp" => KeyCode::PageUp,
        "PgDn" => KeyCode::PageDown,
        "Esc" => KeyCode::Esc,
        "Enter" => KeyCode::Enter,
        "ctrl+c" => return KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        s if s.chars().count() == 1 => KeyCode::Char(s.chars().next().unwrap()),
        other => panic!("no key named {other:?}"),
    };
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::views::{Nav, nav};
    use klug_help::expand_keys;

    /// Every navigation key the help lists is one `views::nav` answers,
    /// and the rows say what it does.
    #[test]
    fn nav_rows_are_the_nav_vocabulary() {
        let want = |text: &str| match text {
            "top" => vec![Nav::Top],
            "bottom" => vec![Nav::Bottom],
            "page up" => vec![Nav::PageUp],
            "page down" => vec![Nav::PageDown],
            _ => vec![Nav::Left, Nav::Down, Nav::Up, Nav::Right],
        };
        for k in SHELL_KEYS.iter().filter(|k| k.by == By::Nav) {
            let keys = expand_keys(k.keys);
            let got: Vec<Nav> = keys
                .iter()
                .map(|n| nav(&event(n)).unwrap_or_else(|| panic!("{n} is not a nav key")))
                .collect();
            let want = want(k.what);
            if want.len() == 1 {
                assert!(got.iter().all(|g| *g == want[0]), "{}: {got:?}", k.keys);
            } else {
                assert_eq!(got, want, "{}", k.keys);
            }
        }
    }

    #[test]
    fn hint_keys_split_alternatives_only() {
        assert_eq!(hint_keys("l / Enter"), "l, Enter");
        assert_eq!(
            expand_keys(&hint_keys("Enter / a")),
            vec!["Enter".to_string(), "a".to_string()]
        );
        assert_eq!(hint_keys("j/k"), "j/k");
    }

    #[test]
    fn a_popups_own_help_has_no_tab_keys() {
        let h = help("browse", &[("Enter", "pick"), ("?", "keys")], false);
        assert!(h.covers("?") && h.covers("Enter") && h.covers("p"));
        assert!(!h.covers("1") && !h.covers("q"), "{}", h.render(100));
        assert_eq!(h.title(Section::Product), "Issei keys");
    }

    #[test]
    fn status_reads_the_table() {
        assert_eq!(status().collect::<Vec<_>>(), [("?", "help"), ("q", "quit")]);
    }
}
