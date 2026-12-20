//! The key hint: after a prefix key (and `keyhint.delay`), one row, never more, of the
//! keys that can follow it, in plain words.
//!
//! qutebrowser has this as its `keyhint` widget (`keyhint.delay`, `keyhint.blacklist`).
//! Until 3.16 Ermine drew it as a which-key sheet of columns with the raw command lines
//! (`xt  config-cycle tabs.show always never`), and the rows past the panel's height were
//! silently left out. Now a level reads like Ply's and Kludge's hint:
//!
//! * a **title**, the keys typed and the prefix's name (`x window/view:`,
//!   [`crate::keytopics::PREFIX_NAMES`]);
//! * the keys that open another level as `key +name` (`I +devtools`), first;
//! * the keys that run something as `key word` (`t tab bar  b pane borders  x title+tab
//!   bar`), the word from [`crate::keytopics::word`], never the command line; a key run
//!   in four directions is one entry (`h/j/k/l focus`);
//! * what does not fit goes to further pages (`... 1/3`, `klug_help::one_line`), turned by
//!   a key the level leaves free ([`Level::more`]: Tab, else Shift+Tab, else none), and the
//!   tail names the key that opens `:keys` from here (`? keys`, `F1 keys`, else `:keys`).
//!
//! Nothing is cut and nothing is dropped: an entry is whole on exactly one page. The clock
//! that decides when the hint opens lives in `modeman` (`ModeEvent::KeyHint`).

use crate::command::CommandRegistry;
use crate::keys::{KeyInfo, KeySequence, SequenceMatch};
use crate::keytopics;
use klug_help::{Hint, SEP, one_line};

/// qutebrowser's `keyhint.blacklist` test: whether `keychain` (a whole binding as
/// qutebrowser prints it, `<Meta+p>x`) matches one of the globs. `*` matches any run of
/// characters and `?` any one; everything else is literal (fnmatch's `[...]` classes are
/// not supported, since `[[` is a binding). Ermine's `<Meta-p>` spelling matches too.
pub fn blacklisted(keychain: &str, blacklist: &[String]) -> bool {
    let dashed = keychain.replace('+', "-");
    blacklist
        .iter()
        .any(|g| glob_match(g, keychain) || glob_match(g, &dashed))
}

fn glob_match(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// One `key word` of the hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// As the help shows keys (`t`, `Space`, `cmd+p`, `h/j/k/l`, `1-8`).
    pub key: String,
    /// `tab bar`, or `+devtools` for a key that opens another level.
    pub word: String,
    /// Opens another level.
    pub group: bool,
    /// The whole bindings it stands for, so a test can find every one.
    pub covers: Vec<KeySequence>,
}

/// The key that opens `:keys` from a level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelpKey {
    /// Bound at this level to `keys` (`<Space>?`): the key parser runs it.
    Bound(KeyInfo, String),
    /// Unbound at this level: the shell takes it while the hint is shown.
    Free(KeyInfo, String),
    /// No key: the tail says `:keys`.
    Typed,
}

impl HelpKey {
    /// The tail's text: `? keys`, `F1 keys`, `:keys`.
    pub fn text(&self) -> String {
        match self {
            HelpKey::Bound(_, s) | HelpKey::Free(_, s) => format!("{s} keys"),
            HelpKey::Typed => ":keys".to_string(),
        }
    }

    fn key(&self) -> Option<&str> {
        match self {
            HelpKey::Bound(_, s) | HelpKey::Free(_, s) => Some(s),
            HelpKey::Typed => None,
        }
    }
}

/// Everything one level of the hint can say, before it meets a width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    /// The keys typed (count included) as the help shows them: `x`, `3g`, `cmd+p`.
    pub keys: String,
    /// The prefix's name (`window/view`).
    pub name: String,
    pub entries: Vec<Entry>,
    /// The key that turns the page, if the level leaves one free.
    pub more: Option<(KeyInfo, String)>,
    pub help: HelpKey,
}

impl Level {
    /// `x window/view:`.
    pub fn title(&self) -> String {
        format!("{} {}:", self.keys, self.name)
    }
}

/// How a piece of the row is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Title,
    Key,
    Word,
    /// `+devtools`: the key opens another level.
    Group,
    Dim,
}

/// The level laid out on one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The pieces, left to right; the tail is pushed to the right edge.
    pub segs: Vec<(String, Style)>,
    pub pages: usize,
    pub page: usize,
    /// The entries on this page (indices into [`Level::entries`]).
    pub shown: Vec<usize>,
    /// Entries on no page (only when the width cannot hold one next to the tail).
    pub dropped: Vec<usize>,
}

impl Row {
    pub fn text(&self) -> String {
        self.segs.iter().map(|(s, _)| s.as_str()).collect()
    }
}

fn cells(s: &str) -> usize {
    s.chars().count()
}

/// `prefix` and then `key`.
fn extend(prefix: &KeySequence, key: KeyInfo) -> Option<KeySequence> {
    KeySequence::from_keys(prefix.keys().iter().copied().chain([key])).ok()
}

/// Nothing is bound at or below `seq`.
fn free(seq: &KeySequence, bindings: &[(KeySequence, String)]) -> bool {
    bindings
        .iter()
        .filter(|(_, c)| !c.trim().is_empty())
        .all(|(s, _)| seq.matches(s) == SequenceMatch::NoMatch)
}

fn parsed(k: &str) -> KeyInfo {
    KeySequence::parse(k).expect("a built-in key").keys()[0]
}

/// Directions in the order a fold lists them: `h/j/k/l`.
const DIRS: &[&str] = &["left", "down", "bottom", "up", "top", "right"];

/// Keys that read as one entry when two or more of a level do the same thing in
/// different directions or to different tabs: `(word, rank)` by command.
fn fold_of(command: &str) -> Option<(&'static str, usize)> {
    let words: Vec<&str> = command.split_whitespace().collect();
    match words.as_slice() {
        ["pane-focus", d] => DIRS.iter().position(|x| x == d).map(|r| ("focus", r)),
        ["scroll", d] => DIRS.iter().position(|x| x == d).map(|r| ("scroll", r)),
        ["devtools", d] => DIRS
            .iter()
            .position(|x| x == d)
            .map(|r| ("dock devtools", r)),
        ["tab-focus", n] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => Some(("go to tab", n)),
            _ => None,
        },
        _ => None,
    }
}

/// The level for `prefix` (the parser's pending keys, count apart) in `mode`, from
/// `bindings` (every binding of the mode in effect: defaults and the user's). `count` is
/// the count typed: then only commands that take one are listed (`takes_count`), as
/// qutebrowser does. Blacklisted bindings and unbound (empty) commands are left out.
/// `None` when nothing follows the prefix.
#[allow(clippy::too_many_arguments)]
pub fn level(
    mode: &str,
    prefix: &KeySequence,
    count: &str,
    bindings: &[(KeySequence, String)],
    blacklist: &[String],
    takes_count: impl Fn(&str) -> bool,
    registry: &CommandRegistry,
    mac: bool,
) -> Option<Level> {
    if prefix.is_empty() {
        return None;
    }
    let n = prefix.len();
    let shown = |k: KeyInfo| crate::help::shown_seq(&KeySequence::from_keys([k]).unwrap(), mac);
    // Next key -> (the command it runs, the deeper bindings).
    type Next<'a> = (Option<&'a str>, Vec<(&'a KeySequence, &'a str)>);
    let mut next: Vec<(KeyInfo, Next)> = Vec::new();
    let mut all_under: Vec<&str> = Vec::new();
    for (seq, cmd) in bindings {
        if cmd.trim().is_empty()
            || prefix.matches(seq) != SequenceMatch::PartialMatch
            || blacklisted(&seq.to_string(), blacklist)
            || (!count.is_empty() && !takes_count(cmd))
        {
            continue;
        }
        all_under.push(cmd);
        let k = seq.keys()[n];
        let i = match next.iter().position(|(x, _)| *x == k) {
            Some(i) => i,
            None => {
                next.push((k, (None, Vec::new())));
                next.len() - 1
            }
        };
        if seq.len() == n + 1 {
            next[i].1.0 = Some(cmd);
        } else {
            next[i].1.1.push((seq, cmd));
        }
    }
    if next.is_empty() {
        return None;
    }
    // Lowercase before uppercase within a letter, then by key.
    next.sort_by(|a, b| {
        let (x, y) = (a.0.to_string(), b.0.to_string());
        (
            x.to_lowercase(),
            x.chars().next().is_some_and(char::is_uppercase),
        )
            .cmp(&(
                y.to_lowercase(),
                y.chars().next().is_some_and(char::is_uppercase),
            ))
    });
    let mut groups: Vec<Entry> = Vec::new();
    let mut direct: Vec<(Entry, Option<(&'static str, usize)>)> = Vec::new();
    for (k, (cmd, deeper)) in &next {
        if !deeper.is_empty() {
            let deeper_prefix = extend(prefix, *k)?;
            let name = keytopics::prefix_name(mode, &deeper_prefix, deeper.iter().map(|(_, c)| *c));
            groups.push(Entry {
                key: shown(*k),
                word: format!("+{name}"),
                group: true,
                covers: deeper.iter().map(|(s, _)| (*s).clone()).collect(),
            });
        }
        if let Some(cmd) = cmd {
            direct.push((
                Entry {
                    key: shown(*k),
                    word: keytopics::word(registry, cmd),
                    group: false,
                    covers: vec![extend(prefix, *k)?],
                },
                fold_of(cmd),
            ));
        }
    }
    // Fold the direction and tab-number runs that have two keys or more.
    let mut entries = groups;
    let mut used = vec![false; direct.len()];
    for i in 0..direct.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let Some((word, _)) = direct[i].1 else {
            entries.push(direct[i].0.clone());
            continue;
        };
        let mut members: Vec<usize> = vec![i];
        for (j, d) in direct.iter().enumerate().skip(i + 1) {
            if !used[j] && d.1.is_some_and(|(w, _)| w == word) {
                members.push(j);
            }
        }
        if members.len() < 2 {
            entries.push(direct[i].0.clone());
            continue;
        }
        for &j in &members {
            used[j] = true;
        }
        members.sort_by_key(|&j| direct[j].1.map_or(0, |(_, r)| r));
        let keys: Vec<&str> = members.iter().map(|&j| direct[j].0.key.as_str()).collect();
        // Two keys for one and the same tab or direction (`g0`, `g^`) keep its own word.
        let ranks: std::collections::BTreeSet<usize> = members
            .iter()
            .filter_map(|&j| direct[j].1.map(|(_, r)| r))
            .collect();
        let word = if ranks.len() < 2 {
            direct[i].0.word.clone()
        } else {
            word.to_string()
        };
        entries.push(Entry {
            key: klug_help::join_keys(&keys),
            word,
            group: false,
            covers: members
                .iter()
                .flat_map(|&j| direct[j].0.covers.clone())
                .collect(),
        });
    }

    let more = ["<Tab>", "<Shift-Tab>"]
        .into_iter()
        .map(parsed)
        .find(|k| extend(prefix, *k).is_some_and(|s| free(&s, bindings)))
        .map(|k| (k, shown(k)));
    let typing = matches!(mode, "command" | "prompt" | "yesno");
    let help = ["?", "<F1>"]
        .into_iter()
        .map(parsed)
        .find_map(|k| {
            let seq = extend(prefix, k)?;
            let bound = bindings
                .iter()
                .find(|(s, c)| *s == seq && !c.trim().is_empty());
            match bound {
                Some((_, c)) if c.trim() == "keys" => Some(HelpKey::Bound(k, shown(k))),
                None if !typing && free(&seq, bindings) => Some(HelpKey::Free(k, shown(k))),
                _ => None,
            }
        })
        .unwrap_or(HelpKey::Typed);
    let mut keys = crate::help::shown_seq(prefix, mac);
    if !count.is_empty() {
        keys = format!("{count}{keys}");
    }
    Some(Level {
        keys,
        name: keytopics::prefix_name(mode, prefix, all_under),
        entries,
        more,
        help,
    })
}

/// The tail's pieces: `Tab more  ? keys` (paged, a paging key), `Tab  ? keys`, `? keys`.
fn tail_segs(level: &Level, paging: Paging) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    if let (Some((_, k)), Paging::Long | Paging::Short) = (&level.more, paging) {
        out.push((k.clone(), Style::Key));
        if paging == Paging::Long {
            out.push((" more".into(), Style::Dim));
        }
        out.push((SEP.into(), Style::Dim));
    }
    match level.help.key() {
        Some(k) => {
            out.push((k.to_string(), Style::Key));
            out.push((" keys".into(), Style::Dim));
        }
        None => out.push((":keys".into(), Style::Key)),
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Paging {
    Long,
    Short,
    None,
}

/// The level on one row of at most `width` cells, showing page `page` (wraps). The
/// title, the page's entries, `... n/m` when paged, and the tail at the right edge.
///
/// The longest form that drops no entry wins: the title gives way to the bare keys and
/// then to nothing, the paging key's `more` goes before the paging key itself; the tail
/// that opens `:keys` always stays.
pub fn row(level: &Level, width: usize, page: usize) -> Row {
    let hints: Vec<Hint> = level
        .entries
        .iter()
        .map(|e| Hint::new(&e.key, &e.word))
        .collect();
    let titles = [level.title(), format!("{}:", level.keys), String::new()];
    let mut best: Option<(Row, usize)> = None;
    for title in &titles {
        let head = if title.is_empty() {
            0
        } else {
            cells(title) + SEP.len()
        };
        let Some(avail) = width.checked_sub(head) else {
            continue;
        };
        let mut whole: Option<Row> = None;
        for paging in [Paging::Long, Paging::Short, Paging::None] {
            if paging != Paging::None && level.more.is_none() {
                continue;
            }
            let tail = tail_segs(level, paging);
            let tail_text: String = tail.iter().map(|(s, _)| s.as_str()).collect();
            let line = one_line(&hints, avail, Some(&Hint::new("", &tail_text)), page);
            // A paging key's words only on a paged row; an unpaged row says no more.
            if line.pages == 1 && paging == Paging::Short {
                continue;
            }
            let tail = if line.pages == 1 {
                tail_segs(level, Paging::None)
            } else {
                tail
            };
            let mut segs: Vec<(String, Style)> = Vec::new();
            if !title.is_empty() {
                segs.push((title.clone(), Style::Title));
                segs.push((SEP.into(), Style::Dim));
            }
            for (n, &i) in line.shown.iter().enumerate() {
                if n > 0 {
                    segs.push((SEP.into(), Style::Dim));
                }
                let e = &level.entries[i];
                segs.push((e.key.clone(), Style::Key));
                segs.push((" ".into(), Style::Dim));
                let style = if e.group { Style::Group } else { Style::Word };
                segs.push((e.word.clone(), style));
            }
            if line.pages > 1 {
                if !line.shown.is_empty() {
                    segs.push((SEP.into(), Style::Dim));
                }
                segs.push((
                    format!("{} {}/{}", klug_help::MORE, line.page + 1, line.pages),
                    Style::Dim,
                ));
            }
            let used: usize = segs.iter().map(|(s, _)| cells(s)).sum();
            let tail_w: usize = tail.iter().map(|(s, _)| cells(s)).sum();
            // `one_line` kept room for the tail and the two spaces before it.
            if used + tail_w <= width {
                segs.push((" ".repeat(width - used - tail_w), Style::Dim));
                segs.extend(tail);
            }
            let row = Row {
                segs,
                pages: line.pages,
                page: line.page,
                shown: line.shown.clone(),
                dropped: line.dropped.clone(),
            };
            // A paged row that does not name its paging key only as a last resort.
            let unnamed = row.pages > 1 && paging == Paging::None && level.more.is_some();
            if row.dropped.is_empty() && !unnamed {
                // `Tab more` unless `Tab` alone saves a page (Ply's rule).
                if whole.as_ref().is_none_or(|w: &Row| row.pages < w.pages) {
                    whole = Some(row);
                }
                continue;
            }
            let lost = 2 * row.dropped.len() + usize::from(unnamed);
            if best.as_ref().is_none_or(|(_, l)| lost < *l) {
                best = Some((row, lost));
            }
        }
        if let Some(row) = whole {
            return row;
        }
    }
    best.map(|(r, _)| r).unwrap_or(Row {
        segs: Vec::new(),
        pages: 1,
        page: 0,
        shown: Vec::new(),
        dropped: (0..level.entries.len()).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_commands;
    use crate::defaults::default_bindings;

    fn seq(s: &str) -> KeySequence {
        KeySequence::parse(s).unwrap()
    }

    fn table(pairs: &[(&str, &str)]) -> Vec<(KeySequence, String)> {
        pairs.iter().map(|(k, c)| (seq(k), c.to_string())).collect()
    }

    fn lvl(mode: &str, prefix: &str, count: &str, b: &[(KeySequence, String)]) -> Option<Level> {
        level(
            mode,
            &seq(prefix),
            count,
            b,
            &[],
            |c| c.starts_with("tab-focus") || c.starts_with("scroll"),
            &builtin_commands(),
            true,
        )
    }

    fn entries(l: &Level) -> Vec<(String, String)> {
        l.entries
            .iter()
            .map(|e| (e.key.clone(), e.word.clone()))
            .collect()
    }

    fn rows(r: &[(&str, &str)]) -> Vec<(String, String)> {
        r.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// The default keymap of a platform, per mode.
    fn defaults(mac: bool) -> Vec<(String, Vec<(KeySequence, String)>)> {
        let mut out: Vec<(String, Vec<(KeySequence, String)>)> = Vec::new();
        for (mode, keys, cmd) in default_bindings(mac) {
            let i = match out.iter().position(|(m, _)| m == mode) {
                Some(i) => i,
                None => {
                    out.push((mode.to_string(), Vec::new()));
                    out.len() - 1
                }
            };
            let s = seq(&keys);
            // A later binding of the same keys wins, as in `InputConfig`.
            out[i].1.retain(|(k, _)| *k != s);
            out[i].1.push((s, cmd.to_string()));
        }
        out
    }

    /// The defaults with a user's binds: a new prefix, a rebound key, an unbound one,
    /// a deeper group and a command no table names.
    fn with_user_binds(mac: bool) -> Vec<(String, Vec<(KeySequence, String)>)> {
        let mut all = defaults(mac);
        let normal = &mut all.iter_mut().find(|(m, _)| m == "normal").unwrap().1;
        let mut bind = |k: &str, c: &str| {
            let s = seq(k);
            normal.retain(|(x, _)| *x != s);
            if !c.is_empty() {
                normal.push((s, c.to_string()));
            }
        };
        bind(",m", "spawn mpv {url}");
        bind(",p", "tab-pin");
        bind(",zz", "zoom");
        bind(",zi", "zoom-in");
        bind("xt", "");
        bind("xT", "config-cycle tabs.show always never");
        bind("g<Tab>", "tab-next");
        bind("zq", "quit");
        all
    }

    fn prefixes(b: &[(KeySequence, String)]) -> Vec<KeySequence> {
        let mut out: Vec<KeySequence> = Vec::new();
        for (s, _) in b {
            for n in 1..s.len() {
                let p = s.slice(0..n);
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// Every prefix level of every mode, of the default keymap and of one with user
    /// binds, at widths 40, 60, 80, 120 and 200: one row no wider than the width, no
    /// entry cut, the tail there, every binding under the prefix on some page, and no
    /// entry that shows a command line.
    #[test]
    fn every_level_fits_one_row_and_loses_nothing() {
        let reg = builtin_commands();
        let mut checked = 0;
        for mac in [true, false] {
            for keymap in [defaults(mac), with_user_binds(mac)] {
                for (mode, b) in &keymap {
                    for p in prefixes(b) {
                        let l = level(mode, &p, "", b, &[], |_| true, &reg, mac)
                            .unwrap_or_else(|| panic!("{mode} {p}: no level"));
                        for e in &l.entries {
                            for (s, c) in b {
                                if e.covers.contains(s) && c.trim().contains(' ') {
                                    assert!(
                                        !e.word.contains(c.trim()),
                                        "{mode} {p}: {:?} shows {c}",
                                        e.word
                                    );
                                }
                            }
                            assert_ne!(e.word, e.key, "{mode} {p}");
                        }
                        for width in [40, 60, 80, 120, 200] {
                            let first = row(&l, width, 0);
                            assert!(first.dropped.is_empty(), "{mode} {p} at {width}: {first:?}");
                            let mut seen: Vec<usize> = Vec::new();
                            for page in 0..first.pages {
                                let r = row(&l, width, page);
                                let text = r.text();
                                let ctx = format!("{mode} {p} at {width}, page {page}: {text:?}");
                                assert!(cells(&text) <= width, "{ctx}");
                                assert!(!text.contains('\n'), "{ctx}");
                                assert!(text.ends_with(&l.help.text()), "{ctx}");
                                for &i in &r.shown {
                                    let e = &l.entries[i];
                                    assert!(
                                        text.contains(&format!("{} {}", e.key, e.word)),
                                        "cut: {ctx}"
                                    );
                                }
                                if r.pages > 1 {
                                    assert!(
                                        text.contains(&format!("... {}/{}", page + 1, r.pages)),
                                        "{ctx}"
                                    );
                                    // Below 60 cells a whole entry may need the room.
                                    if let Some((_, k)) = l.more.as_ref().filter(|_| width >= 60) {
                                        let tail = format!("{k}  {}", l.help.text());
                                        let long = format!("{k} more  {}", l.help.text());
                                        assert!(
                                            text.ends_with(&tail) || text.ends_with(&long),
                                            "paging key not named: {ctx}"
                                        );
                                    }
                                }
                                seen.extend(&r.shown);
                            }
                            seen.sort_unstable();
                            seen.dedup();
                            assert_eq!(seen.len(), l.entries.len(), "{mode} {p} at {width}");
                            checked += 1;
                        }
                        // Every binding under the prefix is in some entry.
                        for (s, c) in b {
                            if !c.trim().is_empty() && p.matches(s) == SequenceMatch::PartialMatch {
                                assert!(
                                    l.entries.iter().any(|e| e.covers.contains(s)),
                                    "{mode} {p}: {s} ({c}) in no entry"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 300, "{checked}");
    }

    /// `x`: the four toggles say what they hide.
    #[test]
    fn x_tells_the_toggles_apart() {
        let all = defaults(true);
        let b = &all.iter().find(|(m, _)| m == "normal").unwrap().1;
        let l = lvl("normal", "x", "", b).unwrap();
        assert_eq!(l.title(), "x window/view:");
        assert_eq!(
            entries(&l),
            rows(&[
                ("b", "pane borders"),
                ("d", "downloads bar"),
                ("o", "open bg tab"),
                ("O", "edit URL bg tab"),
                ("t", "tab bar"),
                ("x", "title+tab bar"),
            ])
        );
        let r = row(&l, 120, 0);
        assert_eq!(r.pages, 1);
        assert!(
            r.text().starts_with(
                "x window/view:  b pane borders  d downloads bar  o open bg tab  O edit URL bg tab  t tab bar  x title+tab bar"
            ),
            "{}",
            r.text()
        );
        assert!(r.text().ends_with("  ? keys"), "{}", r.text());
        assert_eq!(cells(&r.text()), 120);
    }

    #[test]
    fn groups_first_and_folds() {
        let all = defaults(true);
        let b = &all.iter().find(|(m, _)| m == "normal").unwrap().1;
        let space = lvl("normal", "<Space>", "", b).unwrap();
        assert_eq!(space.title(), "Space panes:");
        let e = entries(&space);
        assert!(e.contains(&("h/j/k/l".into(), "focus".into())), "{e:?}");
        // `<Space>?` runs `keys`: the tail names it.
        assert!(matches!(space.help, HelpKey::Bound(..)));
        let w = lvl("normal", "w", "", b).unwrap();
        assert_eq!(w.entries[0].key, "I");
        assert_eq!(w.entries[0].word, "+devtools");
        assert!(w.entries[0].group);
        let wi = lvl("normal", "wI", "", b).unwrap();
        assert!(entries(&wi).contains(&("h/j/k/l".into(), "dock devtools".into())));
        let t = lvl("normal", "<Meta-t>", "", b).unwrap();
        assert_eq!(t.title(), "cmd+t tabs:");
        assert!(entries(&t).contains(&("1-8".into(), "go to tab".into())));
        assert!(entries(&t).contains(&("9".into(), "last tab".into())));
        // Tab turns the page and `?` opens `:keys` (both free under `g`).
        let g = lvl("normal", "g", "", b).unwrap();
        assert_eq!(g.more.as_ref().map(|m| m.1.as_str()), Some("Tab"));
        assert!(matches!(g.help, HelpKey::Free(_, ref k) if k == "?"));
    }

    #[test]
    fn paging_key_follows_the_effective_keymap() {
        let b = table(&[
            ("ga", "open -t"),
            ("gb", "tab-next"),
            ("g<Tab>", "tab-prev"),
        ]);
        let l = lvl("normal", "g", "", &b).unwrap();
        assert_eq!(l.more.as_ref().map(|m| m.1.as_str()), Some("shift+Tab"));
        let b = table(&[
            ("ga", "open -t"),
            ("g<Tab>", "tab-prev"),
            ("g<Shift-Tab>x", "tab-next"),
            ("g?", "zoom"),
            ("g<F1>", "keys"),
        ]);
        let l = lvl("normal", "g", "", &b).unwrap();
        assert!(l.more.is_none());
        assert!(matches!(l.help, HelpKey::Bound(_, ref k) if k == "F1"));
        let b = table(&[("ga", "open -t"), ("g?", "zoom"), ("g<F1>", "zoom")]);
        let l = lvl("normal", "g", "", &b).unwrap();
        assert_eq!(l.help, HelpKey::Typed);
        // Paged with no paging key: the marker and the tail, nothing else.
        let many: Vec<(KeySequence, String)> = ('a'..='z')
            .map(|c| (seq(&format!("g{c}")), "tab-next".to_string()))
            .chain([
                (seq("g<Tab>"), "zoom".to_string()),
                (seq("g<Shift-Tab>"), "zoom".to_string()),
            ])
            .collect();
        let l = lvl("normal", "g", "", &many).unwrap();
        assert!(l.more.is_none());
        let r = row(&l, 60, 0);
        assert!(r.pages > 1);
        assert!(r.text().ends_with("? keys"), "{}", r.text());
        assert!(!r.text().contains("more"), "{}", r.text());
    }

    #[test]
    fn a_paged_row_names_its_paging_key() {
        let all = defaults(true);
        let b = &all.iter().find(|(m, _)| m == "normal").unwrap().1;
        let g = lvl("normal", "g", "", b).unwrap();
        let r = row(&g, 80, 0);
        assert!(r.pages > 1, "{}", r.text());
        assert!(
            r.text().ends_with("Tab more  ? keys") || r.text().ends_with("  Tab  ? keys"),
            "{}",
            r.text()
        );
        // Every page of every level with a free paging key names it.
        for p in 0..r.pages {
            assert!(row(&g, 80, p).text().contains("Tab"), "page {p}");
        }
        let last = row(&g, 80, r.pages - 1);
        assert!(
            last.text()
                .contains(&format!("... {}/{}", r.pages, r.pages))
        );
        assert_eq!(row(&g, 80, r.pages).text(), r.text(), "wraps");
    }

    #[test]
    fn count_keeps_commands_that_take_one() {
        let b = table(&[
            ("gg", "scroll-to-perc 0"),
            ("ga", "open -t"),
            ("gt", "tab-focus 1"),
        ]);
        let l = lvl("normal", "g", "3", &b).unwrap();
        assert_eq!(l.keys, "3g");
        assert_eq!(entries(&l), rows(&[("g", "top"), ("t", "tab 1")]));
    }

    #[test]
    fn not_a_prefix_or_complete() {
        let b = table(&[("<Meta-d>", "pane-new"), ("ga", "open -t")]);
        assert!(lvl("normal", "<Meta-d>", "", &b).is_none());
        assert!(lvl("normal", "q", "", &b).is_none());
        assert!(lvl("normal", "", "", &b).is_none());
    }

    #[test]
    fn blacklist_globs() {
        let b = table(&[
            ("<Meta-p>b", "pane-break"),
            ("<Meta-p>x", "pane-close"),
            ("<Meta-p>=", "pane-masters +"),
        ]);
        let reg = builtin_commands();
        let bl = |g: &[&str]| -> Vec<String> { g.iter().map(|s| s.to_string()).collect() };
        let l = level(
            "normal",
            &seq("<Meta-p>"),
            "",
            &b,
            &bl(&["<Meta-p>x", "*="]),
            |_| true,
            &reg,
            true,
        )
        .unwrap();
        assert_eq!(entries(&l), rows(&[("b", "break out")]));
        assert!(
            level(
                "normal",
                &seq("<Meta-p>"),
                "",
                &b,
                &bl(&["<Meta-p>*"]),
                |_| true,
                &reg,
                true
            )
            .is_none()
        );
        assert!(blacklisted(";b", &[";*".into()]));
        assert!(!blacklisted("gb", &[";*".into()]));
        assert!(blacklisted("[[", &["[[".into()]));
        assert!(blacklisted("<Meta+p>b", &["<Meta+p>*".into()]));
        assert!(blacklisted("<Meta+p>b", &["<Meta-p>*".into()]));
    }

    /// The rows the report shows, written out with `KLUG_HELP_PICTURES` set.
    #[test]
    fn pictures() {
        let Ok(dir) = std::env::var("KLUG_HELP_PICTURES") else {
            return;
        };
        let mut out = String::new();
        for mac in [true, false] {
            let all = defaults(mac);
            for (mode, prefix) in [
                ("normal", "g"),
                ("normal", "x"),
                ("normal", ";"),
                ("normal", "<Space>"),
                ("normal", "y"),
                ("normal", "w"),
                ("normal", "t"),
                ("normal", "<Meta-p>"),
                ("normal", "<Meta-t>"),
            ] {
                let b = &all.iter().find(|(m, _)| m == mode).unwrap().1;
                let l = lvl(mode, prefix, "", b).unwrap();
                for width in [80, 120] {
                    let first = row(&l, width, 0);
                    for page in 0..first.pages {
                        out.push_str(&format!(
                            "mac={mac} {prefix} @{width} {}/{}\n|{}|\n",
                            page + 1,
                            first.pages,
                            row(&l, width, page).text()
                        ));
                    }
                }
            }
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("ermine-hints.txt"), out).unwrap();
    }
}
