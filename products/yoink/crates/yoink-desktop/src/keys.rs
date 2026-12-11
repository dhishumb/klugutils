//! The TUI's keys, as one table: the `?` help, every screen's footer,
//! `yoink keys` and the USERGUIDE's key section are built from it, so none
//! can drift from the others (docs/plans/help-across-products.md in
//! klugutils, the drill-down in shared/klug-help).
//!
//! The keys themselves are dispatched by `match` arms in `tui.rs`; a row
//! here says what one of those arms does. `tui.rs`'s agreement test drives
//! every row's key through its scope's handler and every key a handler
//! takes back to a row, so the two cannot drift either.

use klug_help::{
    Common, Help, Hint, HintLine, Row, Section, either, expand_keys, join_keys, one_line,
};

/// Where a key works: a screen, or a mode or popup of one. Each is a topic
/// of the help, and the help opens on the one you are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The first-run menu (no vault yet).
    FirstRun,
    /// First run: typing a new vault's transfer password.
    FirstRunNew,
    /// First run: typing the path of a vault to adopt.
    FirstRunAdopt,
    /// The unlock screen.
    Unlock,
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
    /// This help, open over a screen.
    Help,
}

impl Scope {
    /// Every scope, in the help's order.
    pub const ALL: [Scope; 19] = [
        Scope::List,
        Scope::ListSearch,
        Scope::Popup,
        Scope::Picker,
        Scope::Delete,
        Scope::Insert,
        Scope::Normal,
        Scope::Generator,
        Scope::Settings,
        Scope::SettingsPassword,
        Scope::SettingsTimeout,
        Scope::Categories,
        Scope::CategoryAdd,
        Scope::CategoryDelete,
        Scope::FirstRun,
        Scope::FirstRunNew,
        Scope::FirstRunAdopt,
        Scope::Unlock,
        Scope::Help,
    ];

    /// Its topic's title in the help.
    pub fn title(self) -> &'static str {
        match self {
            Scope::FirstRun => "First run",
            Scope::FirstRunNew => "First run: new vault",
            Scope::FirstRunAdopt => "First run: adopt a vault",
            Scope::Unlock => "Unlock",
            Scope::List => "List",
            Scope::ListSearch => "List: searching",
            Scope::Popup => "Entry popup",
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
            Scope::Help => "This help",
        }
    }

    /// Whether printable keys are text here (a search, a field, a
    /// password): `?` is typed, so the help is `F1`.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            Scope::ListSearch
                | Scope::Insert
                | Scope::SettingsPassword
                | Scope::SettingsTimeout
                | Scope::CategoryAdd
                | Scope::FirstRunNew
                | Scope::FirstRunAdopt
                | Scope::Unlock
                | Scope::Help
        )
    }

    /// What a footer says before its keys, where typing is the point.
    fn typing(self) -> &'static str {
        match self {
            Scope::ListSearch | Scope::Help => "type to filter",
            Scope::Insert => "type to edit",
            Scope::SettingsPassword | Scope::FirstRunNew => "type password",
            Scope::SettingsTimeout => "type seconds",
            Scope::CategoryAdd => "type a name",
            Scope::FirstRunAdopt => "type a path",
            _ => "",
        }
    }
}

/// Which section of the help a binding is also listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Type: something you type into.
    Type,
    /// Shared keys: the binding means what the shared row says
    /// ([`shared`]).
    Shared,
    /// Only under its scope.
    Screen,
}

/// One key (or several with the same effect) in one scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub scope: Scope,
    pub place: Place,
    /// The keys, as the help writes them (`Up`, `Shift+Tab`, `ctrl+u`).
    pub keys: &'static [&'static str],
    /// What it does, as the help says it.
    pub what: &'static str,
    /// The footer's short label.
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

    /// This help's own row (`?`), which the footer's tail stands for.
    fn is_help(&self) -> bool {
        self.keys == ["?"]
    }
}

use Place::{Screen as S, Shared as Sh, Type as T};
use Scope::*;

const HELP: &str = "this help (type to filter)";
const COPY: &str = "copy the password (the clipboard clears itself)";
const EDIT: &str = "edit the entry (in INSERT)";
const BACKSPACE: &str = "delete the last character typed";

/// Keys that work in every scope, the help included: handled before any
/// screen sees a key.
pub const GLOBAL: &[(&str, &str)] = &[
    ("F1", "this help, also where ? is text; F1 again closes it"),
    ("F2", "the footer's next page, when it ends in ... 1/2"),
];

/// The key that turns a footer's page.
pub const PAGE_KEY: &str = "F2";

/// Every key of every TUI screen, in footer order within a scope.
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
    bind(List, Sh, &["j", "k", "Down", "Up"], "move down / up").hint(2, "move"),
    bind(List, S, &["Tab"], "next entry").hint(1, "next"),
    // Searching.
    bind(ListSearch, S, &["Up", "Down"], "move through the results").hint(2, "navigate"),
    bind(
        ListSearch,
        S,
        &["Enter", "Esc"],
        "stop typing (the search stays)",
    )
    .hint(2, "done"),
    bind(ListSearch, S, &["ctrl+u"], "clear the search").hint(1, "clear"),
    bind(ListSearch, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    // The popup over the list.
    bind(Popup, Sh, &["?"], HELP).hint(1, "help"),
    bind(Popup, S, &["y"], COPY).hint(1, "copy"),
    bind(Popup, S, &["e"], EDIT).hint(1, "edit"),
    bind(Popup, Sh, &["Esc", "q"], "close").hint(2, "close"),
    // The category picker.
    bind(Picker, Sh, &["?"], HELP).hint(1, "help"),
    bind(Picker, Sh, &["j", "k", "Down", "Up"], "move down / up").hint(2, "move"),
    bind(Picker, Sh, &["Enter"], "a new entry of that category").hint(1, "choose"),
    bind(Picker, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    // Confirming a delete.
    bind(Delete, Sh, &["?"], HELP).hint(1, "help"),
    bind(Delete, S, &["y"], "delete it").hint(1, "delete"),
    bind(Delete, S, &["n", "Esc"], "keep it").hint(2, "keep"),
    // Editing: INSERT.
    bind(Insert, S, &["Tab", "Down"], "next field").hint(2, "next"),
    bind(Insert, S, &["Up", "Shift+Tab"], "previous field").hint(1, "prev"),
    bind(Insert, S, &["Esc"], "to NORMAL (save, discard, reveal)").hint(1, "→ NORMAL"),
    bind(Insert, T, &["Backspace"], BACKSPACE).hint(1, "del"),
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
    bind(Normal, S, &["Tab", "Shift+Tab"], "next / previous field").hint(1, "fields"),
    bind(Normal, S, &["r"], "reveal / hide a secret field").hint(1, "reveal"),
    bind(Normal, S, &["g"], "generate into a secret field").hint(1, "generate"),
    bind(Normal, S, &["s"], "save, back to the list").hint(1, "save"),
    bind(Normal, S, &["q"], "discard the changes, back to the list").hint(1, "discard"),
    // The generator.
    bind(Generator, Sh, &["?"], HELP).hint(1, "help"),
    bind(
        Generator,
        S,
        &["Tab"],
        "next format: password, hex, base64, alnum",
    )
    .hint(1, "format"),
    bind(Generator, S, &["+", "="], "longer").hint(1, "longer"),
    bind(Generator, S, &["-", "_"], "shorter").hint(1, "shorter"),
    bind(Generator, S, &["Space", "r"], "a new one").hint(1, "new"),
    bind(
        Generator,
        S,
        &["l", "u", "d", "s"],
        "toggle lower / upper / digits / symbols (password format)",
    )
    .hint(4, "chars"),
    bind(
        Generator,
        S,
        &["y"],
        "copy it (the clipboard clears itself)",
    )
    .hint(1, "copy"),
    bind(Generator, Sh, &["Esc", "q"], "back to the list").hint(1, "back"),
    // Settings.
    bind(Settings, Sh, &["?"], HELP).hint(1, "help"),
    bind(Settings, Sh, &["Up", "Down", "k", "j"], "move up / down").hint(2, "select"),
    bind(
        Settings,
        T,
        &["Enter"],
        "settings: open an item; type a password, timeout or name",
    )
    .hint(1, "open"),
    bind(Settings, Sh, &["Esc", "q"], "back to the list").hint(1, "back"),
    bind(
        SettingsPassword,
        Sh,
        &["Enter"],
        "next step; the last one changes it",
    )
    .hint(1, "next"),
    bind(SettingsPassword, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    bind(SettingsPassword, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    bind(
        SettingsTimeout,
        Sh,
        &["Enter"],
        "save (10 to 86400 seconds)",
    )
    .hint(1, "save"),
    bind(SettingsTimeout, Sh, &["Esc"], "cancel").hint(1, "cancel"),
    bind(SettingsTimeout, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    bind(Categories, Sh, &["?"], HELP).hint(1, "help"),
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
    bind(CategoryAdd, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    bind(CategoryDelete, Sh, &["?"], HELP).hint(1, "help"),
    bind(CategoryDelete, S, &["y"], "delete it").hint(1, "delete"),
    bind(CategoryDelete, S, &["n", "Esc"], "keep it").hint(2, "keep"),
    // First run.
    bind(FirstRun, Sh, &["?"], HELP).hint(1, "help"),
    bind(FirstRun, Sh, &["Up", "Down", "k", "j"], "move up / down").hint(2, "select"),
    bind(
        FirstRun,
        Sh,
        &["Enter"],
        "open the item: a new vault, or one from another machine",
    )
    .hint(1, "open"),
    bind(FirstRun, Sh, &["Esc", "q"], "quit yoink").hint(1, "quit"),
    bind(
        FirstRunNew,
        Sh,
        &["Enter"],
        "next step; the last one creates the vault",
    )
    .hint(1, "next"),
    bind(FirstRunNew, Sh, &["Esc"], "back to the menu").hint(1, "back"),
    bind(FirstRunNew, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    bind(
        FirstRunAdopt,
        Sh,
        &["Enter"],
        "adopt the vault.db at that path (asks its transfer password)",
    )
    .hint(1, "adopt"),
    bind(FirstRunAdopt, Sh, &["Esc"], "back to the menu").hint(1, "back"),
    bind(FirstRunAdopt, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    // Unlocking.
    bind(
        Unlock,
        Sh,
        &["Enter"],
        "unlock (with the password typed, or the keystore's key)",
    )
    .hint(1, "unlock"),
    bind(Unlock, Sh, &["Esc"], "quit yoink").hint(1, "quit"),
    bind(Unlock, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    // This help.
    bind(
        Help,
        S,
        &["Right", "Left", "Tab", "Shift+Tab"],
        "next / previous topic (wraps)",
    )
    .hint(2, "topic"),
    bind(Help, S, &["Down", "Up"], "move down / up").hint(2, "move"),
    bind(Help, S, &["PageDown", "PageUp"], "a page down / up").hint(2, "page"),
    bind(Help, T, &["Backspace"], BACKSPACE).hint(1, "del"),
    bind(Help, Sh, &["Esc"], "clear the filter, then close").hint(1, "clear"),
];

/// Whether `key` (as the table writes it) is bound in `scope`, or works
/// everywhere ([`GLOBAL`]).
pub fn binds(scope: Scope, key: &str) -> bool {
    GLOBAL.iter().any(|(k, _)| *k == key)
        || BINDINGS
            .iter()
            .any(|b| b.scope == scope && b.keys.contains(&key))
}

/// The key that opens the help in `scope`: `?`, or `F1` where `?` is text.
pub fn help_key(scope: Scope) -> &'static str {
    if BINDINGS.iter().any(|b| b.scope == scope && b.is_help()) {
        "?"
    } else {
        "F1"
    }
}

/// A key as a footer shows it.
fn foot_key(k: &str) -> &str {
    match k {
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        "PageDown" => "PgDn",
        "PageUp" => "PgUp",
        other => other,
    }
}

/// A footer's entries for `scope`: its typing note, then each binding but
/// the help's own (the tail says it) as `keys label`; with the binding
/// each came from.
pub fn footer_entries(scope: Scope) -> Vec<(Hint, Option<&'static Binding>)> {
    let mut out = Vec::new();
    if !scope.typing().is_empty() {
        out.push((Hint::new("", scope.typing()), None));
    }
    for b in BINDINGS.iter().filter(|b| b.scope == scope && !b.is_help()) {
        let keys: Vec<&str> = b
            .keys
            .iter()
            .take(b.foot.max(1))
            .map(|k| foot_key(k))
            .collect();
        out.push((Hint::new(&keys.join("/"), b.hint), Some(b)));
    }
    out
}

/// The footer's tail: how to open the help (`? keys`, `F1 keys` where `?`
/// is text, `F1 close` in the help), with `F2 more` before it on a paged
/// line.
fn tail(scope: Scope, paged: bool) -> Hint {
    let end = if scope == Scope::Help {
        "F1 close".to_string()
    } else {
        format!("{} keys", help_key(scope))
    };
    if paged {
        Hint::new("", &format!("{PAGE_KEY} more  {end}"))
    } else {
        Hint::new("", &end)
    }
}

/// The footer for `scope` laid out on one line at most `width` wide
/// ([`one_line`]): never cut, paged with `... n/m` when it does not fit,
/// the tail always at the end. A paged line names [`PAGE_KEY`] in its tail
/// when that leaves room for every entry.
pub fn footer_line(scope: Scope, width: usize, page: usize) -> HintLine {
    let entries: Vec<Hint> = footer_entries(scope).into_iter().map(|e| e.0).collect();
    let short = one_line(&entries, width, Some(&tail(scope, false)), page);
    if short.pages == 1 {
        return short;
    }
    let long = one_line(&entries, width, Some(&tail(scope, true)), page);
    if long.pages > 1 && long.dropped.len() <= short.dropped.len() && !long.tail.is_empty() {
        long
    } else {
        short
    }
}

/// The footer as drawn: [`footer_line`] padded to `width` (the tail flush
/// right), or `status` (cut to fit) with the tail.
pub fn footer(scope: Scope, width: usize, page: usize, status: Option<&str>) -> String {
    let Some(status) = status else {
        return footer_line(scope, width, page).padded(width);
    };
    let tail = tail(scope, false).text();
    let room = width.saturating_sub(tail.chars().count() + 2);
    let mut msg: String = status.chars().take(room).collect();
    if status.chars().count() > room {
        msg = status.chars().take(room.saturating_sub(3)).collect();
        msg.push_str("...");
    }
    let used = msg.chars().count() + tail.chars().count();
    if used >= width {
        return msg;
    }
    format!("{msg}{}{tail}", " ".repeat(width - used))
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
/// [`Place::Shared`] binding's keys and every [`GLOBAL`] key are among
/// these.
fn shared(help: &mut Help) {
    help.shared(Common::Help, "", &["?", "F1"]);
    let mut row = |keys: &str, what: String| {
        help.push(Row {
            section: Section::Shared,
            group: String::new(),
            keys: keys.to_string(),
            what,
        })
    };
    row(PAGE_KEY, GLOBAL[1].1.to_string());
    row("j/k, Down/Up", "move down / up".into());
    row("Enter", "open / choose / confirm".into());
    row("Esc", "back / close / cancel".into());
    row(
        "q",
        format!("{} (on the list); back elsewhere", Common::Quit.what("")),
    );
}

/// The help, built from [`BINDINGS`]: what you type first, the shared
/// keys, then every binding under its scope's title (a topic each, so the
/// help opens on the keys of the screen you are on).
pub fn help() -> Help {
    let mut help = Help::new("Yoink", "");
    let mut typed: Vec<(String, &str)> = Vec::new();
    for b in BINDINGS.iter().filter(|b| b.place == Place::Type) {
        let keys = keys_text(b.keys);
        if !typed.iter().any(|s| s.0 == keys && s.1 == b.what) {
            help.typed(&keys, b.what);
            typed.push((keys, b.what));
        }
    }
    shared(&mut help);
    for s in Scope::ALL {
        for b in BINDINGS.iter().filter(|b| b.scope == s) {
            help.product(s.title(), &keys_text(b.keys), b.what);
        }
    }
    help
}

/// The help as the USERGUIDE's key section: each topic a heading and a
/// table, in the help's order.
pub fn keys_md() -> String {
    let help = help();
    let mut out = String::new();
    for t in help.topics(None) {
        out.push_str(&format!(
            "### {}\n\n| Key | What it does |\n| --- | --- |\n",
            t.title
        ));
        for r in help.topic_rows(&t.name) {
            out.push_str(&format!(
                "| {} | {} |\n",
                md_code(&r.keys),
                r.what.replace('|', "\\|")
            ));
        }
        out.push('\n');
    }
    out
}

/// `s` as inline code, with a fence long enough for the backticks in it.
fn md_code(s: &str) -> String {
    let s = s.replace('|', "\\|");
    if s.contains('`') {
        format!("`` {s} ``")
    } else {
        format!("`{s}`")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klug_help::{HelpNav, TOPIC_SHARED, TOPIC_TYPE};

    #[test]
    fn sections_come_out_in_the_one_order_with_type_first() {
        let h = help();
        assert_eq!(h.sections(), Section::ORDER.to_vec());
        assert_eq!(h.rows()[0].section, Section::Type);
        assert_eq!(h.title(Section::Product), "Yoink keys");
        assert_eq!(h.title(Section::Shared), "Shared keys");
    }

    /// One topic per scope, after Type and Shared, with every binding of
    /// the scope in it; Here is the scope the help was opened from.
    #[test]
    fn the_topics_are_type_shared_and_one_per_scope() {
        let h = help();
        let topics = h.topics(None);
        let names: Vec<&str> = topics.iter().map(|t| t.name.as_str()).collect();
        let mut want = vec![TOPIC_TYPE, TOPIC_SHARED];
        want.extend(Scope::ALL.iter().map(|s| s.title()));
        assert_eq!(names, want);
        for s in Scope::ALL {
            let n = BINDINGS.iter().filter(|b| b.scope == s).count();
            assert!(n > 0, "{s:?} has no keys");
            assert_eq!(h.topic_rows(s.title()).len(), n, "{s:?}");
        }
        let here = h.topics(Some(Scope::Generator.title()));
        assert_eq!(here[0].title, "Here: Generator");
        assert!(here[0].here);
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
        for (k, _) in GLOBAL {
            assert!(h.covers(k), "{k}");
        }
    }

    /// A binding placed under Shared keys is really there, not just
    /// covered by some screen's row of the same key; the same for the
    /// global keys.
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
        for (k, _) in GLOBAL {
            assert!(shared.iter().any(|s| s == k), "{k}");
        }
    }

    /// Every binding has a footer label, and its `foot` keys exist.
    #[test]
    fn every_binding_has_a_footer_label() {
        for b in BINDINGS {
            assert!(!b.hint.is_empty(), "{b:?}");
            assert!(b.foot >= 1 && b.foot <= b.keys.len(), "{b:?}");
        }
    }

    /// For every scope and width: one line no wider than the width, no
    /// entry cut or dropped, the tail at the end of every page, and every
    /// binding of the scope on some page (the help's own row is the tail).
    #[test]
    fn footers_fit_page_and_keep_their_tail_at_every_width() {
        for s in Scope::ALL {
            let entries = footer_entries(s);
            for w in [40, 60, 80, 120, 200] {
                let first = footer_line(s, w, 0);
                assert!(
                    first.dropped.is_empty(),
                    "{s:?} at {w}: dropped {:?}",
                    first.dropped
                );
                let mut seen = vec![false; entries.len()];
                for p in 0..first.pages {
                    let l = footer_line(s, w, p);
                    assert_eq!(l.pages, first.pages, "{s:?} {w}");
                    assert!(!l.text.contains('\n'));
                    assert!(l.text.chars().count() <= w, "{s:?} {w}: {}", l.text);
                    let t = tail(s, l.pages > 1).text();
                    let plain = tail(s, false).text();
                    assert!(
                        l.text.ends_with(&t) || l.text.ends_with(&plain),
                        "{s:?} {w}: no tail in {:?}",
                        l.text
                    );
                    if l.pages > 1 {
                        assert!(l.text.contains(&format!("... {}/{}", p + 1, l.pages)));
                    }
                    for &i in &l.shown {
                        assert!(
                            l.text.contains(&entries[i].0.text()),
                            "cut: {:?}",
                            entries[i]
                        );
                        seen[i] = true;
                    }
                    assert_eq!(l.padded(w).chars().count(), w);
                }
                assert!(seen.iter().all(|x| *x), "{s:?} at {w}: {seen:?}");
                for b in BINDINGS.iter().filter(|b| b.scope == s) {
                    let on_a_page = entries.iter().any(|e| e.1 == Some(b));
                    assert!(on_a_page || (b.is_help() && help_key(s) == "?"), "{b:?}");
                }
            }
        }
    }

    /// Where the footer pages, `F2 more` is in its tail at 80 columns and
    /// up; `? keys` (or `F1 keys`) ends every footer.
    #[test]
    fn a_paged_footer_names_its_page_key() {
        let l = footer_line(List, 80, 0);
        assert!(l.pages > 1, "{}", l.text);
        assert!(l.text.ends_with("F2 more  ? keys"), "{}", l.text);
        assert!(footer_line(ListSearch, 200, 0).text.ends_with("F1 keys"));
        assert!(footer_line(Help, 200, 0).text.ends_with("F1 close"));
        assert_eq!(footer_line(List, 80, 1).page, 1);
        assert_eq!(footer_line(List, 80, l.pages).page, 0, "wraps");
    }

    /// A status message replaces the keys, cut to leave the tail.
    #[test]
    fn a_status_keeps_the_tail() {
        let f = footer(List, 40, 0, Some(&"x".repeat(80)));
        assert_eq!(f.chars().count(), 40);
        assert!(f.ends_with("? keys") && f.contains("..."), "{f}");
        let f = footer(List, 40, 0, Some("copied"));
        assert!(f.starts_with("copied ") && f.ends_with("? keys"), "{f}");
    }

    /// `?` opens the help wherever it is not text; `F1` everywhere.
    #[test]
    fn question_mark_is_bound_only_where_it_is_not_text() {
        for s in Scope::ALL {
            assert_eq!(binds(s, "?"), !s.is_text(), "{s:?}");
            assert_eq!(help_key(s), if s.is_text() { "F1" } else { "?" });
            assert!(binds(s, "F1") && binds(s, "F2"));
        }
    }

    #[test]
    fn the_filter_narrows_across_topics() {
        let h = help();
        let mut nav = HelpNav::new(Some(Scope::List.title()));
        nav.type_str("generator copy");
        let v = nav.visible(&h);
        assert!(!v.rows.is_empty());
        assert!(
            v.rows.iter().all(|r| r.topic == "Generator"),
            "{:?}",
            v.rows
        );
        assert!(h.filter("zzqx").is_empty());
    }

    /// The USERGUIDE's key section is this table.
    #[test]
    fn userguide_keys_are_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../USERGUIDE.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let (begin, end) = (USERGUIDE_BEGIN, USERGUIDE_END);
        let a = text.find(begin).expect("begin marker") + begin.len();
        let b = text.find(end).expect("end marker");
        let want = format!("\n\n{}", keys_md());
        if std::env::var_os("YOINK_BLESS_DOCS").is_some_and(|v| v == "1") {
            let new = format!("{}{want}{}", &text[..a], &text[b..]);
            std::fs::write(&path, new).unwrap();
            return;
        }
        assert!(
            text[a..b] == want,
            "USERGUIDE.md's key section is out of date with keys.rs; \
             run `YOINK_BLESS_DOCS=1 cargo test -p yoink-desktop userguide_keys_are_current`"
        );
    }

    const USERGUIDE_BEGIN: &str = "<!-- keys: generated from crates/yoink-desktop/src/keys.rs -->";
    const USERGUIDE_END: &str = "<!-- keys: end -->";
}
