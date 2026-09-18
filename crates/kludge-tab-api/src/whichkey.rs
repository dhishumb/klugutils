//! The which-key sheet's *content*: the rows for one level of a chord
//! tree, the level-transition rule, and the column packing.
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
    let modified =
        key.starts_with("Ctrl+") || key.starts_with("Alt+") || key.starts_with("S-");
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

/// Column packing for one sheet, in terminal cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WkLayout {
    pub key_w: usize,
    pub desc_w: usize,
    pub ncols: usize,
    pub nrows: usize,
}

/// Cells between two columns. The key is right-aligned in `key_w`, then
/// ` → `, then the desc padded to `desc_w`, then this gap.
pub const WK_COL_GAP: usize = 2;

/// Pack `entries` into as many `key → desc` columns as `width` cells
/// hold, at most `max_rows` rows deep. Keys right-align to the widest
/// key (1..10), descriptions pad to the widest (capped at 36 and at
/// whatever is left of the line).
pub fn which_key_layout(entries: &[WhichKeyEntry], width: u16, max_rows: usize) -> WkLayout {
    let cols = (width as usize).max(1);
    let n = entries.len();
    let key_w = entries
        .iter()
        .map(|e| e.key.chars().count())
        .max()
        .unwrap_or(1)
        .clamp(1, 10);
    let desc_w = entries
        .iter()
        .map(|e| e.desc.chars().count())
        .max()
        .unwrap_or(1)
        .clamp(1, cols.saturating_sub(key_w + 3).max(1))
        .min(36);
    let col_w = key_w + 3 + desc_w + WK_COL_GAP;
    let ncols = (cols / col_w).clamp(1, n.max(1));
    let nrows = n.div_ceil(ncols).clamp(1, max_rows.max(1));
    WkLayout {
        key_w,
        desc_w,
        ncols,
        nrows,
    }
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
            ("Alt+p", "palette"),
            ("Tab", "next pane"),
            ("D", "debug"),
            ("d", "definition"),
            ("h/j/k/l", "focus pane"),
        ];
        let rows = which_key_rows(tree, &[], &[]);
        assert_eq!(keys(&rows), vec!["d", "D", "h/j/k/l", "Tab", "Alt+p"]);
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

    fn rows_of(n: usize, key_len: usize, desc_len: usize) -> Vec<WhichKeyEntry> {
        (0..n)
            .map(|_| WhichKeyEntry {
                key: "k".repeat(key_len),
                desc: "d".repeat(desc_len),
                prefix: false,
            })
            .collect()
    }

    #[test]
    fn layout_packs_columns_that_fit() {
        // key_w 3 + " → " 3 + desc_w 20 + gap 2 = 28 cells a column.
        let rows = rows_of(30, 3, 20);
        let l = which_key_layout(&rows, 80, 50);
        assert_eq!((l.key_w, l.desc_w), (3, 20));
        // 80 / 28 = 2 columns. (The plan's worked example says 3 at this
        // width, which the stated col_w formula can't produce — 3 * 28 =
        // 84 > 80. Reported as a deviation; the formula is kept.)
        assert_eq!((l.ncols, l.nrows), (2, 15));
        // 84 cells is where the third column arrives.
        let l = which_key_layout(&rows, 84, 50);
        assert_eq!((l.ncols, l.nrows), (3, 10));
    }

    #[test]
    fn layout_never_makes_more_columns_than_entries() {
        let rows = rows_of(3, 3, 20);
        let l = which_key_layout(&rows, 200, 50);
        assert_eq!(l.ncols, 3, "at most one column per entry");
        assert_eq!(l.nrows, 1);
    }

    #[test]
    fn layout_caps_rows_at_half_the_body() {
        let rows = rows_of(30, 3, 20);
        let l = which_key_layout(&rows, 80, 4);
        assert_eq!(l.nrows, 4);
        // A narrow terminal still gets one column and a readable desc.
        let l = which_key_layout(&rows, 10, 8);
        assert_eq!(l.ncols, 1);
        assert!(l.desc_w >= 1);
    }

    #[test]
    fn layout_of_an_empty_level_is_still_valid() {
        let l = which_key_layout(&[], 80, 10);
        assert_eq!((l.ncols, l.nrows), (1, 1));
    }
}
