//! Command-line completion: what the completion menu shows for a given command line, and
//! how `completion-item-focus` moves through it. The shell feeds it the live data
//! (registry, config, open tabs) and renders `Completion`; this module has no I/O.

use crate::command::CommandRegistry;
use crate::config::{Config, Value};
use crate::modeman::KeyMode;
use crate::settings::SETTINGS;
use crate::urlmarks::Bookmark;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What gets inserted into the command line when the item is chosen.
    pub text: String,
    pub desc: String,
    /// Third column: current value, URL, ...
    pub extra: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub name: String,
    pub items: Vec<Item>,
}

/// An open tab as the completion lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabEntry {
    /// What the tab bar shows: the tab's name, else the focused pane's title.
    pub title: String,
    /// The focused pane's URL.
    pub url: String,
    /// `(title, url)` of every pane in dwm order (a single-pane tab has one).
    pub panes: Vec<(String, String)>,
    /// Index into `panes` of the focused pane.
    pub focused: usize,
    /// The tab's own name (`tab-rename`), if it has one.
    pub name: Option<String>,
}

/// Live data the completion draws from.
pub struct Sources<'a> {
    pub registry: &'a CommandRegistry,
    pub config: &'a Config,
    /// The open tabs of the window, in order.
    pub tabs: &'a [TabEntry],
    /// `(url, title)` from the browsing history, most recent first.
    pub history: &'a [(String, String)],
    /// Saved session names.
    pub sessions: &'a [String],
    /// `(name, url)` quickmarks in file order.
    pub quickmarks: &'a [(String, String)],
    /// Bookmarks in file order.
    pub bookmarks: &'a [Bookmark],
    /// Bookmark folders in display order.
    pub folders: &'a [String],
    /// `(mode, key, command)` for every binding, for `:keys`.
    pub bindings: &'a [(String, String, String)],
    /// Saved logins (origin and username, no passwords), for `:password-delete`.
    pub logins: &'a [crate::passwords::Login],
}

#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub categories: Vec<Category>,
    /// `(category, item)` of the focused row; `None` shows the text as typed.
    pub selected: Option<(usize, usize)>,
    /// The command line as typed before any item was chosen.
    pub typed: String,
    /// Everything before the word being completed (`:open -t ` for `:open -t exa`).
    prefix: String,
    /// The word being completed, when the menu offers the browsing history for it (not
    /// empty): what the shell asks the history database for, for URLs older than the
    /// in-memory copy holds ([`Completion::add_history`]).
    pub history_partial: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Next,
    Prev,
    NextCategory,
    PrevCategory,
    NextPage,
    PrevPage,
}

impl Focus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "next" => Focus::Next,
            "prev" => Focus::Prev,
            "next-category" => Focus::NextCategory,
            "prev-category" => Focus::PrevCategory,
            "next-page" => Focus::NextPage,
            "prev-page" => Focus::PrevPage,
            _ => return None,
        })
    }
}

const PAGE: usize = 10;

impl Completion {
    /// Build the menu for `text`, the command line without its leading `:`.
    pub fn for_text(text: &str, sources: &Sources) -> Self {
        let (prefix, partial, categories) = build(text, sources);
        let history_partial = (!partial.is_empty() && categories.iter().any(|c| c.name == HISTORY))
            .then(|| partial.clone());
        let filtered = categories
            .into_iter()
            .map(|c| Category {
                name: c.name,
                items: filter(c.items, &partial),
            })
            .filter(|c| !c.items.is_empty())
            .collect();
        Self {
            categories: filtered,
            selected: None,
            typed: text.to_string(),
            prefix,
            history_partial,
        }
    }

    /// Add history entries found elsewhere (the database, for URLs the in-memory copy no
    /// longer holds) after those already listed: filtered by the word being completed, a
    /// URL already listed is skipped. The focused row stays.
    pub fn add_history(&mut self, extra: &[(String, String)]) {
        let Some(partial) = self.history_partial.clone() else {
            return;
        };
        let needle = partial.to_lowercase();
        let listed: std::collections::HashSet<String> = self
            .categories
            .iter()
            .filter(|c| c.name == HISTORY)
            .flat_map(|c| c.items.iter().map(|i| i.text.clone()))
            .collect();
        let mut items: Vec<Item> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (url, title) in extra {
            if listed.contains(url) || !seen.insert(url.clone()) {
                continue;
            }
            if item_matches(url, title, "", &needle) {
                items.push(Item {
                    text: url.clone(),
                    desc: title.clone(),
                    extra: String::new(),
                });
            }
        }
        if items.is_empty() {
            return;
        }
        match self.categories.iter_mut().find(|c| c.name == HISTORY) {
            Some(c) => c.items.extend(items),
            None => self.categories.push(Category {
                name: HISTORY.into(),
                items,
            }),
        }
    }

    /// A one-category menu over fixed items (a prompt's suggestions), filtered by `typed`.
    pub fn for_items(name: &str, items: Vec<Item>, typed: &str) -> Self {
        let items = filter(items, typed);
        Self {
            categories: if items.is_empty() {
                Vec::new()
            } else {
                vec![Category {
                    name: name.to_string(),
                    items,
                }]
            },
            selected: None,
            typed: typed.to_string(),
            prefix: String::new(),
            history_partial: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.categories.iter().all(|c| c.items.is_empty())
    }

    pub fn len(&self) -> usize {
        self.categories.iter().map(|c| c.items.len()).sum()
    }

    pub fn selected_item(&self) -> Option<&Item> {
        let (c, i) = self.selected?;
        self.categories.get(c)?.items.get(i)
    }

    /// The command line to show for the current selection (the typed text when nothing is
    /// selected). Arguments with spaces are quoted.
    pub fn text(&self) -> String {
        match self.selected_item() {
            Some(item) => {
                let arg = if item.text.contains(char::is_whitespace) {
                    format!("\"{}\"", item.text.replace('"', "\\\""))
                } else {
                    item.text.clone()
                };
                format!("{}{}", self.prefix, arg)
            }
            None => self.typed.clone(),
        }
    }

    /// Move the focus; returns false when there is nothing to move through.
    pub fn focus(&mut self, which: Focus) -> bool {
        let n = self.len();
        if n == 0 {
            return false;
        }
        let flat: Vec<(usize, usize)> = self
            .categories
            .iter()
            .enumerate()
            .flat_map(|(c, cat)| (0..cat.items.len()).map(move |i| (c, i)))
            .collect();
        let pos = self
            .selected
            .and_then(|s| flat.iter().position(|f| *f == s));
        // qutebrowser wraps through "nothing selected": next past the end shows the typed
        // text again, and prev from the top goes to the last item.
        let new = match which {
            Focus::Next => match pos {
                None => Some(0),
                Some(p) if p + 1 < n => Some(p + 1),
                Some(_) => None,
            },
            Focus::Prev => match pos {
                None => Some(n - 1),
                Some(0) => None,
                Some(p) => Some(p - 1),
            },
            Focus::NextPage => match pos {
                None => Some((PAGE - 1).min(n - 1)),
                Some(p) => Some((p + PAGE).min(n - 1)),
            },
            Focus::PrevPage => match pos {
                None => Some(n.saturating_sub(PAGE)),
                Some(p) => Some(p.saturating_sub(PAGE)),
            },
            Focus::NextCategory | Focus::PrevCategory => {
                let cats = self.categories.len();
                let cur = self.selected.map(|(c, _)| c);
                let target = match (which, cur) {
                    (Focus::NextCategory, None) => 0,
                    (Focus::NextCategory, Some(c)) => (c + 1) % cats,
                    (Focus::PrevCategory, None) => cats - 1,
                    (Focus::PrevCategory, Some(c)) => (c + cats - 1) % cats,
                    _ => unreachable!(),
                };
                flat.iter().position(|(c, i)| *c == target && *i == 0)
            }
        };
        self.selected = new.map(|p| flat[p]);
        true
    }
}

/// Split the command line into (prefix, partial word, categories to offer).
fn build(text: &str, s: &Sources) -> (String, String, Vec<Category>) {
    // `:keys` filters by every word typed after it ("new tab"), in the help's own order
    // (`help.rs`), so nothing is left for `filter`.
    if let Some(rest) = text.strip_prefix("keys")
        && rest.starts_with(char::is_whitespace)
    {
        let partial = rest.trim_start();
        let prefix = text[..text.len() - partial.len()].to_string();
        return (prefix, String::new(), bindings(s, partial));
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let ends_with_space = text.ends_with(char::is_whitespace);
    // The word under completion and everything before it.
    let (prefix, partial) = if words.is_empty() || (words.len() == 1 && !ends_with_space) {
        (
            String::new(),
            words.first().copied().unwrap_or("").to_string(),
        )
    } else if ends_with_space {
        (text.to_string(), String::new())
    } else {
        let last = words[words.len() - 1];
        (
            text[..text.len() - last.len()].to_string(),
            last.to_string(),
        )
    };
    if prefix.is_empty() {
        return (prefix, partial, vec![commands(s)]);
    }
    let command = words[0];
    // Options that take a value (`-f F`): the value is not a positional.
    let options = s
        .registry
        .get(command)
        .map(|spec| spec.flags_with_args())
        .unwrap_or_default();
    let is_option = |w: &str| options.iter().any(|o| o == w);
    // The value of such an option is being completed.
    let before = if ends_with_space {
        words.last().copied()
    } else {
        words.len().checked_sub(2).map(|i| words[i])
    };
    if let Some(opt) = before.filter(|w| words.len() > 1 && is_option(w)) {
        let cats = match (command, opt) {
            ("bookmark-add", "-f" | "--folder") => vec![folders(s)],
            _ => Vec::new(),
        };
        return (prefix, partial, cats);
    }
    // Positional index of the word being completed (flags like -t do not count).
    let mut args: Vec<&str> = Vec::new();
    let mut skip = false;
    for w in &words[1..] {
        if std::mem::take(&mut skip) {
            continue;
        }
        if w.starts_with('-') {
            skip = is_option(w);
            continue;
        }
        args.push(w);
    }
    let arg_index = if ends_with_space {
        args.len()
    } else {
        args.len().saturating_sub(1)
    };
    let cats = match (command, arg_index) {
        ("set" | "config-cycle" | "config-unset", 0) => vec![settings(s)],
        ("set" | "config-cycle", i) if i >= 1 => args
            .first()
            .map(|name| setting_values(s, name))
            .unwrap_or_default(),
        ("bind", 1) => vec![commands(s)],
        ("help", 0) => vec![help_pages(), commands(s)],
        // `tab-select name:` (`gn`): tabs by their names, named ones first, no panes; what
        // is typed after `name:` filters them.
        ("tab-select", 0) if partial.starts_with(crate::panes::NAME_PREFIX) => {
            let typed = partial[crate::panes::NAME_PREFIX.len()..].to_string();
            return (prefix, typed, tab_names(s));
        }
        ("tab-select", 0) => vec![tabs(s, true)],
        ("tab-focus" | "tab-take" | "tab-give", 0) => vec![tabs(s, false)],
        ("open" | "tab-clone", 0) => vec![urls(s), quickmarks(s), bookmarks(s), history(s)],
        ("quickmark-load" | "quickmark-del", 0) => vec![quickmark_names(s)],
        ("bookmark-load" | "bookmark-del" | "bookmark-move", 0) => vec![bookmarks(s)],
        ("bookmark-move", 1)
        | ("bookmark-folder-rename", 0 | 1)
        | ("bookmark-folder-del" | "bookmark-folder-new", 0) => {
            vec![folders(s)]
        }
        ("bookmark-import", 0) => vec![import_formats()],
        ("mode-enter", 0) => vec![modes()],
        ("session-load" | "session-delete" | "session-save", 0) => vec![sessions(s)],
        ("password-delete", 0) => vec![logins(s)],
        _ => Vec::new(),
    };
    (prefix, partial, cats)
}

fn filter(items: Vec<Item>, partial: &str) -> Vec<Item> {
    if partial.is_empty() {
        return items;
    }
    let needle = partial.to_lowercase();
    let mut starts = Vec::new();
    let mut contains = Vec::new();
    for item in items {
        if item.text.to_lowercase().starts_with(&needle) {
            starts.push(item);
        } else if item_matches(&item.text, &item.desc, &item.extra, &needle) {
            contains.push(item);
        }
    }
    starts.extend(contains);
    starts
}

fn commands(s: &Sources) -> Category {
    let mut items: Vec<Item> = s
        .registry
        .specs()
        .filter(|spec| !spec.debug && !spec.not_implemented)
        .map(|spec| Item {
            text: spec.name.clone(),
            desc: spec.desc.clone(),
            extra: String::new(),
        })
        .collect();
    for (alias, target) in &s.config.get_aliases() {
        items.push(Item {
            text: alias.clone(),
            desc: format!("alias for {target}"),
            extra: String::new(),
        });
    }
    items.sort_by(|a, b| a.text.cmp(&b.text));
    Category {
        name: "Commands".into(),
        items,
    }
}

fn settings(s: &Sources) -> Category {
    let items = SETTINGS
        .iter()
        .map(|spec| Item {
            text: spec.name.to_string(),
            // Settings Ermine accepts without acting on them say so first.
            desc: match crate::support::reason(spec.name) {
                Some(_) => format!("(no effect in Ermine) {}", spec.desc),
                None => spec.desc.to_string(),
            },
            extra: s.config.get(spec.name).to_string(),
        })
        .collect();
    Category {
        name: "Settings".into(),
        items,
    }
}

fn setting_values(s: &Sources, name: &str) -> Vec<Category> {
    let Some(spec) = crate::config::spec(name) else {
        return Vec::new();
    };
    let current = s.config.get(name);
    let default = crate::settings::default_value(name).unwrap_or(Value::Null);
    let mut items = Vec::new();
    let mut push = |text: String, desc: &str| {
        if !items.iter().any(|i: &Item| i.text == text) {
            items.push(Item {
                text,
                desc: desc.to_string(),
                extra: String::new(),
            });
        }
    };
    push(current.to_string(), "current value");
    push(default.to_string(), "default value");
    match spec.ty {
        "Bool" => {
            push("true".into(), "");
            push("false".into(), "");
        }
        "BoolAsk" => {
            push("true".into(), "");
            push("false".into(), "");
            push("ask".into(), "");
        }
        _ => {
            for v in spec.valid {
                push((*v).to_string(), "");
            }
        }
    }
    if spec.none_ok {
        push("null".into(), "unset");
    }
    vec![Category {
        name: format!("{name} ({})", spec.ty),
        items,
    }]
}

/// The tabs by index. With `panes`, a tab with more than one pane is followed by its
/// panes, indented, as `TAB.PANE` (what `tab-select` takes to focus that pane).
fn tabs(s: &Sources, panes: bool) -> Category {
    let mut items = Vec::new();
    for (i, tab) in s.tabs.iter().enumerate() {
        let count = if tab.panes.len() > 1 {
            format!(" ·{}", tab.panes.len())
        } else {
            String::new()
        };
        items.push(Item {
            text: (i + 1).to_string(),
            desc: format!("{}{count}", tab.title),
            extra: tab.url.clone(),
        });
        if !panes || tab.panes.len() < 2 {
            continue;
        }
        for (j, (title, url)) in tab.panes.iter().enumerate() {
            let mark = if j == tab.focused { "*" } else { " " };
            items.push(Item {
                text: format!("{}.{}", i + 1, j + 1),
                desc: format!("    {mark} {}", if title.is_empty() { url } else { title }),
                extra: url.clone(),
            });
        }
    }
    Category {
        name: "Tabs".into(),
        items,
    }
}

/// The tabs for `tab-select name:`: the named ones (inserting `name:NAME`), then the
/// others (inserting their index), each tab once.
fn tab_names(s: &Sources) -> Vec<Category> {
    let (mut named, mut other) = (Vec::new(), Vec::new());
    for (i, tab) in s.tabs.iter().enumerate() {
        match &tab.name {
            Some(name) => named.push(Item {
                text: format!("{}{name}", crate::panes::NAME_PREFIX),
                desc: format!(
                    "{} · {}",
                    i + 1,
                    tab.panes.get(tab.focused).map_or("", |p| &p.0)
                ),
                extra: tab.url.clone(),
            }),
            None => other.push(Item {
                text: (i + 1).to_string(),
                desc: tab.title.clone(),
                extra: tab.url.clone(),
            }),
        }
    }
    [("Named tabs", named), ("Other tabs", other)]
        .into_iter()
        .map(|(name, items)| Category {
            name: name.into(),
            items,
        })
        .collect()
}

fn urls(s: &Sources) -> Category {
    let mut items = Vec::new();
    if let Value::Dict(engines) = s.config.get("url.searchengines") {
        for (name, url) in engines {
            if name != "DEFAULT" {
                items.push(Item {
                    text: name.clone(),
                    desc: "search engine".into(),
                    extra: url.as_str().unwrap_or("").to_string(),
                });
            }
        }
    }
    for url in s.config.get_str_list("url.start_pages") {
        items.push(Item {
            text: url,
            desc: "start page".into(),
            extra: String::new(),
        });
    }
    for (title, url) in s.tabs.iter().flat_map(|t| &t.panes) {
        if !url.is_empty() && !items.iter().any(|i| &i.text == url) {
            items.push(Item {
                text: url.clone(),
                desc: title.clone(),
                extra: "open tab".into(),
            });
        }
    }
    Category {
        name: "URLs".into(),
        items,
    }
}

/// Quickmarks as URLs (`open` completion): the URL is inserted, the name shown.
fn quickmarks(s: &Sources) -> Category {
    Category {
        name: "Quickmarks".into(),
        items: s
            .quickmarks
            .iter()
            .map(|(name, url)| Item {
                text: url.clone(),
                desc: name.clone(),
                extra: String::new(),
            })
            .collect(),
    }
}

/// Quickmarks by name (`quickmark-load` completion).
fn quickmark_names(s: &Sources) -> Category {
    Category {
        name: "Quickmarks".into(),
        items: s
            .quickmarks
            .iter()
            .map(|(name, url)| Item {
                text: name.clone(),
                desc: url.clone(),
                extra: String::new(),
            })
            .collect(),
    }
}

/// Bookmarks by URL, described as `Folder › title`, so a folder name finds everything in
/// it (`:open jira` lists `Work/Jira`).
fn bookmarks(s: &Sources) -> Category {
    Category {
        name: "Bookmarks".into(),
        items: s
            .bookmarks
            .iter()
            .map(|b| Item {
                text: b.url.clone(),
                desc: b.label(),
                extra: String::new(),
            })
            .collect(),
    }
}

/// Saved logins as `ORIGIN USERNAME` (the two arguments of `:password-delete`).
fn logins(s: &Sources) -> Category {
    Category {
        name: "Saved logins".into(),
        items: s
            .logins
            .iter()
            .map(|l| Item {
                text: format!(
                    "{} {}",
                    crate::passwords::quote_arg(&l.origin),
                    crate::passwords::quote_arg(&l.user)
                ),
                desc: l.user.clone(),
                extra: l.origin.clone(),
            })
            .collect(),
    }
}

/// Bookmark folders with their bookmark counts (subfolders included).
fn folders(s: &Sources) -> Category {
    let count = |f: &str| {
        let below = format!("{f}/");
        s.bookmarks
            .iter()
            .filter(|b| b.folder == f || b.folder.starts_with(&below))
            .count()
    };
    Category {
        name: "Folders".into(),
        items: s
            .folders
            .iter()
            .map(|f| Item {
                text: f.clone(),
                desc: match count(f) {
                    1 => "1 bookmark".into(),
                    n => format!("{n} bookmarks"),
                },
                extra: String::new(),
            })
            .collect(),
    }
}

/// The user docs `:help` opens (`docs::HELP_PAGES`).
fn help_pages() -> Category {
    Category {
        name: "Guides".into(),
        items: crate::docs::HELP_PAGES
            .iter()
            .map(|(topic, _, title)| Item {
                text: topic.to_string(),
                desc: title.to_string(),
                extra: String::new(),
            })
            .collect(),
    }
}

fn import_formats() -> Category {
    let items = [
        (
            "chrome",
            "Chrome's Bookmarks file (its default profile without a path)",
        ),
        (
            "firefox-html",
            "the bookmark HTML that Firefox, Chrome and Safari export",
        ),
        (
            "qutebrowser",
            "qutebrowser's bookmarks/urls (its default without a path)",
        ),
    ]
    .iter()
    .map(|(name, desc)| Item {
        text: name.to_string(),
        desc: desc.to_string(),
        extra: String::new(),
    })
    .collect();
    Category {
        name: "Formats".into(),
        items,
    }
}

/// The history category's name.
const HISTORY: &str = "History";

/// Whether an item matches what is typed (`needle`, lowercased): in its text, its
/// description or its extra column. The menu's filter, and the shell's for history rows
/// read from the database.
pub fn item_matches(text: &str, desc: &str, extra: &str, needle: &str) -> bool {
    needle.is_empty()
        || text.to_lowercase().contains(needle)
        || desc.to_lowercase().contains(needle)
        || extra.to_lowercase().contains(needle)
}

fn history(s: &Sources) -> Category {
    Category {
        name: HISTORY.into(),
        items: s
            .history
            .iter()
            .map(|(url, title)| Item {
                text: url.clone(),
                desc: title.clone(),
                extra: String::new(),
            })
            .collect(),
    }
}

fn sessions(s: &Sources) -> Category {
    Category {
        name: "Sessions".into(),
        items: s
            .sessions
            .iter()
            .map(|n| Item {
                text: n.clone(),
                desc: String::new(),
                extra: String::new(),
            })
            .collect(),
    }
}

/// The `:keys` list: the bindings as the shared help lays them out (`help.rs`), a category
/// per section and mode, filtered by `query`.
fn bindings(s: &Sources, query: &str) -> Vec<Category> {
    crate::help::KeyHelp::build(s.bindings, s.registry, cfg!(target_os = "macos")).categories(query)
}

fn modes() -> Category {
    let items = [
        KeyMode::Normal,
        KeyMode::Insert,
        KeyMode::Passthrough,
        KeyMode::Caret,
        KeyMode::Hint,
    ]
    .iter()
    .filter(|m| m.can_enter_manually())
    .map(|m| Item {
        text: m.name().to_string(),
        desc: String::new(),
        extra: String::new(),
    })
    .collect();
    Category {
        name: "Modes".into(),
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;

    fn sources<'a>(reg: &'a CommandRegistry, cfg: &'a Config, tabs: &'a [TabEntry]) -> Sources<'a> {
        Sources {
            registry: reg,
            config: cfg,
            tabs,
            history: &[],
            sessions: &[],
            quickmarks: &[],
            bookmarks: &[],
            folders: &[],
            bindings: &[],
            logins: &[],
        }
    }

    /// History the in-memory copy no longer holds comes from the database and is added
    /// after what is listed: filtered by the word, without duplicates.
    #[test]
    fn older_history_is_added() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let recent = [("https://new.example/rust".to_string(), "New".to_string())];
        let s = Sources {
            history: &recent,
            ..sources(&reg, &cfg, &[])
        };
        let mut c = Completion::for_text("open rust", &s);
        assert_eq!(c.history_partial.as_deref(), Some("rust"));
        c.add_history(&[
            ("https://new.example/rust".into(), "New".into()),
            ("https://old.example/a".into(), "Rust book".into()),
            ("https://old.example/b".into(), "Other".into()),
        ]);
        let history: Vec<&str> = c
            .categories
            .iter()
            .filter(|c| c.name == HISTORY)
            .flat_map(|c| c.items.iter().map(|i| i.text.as_str()))
            .collect();
        assert_eq!(
            history,
            ["https://new.example/rust", "https://old.example/a"]
        );
        // Nothing typed, or no history in the menu: nothing is asked.
        assert_eq!(Completion::for_text("open ", &s).history_partial, None);
        assert_eq!(Completion::for_text("set rust", &s).history_partial, None);
        // The category appears when only the database had a match.
        let mut c = Completion::for_text("open zzz", &s);
        assert!(c.categories.iter().all(|c| c.name != HISTORY));
        c.add_history(&[("https://old.example/zzz".into(), String::new())]);
        assert_eq!(c.categories.last().unwrap().items.len(), 1);
    }

    #[test]
    fn saved_logins() {
        use crate::passwords::Login;
        let reg = builtin_commands();
        let cfg = Config::new();
        let logins = [
            Login::new("https://a.example", "bob"),
            Login::new("https://b.example", "amy smith"),
        ];
        let s = Sources {
            logins: &logins,
            ..sources(&reg, &cfg, &[])
        };
        let texts = |line: &str| -> Vec<String> {
            Completion::for_text(line, &s)
                .categories
                .iter()
                .flat_map(|c| c.items.iter().map(|i| i.text.clone()))
                .collect()
        };
        assert_eq!(
            texts("password-delete "),
            ["https://a.example bob", "https://b.example \"amy smith\""]
        );
        // A username finds its login too.
        assert_eq!(
            texts("password-delete amy"),
            ["https://b.example \"amy smith\""]
        );
        assert!(texts("password-fill ").is_empty());
    }

    #[test]
    fn command_names() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let c = Completion::for_text("tab-cl", &sources(&reg, &cfg, &[]));
        assert_eq!(c.categories.len(), 1);
        assert_eq!(c.categories[0].items[0].text, "tab-clone");
        assert!(c.categories[0].items.iter().any(|i| i.text == "tab-close"));
        // Prefix matches come before substring matches.
        let c = Completion::for_text("close", &sources(&reg, &cfg, &[]));
        assert_eq!(c.categories[0].items[0].text, "close");
        assert!(c.categories[0].items.iter().any(|i| i.text == "tab-close"));
    }

    #[test]
    fn settings_and_values() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let c = Completion::for_text("set tabs.wr", &sources(&reg, &cfg, &[]));
        assert_eq!(c.categories[0].items[0].text, "tabs.wrap");
        assert_eq!(c.categories[0].items[0].extra, "true");
        let c = Completion::for_text("set tabs.wrap ", &sources(&reg, &cfg, &[]));
        let texts: Vec<&str> = c.categories[0]
            .items
            .iter()
            .map(|i| i.text.as_str())
            .collect();
        assert_eq!(texts, vec!["true", "false"]);
        let c = Completion::for_text("set -t tabs.position ", &sources(&reg, &cfg, &[]));
        let texts: Vec<&str> = c.categories[0]
            .items
            .iter()
            .map(|i| i.text.as_str())
            .collect();
        assert_eq!(texts, vec!["top", "bottom", "left", "right"]);
    }

    #[test]
    fn focus_wraps_through_typed_text() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let mut c = Completion::for_text("set tabs.wrap ", &sources(&reg, &cfg, &[]));
        assert_eq!(c.text(), "set tabs.wrap ");
        assert!(c.focus(Focus::Next));
        assert_eq!(c.text(), "set tabs.wrap true");
        c.focus(Focus::Next);
        assert_eq!(c.text(), "set tabs.wrap false");
        c.focus(Focus::Next);
        assert_eq!(c.selected, None);
        assert_eq!(c.text(), "set tabs.wrap ");
        c.focus(Focus::Prev);
        assert_eq!(c.text(), "set tabs.wrap false");
        let mut empty = Completion::for_text("nop ", &sources(&reg, &cfg, &[]));
        assert!(!empty.focus(Focus::Next));
    }

    fn single(title: &str, url: &str) -> TabEntry {
        TabEntry {
            title: title.into(),
            url: url.into(),
            panes: vec![(title.into(), url.into())],
            focused: 0,
            name: None,
        }
    }

    #[test]
    fn tab_select_by_name_lists_named_tabs_first() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let named = |name: &str, title: &str, url: &str| TabEntry {
            name: Some(name.into()),
            title: name.into(),
            ..single(title, url)
        };
        let tabs = vec![
            single("Example Domain", "https://example.com/"),
            named("work", "Jira", "https://jira.example/"),
            single("Rust", "https://rust-lang.org/"),
            named("my mail", "Inbox", "https://mail.example/"),
        ];
        let c = Completion::for_text("tab-select name:", &sources(&reg, &cfg, &tabs));
        let rows: Vec<(&str, &str)> = c
            .categories
            .iter()
            .flat_map(|c| c.items.iter().map(|i| (i.text.as_str(), i.desc.as_str())))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("name:work", "2 · Jira"),
                ("name:my mail", "4 · Inbox"),
                ("1", "Example Domain"),
                ("3", "Rust"),
            ]
        );
        assert_eq!(c.categories[0].name, "Named tabs");
        // What follows `name:` filters; choosing a name inserts it (quoted with a space).
        let mut c = Completion::for_text("tab-select name:my", &sources(&reg, &cfg, &tabs));
        assert_eq!(c.len(), 1);
        c.focus(Focus::Next);
        assert_eq!(c.text(), "tab-select \"name:my mail\"");
        // A title of an unnamed tab still finds it, by index.
        let mut c = Completion::for_text("tab-select name:rust", &sources(&reg, &cfg, &tabs));
        c.focus(Focus::Next);
        assert_eq!(c.text(), "tab-select 3");
    }

    #[test]
    fn panes_under_their_tab() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let tabs = vec![
            single("Example Domain", "https://example.com/"),
            TabEntry {
                title: "Docs".into(),
                url: "https://docs.rs/".into(),
                panes: vec![
                    ("Rust".into(), "https://rust-lang.org/".into()),
                    ("Docs".into(), "https://docs.rs/".into()),
                ],
                focused: 1,
                name: None,
            },
        ];
        let c = Completion::for_text("tab-select ", &sources(&reg, &cfg, &tabs));
        let rows: Vec<(&str, &str)> = c.categories[0]
            .items
            .iter()
            .map(|i| (i.text.as_str(), i.desc.as_str()))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("1", "Example Domain"),
                ("2", "Docs ·2"),
                ("2.1", "      Rust"),
                ("2.2", "    * Docs"),
            ]
        );
        // A pane matches by its own title; choosing it inserts TAB.PANE.
        let mut c = Completion::for_text("tab-select rust", &sources(&reg, &cfg, &tabs));
        c.focus(Focus::Next);
        assert_eq!(c.text(), "tab-select 2.1");
        // tab-focus takes no pane: tabs only.
        let c = Completion::for_text("tab-focus ", &sources(&reg, &cfg, &tabs));
        assert_eq!(c.categories[0].items.len(), 2);
        // `open` offers every pane's URL.
        let c = Completion::for_text("open ", &sources(&reg, &cfg, &tabs));
        assert!(
            c.categories[0]
                .items
                .iter()
                .any(|i| i.text == "https://rust-lang.org/")
        );
    }

    #[test]
    fn tabs_and_quoting() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let tabs = vec![
            single("Example Domain", "https://example.com/"),
            single("Rust", "https://rust-lang.org/"),
        ];
        let mut c = Completion::for_text("tab-select ru", &sources(&reg, &cfg, &tabs));
        assert_eq!(c.categories[0].items.len(), 1);
        c.focus(Focus::Next);
        assert_eq!(c.text(), "tab-select 2");
        let mut c = Completion::for_text("open ", &sources(&reg, &cfg, &tabs));
        assert!(
            c.categories[0]
                .items
                .iter()
                .any(|i| i.text == "https://example.com/")
        );
        c.focus(Focus::Prev);
        assert_eq!(c.text(), "open https://rust-lang.org/");
    }

    #[test]
    fn bookmark_folders() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let mut marks = crate::urlmarks::Bookmarks::default();
        let now = "2026-10-28T09:30:00Z";
        marks
            .add("https://jira.example/", "Board", "Work/Jira", now, false)
            .unwrap();
        marks
            .add("https://news.example/", "News", "", now, false)
            .unwrap();
        let bookmarks: Vec<Bookmark> = marks.iter().cloned().collect();
        let folders = marks.folders().to_vec();
        let src = Sources {
            bookmarks: &bookmarks,
            folders: &folders,
            ..sources(&reg, &cfg, &[])
        };
        let items = |c: &Completion| -> Vec<(String, String)> {
            c.categories
                .iter()
                .flat_map(|c| c.items.iter().map(|i| (i.text.clone(), i.desc.clone())))
                .collect()
        };
        // A folder name finds the bookmarks in it; the description shows the folder.
        let c = Completion::for_text("open jira", &src);
        assert_eq!(
            items(&c),
            [(
                "https://jira.example/".to_string(),
                "Work/Jira \u{203a} Board".to_string()
            )]
        );
        let c = Completion::for_text("bookmark-load ", &src);
        assert_eq!(c.categories[0].items[1].desc, "News");
        // Folder arguments.
        let c = Completion::for_text("bookmark-add -f Wo", &src);
        assert_eq!(c.categories[0].name, "Folders");
        assert_eq!(
            items(&c),
            [
                ("Work".to_string(), "1 bookmark".to_string()),
                ("Work/Jira".to_string(), "1 bookmark".to_string())
            ]
        );
        assert_eq!(
            Completion::for_text("bookmark-add --folder ", &src).categories[0].name,
            "Folders"
        );
        // The option's value is not the url positional.
        assert!(Completion::for_text("bookmark-add -f Work ", &src).is_empty());
        let c = Completion::for_text("bookmark-move https://news.example/ ", &src);
        assert_eq!(c.categories[0].name, "Folders");
        let c = Completion::for_text("bookmark-move ", &src);
        assert_eq!(c.categories[0].name, "Bookmarks");
        let c = Completion::for_text("bookmark-folder-rename Work ", &src);
        assert_eq!(c.categories[0].name, "Folders");
        let c = Completion::for_text("bookmark-import f", &src);
        assert_eq!(c.categories[0].items[0].text, "firefox-html");
        // Prompt suggestions.
        let items = folders
            .iter()
            .map(|f| Item {
                text: f.clone(),
                desc: String::new(),
                extra: String::new(),
            })
            .collect();
        let mut c = Completion::for_items("Folders", items, "jir");
        assert_eq!(c.len(), 1);
        c.focus(Focus::Next);
        assert_eq!(c.selected_item().unwrap().text, "Work/Jira");
    }

    #[test]
    fn keys_found_by_everyday_words() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let bindings: Vec<(String, String, String)> = crate::defaults::default_bindings(true)
            .into_iter()
            .map(|(m, k, c)| (m.to_string(), k, c.to_string()))
            .collect();
        let keys_for = |word: &str| -> Vec<String> {
            let s = Sources {
                bindings: &bindings,
                ..sources(&reg, &cfg, &[])
            };
            let c = Completion::for_text(&format!("keys {word}"), &s);
            c.categories
                .iter()
                .flat_map(|cat| cat.items.iter().map(|i| i.text.clone()))
                .collect()
        };
        for (word, key) in [
            ("back", "H"),
            ("forward", "L"),
            ("find", "/"),
            ("copy", "yy"),
            ("folder", "gM"),
            ("bookmark", "M"),
            ("reload", "r"),
            ("new tab", "O"),
        ] {
            let found = keys_for(word);
            assert!(
                found.iter().any(|k| k == key),
                "{word:?} should find {key}: {found:?}"
            );
        }
        // A preset command line is described by the command it presets, by its flag when
        // the flag says more; a chain by its first command's first sentence.
        use crate::help::short_desc;
        assert_eq!(
            short_desc(&reg, "cmd-set-text -s :open -t"),
            ":open -t: open in a new tab"
        );
        assert_eq!(
            short_desc(&reg, "cmd-set-text /"),
            "/: search for (find) a text on the current page"
        );
        assert!(
            short_desc(&reg, "clear-keychain ;; search").starts_with("clear-keychain ;; search: ")
        );
    }

    #[test]
    fn categories_navigation() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let mut c = Completion::for_text("", &sources(&reg, &cfg, &[]));
        assert_eq!(c.categories.len(), 1);
        c.focus(Focus::NextPage);
        assert_eq!(c.selected, Some((0, PAGE - 1)));
        c.focus(Focus::PrevPage);
        assert_eq!(c.selected, Some((0, 0)));
        c.focus(Focus::NextCategory);
        assert_eq!(c.selected, Some((0, 0)));
    }
}
