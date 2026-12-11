//! issei's keys, written once (the Kludge `HelpTable` shape, crate
//! `klug-help`).
//!
//! Every view state has one [`Table`] of [`Key`] rows `(keys, short,
//! full)`, next to the handler that answers them; a view says which one
//! is in front with [`crate::tui::app::View::keys`]. From those tables:
//!
//! - the status bar: the rows with a `short`, in table order, laid out by
//!   [`klug_help::one_line`] and paged with `F2` ([`PAGE_KEY`]);
//! - the `?` help: one topic per table ([`Table::here`], `tab › state`),
//!   plus Type ([`TYPED`]) and Shared ([`SHARED`]), opened on the table in
//!   front ([`help`]);
//! - `issei keys [--json|--tsv]` and `docs/keys.md` ([`markdown`]).
//!
//! Tests drive every table key through its state's handler, and every
//! plausible key the other way, so a table cannot drift from the keys.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use klug_help::{Common, Help, Row, Section};

/// The product's name as the help's third section shows it.
pub const PRODUCT: &str = "Issei";

/// The key that shows the status bar's next page of keys. Free in every
/// state: no view binds an F-key, and the shell takes it before a popup
/// or a text field sees it.
pub const PAGE_KEY: &str = "F2";

/// One key row: the keys as `klug_help::expand_keys` reads them (`a, b`
/// alternatives, `h/j/k/l`, `1-7`), the status bar's word (empty: help
/// only) and the help's full text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub keys: &'static str,
    pub short: &'static str,
    pub full: &'static str,
}

/// A row shown on the status bar and in the help.
pub const fn k(keys: &'static str, short: &'static str, full: &'static str) -> Key {
    Key { keys, short, full }
}

/// A row in the help only.
pub const fn quiet(keys: &'static str, full: &'static str) -> Key {
    Key {
        keys,
        short: "",
        full,
    }
}

/// The pseudo-key of a text field's rows: every printable character.
pub const TYPE: &str = "type";

/// One state's keys: `here` names it (`tab › state`, the help's topic),
/// `parts` hold its rows (a host's rows can be shared by its states).
#[derive(Debug)]
pub struct Table {
    pub here: &'static str,
    pub parts: &'static [&'static [Key]],
}

impl Table {
    /// Every row, in order.
    pub fn rows(&self) -> impl Iterator<Item = &'static Key> + use<> {
        let parts: &'static [&'static [Key]] = self.parts;
        parts.iter().flat_map(|p| p.iter())
    }

    /// The tab the table belongs to (`projects` of `projects › list`).
    pub fn tab(&self) -> &'static str {
        self.here.split(" › ").next().unwrap_or(self.here)
    }

    /// The row holding the key named `key` (expanded, as the help reads
    /// it).
    pub fn row(&self, key: &str) -> Option<&'static Key> {
        self.rows()
            .find(|r| klug_help::expand_keys(r.keys).iter().any(|k| k == key))
    }

    /// Whether a row holds the key named `key`.
    pub fn has(&self, key: &str) -> bool {
        self.row(key).is_some()
    }

    /// Whether a text field has the keys (a [`TYPE`] row).
    pub fn typing(&self) -> bool {
        self.rows().any(|r| r.keys == TYPE)
    }

    /// The status bar's entries: the rows with a short word, in order,
    /// each as its first key (`l, Right, Enter` shows `l`).
    pub fn hints(&self) -> Vec<klug_help::Hint> {
        self.rows()
            .filter(|r| !r.short.is_empty())
            .map(|r| klug_help::Hint::new(bar_key(r.keys), r.short))
            .collect()
    }

    /// `key short` pairs on one line, for a popup's own footer.
    pub fn footer(&self) -> String {
        self.rows()
            .filter(|r| !r.short.is_empty())
            .map(|r| format!("{} {}", bar_key(r.keys), r.short))
            .collect::<Vec<_>>()
            .join("  ")
    }
}

/// The key a row shows on the bar: its first alternative.
pub fn bar_key(keys: &str) -> &str {
    keys.split(", ").next().unwrap_or(keys)
}

/// A view with no keys of its own.
pub static NONE: Table = Table {
    here: "",
    parts: &[],
};

/// The keys every tab answers: the shell's (`App::global_key`, Ctrl-C,
/// `F2`) and the `views::nav` vocabulary. The help's Shared topic.
pub const SHARED: &[Key] = &[
    k(
        "?",
        "keys",
        "help: the keys of where you are, then every place",
    ),
    quiet("1-7", "go to tab 1-7"),
    quiet("[, ]", "previous / next tab"),
    quiet("q, ctrl+c", "quit (asks while apps run)"),
    quiet(PAGE_KEY, "the status bar's next page of keys"),
    quiet("h/j/k/l", "move; h goes back, l goes in"),
    quiet("Left/Down/Up/Right", "move, as h/j/k/l"),
    quiet("g, Home", "top"),
    quiet("G, End", "bottom"),
    quiet("K, PgUp", "page up"),
    quiet("J, PgDn", "page down"),
    quiet("Esc", "back; closes a popup"),
];

/// The shared rows that are the `views::nav` vocabulary (every list
/// answers them; a state's table need not repeat them).
pub const NAV_KEYS: &[&str] = &[
    "h", "j", "k", "l", "Left", "Down", "Up", "Right", "g", "Home", "G", "End", "K", "PgUp", "J",
    "PgDn",
];

/// The shared wording of a [`SHARED`] row, for the keys every product
/// has.
fn common(keys: &str) -> Option<String> {
    let (c, noun) = match keys {
        "?" => (Common::Help, ""),
        // Not `Common::Number`: its words say 1-9, and Issei's 8 and 9
        // do nothing (the row's own text says 1-7).
        "[, ]" => (Common::NextPrev, "tab"),
        "q, ctrl+c" => (Common::Quit, ""),
        _ => return None,
    };
    Some(c.what(noun))
}

/// A place to type into and the key that opens it.
#[derive(Clone, Copy, Debug)]
pub struct Typed {
    pub keys: &'static str,
    pub what: &'static str,
    /// The tab it is reached from (`popup` for a popup).
    pub tab: &'static str,
}

const fn typed(keys: &'static str, what: &'static str, tab: &'static str) -> Typed {
    Typed { keys, what, tab }
}

/// What can be typed, and where from. Each key is a row of one of that
/// tab's tables (a test holds it to that).
pub const TYPED: &[Typed] = &[
    typed("a", "add a project: browse to its repo", "projects"),
    typed("e", "a project's alias", "projects"),
    typed("/", "filter the projects as you type", "projects"),
    typed("Enter", "an app's field (on the app's fields)", "projects"),
    typed("e", "a project's alias (on a project row)", "env"),
    typed("i, Enter", "the value under the cursor", "env"),
    typed("a", "a new key, blank in every env", "env"),
    typed("S", "one key across apps (grid or master)", "env"),
    typed("/", "filter the keys (grid or master)", "env"),
    typed("a", "a new run profile: its name, then its apps", "run"),
    typed("e", "rename the run profile", "run"),
    typed("/", "filter the running app's log", "run"),
    typed("a", "add a story: its Jira key or issue URL", "stories"),
    typed("n", "a new story: a key for it", "stories"),
    typed("e", "the story text in place (Esc saves)", "stories"),
    typed("i, Enter", "write to the agent (agent pane)", "stories"),
    typed("e, Enter", "a setting", "settings"),
    typed("/", "filter issei's log", "logs"),
    typed("/", "filter the folders (browse)", "popup"),
    typed("p", "type a path (browse)", "popup"),
];

/// Every table, in tab order, then the popups'. The help's topics, the
/// export and `docs/keys.md` list them in this order.
pub fn all() -> Vec<&'static Table> {
    use crate::tui::views::{
        agent, area_projects, area_run, browse, dashboard, draft_review, env_grid, lint, master,
        profiles, project_detail, settings, sidebar, store, store_env, stories, story,
    };
    use crate::tui::widgets::{confirm, help as help_view, log_tail, picker, prompt};
    vec![
        &area_projects::LIST,
        &area_projects::FILTER,
        &area_projects::APP,
        &area_projects::SETUP,
        &area_projects::GITOPS,
        &area_projects::ENV_LINE,
        &project_detail::FIELDS_KEYS,
        &profiles::LIST,
        &profiles::ENV_ROW,
        &profiles::APP_ROW,
        &area_run::APPS,
        &dashboard::LIST,
        &dashboard::LOG,
        &dashboard::FILTER,
        &sidebar::PROJECT,
        &sidebar::APP,
        &env_grid::GRID,
        &store_env::GRID,
        &env_grid::EDIT,
        &env_grid::FILTER,
        &master::MATRIX,
        &master::VALUES,
        &master::FILTER,
        &lint::LIST,
        &stories::LIST,
        &stories::JIRA,
        &story::WORK,
        &story::EDIT,
        &agent::CHAT,
        &agent::PLAN,
        &agent::COMPOSE,
        &agent::PLAN_EDIT,
        &settings::KEYS,
        &store::TABLES,
        &store::ROWS,
        &store::ROW,
        &log_tail::LOGS,
        &log_tail::FILTER,
        &confirm::KEYS,
        &prompt::KEYS,
        &picker::MANY,
        &picker::ONE,
        &browse::ADD,
        &browse::PICK,
        &browse::FILTER,
        &draft_review::APPS,
        &draft_review::LIBRARY,
        &draft_review::ENV_FILE,
        &draft_review::GITHUB,
        &draft_review::GITOPS,
        &draft_review::WORKING,
        &draft_review::PICK,
        &help_view::KEYS,
    ]
}

/// The short word of a help row (`group` = a table's `here`), for the
/// help's one-line list; the full text when it has none.
pub fn short_of(row: &Row) -> &str {
    if row.section != Section::Product {
        return &row.what;
    }
    all()
        .into_iter()
        .filter(|t| t.here == row.group)
        .flat_map(|t| t.rows())
        .find(|k| k.keys == row.keys && k.full == row.what)
        .map(|k| if k.short.is_empty() { k.full } else { k.short })
        .unwrap_or(&row.what)
}

/// The whole help: Type, Shared, then every table as its own topic.
pub fn help() -> Help {
    let mut h = Help::new(PRODUCT, "");
    for t in TYPED {
        h.typed(t.keys, &format!("{}: {}", t.tab, t.what));
    }
    for r in SHARED {
        h.push(Row {
            section: Section::Shared,
            group: String::new(),
            keys: r.keys.to_string(),
            what: common(r.keys).unwrap_or_else(|| r.full.to_string()),
        });
    }
    for t in all() {
        for r in t.rows() {
            h.product(t.here, r.keys, r.full);
        }
    }
    h
}

/// The key reference as markdown (`docs/keys.md`): one section per
/// topic, a row per key.
pub fn markdown() -> String {
    let h = help();
    let mut out = String::from(
        "# issei keys\n\n<!-- Generated from the key tables (src/tui/keys.rs and each view); \
         `ISSEI_BLESS=1 cargo test --lib keys_md_is_current` rewrites it. -->\n\n\
         The same rows as `?` in the TUI and `issei keys`. The status bar shows \
         the keys of where you are (`F2` pages them when they do not fit).\n",
    );
    for t in h.topics(None) {
        out.push_str(&format!("\n## {}\n\n| Keys | |\n|---|---|\n", t.title));
        for r in h.topic_rows(&t.name) {
            let keys = r.keys.replace('|', "\\|");
            out.push_str(&format!("| `{keys}` | {} |\n", r.what.replace('|', "\\|")));
        }
    }
    out
}

/// A key name of the tables as the terminal sends it; `None` for the
/// [`TYPE`] pseudo-key.
pub fn event(name: &str) -> Option<KeyEvent> {
    let code = match name {
        TYPE => return None,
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
        "Tab" => KeyCode::Tab,
        "S-Tab" => KeyCode::BackTab,
        "Backspace" => KeyCode::Backspace,
        "Delete" => KeyCode::Delete,
        "Space" => KeyCode::Char(' '),
        "ctrl+c" => return Some(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        s if s.len() >= 2 && s.starts_with('F') && s[1..].parse::<u8>().is_ok() => {
            KeyCode::F(s[1..].parse().unwrap())
        }
        s if s.chars().count() == 1 => KeyCode::Char(s.chars().next().unwrap()),
        other => panic!("no key named {other:?}"),
    };
    Some(KeyEvent::new(code, KeyModifiers::NONE))
}

/// The name [`event`] reads back for a plain key (`None` for one the
/// tables never name).
pub fn name(key: &KeyEvent) -> Option<String> {
    if key.modifiers != KeyModifiers::NONE && key.modifiers != KeyModifiers::SHIFT {
        return None;
    }
    Some(
        match key.code {
            KeyCode::Left => "Left",
            KeyCode::Down => "Down",
            KeyCode::Up => "Up",
            KeyCode::Right => "Right",
            KeyCode::Home => "Home",
            KeyCode::End => "End",
            KeyCode::PageUp => "PgUp",
            KeyCode::PageDown => "PgDn",
            KeyCode::Esc => "Esc",
            KeyCode::Enter => "Enter",
            KeyCode::Tab => "Tab",
            KeyCode::BackTab => "S-Tab",
            KeyCode::Backspace => "Backspace",
            KeyCode::Delete => "Delete",
            KeyCode::Char(' ') => "Space",
            KeyCode::Char(c) => return Some(c.to_string()),
            KeyCode::F(n) => return Some(format!("F{n}")),
            _ => return None,
        }
        .to_string(),
    )
}

/// Whether `table` (or, for a list key, the nav vocabulary) has a row
/// for the key named `name`; a text field's table covers every
/// printable character.
pub fn covers(table: &Table, name: &str) -> bool {
    let printable = name.chars().count() == 1 || name == "Space";
    if table.typing() && printable {
        return true;
    }
    table
        .rows()
        .any(|r| klug_help::expand_keys(r.keys).iter().any(|k| k == name))
}

/// Every key the tables name, expanded (`TYPE` left out).
pub fn expanded(table: &Table) -> Vec<String> {
    table
        .rows()
        .filter(|r| r.keys != TYPE)
        .flat_map(|r| klug_help::expand_keys(r.keys))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::views::{Nav, nav};
    use klug_help::expand_keys;

    /// Every navigation key the help lists is one `views::nav` answers.
    #[test]
    fn nav_rows_are_the_nav_vocabulary() {
        for n in NAV_KEYS {
            let e = event(n).unwrap();
            assert!(nav(&e).is_some(), "{n} is not a nav key");
        }
        let left = nav(&event("h").unwrap());
        assert_eq!(left, Some(Nav::Left));
        let listed: Vec<String> = SHARED.iter().flat_map(|r| expand_keys(r.keys)).collect();
        for n in NAV_KEYS {
            assert!(listed.iter().any(|l| l == n), "{n} not in SHARED");
        }
    }

    /// Every key name the tables use reads as a key, and back.
    #[test]
    fn every_table_key_is_a_key() {
        for t in all() {
            for name in expanded(t) {
                let e = event(&name).unwrap_or_else(|| panic!("{}: {name}", t.here));
                if name != "ctrl+c" {
                    assert_eq!(
                        super::name(&e).as_deref(),
                        Some(name.as_str()),
                        "{}",
                        t.here
                    );
                }
            }
        }
    }

    /// Each topic is one table: names are unique, every table has rows,
    /// a key is on one row of its table, and every row says something.
    #[test]
    fn tables_are_distinct_and_whole() {
        let mut seen = std::collections::HashSet::new();
        for t in all() {
            assert!(seen.insert(t.here), "{} twice", t.here);
            assert!(t.here.contains(" › "), "{}", t.here);
            assert!(t.rows().next().is_some(), "{} is empty", t.here);
            let keys = expanded(t);
            let mut once = std::collections::HashSet::new();
            for k in &keys {
                assert!(once.insert(k), "{}: {k} on two rows", t.here);
            }
            for r in t.rows() {
                assert!(!r.full.is_empty(), "{}: {}", t.here, r.keys);
                assert!(r.short.chars().count() <= 12, "{}: {}", t.here, r.short);
            }
        }
    }

    /// The README's key table (Quick start) names only keys the tables
    /// have.
    #[test]
    fn readme_keys_are_table_keys() {
        let readme = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
        )
        .unwrap();
        let start = readme
            .find("Everything is done from inside")
            .expect("the Quick start's key table");
        let h = help();
        let mut n = 0;
        for line in readme[start..]
            .lines()
            .skip_while(|l| !l.starts_with('|'))
            .take_while(|l| l.starts_with('|'))
            .skip(2)
        {
            let first = line.split('|').nth(1).unwrap();
            for key in first.split('`').skip(1).step_by(2) {
                assert!(h.covers(key), "README names `{key}`: {line}");
                n += 1;
            }
        }
        assert!(n >= 20, "{n} keys read");
    }

    /// Every bar entry fits a 40-column status bar (39 for the keys)
    /// beside `F2 more  ? keys` and the page marker, so `one_line` never
    /// drops one: 13 columns beside `... 9/9`, 11 beside `... 10/12`
    /// (a table of ten entries or more may need two-digit pages).
    #[test]
    fn every_bar_entry_fits_forty_columns() {
        let mut long = Vec::new();
        for t in all() {
            let hints = t.hints();
            let room = if hints.len() >= 10 { 11 } else { 13 };
            for h in hints {
                if h.text().chars().count() > room {
                    long.push(format!("{}: {}", t.here, h.text()));
                }
            }
        }
        assert!(long.is_empty(), "{}", long.join("\n"));
    }

    /// The help holds every row of every table, under its table's topic,
    /// with Type and Shared too; the short word comes back for a row.
    #[test]
    fn the_help_holds_every_table() {
        let h = help();
        let topics = h.topics(Some("run › apps"));
        assert_eq!(topics[0].title, "Here: run › apps");
        assert!(topics.iter().any(|t| t.name == "Type"));
        assert!(topics.iter().any(|t| t.name == "Shared"));
        for t in all() {
            let rows = h.topic_rows(t.here);
            assert_eq!(rows.len(), t.rows().count(), "{}", t.here);
        }
        let row = h
            .topic_rows("run › apps")
            .into_iter()
            .find(|r| r.keys == "Enter")
            .unwrap();
        assert_eq!(short_of(row), "run");
    }

    /// Each typed place is a row of one of its tab's tables.
    #[test]
    fn typed_keys_are_rows_of_their_tab() {
        for t in TYPED {
            for key in expand_keys(t.keys) {
                let found = all()
                    .into_iter()
                    .filter(|tb| tb.tab() == t.tab)
                    .any(|tb| expanded(tb).contains(&key));
                assert!(found, "{} {key}: {}", t.tab, t.what);
            }
        }
    }

    /// No state binds the page key, `?`, `q` or a digit: the shell's.
    #[test]
    fn no_table_takes_a_shell_key() {
        for t in all() {
            for key in expanded(t) {
                let shell = key == PAGE_KEY
                    || key == "?" && !t.here.starts_with("popup")
                    || key == "q" && t.here != "store › row"
                    || key.len() == 1 && key.chars().all(|c| c.is_ascii_digit());
                assert!(!shell, "{}: {key}", t.here);
            }
        }
    }

    /// `docs/keys.md` is the tables' markdown (`ISSEI_BLESS=1` rewrites).
    #[test]
    fn keys_md_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/keys.md");
        let want = markdown();
        if std::env::var_os("ISSEI_BLESS").is_some() {
            std::fs::write(&path, &want).unwrap();
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            have == want,
            "docs/keys.md is stale: ISSEI_BLESS=1 cargo test --lib keys_md_is_current"
        );
    }
}
