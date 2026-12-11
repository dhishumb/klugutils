//! The which-key sheet's *content*: the rows for one level of a chord
//! tree, the level-transition rule, and the one line a level is drawn as
//! ([`sheet_line`], paged with [`PAGE_NEXT`] / [`PAGE_PREV`]; 8.16 - it
//! was a column block that dropped what did not fit).
//!
//! Everything here is a pure function of data the tabs declare, so the
//! sheet can be unit-tested without a pty (see CLAUDE.md's
//! keychord-testing rule). The clock that decides *whether* the sheet is
//! up lives in `kludge-core::whichkey`; the drawing lives in
//! `kludge-core::app`.
//!
//! A tab declares its chords as `&'static [(chord, desc)]` with
//! whitespace-separated tokens — `("D b", "toggle breakpoint")` — plus a
//! group-name table `[("D", "debug")]`. [`which_key_rows`] turns that
//! into the rows for one level: direct children become action rows,
//! anything deeper collapses into a single `+name` prefix row.

/// One row of the sheet: a key, what it does, and whether it opens
/// another level (drawn in the prefix colour, desc spelled `+name`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhichKeyEntry {
    pub key: String,
    pub desc: String,
    pub prefix: bool,
}

/// One level of a chord tree, ready to draw.
///
/// `level` is the identity the shell compares before and after a key to
/// decide whether the sheet armed, moved or closed — `"leader"`,
/// `"leader/D"`. `pin` asks for the sheet at once, ignoring the idle
/// clock (nothing produces one today; see the plan).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhichKeySheet {
    pub level: String,
    pub title: String,
    pub footer: String,
    pub entries: Vec<WhichKeyEntry>,
    pub pin: bool,
}

/// Rows for the level reached by `path` in `tree`.
///
/// Chords are whitespace-separated token lists (`"D b"`, `"w n"`,
/// `"1-9"`). A chord is in scope when its leading tokens equal `path`;
/// the next token is the row's key. If tokens remain after that, the key
/// opens a group: one row per distinct key, desc `+<group name>` looked
/// up in `groups` by the full prefix path (`"D"`, `"D x"`), falling back
/// to `+<key>`. Rows are deduped and sorted per doom's
/// `which-key-key-order-alpha`.
pub fn which_key_rows(
    tree: &[(&str, &str)],
    groups: &[(&str, &str)],
    path: &[&str],
) -> Vec<WhichKeyEntry> {
    let mut out: Vec<WhichKeyEntry> = Vec::new();
    for (chord, desc) in tree {
        let tokens: Vec<&str> = chord.split_whitespace().collect();
        if tokens.len() <= path.len() {
            continue;
        }
        if tokens[..path.len()] != *path {
            continue;
        }
        let key = tokens[path.len()];
        let deeper = tokens.len() > path.len() + 1;
        let (desc, prefix) = if deeper {
            let full = tokens[..=path.len()].join(" ");
            let name = groups
                .iter()
                .find(|(g, _)| *g == full)
                .map(|(_, n)| *n)
                .unwrap_or(key);
            (format!("+{name}"), true)
        } else {
            ((*desc).to_string(), false)
        };
        // First spelling of a key wins: an action row already emitted is
        // never downgraded to a prefix row, and a group only ever gets
        // one row however many leaves hang off it.
        if out.iter().any(|e| e.key == key) {
            continue;
        }
        out.push(WhichKeyEntry {
            key: key.to_string(),
            desc,
            prefix,
        });
    }
    out.sort_by_cached_key(|e| sort_key(&e.key));
    out
}

/// doom's `which-key-key-order-alpha`, in kludge's spellings: plain keys
/// first by letter (lowercase before its shifted twin), then named keys
/// (`Tab`, `Enter`, `Space`, arrows), then modified chords.
///
/// "Plain" is a single character, a folded range (`1-9`) or a folded
/// alternation (`h/j/k/l`) — the spellings kludge's tables actually use.
pub fn sort_key(key: &str) -> (u8, String, bool) {
    let modified = key.starts_with("Ctrl+") || key.starts_with("Alt+") || key.starts_with("S-");
    let plain = key.chars().count() == 1 || key.ends_with("-9") || key.contains('/');
    let group = if modified {
        2
    } else if plain {
        0
    } else {
        1
    };
    let upper = key.chars().next().is_some_and(|c| c.is_uppercase());
    (group, key.to_lowercase(), upper)
}

/// What the shell should do with the clock after a key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WkOp {
    /// Nothing is pending any more — close the sheet.
    Clear,
    /// A new level is pending — start (or restart) the idle clock.
    Arm,
    /// A new level is pending that wants the sheet at once.
    Pin,
    /// Same level as before — leave the clock alone.
    Keep,
}

/// The wrapper rule from the spec: compare the level identity before and
/// after a key and say what happens to the clock.
pub fn wk_transition(before: Option<&str>, after: Option<&WhichKeySheet>) -> WkOp {
    match after {
        None => WkOp::Clear,
        Some(sheet) => {
            if before == Some(sheet.level.as_str()) {
                WkOp::Keep
            } else if sheet.pin {
                WkOp::Pin
            } else {
                WkOp::Arm
            }
        }
    }
}

/// The next page of a paged sheet while it is on screen. `Right` is a
/// chord at no level of any tree (the shell's, the tab group, the
/// editor's leader and its groups, the `z` / `g` levels, the Git
/// review's and the HTTP tab's prefixes): `Tab` is the editor's
/// `<leader> Tab` (next pane), so it could not be the page key.
pub const PAGE_NEXT: crossterm::event::KeyCode = crossterm::event::KeyCode::Right;
/// The previous page (wraps).
pub const PAGE_PREV: crossterm::event::KeyCode = crossterm::event::KeyCode::Left;
/// Back one level of a pending chord (at the top level: cancel, like
/// `Esc`). A chord at no level either.
pub const BACK_KEY: crossterm::event::KeyCode = crossterm::event::KeyCode::Backspace;
/// How the sheet names [`PAGE_NEXT`] beside its page marker.
pub const PAGE_HINT: &str = "Right more";

/// The sheet's tail: `? keys` where `?` is a chord of the level (the
/// leader's `? keybinding help`), else `F1 keys` - F1 opens the help
/// from anywhere, a pending chord included.
pub fn help_tail(level_has_question: bool) -> klug_help::Hint {
    if level_has_question {
        klug_help::Hint::new("?", "keys")
    } else {
        klug_help::Hint::new("F1", "keys")
    }
}

/// One level of a chord tree laid out on one line ([`sheet_line`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetLine {
    /// The level's title, shown first (empty when the line had no room
    /// for it beside the entries).
    pub title: String,
    /// The entries laid out by [`klug_help::one_line`]: the page asked
    /// for, `... n/m` when paged, the tail.
    pub line: klug_help::HintLine,
    /// What each laid-out entry is (`line.shown` indexes into it): the
    /// level's entries, the `?` row left to the tail.
    pub entries: Vec<WhichKeyEntry>,
    /// The words the entries were laid out with (a description, or its
    /// short form when the full one could not fit).
    pub words: Vec<String>,
}

/// The sheet of one level as ONE line at most `width` columns wide:
/// `title  key desc  key desc  ... 1/2  Right more  ? keys`.
///
/// Every entry of the level is on some page, whole (the `?` row as the
/// tail): a description that cannot fit beside the tail and the page
/// marker falls back to its short form ([`klug_help::short_word`]), then
/// to the key alone; the title goes before an entry would, and the
/// `Right more` hint before that. `page` wraps.
pub fn sheet_line(sheet: &WhichKeySheet, width: usize, page: usize) -> SheetLine {
    let has_q = sheet.entries.iter().any(|e| e.key == "?");
    let entries: Vec<WhichKeyEntry> = sheet
        .entries
        .iter()
        .filter(|e| e.key != "?")
        .cloned()
        .collect();
    let tail = help_tail(has_q);
    let paged_tail = klug_help::Hint::new(&format!("{PAGE_HINT}  {}", tail.key), &tail.word);
    let mut words: Vec<String> = entries.iter().map(|e| e.desc.clone()).collect();
    let title_w = sheet.title.chars().count();
    // One page beats a title: a level that fits only without its title
    // goes without it rather than page.
    if title_w > 0 {
        let full = |room: usize| {
            let hints: Vec<klug_help::Hint> = entries
                .iter()
                .map(|e| klug_help::Hint::new(&e.key, &e.desc))
                .collect();
            klug_help::one_line(&hints, room, Some(&tail), page)
        };
        let titled = full(width.saturating_sub(title_w + klug_help::SEP.len()));
        if titled.pages > 1 {
            let bare = full(width);
            if bare.pages == 1 && bare.dropped.is_empty() {
                return SheetLine {
                    title: String::new(),
                    line: bare,
                    entries,
                    words,
                };
            }
        }
    }
    // Tries, most informative first: with the title, then without it,
    // then without the page hint. Within each, a dropped entry's word is
    // shortened, then left out (the key stays).
    let mut best: Option<SheetLine> = None;
    for (with_title, with_hint) in [(true, true), (false, true), (false, false)] {
        let room = if with_title && title_w > 0 {
            width.saturating_sub(title_w + klug_help::SEP.len())
        } else {
            width
        };
        for shorten in 0..3 {
            if shorten == 1 {
                // Only the words of entries that did not fit change.
                if let Some(b) = &best {
                    for &i in &b.line.dropped {
                        words[i] = klug_help::short_word(&entries[i].desc);
                    }
                }
            } else if shorten == 2 {
                if let Some(b) = &best {
                    for &i in &b.line.dropped {
                        words[i] = String::new();
                    }
                }
            }
            let hints: Vec<klug_help::Hint> = entries
                .iter()
                .zip(&words)
                .map(|(e, w)| klug_help::Hint::new(&e.key, w))
                .collect();
            let mut line = klug_help::one_line(&hints, room, Some(&tail), page);
            if line.pages > 1 && with_hint {
                let hinted = klug_help::one_line(&hints, room, Some(&paged_tail), page);
                if hinted.dropped.is_empty() {
                    line = hinted;
                }
            }
            let laid = SheetLine {
                title: if with_title {
                    sheet.title.clone()
                } else {
                    String::new()
                },
                line,
                entries: entries.clone(),
                words: words.clone(),
            };
            if laid.line.dropped.is_empty() {
                return laid;
            }
            best = Some(laid);
        }
        // The next try starts from the full words again.
        words = entries.iter().map(|e| e.desc.clone()).collect();
    }
    best.unwrap_or_else(|| SheetLine {
        title: String::new(),
        line: klug_help::one_line(&[], width, Some(&tail), 0),
        entries,
        words,
    })
}

/// How many pages [`sheet_line`] gives `sheet` at `width`.
pub fn sheet_pages(sheet: &WhichKeySheet, width: usize) -> usize {
    sheet_line(sheet, width, 0).line.pages
}

/// Checks [`sheet_line`]'s promises for `sheet` at `width` on every page:
/// title and line together one line no wider than `width`, the tail at
/// the end, no entry cut or dropped, every entry on exactly one page (the
/// `?` row as the tail). Returns the page count; `Err` names the broken
/// promise. Used by the tests of every crate that has a chord tree.
pub fn check_sheet_line(sheet: &WhichKeySheet, width: usize) -> Result<usize, String> {
    let first = sheet_line(sheet, width, 0);
    let has_q = sheet.entries.iter().any(|e| e.key == "?");
    let tail = help_tail(has_q).text();
    let mut seen: Vec<usize> = Vec::new();
    for p in 0..first.line.pages {
        let l = sheet_line(sheet, width, p);
        let whole = if l.title.is_empty() {
            l.line.text.clone()
        } else {
            format!("{}{}{}", l.title, klug_help::SEP, l.line.text)
        };
        let ctx = format!("{} at {width}, page {p}: {whole:?}", sheet.level);
        if whole.contains('\n') || whole.chars().count() > width {
            return Err(format!("not one line within the width: {ctx}"));
        }
        if !l.line.dropped.is_empty() {
            return Err(format!("dropped {:?}: {ctx}", l.line.dropped));
        }
        if !whole.ends_with(&tail) {
            return Err(format!("no `{tail}` tail: {ctx}"));
        }
        for &i in &l.line.shown {
            let e = &l.entries[i];
            let text = klug_help::Hint::new(&e.key, &l.words[i]).text();
            if !l.line.text.contains(&text) {
                return Err(format!("entry {text:?} cut: {ctx}"));
            }
        }
        seen.extend(&l.line.shown);
    }
    seen.sort_unstable();
    let want: Vec<usize> = (0..first.entries.len()).collect();
    if seen != want {
        return Err(format!(
            "{} at {width}: entries {want:?} but the pages show {seen:?}",
            sheet.level
        ));
    }
    Ok(first.line.pages)
}

/// A state's keys as one footer line at most `width` wide: each row of
/// `rows` (a [`crate::HelpTable`]'s, filtered by the caller) as `key
/// short`, in table order (most useful first), the first page of
/// [`klug_help::one_line`] (`... 1/n` when more do not fit: the `?`
/// modal lists them all), ending in `tail` (`? keys`, or `F1 keys`
/// where the state types or searches with `?`).
pub fn table_line<'a>(
    rows: impl IntoIterator<Item = &'a crate::HereKey>,
    width: usize,
    tail: &klug_help::Hint,
) -> klug_help::HintLine {
    let hints: Vec<klug_help::Hint> = rows
        .into_iter()
        .map(|(k, short, _)| klug_help::Hint::new(k, short))
        .collect();
    klug_help::one_line(&hints, width, Some(tail), 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &[(&str, &str)] = &[
        ("c", "cycle chat"),
        ("D b", "toggle breakpoint"),
        ("D c", "continue"),
        ("w n", "next workspace"),
        ("1-9", "jump to tab"),
    ];
    const GROUPS: &[(&str, &str)] = &[("D", "debug"), ("w", "workspace")];

    fn keys(rows: &[WhichKeyEntry]) -> Vec<&str> {
        rows.iter().map(|e| e.key.as_str()).collect()
    }

    #[test]
    fn top_level_folds_groups_and_sorts_alpha() {
        let rows = which_key_rows(TREE, GROUPS, &[]);
        assert_eq!(keys(&rows), vec!["1-9", "c", "D", "w"]);
        assert_eq!(rows[2].desc, "+debug");
        assert!(rows[2].prefix);
        assert_eq!(rows[3].desc, "+workspace");
        assert!(rows[3].prefix);
        assert!(!rows[1].prefix);
    }

    #[test]
    fn group_level_lists_actions_only() {
        let rows = which_key_rows(TREE, GROUPS, &["D"]);
        assert_eq!(keys(&rows), vec!["b", "c"]);
        assert!(rows.iter().all(|e| !e.prefix));
        // Chrome keys that leave the level are never rows.
        assert!(!rows.iter().any(|e| e.key == "Esc" || e.key == "Enter"));
    }

    #[test]
    fn a_group_without_a_name_falls_back_to_the_key() {
        let rows = which_key_rows(TREE, &[], &[]);
        let d = rows.iter().find(|e| e.key == "D").unwrap();
        assert_eq!(d.desc, "+D");
    }

    #[test]
    fn lowercase_sorts_before_its_shifted_twin_then_named_then_modified() {
        let tree: &[(&str, &str)] = &[
            ("S-Tab", "previous pane"),
            ("Tab", "next pane"),
            ("D", "debug"),
            ("d", "definition"),
            ("h/j/k/l", "focus pane"),
        ];
        let rows = which_key_rows(tree, &[], &[]);
        assert_eq!(keys(&rows), vec!["d", "D", "h/j/k/l", "Tab", "S-Tab"]);
    }

    #[test]
    fn transitions_follow_the_wrapper_rule() {
        let sheet = |level: &str, pin: bool| WhichKeySheet {
            level: level.into(),
            title: "t".into(),
            footer: "f".into(),
            entries: Vec::new(),
            pin,
        };
        assert_eq!(wk_transition(Some("leader"), None), WkOp::Clear);
        assert_eq!(wk_transition(None, None), WkOp::Clear);
        assert_eq!(
            wk_transition(None, Some(&sheet("leader", false))),
            WkOp::Arm
        );
        assert_eq!(
            wk_transition(Some("leader"), Some(&sheet("leader/D", false))),
            WkOp::Arm
        );
        assert_eq!(
            wk_transition(Some("leader/D"), Some(&sheet("leader/D", false))),
            WkOp::Keep
        );
        assert_eq!(
            wk_transition(Some("leader"), Some(&sheet("search", true))),
            WkOp::Pin
        );
        // An unchanged pin level is still Keep — pinning twice would
        // re-open a sheet the user just closed.
        assert_eq!(
            wk_transition(Some("search"), Some(&sheet("search", true))),
            WkOp::Keep
        );
    }

    fn level(
        title: &str,
        tree: &[(&str, &str)],
        groups: &[(&str, &str)],
        path: &[&str],
    ) -> WhichKeySheet {
        WhichKeySheet {
            level: title.into(),
            title: title.into(),
            footer: String::new(),
            entries: which_key_rows(tree, groups, path),
            pin: false,
        }
    }

    #[test]
    fn a_level_is_one_line_at_every_width_and_drops_nothing() {
        let long: Vec<(String, String)> = (0..40)
            .map(|i| {
                (
                    format!("k{i}"),
                    format!("a fairly long description number {i}"),
                )
            })
            .collect();
        let long: Vec<(&str, &str)> = long.iter().map(|(k, d)| (k.as_str(), d.as_str())).collect();
        let mut with_q = TREE.to_vec();
        with_q.push(("?", "keybinding help"));
        for sheet in [
            level("Space", TREE, GROUPS, &[]),
            level("Space D  debug", TREE, GROUPS, &["D"]),
            level("Space", &with_q, GROUPS, &[]),
            level("many", &long, &[], &[]),
        ] {
            for w in [30, 40, 60, 80, 120, 200] {
                let pages = check_sheet_line(&sheet, w).unwrap_or_else(|e| panic!("{e}"));
                assert!(pages >= 1);
            }
        }
        // The long level pages at 80 and the marker and the page hint say so.
        let s = level("many", &long, &[], &[]);
        let l = sheet_line(&s, 80, 0);
        assert!(l.line.pages > 1);
        assert!(l.line.text.contains("... 1/"), "{}", l.line.text);
        assert!(
            l.line.text.ends_with("Right more  F1 keys"),
            "{}",
            l.line.text
        );
        // Pages wrap.
        assert_eq!(sheet_line(&s, 80, l.line.pages).line.text, l.line.text);
    }

    #[test]
    fn the_question_row_is_the_tail() {
        let mut with_q = TREE.to_vec();
        with_q.push(("?", "keybinding help"));
        let l = sheet_line(&level("Space", &with_q, GROUPS, &[]), 200, 0);
        assert_eq!(
            format!("{}  {}", l.title, l.line.text),
            "Space  1-9 jump to tab  c cycle chat  D +debug  w +workspace  ? keys"
        );
        let l = sheet_line(&level("Space D  debug", TREE, GROUPS, &["D"]), 200, 0);
        assert_eq!(l.line.text, "b toggle breakpoint  c continue  F1 keys");
    }

    #[test]
    fn a_narrow_line_shortens_words_before_it_drops_anything() {
        let tree: &[(&str, &str)] = &[
            ("u", "lowercase {motion} (guu: line)"),
            ("w 1-9", "workspace N (set: app N)"),
        ];
        let s = level("Space", tree, &[("w", "workspace")], &[]);
        let l = sheet_line(&s, 24, 0);
        assert!(l.line.dropped.is_empty(), "{l:?}");
        assert!(check_sheet_line(&s, 24).is_ok());
    }

    #[test]
    fn table_lines_fit_and_end_in_the_tail() {
        const ROWS: &[crate::HereKey] = &[
            ("j / k", "move", "Move"),
            ("Enter", "open", "Open"),
            ("d", "delete", "Delete"),
        ];
        let t = help_tail(true);
        assert_eq!(
            table_line(ROWS, 80, &t).text,
            "j / k move  Enter open  d delete  ? keys"
        );
        let narrow = table_line(ROWS, 30, &t);
        assert!(narrow.text.chars().count() <= 30);
        assert!(narrow.text.ends_with("? keys"));
        assert!(narrow.text.contains("... 1/"), "{}", narrow.text);
    }
}
