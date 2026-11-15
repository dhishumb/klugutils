//! The line-wise ex commands: `:g/pat/cmd` / `:g!` / `:v` (with `d`, `s`
//! and `norm` as the command), `:norm[al] {keys}` over a range, and
//! `:sort[!] [u] [n] [i]`.
//!
//! Pure: parsing, the rows `:g` / `:v` select, the sort, and the key
//! string `:norm` feeds. The buffer runs them (`Buffer::try_line_ex`),
//! each as one undo step.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use regex::{Regex, RegexBuilder};

use crate::substitute::{Ctx, range_prefix, translate};

/// What `:g` runs on each matching row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GCmd {
    /// `d`: delete the row.
    Delete,
    /// `s/a/b/[g]`: the `:s` text (without a range), run on the row.
    Subst(String),
    /// `norm[al] keys`: keys fed with the cursor at the row's start.
    Normal(String),
    /// Nothing given: report how many rows match.
    Count,
}

/// `:sort` options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SortOpts {
    /// `!`: reverse.
    pub reverse: bool,
    /// `u`: drop duplicates (after the sort, the first of each run).
    pub unique: bool,
    /// `n`: by the first decimal number in the row; rows without one
    /// first, in their original order (vim).
    pub numeric: bool,
    /// `i`: ignore case.
    pub icase: bool,
}

/// A parsed line-wise ex command.
#[derive(Clone, Debug)]
pub enum LineEx {
    Global {
        range: (usize, usize),
        invert: bool,
        regex: Regex,
        cmd: GCmd,
    },
    Normal {
        range: (usize, usize),
        keys: String,
    },
    Sort {
        range: (usize, usize),
        opts: SortOpts,
    },
}

fn strip_word<'a>(s: &'a str, names: &[&str]) -> Option<&'a str> {
    // Longest name first so `normal` wins over `norm`.
    let mut names: Vec<&&str> = names.iter().collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    for n in names {
        if let Some(rest) = s.strip_prefix(*n)
            && !rest.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            return Some(rest);
        }
    }
    None
}

/// Parse `cmd` (without the leading `:`). `Ok(None)` when it is none of
/// these commands; `Err` with a message for a malformed one.
pub fn parse(cmd: &str, ctx: &Ctx) -> Result<Option<LineEx>, String> {
    let (range, rest) = match range_prefix(cmd, ctx) {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let whole = (0, ctx.last_row);
    let here = (ctx.cursor_row, ctx.cursor_row);
    let rest = rest.trim_start();

    // `:g` / `:g!` / `:global` / `:v` / `:vglobal`.
    let global = if let Some(r) = strip_word(rest, &["vglobal", "v"]) {
        Some((true, r))
    } else if let Some(r) = strip_word(rest, &["global", "g"]) {
        match r.strip_prefix('!') {
            Some(r2) => Some((true, r2)),
            None => Some((false, r)),
        }
    } else {
        None
    };
    if let Some((invert, body)) = global {
        let mut it = body.chars();
        let Some(delim) = it.next() else {
            return Err(":g needs /pattern/".into());
        };
        if delim.is_alphanumeric() || delim.is_whitespace() || delim == '\\' || delim == '"' {
            return Err(":g needs /pattern/".into());
        }
        let body: String = it.collect();
        let (pat, cmd_text) = split_pattern(&body, delim);
        if pat.is_empty() && ctx.last_search.is_empty() {
            return Err(":g - no previous search pattern".into());
        }
        let pat = if pat.is_empty() {
            regex::escape(ctx.last_search)
        } else {
            translate(&pat)
        };
        let regex = RegexBuilder::new(&pat).build().map_err(|e| {
            format!(
                ":g - bad pattern: {}",
                e.to_string().lines().last().unwrap_or("")
            )
        })?;
        let c = cmd_text.trim();
        let gcmd = if c.is_empty() {
            GCmd::Count
        } else if c == "d" || c == "delete" {
            GCmd::Delete
        } else if let Some(keys) = strip_word(c, &["normal", "norm"]) {
            let keys = keys.strip_prefix('!').unwrap_or(keys);
            GCmd::Normal(keys.strip_prefix(' ').unwrap_or(keys).to_string())
        } else if c.starts_with('s') && c.chars().nth(1).is_some_and(|d| !d.is_alphanumeric()) {
            GCmd::Subst(c.to_string())
        } else {
            return Err(format!(":g runs d, s and norm - not `{c}`"));
        };
        return Ok(Some(LineEx::Global {
            range: range.unwrap_or(whole),
            invert,
            regex,
            cmd: gcmd,
        }));
    }

    if let Some(keys) = strip_word(rest, &["normal", "norma", "norm"]) {
        let keys = keys.strip_prefix('!').unwrap_or(keys);
        let keys = keys.strip_prefix(' ').unwrap_or(keys);
        if keys.is_empty() {
            return Err(":norm needs keys".into());
        }
        return Ok(Some(LineEx::Normal {
            range: range.unwrap_or(here),
            keys: keys.to_string(),
        }));
    }

    if let Some(args) = strip_word(rest, &["sort", "sor"]) {
        let mut opts = SortOpts::default();
        let mut args = args;
        if let Some(a) = args.strip_prefix('!') {
            opts.reverse = true;
            args = a;
        }
        for c in args.chars().filter(|c| !c.is_whitespace()) {
            match c {
                'u' => opts.unique = true,
                'n' => opts.numeric = true,
                'i' => opts.icase = true,
                other => return Err(format!(":sort - unknown option `{other}`")),
            }
        }
        return Ok(Some(LineEx::Sort {
            range: range.unwrap_or(whole),
            opts,
        }));
    }
    Ok(None)
}

/// The pattern up to the first unescaped `delim` (`\<delim>` is the
/// delimiter itself), and everything after it.
fn split_pattern(s: &str, delim: char) -> (String, String) {
    let mut pat = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&n) = chars.peek()
        {
            if n == delim {
                pat.push(n);
            } else {
                pat.push(c);
                pat.push(n);
            }
            chars.next();
            continue;
        }
        if c == delim {
            return (pat, chars.collect());
        }
        pat.push(c);
    }
    (pat, String::new())
}

/// The rows in `range` that `regex` matches (`invert`: doesn't match).
#[must_use]
pub fn matching_rows(
    rows: &[String],
    range: (usize, usize),
    regex: &Regex,
    invert: bool,
) -> Vec<usize> {
    let (a, z) = range;
    (a..=z.min(rows.len().saturating_sub(1)))
        .filter(|&r| regex.is_match(&rows[r]) != invert)
        .collect()
}

/// `rows` without the rows in `drop` (sorted ascending).
#[must_use]
pub fn delete_rows(rows: &[String], drop: &[usize]) -> Vec<String> {
    let mut d = drop.iter().peekable();
    let mut out = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        if d.peek() == Some(&&i) {
            d.next();
            continue;
        }
        out.push(r.clone());
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn first_number(s: &str) -> Option<i128> {
    let b = s.as_bytes();
    let i = b.iter().position(u8::is_ascii_digit)?;
    let neg = i > 0 && b[i - 1] == b'-';
    let n = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let v: i128 = s[i..i + n].parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Sort `rows` as vim's `:sort` with `opts` (stable).
#[must_use]
pub fn sort_rows(rows: &[String], opts: SortOpts) -> Vec<String> {
    let mut v: Vec<String> = rows.to_vec();
    if opts.numeric {
        // Rows with no number keep their order and come first.
        v.sort_by_key(|r| first_number(r).map_or((0u8, 0i128), |n| (1u8, n)));
    } else if opts.icase {
        v.sort_by_key(|r| r.to_lowercase());
    } else {
        v.sort();
    }
    if opts.reverse {
        v.reverse();
    }
    if opts.unique {
        let key = |r: &String| {
            if opts.numeric {
                format!("{:?}", first_number(r))
            } else if opts.icase {
                r.to_lowercase()
            } else {
                r.clone()
            }
        };
        let mut out: Vec<String> = Vec::with_capacity(v.len());
        for r in v {
            if out.last().is_some_and(|p| key(p) == key(&r)) {
                continue;
            }
            out.push(r);
        }
        v = out;
    }
    v
}

/// The keys `:norm` feeds: plain characters, plus `<Esc>` `<CR>`
/// `<Enter>` `<Tab>` `<BS>` `<lt>` (case-insensitive). An unknown
/// `<...>` is typed as written.
#[must_use]
pub fn parse_keys(s: &str) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let k = |c: KeyCode| KeyEvent::new(c, KeyModifiers::NONE);
    while i < chars.len() {
        if chars[i] == '<'
            && let Some(end) = chars[i..].iter().position(|c| *c == '>')
        {
            let name: String = chars[i + 1..i + end].iter().collect();
            let code = match name.to_ascii_lowercase().as_str() {
                "esc" => Some(KeyCode::Esc),
                "cr" | "enter" | "return" => Some(KeyCode::Enter),
                "tab" => Some(KeyCode::Tab),
                "bs" | "backspace" => Some(KeyCode::Backspace),
                "lt" => Some(KeyCode::Char('<')),
                "space" => Some(KeyCode::Char(' ')),
                _ => None,
            };
            if let Some(code) = code {
                out.push(k(code));
                i += end + 1;
                continue;
            }
        }
        out.push(crate::vim::normalize(&k(KeyCode::Char(chars[i]))));
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(last_row: usize) -> Ctx<'static> {
        Ctx {
            cursor_row: 1,
            last_row,
            visual: Some((1, 2)),
            last_search: "foo",
        }
    }

    fn rows(s: &str) -> Vec<String> {
        s.split('\n').map(String::from).collect()
    }

    #[test]
    fn global_and_vglobal_parse() {
        let c = ctx(9);
        match parse("g/TODO/d", &c).unwrap().unwrap() {
            LineEx::Global {
                range,
                invert,
                cmd,
                regex,
            } => {
                assert_eq!(range, (0, 9));
                assert!(!invert);
                assert_eq!(cmd, GCmd::Delete);
                assert!(regex.is_match("x TODO y"));
            }
            other => panic!("{other:?}"),
        }
        match parse("v/keep/d", &c).unwrap().unwrap() {
            LineEx::Global { invert, .. } => assert!(invert),
            other => panic!("{other:?}"),
        }
        match parse("g!/keep/d", &c).unwrap().unwrap() {
            LineEx::Global { invert, .. } => assert!(invert),
            other => panic!("{other:?}"),
        }
        match parse("'<,'>g/a/s/a/b/g", &c).unwrap().unwrap() {
            LineEx::Global { range, cmd, .. } => {
                assert_eq!(range, (1, 2));
                assert_eq!(cmd, GCmd::Subst("s/a/b/g".into()));
            }
            other => panic!("{other:?}"),
        }
        match parse("g/x/norm A;", &c).unwrap().unwrap() {
            LineEx::Global { cmd, .. } => assert_eq!(cmd, GCmd::Normal("A;".into())),
            other => panic!("{other:?}"),
        }
        match parse("g//d", &c).unwrap().unwrap() {
            LineEx::Global { regex, .. } => assert!(regex.is_match("foo")),
            other => panic!("{other:?}"),
        }
        assert!(parse("g/x/move 0", &c).is_err());
        assert!(parse("s/a/b/", &c).unwrap().is_none(), ":s is not ours");
        assert!(parse("e foo", &c).unwrap().is_none());
    }

    #[test]
    fn matching_and_deleting_rows() {
        let r = rows("a TODO\nb\nc TODO\nd");
        let re = Regex::new("TODO").unwrap();
        assert_eq!(matching_rows(&r, (0, 3), &re, false), vec![0, 2]);
        assert_eq!(matching_rows(&r, (0, 3), &re, true), vec![1, 3]);
        assert_eq!(matching_rows(&r, (1, 3), &re, false), vec![2]);
        assert_eq!(delete_rows(&r, &[0, 2]), rows("b\nd"));
        assert_eq!(delete_rows(&rows("x"), &[0]), rows(""));
    }

    #[test]
    fn normal_parses_a_range_and_keys() {
        let c = ctx(9);
        match parse("%norm A;", &c).unwrap().unwrap() {
            LineEx::Normal { range, keys } => {
                assert_eq!(range, (0, 9));
                assert_eq!(keys, "A;");
            }
            other => panic!("{other:?}"),
        }
        match parse("normal! ix<Esc>", &c).unwrap().unwrap() {
            LineEx::Normal { range, keys } => {
                assert_eq!(range, (1, 1));
                assert_eq!(keys, "ix<Esc>");
            }
            other => panic!("{other:?}"),
        }
        let ks = parse_keys("ix<Esc>j<lt>");
        assert_eq!(ks.len(), 5);
        assert_eq!(ks[2].code, KeyCode::Esc);
        assert_eq!(ks[4].code, KeyCode::Char('<'));
    }

    #[test]
    fn sort_variants() {
        let r = rows("pear\napple\nPear\napple\nfig");
        let parse_opts = |s: &str| match parse(s, &ctx(4)).unwrap().unwrap() {
            LineEx::Sort { opts, range } => {
                assert_eq!(range, (0, 4));
                opts
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            sort_rows(&r, parse_opts("sort")),
            rows("Pear\napple\napple\nfig\npear")
        );
        assert_eq!(
            sort_rows(&r, parse_opts("sort!")),
            rows("pear\nfig\napple\napple\nPear")
        );
        assert_eq!(
            sort_rows(&r, parse_opts("sort u")),
            rows("Pear\napple\nfig\npear")
        );
        assert_eq!(
            sort_rows(&r, parse_opts("sort ui")),
            rows("apple\nfig\npear")
        );
        let n = rows("item 10\nitem 9\nnone\nitem -2\nitem 9");
        assert_eq!(
            sort_rows(&n, parse_opts("sort n")),
            rows("none\nitem -2\nitem 9\nitem 9\nitem 10")
        );
        assert_eq!(
            sort_rows(&n, parse_opts("sort nu")),
            rows("none\nitem -2\nitem 9\nitem 10")
        );
        assert!(parse("sort x", &ctx(4)).is_err());
        match parse("2,3sort", &ctx(4)).unwrap().unwrap() {
            LineEx::Sort { range, .. } => assert_eq!(range, (1, 2)),
            other => panic!("{other:?}"),
        }
    }
}
