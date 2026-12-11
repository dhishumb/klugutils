//! The `:keys` list in the layout every klugutils product shares (`klug_help`,
//! `docs/plans/help-across-products.md` in the klugutils repository): first what you can
//! type (the command line, `o`/`O`, `/`), then the keys every product has in the shared
//! wording (help, focus a pane, go to a tab, next/previous, close, quit), then the rest
//! by mode. It is built from the bindings in effect each time the list opens, so it
//! cannot drift from them; the completion menu (`completion.rs`) shows it as categories
//! and runs a row's key on Enter, and `ermine://help` shows its plain-text picture.

use klug_help::{Common, Help, Row, Section, Topic};
/// The drill-down's state and Esc's answer, for the shell's `:keys` view.
pub use klug_help::{Escape, HelpNav};

use crate::command::CommandRegistry;
use crate::completion::{Category, Item};
use crate::config::Config;
use crate::keys::KeySequence;
use crate::keytopics;
use std::collections::BTreeMap;

/// Widest key text a row's first line takes before the rest of its keys go on a second
/// row with the same text.
const ROW_KEYS_MAX: usize = 28;

/// The help, and which key as bound each of its keys stands for.
pub struct KeyHelp {
    pub help: Help,
    /// `(shown key, key as bound)` for every binding, in binding order.
    keys: Vec<(String, String)>,
}

/// A binding's key in the shared notation: `<Space>h` is `Space h`, `<Meta-Shift-p>` is
/// `cmd+shift+p` (`super+shift+p` off macOS), `<Ctrl-Alt-t>3` is `ctrl+alt+t 3`, `gg` stays
/// `gg`. A key that does not parse is shown as written.
pub fn shown_key(keys: &str, mac: bool) -> String {
    match KeySequence::parse(keys) {
        Ok(seq) => shown_seq(&seq, mac),
        Err(_) => keys.to_string(),
    }
}

/// A parsed key sequence in the shared notation ([`shown_key`]).
pub fn shown_seq(seq: &KeySequence, mac: bool) -> String {
    let mut out = String::new();
    let mut last_named = false;
    for (i, k) in seq.iter().enumerate() {
        let s = k.to_string();
        let named = s.len() > 2 && s.starts_with('<') && s.ends_with('>');
        if i > 0 && (named || last_named) {
            out.push(' ');
        }
        if named {
            out.push_str(&chord(&s[1..s.len() - 1], mac));
        } else {
            out.push_str(&s);
        }
        last_named = named;
    }
    out
}

/// `Meta+Shift+p` (a `KeyInfo`'s text inside `<>`) as `cmd+shift+p`.
fn chord(inner: &str, mac: bool) -> String {
    const MODS: [(&str, &str); 6] = [
        ("AltGr+", "altgr"),
        ("Meta+", "meta"),
        ("Ctrl+", "ctrl"),
        ("Alt+", "alt"),
        ("Shift+", "shift"),
        ("Num+", "num"),
    ];
    let mut rest = inner;
    let mut held: Vec<&str> = Vec::new();
    'strip: loop {
        for (prefix, name) in MODS {
            if let Some(r) = rest.strip_prefix(prefix)
                && !r.is_empty()
            {
                held.push(name);
                rest = r;
                continue 'strip;
            }
        }
        break;
    }
    let meta = if mac { "cmd" } else { "super" };
    let mut parts: Vec<&str> = ["ctrl", "alt", "altgr", "meta", "shift", "num"]
        .into_iter()
        .filter(|m| held.contains(m))
        .map(|m| if m == "meta" { meta } else { m })
        .collect();
    // Arrows as arrows: `cmd+shift+←/↓/↑/→` fits where the names would not.
    parts.push(match rest {
        "Escape" => "Esc",
        "Left" => "←",
        "Down" => "↓",
        "Up" => "↑",
        "Right" => "→",
        r => r,
    });
    parts.join("+")
}

/// Where a shown key splits into what a fold keeps and the key itself, as `klug_help`
/// folds them: `cmd+p n` is `cmd+p ` and `n`, `Space h` is `Space ` and `h`.
fn prefix_of(k: &str) -> &str {
    let Some((last, _)) = k.char_indices().last() else {
        return "";
    };
    match k[..last].rfind(['+', ' ']) {
        Some(i) => &k[..=i],
        None => "",
    }
}

/// Keys folded per prefix (`cmd+h/j/k/l`) and listed with `, ` on one row, or two when
/// they are many: the first as many folds as fit in [`ROW_KEYS_MAX`], the second the rest.
/// The leader's keys come first, then plain keys, then the platform's pane modifier
/// (`cmd`, Linux `ctrl+alt`), then the rest, each in the order given.
fn pack(keys: &[String], mac: bool) -> Vec<String> {
    let mut families: Vec<(&str, Vec<&str>)> = Vec::new();
    for k in keys {
        let p = prefix_of(k);
        match families.iter_mut().find(|(q, _)| *q == p) {
            Some((_, v)) => v.push(k),
            None => families.push((p, vec![k])),
        }
    }
    let primary = if mac { "cmd+" } else { "ctrl+alt+" };
    families.sort_by_key(|(p, _)| match *p {
        p if p.starts_with("Space") => 0,
        "" => 1,
        p if p.starts_with(primary) => 2,
        _ => 3,
    });
    let mut rows: Vec<String> = Vec::new();
    for (_, family) in families {
        let folded = klug_help::join_keys(&family);
        let fits = |row: &String| row.chars().count() + 2 + folded.chars().count() <= ROW_KEYS_MAX;
        match rows.as_mut_slice() {
            [first] if fits(first) => {
                first.push_str(", ");
                first.push_str(&folded);
            }
            [_, second] => {
                second.push_str(", ");
                second.push_str(&folded);
            }
            _ => rows.push(folded),
        }
    }
    rows
}

/// A flag's or a command's description as a short clause: its first sentence, without the
/// full stop, starting in lower case (`Open in a new tab.` is `open in a new tab`; `URL`
/// stays).
pub(crate) fn clause(desc: &str) -> String {
    let first = match desc.find(". ") {
        Some(i) => &desc[..i],
        None => desc.lines().next().unwrap_or(""),
    };
    let first = first.trim().trim_end_matches('.');
    let mut chars = first.chars();
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) if !b.is_uppercase() => {
            format!("{}{}", a.to_lowercase(), &first[a.len_utf8()..])
        }
        _ => first.to_string(),
    }
}

/// What an Ermine-keys row says: the command line, then the most specific text there is:
/// its flags' descriptions (`open -t: open in a new tab`), else its command's first
/// sentence. A preset command line is named by what it types (`:tab-focus: ...`); a `;;`
/// chain is described by its first command.
pub(crate) fn short_desc(registry: &CommandRegistry, command: &str) -> String {
    let first = command.split(";;").next().unwrap_or("").trim();
    let mut words: Vec<&str> = first.split_whitespace().collect();
    let mut line = command.trim().to_string();
    if words.first() == Some(&"cmd-set-text") {
        words = words[1..]
            .iter()
            .copied()
            .skip_while(|w| w.starts_with('-'))
            .collect();
        line = words.join(" ");
        if let Some(w) = words.first_mut() {
            *w = match w.chars().next() {
                Some('/' | '?') => "search",
                _ => w.trim_start_matches(':'),
            };
        }
    }
    let Some((name, args)) = words.split_first() else {
        return line;
    };
    let Some(spec) = registry.get(name) else {
        return line;
    };
    let mut flags: Vec<String> = Vec::new();
    // What follows `--` or a command line given as an argument (`hint links fill :open
    // -t`) belongs to something else.
    for w in args
        .iter()
        .take_while(|w| **w != "--" && !w.starts_with(':'))
    {
        let found: Vec<&crate::command::ArgSpec> = if let Some(long) = w.strip_prefix("--") {
            spec.args
                .iter()
                .filter(|a| a.is_flag() && a.name == long)
                .collect()
        } else if let Some(shorts) = w.strip_prefix('-') {
            shorts
                .chars()
                .filter_map(|c| {
                    spec.args.iter().find(|a| {
                        matches!(a.kind, crate::command::ArgKind::Flag { short: Some(s), .. } if s == c)
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        for f in found {
            let c = clause(&f.desc);
            if !c.is_empty() && !flags.contains(&c) {
                flags.push(c);
            }
        }
    }
    let text = if flags.is_empty() {
        clause(&spec.desc)
    } else {
        flags.join("; ")
    };
    if text.is_empty() {
        line
    } else {
        format!("{line}: {text}")
    }
}

/// Where a binding goes in the help.
enum Place {
    /// The Type section (the command line, open, find); the number orders its rows.
    Type(u8),
    /// A shared key: its wording, the noun, and the key's place within the row.
    Shared(Common, &'static str, u8),
    Product,
}

fn place(command: &str, shown: &str) -> Place {
    let words: Vec<&str> = command.split_whitespace().collect();
    match words.as_slice() {
        // The command line, `:open` here or in a new tab, find: one row each. The other
        // presets (`go`, `xo`, `T`, `b`, `ss`, ...) are Ermine keys like any other.
        ["cmd-set-text", rest @ ..] => {
            let preset: Vec<&str> = rest
                .iter()
                .copied()
                .skip_while(|w| w.starts_with('-'))
                .collect();
            match preset.as_slice() {
                [":"] => Place::Type(0),
                [":open"] | [":open", "-t"] => Place::Type(1),
                ["/"] | ["?"] => Place::Type(2),
                _ => Place::Product,
            }
        }
        ["keys"] => Place::Shared(Common::Help, "", 0),
        ["pane-focus", dir] => match *dir {
            "left" => Place::Shared(Common::Focus, "pane", 0),
            "down" => Place::Shared(Common::Focus, "pane", 1),
            "up" => Place::Shared(Common::Focus, "pane", 2),
            "right" => Place::Shared(Common::Focus, "pane", 3),
            _ => Place::Product,
        },
        ["pane-ratio", "-"] => Place::Shared(Common::Resize, "pane", 0),
        ["pane-ratio", "+"] => Place::Shared(Common::Resize, "pane", 1),
        ["tab-focus", n] => {
            // `9` goes to the last tab, as in Chrome; the others to their number.
            let digit = shown.chars().last().and_then(|c| c.to_digit(10));
            match (digit, n.parse::<i64>()) {
                (Some(d @ 1..=8), Ok(m)) if i64::from(d) == m => {
                    Place::Shared(Common::Number, "tab", d as u8)
                }
                (Some(9), Ok(-1)) => Place::Shared(Common::Number, "tab", 9),
                _ => Place::Product,
            }
        }
        ["tab-next"] => Place::Shared(Common::NextPrev, "tab", 0),
        ["tab-prev"] => Place::Shared(Common::NextPrev, "tab", 1),
        ["fullscreen"] => Place::Shared(Common::Fullscreen, "window", 0),
        ["pane-fullscreen"] => Place::Shared(Common::Fullscreen, "pane", 0),
        ["tab-close"] => Place::Shared(Common::Close, "tab", 0),
        ["pane-close"] => Place::Shared(Common::Close, "pane", 0),
        ["close"] => Place::Shared(Common::Close, "window", 0),
        ["quit"] => Place::Shared(Common::Quit, "", 0),
        _ => Place::Product,
    }
}

/// What a Type row says, by its place ([`Place::Type`]).
fn typed_what(slot: u8) -> String {
    match slot {
        0 => format!(
            "{}: :open, :set, :help, :bind ... (Tab completes)",
            Common::Palette.what("")
        ),
        1 => "open a URL or search here / in a new tab".to_string(),
        _ => "find in page (? backwards; n / N: next / previous match)".to_string(),
    }
}

/// How a piece of the `:keys` topic strip is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripStyle {
    /// The topic shown below.
    Selected,
    Topic,
    /// A topic with no hits for the filter typed.
    Empty,
    Dim,
}

/// The strip above the `:keys` list: the topics with their counts (`Here: caret 31  Type 4
/// Shared 12  tabs 30 ...`), the selected one marked, as many as fit in `width` cells
/// around it (`…` where some are left out), then how to switch (`←/→ topic`).
pub fn topic_strip(
    topics: &[Topic],
    selected: Option<usize>,
    width: usize,
) -> Vec<(String, StripStyle)> {
    const SEP: &str = "  ";
    const TAIL: &str = "←/→ Tab topic";
    let cells = |s: &str| s.chars().count();
    let texts: Vec<String> = topics
        .iter()
        .map(|t| format!("{} {}", t.title, t.count))
        .collect();
    let n = texts.len();
    let mut out: Vec<(String, StripStyle)> = Vec::new();
    if n == 0 {
        return out;
    }
    let budget = width.saturating_sub(cells(TAIL) + SEP.len());
    // The run [a, b] around the selected topic, with `… ` / ` …` where it is cut.
    let width_of = |a: usize, b: usize| {
        let body: usize = (a..=b).map(|i| cells(&texts[i])).sum::<usize>() + SEP.len() * (b - a);
        body + if a > 0 { 2 } else { 0 } + if b + 1 < n { 2 } else { 0 }
    };
    let sel = selected.unwrap_or(0).min(n - 1);
    let (mut a, mut b) = (sel, sel);
    loop {
        let mut grew = false;
        if b + 1 < n && width_of(a, b + 1) <= budget {
            b += 1;
            grew = true;
        }
        if a > 0 && width_of(a - 1, b) <= budget {
            a -= 1;
            grew = true;
        }
        if !grew {
            break;
        }
    }
    if a > 0 {
        out.push(("… ".into(), StripStyle::Dim));
    }
    for i in a..=b {
        if i > a {
            out.push((SEP.into(), StripStyle::Dim));
        }
        let style = if Some(i) == selected {
            StripStyle::Selected
        } else if topics[i].count == 0 {
            StripStyle::Empty
        } else {
            StripStyle::Topic
        };
        out.push((texts[i].clone(), style));
    }
    if b + 1 < n {
        out.push((" …".into(), StripStyle::Dim));
    }
    let used: usize = out.iter().map(|(s, _)| cells(s)).sum();
    if used + SEP.len() + cells(TAIL) <= width {
        out.push((" ".repeat(width - used - cells(TAIL)), StripStyle::Dim));
        out.push((TAIL.into(), StripStyle::Dim));
    }
    out
}

impl KeyHelp {
    /// The help for `bindings` (`(mode, keys, command)`, as `Sources::bindings`), with
    /// descriptions from `registry`; `mac` names Meta `cmd`, else `super`. Ermine's own
    /// keys are grouped by topic (`crate::keytopics`): what they do in normal mode, the
    /// mode's own topic for the keys of caret mode, the command line, a prompt. An unbound
    /// key (an empty command) is not listed.
    pub fn build(
        bindings: &[(String, String, String)],
        registry: &CommandRegistry,
        mac: bool,
    ) -> Self {
        // Each (shown key, command) once, with every mode it is bound in.
        struct Entry<'a> {
            shown: String,
            command: &'a str,
            modes: Vec<&'a str>,
        }
        let mut entries: Vec<Entry> = Vec::new();
        let mut keys: Vec<(String, String)> = Vec::new();
        for (mode, key, command) in bindings {
            if command.trim().is_empty() {
                continue;
            }
            let shown = shown_key(key, mac);
            if !keys.iter().any(|(s, k)| *s == shown && k == key) {
                keys.push((shown.clone(), key.clone()));
            }
            match entries
                .iter_mut()
                .find(|e| e.shown == shown && e.command == command)
            {
                Some(e) => {
                    if !e.modes.contains(&mode.as_str()) {
                        e.modes.push(mode);
                    }
                }
                None => entries.push(Entry {
                    shown,
                    command,
                    modes: vec![mode],
                }),
            }
        }

        let mut help = Help::new("Ermine", "Space");
        // Type: one row per surface, `:` first, then open, then find.
        let mut typed: Vec<(u8, Vec<String>)> = Vec::new();
        // Shared: one row (or a few, when the keys are many) per wording and noun; each key
        // with its place in the wording.
        type Ordered = Vec<(u8, String)>;
        let mut shared: Vec<(Common, &str, Ordered)> = Vec::new();
        // The rest: one row per command line within each topic.
        let mut product: Vec<(&'static str, &str, Vec<String>)> = Vec::new();
        for e in &entries {
            match place(e.command, &e.shown) {
                Place::Type(slot) => match typed.iter_mut().find(|t| t.0 == slot) {
                    Some(t) => t.1.push(e.shown.clone()),
                    None => typed.push((slot, vec![e.shown.clone()])),
                },
                Place::Shared(common, noun, order) => {
                    match shared.iter_mut().find(|s| s.0 == common && s.1 == noun) {
                        Some(s) => s.2.push((order, e.shown.clone())),
                        None => shared.push((common, noun, vec![(order, e.shown.clone())])),
                    }
                }
                Place::Product => {
                    // A key bound to one command in several modes may be in several
                    // topics: `Esc` leaves caret mode and a prompt.
                    let mut topics: Vec<&'static str> = Vec::new();
                    for m in &e.modes {
                        let t = keytopics::topic(m, e.command);
                        if !topics.contains(&t) {
                            topics.push(t);
                        }
                    }
                    for t in topics {
                        match product.iter_mut().find(|p| p.0 == t && p.1 == e.command) {
                            Some(p) => {
                                if !p.2.contains(&e.shown) {
                                    p.2.push(e.shown.clone());
                                }
                            }
                            None => product.push((t, e.command, vec![e.shown.clone()])),
                        }
                    }
                }
            }
        }

        typed.sort_by_key(|t| t.0);
        for (slot, shown) in &typed {
            let what = typed_what(*slot);
            for keys in pack(shown, mac) {
                help.typed(&keys, &what);
            }
        }
        help.typed(
            ":keys WORDS",
            "this list, narrowed to the rows with every word",
        );

        shared.sort_by_key(|s| Common::ALL.iter().position(|c| *c == s.0));
        for (common, noun, mut shown) in shared {
            // Within a prefix the keys go in the wording's order (left/down/up/right,
            // next/previous, 1-9).
            shown.sort_by_key(|(order, _)| *order);
            let shown: Vec<String> = shown.into_iter().map(|(_, k)| k).collect();
            for keys in pack(&shown, mac) {
                help.push(Row {
                    section: Section::Shared,
                    group: String::new(),
                    keys,
                    what: common.what(noun),
                });
            }
        }

        // Topics in `keytopics::TOPICS` order; within one, commands in binding order.
        product.sort_by_key(|p| keytopics::topic_rank(p.0));
        for (topic, command, shown) in &product {
            // The hint's plain word first, so `:keys tab bar` finds what the hint says.
            let what = if keytopics::has_word(command) {
                format!(
                    "{} — {}",
                    keytopics::word(registry, command),
                    short_desc(registry, command)
                )
            } else {
                short_desc(registry, command)
            };
            for keys in pack(shown, mac) {
                help.product(topic, &keys, &what);
            }
        }
        KeyHelp { help, keys }
    }

    /// The topic `:keys` opens on from `mode` (`Here: caret`): the mode's own topic when
    /// it has keys there; `None` from normal mode, whose keys span every topic (the list
    /// then opens on the first, Type).
    pub fn here(&self, mode: &str) -> Option<&'static str> {
        let t = keytopics::mode_topic(mode)?;
        (!self.help.topic_rows(t).is_empty()).then_some(t)
    }

    /// The items of one help row: one per key it stands for, whose text is the key as
    /// bound (so Enter runs it) and whose third column is the key as the help shows it.
    fn items(&self, row: &Row, keep: impl Fn(&str) -> bool) -> Vec<Item> {
        klug_help::expand_keys(&row.keys)
            .iter()
            .flat_map(|shown| {
                self.keys
                    .iter()
                    .filter(move |(s, _)| s == shown)
                    .map(move |(_, key)| (shown, key))
            })
            .filter(|(_, key)| keep(key))
            .map(|(shown, key)| Item {
                text: key.clone(),
                desc: row.what.clone(),
                extra: shown.clone(),
            })
            .collect()
    }

    /// The `:keys` menu as the drill-down shows it ([`HelpNav`]): the selected topic's
    /// keys under its title (`Here: caret`, `tabs`), or, while a filter is typed, the hits
    /// of every topic, a category per topic.
    pub fn nav_categories(&self, nav: &HelpNav) -> Vec<Category> {
        let v = nav.visible(&self.help);
        let mut out: Vec<Category> = Vec::new();
        for hit in &v.rows {
            let name = match v.topic {
                Some(i) => v.topics[i].title.clone(),
                None => hit.topic.clone(),
            };
            let items = self.items(hit.row, |_| true);
            if items.is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(c) if c.name == name => c.items.extend(items),
                _ => out.push(Category { name, items }),
            }
        }
        out
    }

    /// The `:keys` menu for `query`: a category per section (and per mode within Ermine's
    /// own keys) in the shared order; an item per key, whose text is the key as bound (so
    /// Enter runs it) and whose third column is the key as the help shows it. A row stays
    /// when it has every word of `query` (`Help::filter`); a key also stays when its bound
    /// form has them (`<Meta`).
    pub fn categories(&self, query: &str) -> Vec<Category> {
        let kept = self.help.filter(query);
        let kept_rows = kept.rows();
        let mut out: Vec<Category> = Vec::new();
        for row in self.help.rows() {
            let whole = kept_rows.contains(&row);
            let items = self.items(row, |key| {
                whole || (!query.trim().is_empty() && klug_help::matches(key, query))
            });
            if items.is_empty() {
                continue;
            }
            let name = match row.group.as_str() {
                "" => self.help.title(row.section),
                g => format!("{}: {g}", self.help.title(row.section)),
            };
            match out.last_mut() {
                Some(c) if c.name == name => c.items.extend(items),
                _ => out.push(Category { name, items }),
            }
        }
        out
    }
}

/// The bindings in effect for `config` as the key parser gets them (`InputConfig`: this
/// platform's defaults, then `bindings.commands` of every layer; an empty or `null`
/// command unbinds), as `(mode, keys, command)`: modes in the defaults' order, keys sorted
/// within a mode, the way the shell's `:keys` list reads them.
pub fn effective_bindings(config: &Config, mac: bool) -> Vec<(String, String, String)> {
    let mut modes: Vec<(String, BTreeMap<KeySequence, String>)> = Vec::new();
    let mut put = |mode: &str, seq: KeySequence, command: &str| {
        let i = match modes.iter().position(|(m, _)| m == mode) {
            Some(i) => i,
            None => {
                modes.push((mode.to_string(), BTreeMap::new()));
                modes.len() - 1
            }
        };
        if command.trim().is_empty() {
            modes[i].1.remove(&seq);
        } else {
            modes[i].1.insert(seq, command.to_string());
        }
    };
    for (mode, keys, command) in crate::defaults::default_bindings(mac) {
        if let Ok(seq) = KeySequence::parse(&keys) {
            put(mode, seq, command);
        }
    }
    for (mode, keys, command) in config.user_bindings() {
        if let Ok(seq) = KeySequence::parse(&keys) {
            put(&mode, seq, &command);
        }
    }
    modes
        .into_iter()
        .flat_map(|(m, b)| {
            b.into_iter()
                .map(move |(k, c)| (m.clone(), k.to_string(), c))
        })
        .collect()
}

/// `ermine keys [--json|--tsv] [QUERY...]`: the key help of `bindings` (the rows whose
/// words hold every word of the query) as plain text, JSON (`Help::to_json`, schema 1) or
/// TSV. `Err` with the usage for an unknown option.
pub fn keys_command(
    args: &[String],
    bindings: &[(String, String, String)],
    registry: &CommandRegistry,
    mac: bool,
) -> Result<String, String> {
    let mut format = "text";
    let mut words: Vec<&str> = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => format = "json",
            "--tsv" => format = "tsv",
            "-h" | "--help" => return Err(KEYS_USAGE.to_string()),
            o if o.starts_with('-') && o.len() > 1 => {
                return Err(format!("ermine keys: unknown option {o}\n{KEYS_USAGE}"));
            }
            w => words.push(w),
        }
    }
    let help = KeyHelp::build(bindings, registry, mac)
        .help
        .filter(&words.join(" "));
    Ok(match format {
        "json" => format!("{}\n", help.to_json("ermine")),
        "tsv" => help.to_tsv(),
        _ => help.render(100),
    })
}

/// What `ermine keys --help` prints.
pub const KEYS_USAGE: &str = "usage: ermine keys [--json|--tsv] [QUERY...]\n\n\
    Every key in effect (the defaults and config.toml / autoconfig.toml's bindings) by\n\
    topic, as `:keys` lists them; QUERY keeps the rows holding every word. Reads only the\n\
    config files: no browser starts and nothing is written.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use crate::completion::{Completion, Sources};
    use crate::config::Config;
    use crate::defaults::default_bindings;

    fn bindings(mac: bool) -> Vec<(String, String, String)> {
        default_bindings(mac)
            .into_iter()
            .map(|(m, k, c)| (m.to_string(), k, c.to_string()))
            .collect()
    }

    fn help(mac: bool) -> KeyHelp {
        KeyHelp::build(&bindings(mac), &builtin_commands(), mac)
    }

    #[test]
    fn shown_keys() {
        for (keys, mac, shown) in [
            ("<Space>h", true, "Space h"),
            ("<Meta-Shift-p>", true, "cmd+shift+p"),
            ("<Meta-Shift-p>", false, "super+shift+p"),
            ("<Ctrl-Alt-t>3", false, "ctrl+alt+t 3"),
            ("<Meta-p>n", true, "cmd+p n"),
            ("gg", true, "gg"),
            ("<Escape>", true, "Esc"),
            ("<F1>", true, "F1"),
            ("<Meta-?>", true, "cmd+?"),
            ("<Ctrl-T>", true, "ctrl+t"),
            ("<Space><Return>", true, "Space Return"),
            (";y", true, ";y"),
            ("<Meta-Shift-Left>", true, "cmd+shift+←"),
        ] {
            assert_eq!(shown_key(keys, mac), shown, "{keys}");
        }
    }

    /// The sections come out in the shared order, Type first, on both platforms; the
    /// command line is the first thing listed and the help key the first shared one.
    #[test]
    fn sections_in_the_shared_order() {
        for mac in [true, false] {
            let h = help(mac);
            assert_eq!(h.help.sections(), Section::ORDER.to_vec());
            let rows = h.help.rows();
            assert_eq!(rows[0].section, Section::Type);
            assert!(rows[0].keys.starts_with(":, "), "{:?}", rows[0]);
            // Then open (`o`, `O`), find (`/`, `?`) and this list's filter, one row each.
            let typed: Vec<&str> = rows
                .iter()
                .filter(|r| r.section == Section::Type)
                .map(|r| r.keys.as_str())
                .collect();
            assert_eq!(typed.len(), 4, "{typed:?}");
            assert_eq!(typed[1], "o/O");
            assert!(typed[2].starts_with("/, ?, "), "{typed:?}");
            assert_eq!(typed[3], ":keys WORDS");
            // Each shared wording is one row, or two when its keys are many.
            let shared: Vec<&str> = rows
                .iter()
                .filter(|r| r.section == Section::Shared)
                .map(|r| r.what.as_str())
                .collect();
            for what in &shared {
                assert!(shared.iter().filter(|w| *w == what).count() <= 2, "{what}");
            }
            assert!(rows[0].what.starts_with("type a command"));
            let first_shared = rows.iter().find(|r| r.section == Section::Shared).unwrap();
            assert_eq!(first_shared.what, Common::Help.what(""));
            assert!(
                first_shared.keys.starts_with("Space ?, F1"),
                "{first_shared:?}"
            );
            // The `:keys` menu has the same order.
            let cats = h.categories("");
            assert_eq!(cats[0].name, "Type");
            assert_eq!(cats[0].items[0].text, ":");
            assert_eq!(cats[1].name, "Shared keys (leader: Space)");
            assert!(
                cats[2..]
                    .iter()
                    .all(|c| c.name.starts_with("Ermine keys: "))
            );
        }
    }

    /// Every default binding is in the help, on macOS and on Linux, and every one of its
    /// keys is an item of the `:keys` menu that runs that key.
    #[test]
    fn every_binding_is_covered() {
        for mac in [true, false] {
            let h = help(mac);
            let items: Vec<Item> = h.categories("").into_iter().flat_map(|c| c.items).collect();
            for (mode, keys, command) in default_bindings(mac) {
                let shown = shown_key(&keys, mac);
                assert!(
                    h.help.covers(&shown),
                    "mac={mac} {mode} {keys} ({shown}) {command}"
                );
                assert!(
                    items.iter().any(|i| i.text == keys && i.extra == shown),
                    "mac={mac} {mode} {keys} not in the menu"
                );
            }
        }
    }

    /// The `:keys` filter, through the completion: a word keeps the rows that have it, a
    /// second word narrows them, nonsense leaves nothing.
    #[test]
    fn keys_filter_narrows() {
        let reg = builtin_commands();
        let cfg = Config::new();
        let b = bindings(cfg!(target_os = "macos"));
        let menu = |query: &str| -> Vec<(String, String)> {
            let s = Sources {
                registry: &reg,
                config: &cfg,
                tabs: &[],
                history: &[],
                sessions: &[],
                quickmarks: &[],
                bookmarks: &[],
                folders: &[],
                bindings: &b,
                logins: &[],
            };
            Completion::for_text(&format!("keys {query}"), &s)
                .categories
                .into_iter()
                .flat_map(|c| c.items.into_iter().map(move |i| (c.name.clone(), i.text)))
                .collect()
        };
        let all = menu("");
        let pane = menu("pane");
        let pane_left = menu("pane left");
        assert!(!pane.is_empty() && pane.len() < all.len());
        assert!(!pane_left.is_empty() && pane_left.len() < pane.len());
        assert!(pane_left.iter().all(|r| pane.contains(r)));
        // "pane left" keeps the focus row (all four directions: a row is the unit) and
        // drops the other pane keys.
        assert!(pane_left.iter().any(|(_, k)| k == "<Space>h"));
        assert!(pane.iter().any(|(_, k)| k == "<Space>f"));
        assert!(!pane_left.iter().any(|(_, k)| k == "<Space>f"));
        assert!(menu("xyzzy-nothing").is_empty());
        // The section names filter too, and so does a key as bound.
        assert!(menu("type").iter().any(|(c, k)| c == "Type" && k == "o"));
        assert!(menu("<Space>h").iter().any(|(_, k)| k == "<Space>h"));
        // Choosing a row puts its key after `:keys`, which runs it.
        let s = Sources {
            registry: &reg,
            config: &cfg,
            tabs: &[],
            history: &[],
            sessions: &[],
            quickmarks: &[],
            bookmarks: &[],
            folders: &[],
            bindings: &b,
            logins: &[],
        };
        let mut c = Completion::for_text("keys pane left", &s);
        c.focus(crate::completion::Focus::Next);
        assert_eq!(
            c.text(),
            format!("keys {}", c.selected_item().unwrap().text)
        );
    }

    /// The plain-text picture; with `KLUG_HELP_PICTURES` set it is written there for review
    /// (`ermine.txt`, `ermine-filtered.txt` for `pane`, and `ermine-linux.txt`).
    #[test]
    fn picture() {
        let h = help(true);
        let full = h.help.render(100);
        let filtered = h.help.filter("pane").render(100);
        assert!(full.starts_with("Type\n  :, "), "{full}");
        assert!(full.contains("\nShared keys (leader: Space)\n"));
        // Ermine's own keys come under topic headings, in `keytopics::TOPICS` order.
        assert!(full.contains("\nErmine keys\n  tabs\n"), "{full}");
        assert!(full.contains("\n  window/view\n"));
        assert!(full.lines().all(|l| l.chars().count() <= 100));
        assert!(filtered.lines().count() < full.lines().count());
        if let Ok(dir) = std::env::var("KLUG_HELP_PICTURES") {
            let dir = std::path::Path::new(&dir);
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("ermine.txt"), &full).unwrap();
            std::fs::write(dir.join("ermine-filtered.txt"), &filtered).unwrap();
            std::fs::write(dir.join("ermine-linux.txt"), help(false).help.render(100)).unwrap();
            // The `:keys` view as the menu draws it: the strip, then category and rows.
            let mut view = String::new();
            for (mode, filter) in [("caret", ""), ("normal", ""), ("normal", "tab bar")] {
                let mut nav = HelpNav::new(h.here(mode));
                nav.type_str(filter);
                let vis = nav.visible(&h.help);
                let strip: String = topic_strip(&vis.topics, vis.topic, 120)
                    .iter()
                    .map(|(s, _)| s.as_str())
                    .collect();
                view.push_str(&format!(
                    "--- :keys from {mode}, typed {filter:?}\n{strip}\n"
                ));
                for c in h.nav_categories(&nav) {
                    view.push_str(&format!("{}\n", c.name));
                    for i in c.items.iter().take(8) {
                        view.push_str(&format!("  {:<12} {:<60} {}\n", i.text, i.desc, i.extra));
                    }
                    if c.items.len() > 8 {
                        view.push_str(&format!("  ... {} more\n", c.items.len() - 8));
                    }
                }
            }
            std::fs::write(dir.join("ermine-keys-view.txt"), view).unwrap();
        }
    }

    /// Every row of Ermine's own keys is under a topic of the table, in its order, and
    /// no topic is `other` with the defaults.
    #[test]
    fn product_rows_are_grouped_by_topic() {
        for mac in [true, false] {
            let h = help(mac);
            let topics = h.help.topics(None);
            let names: Vec<&str> = topics.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(&names[..2], &["Type", "Shared"]);
            let ranks: Vec<usize> = names[2..]
                .iter()
                .map(|n| keytopics::topic_rank(n))
                .collect();
            assert!(ranks.windows(2).all(|w| w[0] < w[1]), "{names:?}");
            assert!(!names.contains(&keytopics::TOPIC_OTHER), "{names:?}");
            for t in [
                "tabs",
                "panes",
                "hints",
                "window/view",
                "caret",
                "command line",
                "prompt",
            ] {
                assert!(names.contains(&t), "{t} missing: {names:?}");
            }
        }
    }

    /// `:keys` opens on Here for a mode of its own, on Type from normal mode; Tab moves
    /// between topics, typing filters across them (hits named by topic), Esc clears then
    /// closes.
    #[test]
    fn the_keys_drill_down() {
        let h = help(true);
        assert_eq!(h.here("caret"), Some("caret"));
        assert_eq!(h.here("insert"), Some("insert"));
        assert_eq!(h.here("command"), Some("command line"));
        assert_eq!(h.here("normal"), None);
        let mut nav = HelpNav::new(h.here("caret"));
        let cats = h.nav_categories(&nav);
        assert_eq!(cats.len(), 1);
        assert!(
            cats[0].name.starts_with("Here: caret"),
            "{:?}",
            cats[0].name
        );
        assert!(cats[0].items.iter().any(|i| i.text == "v"));
        nav.next_topic(&h.help);
        assert_eq!(h.nav_categories(&nav)[0].name, "Type");
        nav.prev_topic(&h.help);
        nav.prev_topic(&h.help);
        let last = h.help.topics(Some("caret")).last().unwrap().title.clone();
        assert_eq!(h.nav_categories(&nav)[0].name, last, "wraps");
        nav.type_str("tab bar");
        let hits = h.nav_categories(&nav);
        assert!(hits.iter().any(|c| c.name == "window/view"), "{hits:?}");
        assert!(
            hits.iter().flat_map(|c| &c.items).any(|i| i.text == "xt"),
            "{hits:?}"
        );
        assert_eq!(nav.clear_or_close(), klug_help::Escape::Cleared);
        assert_eq!(nav.clear_or_close(), klug_help::Escape::Closed);
        // From normal mode: Type first.
        let nav = HelpNav::new(h.here("normal"));
        assert_eq!(h.nav_categories(&nav)[0].name, "Type");
    }

    #[test]
    fn topic_strip_fits_and_shows_the_selection() {
        let h = help(true);
        let topics = h.help.topics(Some("caret"));
        for width in [40, 60, 80, 120, 200] {
            for sel in [Some(0), Some(5), Some(topics.len() - 1), None] {
                let segs = topic_strip(&topics, sel, width);
                let text: String = segs.iter().map(|(s, _)| s.as_str()).collect();
                assert!(text.chars().count() <= width, "{width}: {text}");
                if let Some(i) = sel {
                    let want = format!("{} {}", topics[i].title, topics[i].count);
                    assert!(
                        segs.iter()
                            .any(|(s, st)| *s == want && *st == StripStyle::Selected),
                        "{width} {sel:?}: {text}"
                    );
                }
            }
        }
        let segs = topic_strip(&topics, Some(0), 200);
        let text: String = segs.iter().map(|(s, _)| s.as_str()).collect();
        assert!(text.starts_with("Here: caret "), "{text}");
        assert!(text.ends_with("←/→ Tab topic"), "{text}");
    }

    /// A user's key replaces the default in its topic; a command no table names is under
    /// `other`; an unbound key is gone.
    #[test]
    fn user_binds_land_in_their_topic() {
        let mut cfg = Config::new();
        cfg.load_toml(
            "[bindings.normal]\n\
             \",p\" = \"tab-pin\"\n\
             \",m\" = \"spawn mpv {url}\"\n\
             \"xt\" = \"null\"\n\
             \"xT\" = \"config-cycle tabs.show always never\"\n",
            crate::config::Scope::File,
        )
        .unwrap();
        let b = effective_bindings(&cfg, true);
        assert!(!b.iter().any(|(m, k, _)| m == "normal" && k == "xt"));
        let h = KeyHelp::build(&b, &builtin_commands(), true);
        let view = h.help.topic_rows("window/view");
        let toggle = view
            .iter()
            .find(|r| r.what.starts_with("tab bar — config-cycle tabs.show"))
            .unwrap();
        assert_eq!(toggle.keys, "xT");
        assert!(
            h.help
                .topic_rows("tabs")
                .iter()
                .any(|r| r.keys.contains(",p"))
        );
        let other = h.help.topic_rows(keytopics::TOPIC_OTHER);
        assert_eq!(other.len(), 1, "{other:?}");
        assert_eq!(other[0].keys, ",m");
        assert!(!h.help.covers("xt"));
    }

    /// `ermine keys --json`: parses, schema 1, a row per help row, and the rows' keys are
    /// exactly the bindings in effect.
    #[test]
    fn keys_json_is_the_effective_keymap() {
        let reg = builtin_commands();
        let mut cfg = Config::new();
        cfg.load_toml(
            "[bindings.normal]\n\",p\" = \"tab-pin\"\n\"xt\" = \"null\"\n",
            crate::config::Scope::File,
        )
        .unwrap();
        for mac in [true, false] {
            let b = effective_bindings(&cfg, mac);
            let text = keys_command(&["--json".into()], &b, &reg, mac).unwrap();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(v["schema"], 1);
            assert_eq!(v["product"], "ermine");
            let rows = v["keys"].as_array().unwrap();
            let h = KeyHelp::build(&b, &reg, mac);
            assert_eq!(rows.len(), h.help.rows().len());
            let mut covered: Vec<String> = rows
                .iter()
                .flat_map(|r| klug_help::expand_keys(r["keys"].as_str().unwrap()))
                .collect();
            covered.sort();
            covered.dedup();
            let mut want: Vec<String> = b.iter().map(|(_, k, _)| shown_key(k, mac)).collect();
            want.sort();
            want.dedup();
            // `:keys WORDS` is a Type row with no binding of its own.
            covered.retain(|k| k != ":keys WORDS");
            assert_eq!(covered, want);
            for r in rows {
                assert!(!r["topic"].as_str().unwrap().is_empty());
            }
            let tsv = keys_command(&["--tsv".into(), "tab".into()], &b, &reg, mac).unwrap();
            assert!(tsv.starts_with("keys\twhat\ttopic\tsection\n"));
            assert!(tsv.lines().count() > 3);
            let text = keys_command(&[], &b, &reg, mac).unwrap();
            assert!(text.starts_with("Type\n"));
            assert!(keys_command(&["--nope".into()], &b, &reg, mac).is_err());
        }
    }
}
