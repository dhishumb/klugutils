//! The TUI's keys, as one table: the `?` help and every screen's footer are
//! built from it, so neither can drift from the other
//! (docs/plans/help-across-products.md in klugutils).
//!
//! The keys themselves are still dispatched by `match` arms in `tui.rs`;
//! a row here says what one of those arms does. Change both together.

use klug_help::{Common, Help, Row, Section, either, expand_keys, join_keys};

/// Where a key works: a screen, or a mode or popup of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The entry list.
    List,
    /// The list while typing a search.
    ListSearch,
    /// The read-only popup over the list (Enter on an entry).
    Popup,
    /// The category picker before a new entry.
    Picker,
    /// Confirming a delete from the list.
    Delete,
    /// The entry screen, read-only.
    View,
    /// The entry screen, typing into a field.
    Insert,
    /// The entry screen between fields (vim's NORMAL).
    Normal,
    /// The password generator.
    Generator,
    /// The settings menu.
    Settings,
    /// Settings: changing the transfer password.
    SettingsPassword,
    /// Settings: a timeout.
    SettingsTimeout,
    /// Settings: the custom categories.
    Categories,
    /// Settings: naming a new category.
    CategoryAdd,
    /// Settings: confirming a category's delete.
    CategoryDelete,
}

impl Scope {
    /// Its group's title in the help. The popup and the read-only entry
    /// screen do the same things, so they share one group.
    pub fn title(self) -> &'static str {
        match self {
            Scope::List => "List",
            Scope::ListSearch => "List, searching",
            Scope::Popup | Scope::View => "Entry",
            Scope::Picker => "New entry: category",
            Scope::Delete => "Delete an entry",
            Scope::Insert => "Edit: INSERT",
            Scope::Normal => "Edit: NORMAL",
            Scope::Generator => "Generator",
            Scope::Settings => "Settings",
            Scope::SettingsPassword => "Settings: transfer password",
            Scope::SettingsTimeout => "Settings: timeouts",
            Scope::Categories => "Settings: categories",
            Scope::CategoryAdd => "Settings: new category",
            Scope::CategoryDelete => "Settings: delete a category",
        }
    }

    /// What a footer says before its keys, where typing is the point.
    fn typing(self) -> &'static str {
        match self {
            Scope::ListSearch => "type to filter",
            Scope::Insert => "type to edit",
            _ => "",
        }
    }
}

/// Which section of the help a binding is listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Type: something you type into.
    Type,
    /// Shared keys: the binding means what the shared row says
    /// ([`shared`]), so it is listed there once.
    Shared,
    /// Yoink keys, under its scope's title.
    Screen,
}

/// One key (or several with the same effect) on one screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub scope: Scope,
    pub place: Place,
    /// The keys, as the help writes them (`Up`, `Shift+Tab`, `ctrl+u`).
    pub keys: &'static [&'static str],
    /// What it does, as the help says it.
    pub what: &'static str,
    /// The footer's short label; empty when the footer leaves it out.
    pub hint: &'static str,
    /// How many of `keys` (from the first) the footer shows.
    pub foot: usize,
}

const fn bind(
    scope: Scope,
    place: Place,
    keys: &'static [&'static str],
    what: &'static str,
) -> Binding {
    Binding {
        scope,
        place,
        keys,
        what,
        hint: "",
        foot: 0,
    }
}

impl Binding {
    /// In the footer as the first `foot` keys and `label`.
    const fn hint(self, foot: usize, label: &'static str) -> Binding {
        Binding {
            hint: label,
            foot,
            ..self
        }
    }
}

use Place::{Screen as S, Shared as Sh, Type as T};
use Scope::*;

const HELP: &str = "this help (type to filter)";
const COPY: &str = "copy the password (the clipboard clears itself)";
const EDIT: &str = "edit the entry (in INSERT)";
const BACKSPACE: &str = "delete the last character typed";

/// Every key of the TUI's list, entry, generator and settings screens, in
/// footer order within a scope (`?` first: at 80 columns the end is cut). (The first-run and unlock screens only
/// take a password or a path.)
pub const BINDINGS: &[Binding] = &[
    // The list.
    bind(List, Sh, &["?"], HELP).hint(1, "help"),
    bind(
        List,
        T,
        &["/"],
        "search entries: title, username, url, tags",
    )
    .hint(1, "search"),
    bind(List, Sh, &["Enter"], "open the entry (a popup)").hint(1, "view"),
    bind(List, S, &["y"], COPY).hint(1, "copy"),
    bind(List, S, &["a"], "add an entry (pick its category)").hint(1, "add"),
    bind(List, S, &["e"], EDIT).hint(1, "edit"),
    bind(List, S, &["d"], "delete the entry (asks first)").hint(1, "delete"),
    bind(List, S, &["g"], "the password generator").hint(1, "generator"),
    bind(List, S, &["s", "S"], "settings").hint(1, "settings"),
    bind(List, S, &["l"], "lock the vault").hint(1, "lock"),
    bind(List, Sh, &["q", "Esc"], "quit yoink").hint(1, "quit"),
    bind(List, Sh, &["j", "k", "Down", "Up"], "move down / up"),
    // Searching.
    bind(ListSearch, S, &["Up", "Down"], "move through the results").hint(2, "navigate"),
    bind(
        ListSearch,
        S,
        &["Enter", "Esc"],
        "stop typing (the search stays)",
    )
    .hint(2, "exit search"),
    bind(ListSearch, S, &["ctrl+u"], "clear the search").hint(1, "clear"),
    bind(ListSearch, T, &["Backspace"], BACKSPACE),
    // The popup over the list.
    bind(Popup, Sh, &["?"], HELP).hint(1, "help"),
    bind(Popup, S, &["y"], COPY).hint(1, "copy password"),
    bind(Popup, S, &["e"], EDIT).hint(1, "edit"),
    bind(Popup, Sh, &["Esc", "q"], "close").hint(2, "close"),
    // The category picker.
    bind(Picker, Sh, &["k", "j", "Up", "Down"], "move up / down"),
    bind(Picker, Sh, &["Enter"], "a new entry of that category"),
    bind(Picker, Sh, &["Esc"], "cancel"),
    // Confirming a delete.
    bind(Delete, S, &["y"], "delete it"),
    bind(Delete, S, &["n", "Esc"], "keep it"),
    // The entry, read-only.
    bind(View, Sh, &["?"], HELP).hint(1, "help"),
    bind(View, S, &["e"], EDIT).hint(1, "edit"),
    bind(View, S, &["y"], COPY).hint(1, "copy password"),
    bind(View, Sh, &["Esc", "q"], "back to the list").hint(1, "back"),
    // Editing: INSERT.
    bind(Insert, S, &["Tab", "Down"], "next field").hint(2, "next field"),
    bind(Insert, S, &["Up", "Shift+Tab"], "previous field").hint(1, "prev"),
    bind(Insert, S, &["Esc"], "to NORMAL (save, discard, reveal)").hint(1, "→ NORMAL"),
    bind(Insert, T, &["Backspace"], BACKSPACE),
    // Editing: NORMAL.
    bind(Normal, Sh, &["?"], HELP).hint(1, "help"),
    bind(
        Normal,
        T,
        &["i", "a"],
        "type into the entry's fields (INSERT; Esc for NORMAL)",
    )
    .hint(1, "insert"),
    bind(
        Normal,
        S,
        &["j", "k", "Down", "Up"],
        "next / previous field",
    )
    .hint(2, "nav"),
    bind(Normal, S, &["Tab", "Shift+Tab"], "next / previous field"),
    bind(Normal, S, &["r"], "reveal / hide a secret field").hint(1, "reveal"),
    bind(Normal, S, &["g"], "generate into a secret field").hint(1, "generate"),
    bind(Normal, S, &["s"], "save, back to the list").hint(1, "save"),
    bind(Normal, S, &["q"], "discard the changes, back to the list").hint(1, "discard"),
    // The generator.
    bind(
        Generator,
        S,
        &["Tab"],
        "next format: password, hex, base64, alnum",
    )
    .hint(1, "format"),
    bind(Generator, S, &["+", "="], "longer").hint(1, "longer"),
    bind(Generator, S, &["-", "_"], "shorter").hint(1, "shorter"),
    bind(Generator, S, &["Space", "r"], "a new one").hint(1, "regenerate"),
    bind(
        Generator,
        S,
        &["l", "u", "d", "s"],
        "toggle lower / upper / digits / symbols (password format)",
    ),
    bind(
        Generator,
        S,
        &["y"],
        "copy it (the clipboard clears itself)",
    )
    .hint(1, "copy"),
    bind(Generator, Sh, &["Esc", "q"], "back to the list").hint(1, "back"),
    // Settings.
    bind(Settings, Sh, &["Up", "Down", "k", "j"], "move up / down").hint(2, "select"),
    bind(
        Settings,
        T,
        &["Enter"],
        "settings: open an item; type a password, timeout or name",
    )
    .hint(1, "open"),
    bind(Settings, Sh, &["Esc", "q"], "back to the list").hint(1, "back to list"),
    bind(
        SettingsPassword,
        Sh,
        &["Enter"],
        "next step; the last one changes it",
    )
    .hint(1, "next"),
    bind(SettingsPassword, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    bind(SettingsPassword, T, &["Backspace"], BACKSPACE),
    bind(
        SettingsTimeout,
        Sh,
        &["Enter"],
        "save (10 to 86400 seconds)",
    )
    .hint(1, "save"),
    bind(SettingsTimeout, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    bind(SettingsTimeout, T, &["Backspace"], BACKSPACE),
    bind(Categories, Sh, &["Up", "Down", "k", "j"], "move up / down").hint(2, "select"),
    bind(Categories, S, &["a"], "add a category (type its name)").hint(1, "add"),
    bind(
        Categories,
        S,
        &["d"],
        "delete the category (refused while entries use it)",
    )
    .hint(1, "delete"),
    bind(Categories, Sh, &["Esc", "q"], "back to the settings").hint(1, "back"),
    bind(CategoryAdd, Sh, &["Enter"], "add it").hint(1, "add"),
    bind(CategoryAdd, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    bind(CategoryAdd, T, &["Backspace"], BACKSPACE),
    bind(CategoryDelete, S, &["y"], "delete it").hint(1, "delete"),
    bind(CategoryDelete, S, &["n", "Esc"], "keep it").hint(1, "cancel"),
];

/// Whether `key` (as the table writes it) is bound in `scope`.
pub fn binds(scope: Scope, key: &str) -> bool {
    BINDINGS
        .iter()
        .any(|b| b.scope == scope && b.keys.contains(&key))
}

/// A key as a footer shows it.
fn foot_key(k: &str) -> &str {
    match k {
        "Up" => "↑",
        "Down" => "↓",
        other => other,
    }
}

/// The footer for `scope`: its typing note, then each binding with a hint
/// as `keys label`, two spaces apart.
pub fn footer(scope: Scope) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !scope.typing().is_empty() {
        parts.push(scope.typing().to_string());
    }
    for b in BINDINGS
        .iter()
        .filter(|b| b.scope == scope && !b.hint.is_empty())
    {
        let keys: Vec<&str> = b
            .keys
            .iter()
            .take(b.foot.max(1))
            .map(|k| foot_key(k))
            .collect();
        parts.push(format!("{} {}", keys.join("/"), b.hint));
    }
    parts.join("  ")
}

/// A row's keys as the help writes them: folded (`j/k`) where the fold
/// reads back to the same keys, else listed (`+, =`: a fold would make
/// `+/=` read as `+` and `+=`).
fn keys_text(keys: &[&str]) -> String {
    let folded = join_keys(keys);
    if expand_keys(&folded) == keys {
        folded
    } else {
        either(keys)
    }
}

/// The shared keys, in [`Common`]'s wording where it has one. Every
/// [`Place::Shared`] binding's keys are among these.
fn shared(help: &mut Help) {
    help.shared(Common::Help, "", &["?"]);
    let mut row = |keys: &str, what: String| {
        help.push(Row {
            section: Section::Shared,
            group: String::new(),
            keys: keys.to_string(),
            what,
        })
    };
    row("j/k, Down/Up", "move down / up".into());
    row("Enter", "open / choose / confirm".into());
    row("Esc", "back / close / cancel".into());
    row(
        "q",
        format!("{} (on the list); back elsewhere", Common::Quit.what("")),
    );
}

/// The help, built from [`BINDINGS`]: what you type first, the shared keys,
/// then the rest grouped by screen. A row said the same way twice in one
/// place is listed once.
pub fn help() -> Help {
    let mut help = Help::new("Yoink", "");
    let mut seen: Vec<(&str, String, &str)> = Vec::new();
    for b in BINDINGS.iter().filter(|b| b.place == Place::Type) {
        let keys = keys_text(b.keys);
        if !seen.iter().any(|s| s.1 == keys && s.2 == b.what) {
            help.typed(&keys, b.what);
            seen.push(("", keys, b.what));
        }
    }
    shared(&mut help);
    for b in BINDINGS.iter().filter(|b| b.place == Place::Screen) {
        let group = b.scope.title();
        let keys = keys_text(b.keys);
        if !seen
            .iter()
            .any(|s| s.0 == group && s.1 == keys && s.2 == b.what)
        {
            help.product(group, &keys, b.what);
            seen.push((group, keys, b.what));
        }
    }
    help
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_come_out_in_the_one_order_with_type_first() {
        let h = help();
        assert_eq!(h.sections(), Section::ORDER.to_vec());
        assert_eq!(h.rows()[0].section, Section::Type);
        assert_eq!(h.title(Section::Product), "Yoink keys");
        assert_eq!(h.title(Section::Shared), "Shared keys");
    }

    #[test]
    fn every_binding_in_the_table_is_in_the_help() {
        let h = help();
        for b in BINDINGS {
            for k in b.keys {
                assert!(
                    h.covers(k),
                    "{:?} {k} ({}) is not in the help",
                    b.scope,
                    b.what
                );
            }
        }
    }

    /// A binding listed only under Shared keys is really there, not just
    /// covered by some other screen's row of the same key.
    #[test]
    fn shared_bindings_are_in_the_shared_section() {
        let h = help();
        let shared: Vec<String> = h
            .rows()
            .into_iter()
            .filter(|r| r.section == Section::Shared)
            .flat_map(|r| expand_keys(&r.keys))
            .collect();
        for b in BINDINGS.iter().filter(|b| b.place == Place::Shared) {
            for k in b.keys {
                assert!(shared.iter().any(|s| s == k), "{:?} {k}", b.scope);
            }
        }
    }

    /// Every screen with a footer has some key in it, and a footer only
    /// names keys of its own scope.
    #[test]
    fn footers_come_from_the_table() {
        assert_eq!(
            footer(List),
            "? help  / search  Enter view  y copy  a add  e edit  d delete  g generator  s settings  l lock  q quit"
        );
        assert_eq!(
            footer(ListSearch),
            "type to filter  ↑/↓ navigate  Enter/Esc exit search  ctrl+u clear"
        );
        assert_eq!(
            footer(Normal),
            "? help  i insert  j/k nav  r reveal  g generate  s save  q discard"
        );
        for b in BINDINGS.iter().filter(|b| !b.hint.is_empty()) {
            assert!(b.foot >= 1 && b.foot <= b.keys.len(), "{b:?}");
            assert!(footer(b.scope).contains(b.hint), "{b:?}");
        }
    }

    /// `?` opens the help on the list, the popup, the read-only entry and
    /// NORMAL; where it is text (searching, INSERT) the table leaves it out.
    #[test]
    fn question_mark_is_bound_only_where_it_is_not_text() {
        for s in [List, Popup, View, Normal] {
            assert!(binds(s, "?"), "{s:?}");
        }
        for s in [ListSearch, Insert, CategoryAdd, SettingsPassword] {
            assert!(!binds(s, "?"), "{s:?}");
        }
    }

    #[test]
    fn the_filter_narrows() {
        let h = help();
        let all = h.rows().len();
        let one = h.filter("generator");
        assert!(!one.is_empty() && one.rows().len() < all);
        assert!(one.rows().iter().all(|r| {
            format!("{} {}", r.group, r.what)
                .to_lowercase()
                .contains("generator")
        }));
        let two = h.filter("generator copy");
        assert!(!two.is_empty() && two.rows().len() < one.rows().len());
        assert!(two.rows().iter().all(|r| r.what.contains("copy")));
        assert!(h.filter("zzqx").is_empty());
    }
}
