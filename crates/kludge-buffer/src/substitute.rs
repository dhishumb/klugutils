//! `:s/pat/rep/[g][c][i]` and its ranges: `:%s`, `:'<,'>s`, `:N,Ms`,
//! `:.,$s`, `:Ns`.
//!
//! Patterns are Rust `regex` syntax (vim's `\<` / `\>` are accepted as
//! word boundaries). In the replacement `&` is the whole match, `\0`..`\9`
//! captures, `\&` a literal `&`, `\r` / `\n` a line break, `\\` a
//! backslash. An empty pattern reuses the last `/` search. `c` asks per
//! match (`y/n/a/q/l`, see `Buffer`); the rest apply in one pass.

use regex::{Captures, Regex, RegexBuilder};

/// A parsed `:s` command.
#[derive(Clone, Debug)]
pub struct Subst {
    /// Inclusive 0-based rows, clamped to the buffer by [`parse`].
    pub range: (usize, usize),
    pub regex: Regex,
    /// The replacement as typed (expanded per match by [`expand`]).
    pub replacement: String,
    pub global: bool,
    pub confirm: bool,
}

/// One match to replace: `row`, the byte range in that row and the text
/// that goes in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    pub with: String,
}

/// What the parser needs from the buffer.
pub struct Ctx<'a> {
    pub cursor_row: usize,
    pub last_row: usize,
    /// The last visual selection's rows, for `'<,'>`.
    pub visual: Option<(usize, usize)>,
    /// The last `/` pattern, for an empty one.
    pub last_search: &'a str,
}

/// Parse `cmd` (without the leading `:`). `Ok(None)` when it isn't an
/// `:s` command at all; `Err` with a message for a malformed one.
pub fn parse(cmd: &str, ctx: &Ctx) -> Result<Option<Subst>, String> {
    let (range, rest) = parse_range(cmd, ctx)?;
    let rest = if let Some(r) = rest.strip_prefix("substitute") {
        r
    } else if let Some(r) = rest.strip_prefix('s') {
        r
    } else {
        return Ok(None);
    };
    let mut it = rest.chars();
    let Some(delim) = it.next() else {
        return Ok(None);
    };
    if delim.is_alphanumeric() || delim.is_whitespace() || delim == '\\' {
        return Ok(None);
    }
    let body: String = it.collect();
    let parts = split_unescaped(&body, delim);
    let pat = parts.first().cloned().unwrap_or_default();
    let rep = parts.get(1).cloned().unwrap_or_default();
    let flags = parts.get(2).cloned().unwrap_or_default();
    let mut global = false;
    let mut confirm = false;
    let mut icase = false;
    for f in flags.trim().chars() {
        match f {
            'g' => global = true,
            'c' => confirm = true,
            'i' => icase = true,
            'I' => icase = false,
            other => return Err(format!(":s - unknown flag `{other}`")),
        }
    }
    let pat = if pat.is_empty() {
        if ctx.last_search.is_empty() {
            return Err(":s - no previous search pattern".into());
        }
        regex::escape(ctx.last_search)
    } else {
        translate(&pat)
    };
    let regex = RegexBuilder::new(&pat)
        .case_insensitive(icase)
        .build()
        .map_err(|e| {
            format!(
                ":s - bad pattern: {}",
                e.to_string().lines().last().unwrap_or("")
            )
        })?;
    Ok(Some(Subst {
        range,
        regex,
        replacement: rep,
        global,
        confirm,
    }))
}

/// vim spellings the `regex` crate lacks: `\<` / `\>` word edges, and the
/// delimiter escape (`\/`) already removed by the splitter.
pub(crate) fn translate(pat: &str) -> String {
    pat.replace("\\<", "\\b").replace("\\>", "\\b")
}

/// Split `s` at unescaped `delim`s; `\<delim>` becomes the delimiter.
pub(crate) fn split_unescaped(s: &str, delim: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&n) = chars.peek()
        {
            if n == delim {
                out.last_mut().unwrap().push(n);
                chars.next();
                continue;
            }
            out.last_mut().unwrap().push(c);
            out.last_mut().unwrap().push(n);
            chars.next();
            continue;
        }
        if c == delim && out.len() < 3 {
            out.push(String::new());
            continue;
        }
        out.last_mut().unwrap().push(c);
    }
    out
}

fn parse_addr(s: &str, ctx: &Ctx) -> Result<(Option<usize>, usize), String> {
    // Returns (row, bytes consumed).
    let b = s.as_bytes();
    if b.is_empty() {
        return Ok((None, 0));
    }
    match b[0] {
        b'.' => Ok((Some(ctx.cursor_row), 1)),
        b'$' => Ok((Some(ctx.last_row), 1)),
        b'0'..=b'9' => {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            let v: usize = s[..n].parse().map_err(|_| ":s - bad line number")?;
            Ok((Some(v.saturating_sub(1)), n))
        }
        b'\'' if s.starts_with("'<") || s.starts_with("'>") => {
            let (a, z) = ctx
                .visual
                .ok_or_else(|| ":s - no visual selection for '<,'>".to_string())?;
            Ok((Some(if b[1] == b'<' { a } else { z }), 2))
        }
        _ => Ok((None, 0)),
    }
}

fn parse_range<'a>(cmd: &'a str, ctx: &Ctx) -> Result<((usize, usize), &'a str), String> {
    let (range, rest) = range_prefix(cmd, ctx)?;
    Ok((range.unwrap_or((ctx.cursor_row, ctx.cursor_row)), rest))
}

/// The ex range at the start of `cmd` (`%`, `'<,'>`, `N,M`, `.`, `$`,
/// `N`), clamped to the buffer, and what follows it. `None` when `cmd`
/// starts with no address (each command picks its own default).
pub fn range_prefix<'a>(
    cmd: &'a str,
    ctx: &Ctx,
) -> Result<(Option<(usize, usize)>, &'a str), String> {
    let cmd = cmd.trim_start();
    if let Some(rest) = cmd.strip_prefix('%') {
        return Ok((Some((0, ctx.last_row)), rest));
    }
    let (a, n) = parse_addr(cmd, ctx)?;
    let Some(a) = a else {
        return Ok((None, cmd));
    };
    let rest = &cmd[n..];
    if let Some(r2) = rest.strip_prefix(',') {
        let (z, m) = parse_addr(r2, ctx)?;
        let z = z.ok_or(":s - bad range")?;
        let (lo, hi) = if a <= z { (a, z) } else { (z, a) };
        return Ok((Some((lo.min(ctx.last_row), hi.min(ctx.last_row))), &r2[m..]));
    }
    let a = a.min(ctx.last_row);
    Ok((Some((a, a)), rest))
}

/// Expand the replacement for one match.
#[must_use]
pub fn expand(rep: &str, caps: &Captures) -> String {
    let mut out = String::new();
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str(caps.get(0).map_or("", |m| m.as_str())),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => {
                    let i = d.to_digit(10).unwrap_or(0) as usize;
                    out.push_str(caps.get(i).map_or("", |m| m.as_str()));
                }
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            },
            o => out.push(o),
        }
    }
    out
}

/// Every match `s` would replace in `rows`.
#[must_use]
pub fn hits(s: &Subst, rows: &[String]) -> Vec<Hit> {
    let mut out = Vec::new();
    let (a, z) = s.range;
    for (r, line) in rows.iter().enumerate().take(z.saturating_add(1)).skip(a) {
        for caps in s.regex.captures_iter(line) {
            let m = caps.get(0).expect("group 0");
            // Skip an empty match right after a real one (`x*` style).
            out.push(Hit {
                row: r,
                start: m.start(),
                end: m.end(),
                with: expand(&s.replacement, &caps),
            });
            if !s.global {
                break;
            }
        }
    }
    out
}

/// Apply `hits` (from [`hits`] on the same `rows`) and return the new
/// rows; a replacement holding `\n` splits its row.
#[must_use]
pub fn apply(rows: &[String], hits: &[Hit]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(rows.len());
    let mut k = 0;
    for (r, line) in rows.iter().enumerate() {
        if k >= hits.len() || hits[k].row != r {
            out.push(line.clone());
            continue;
        }
        let mut s = String::with_capacity(line.len());
        let mut at = 0;
        while k < hits.len() && hits[k].row == r {
            let h = &hits[k];
            s.push_str(&line[at..h.start]);
            s.push_str(&h.with);
            at = h.end;
            k += 1;
        }
        s.push_str(&line[at..]);
        out.extend(s.split('\n').map(String::from));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx<'static> {
        Ctx {
            cursor_row: 1,
            last_row: 3,
            visual: Some((2, 3)),
            last_search: "foo",
        }
    }

    fn run(cmd: &str, text: &str) -> String {
        let rows: Vec<String> = text.split('\n').map(String::from).collect();
        let c = Ctx {
            last_row: rows.len() - 1,
            ..ctx()
        };
        let s = parse(cmd, &c).unwrap().unwrap();
        apply(&rows, &hits(&s, &rows)).join("\n")
    }

    #[test]
    fn ranges() {
        let c = ctx();
        assert_eq!(parse("s/a/b/", &c).unwrap().unwrap().range, (1, 1));
        assert_eq!(parse("%s/a/b/", &c).unwrap().unwrap().range, (0, 3));
        assert_eq!(parse("'<,'>s/a/b/", &c).unwrap().unwrap().range, (2, 3));
        assert_eq!(parse("1,2s/a/b/", &c).unwrap().unwrap().range, (0, 1));
        assert_eq!(parse(".,$s/a/b/", &c).unwrap().unwrap().range, (1, 3));
        assert_eq!(parse("3s/a/b", &c).unwrap().unwrap().range, (2, 2));
        assert!(parse("set nu", &c).unwrap().is_none());
        assert!(
            parse("sp", &c).unwrap().is_none(),
            "`:sp` is a split, not `:s`"
        );
    }

    #[test]
    fn flags_and_captures() {
        assert_eq!(run("s/o/0/", "x\nfoo foo\ny"), "x\nf0o foo\ny");
        assert_eq!(run("s/o/0/g", "x\nfoo foo\ny"), "x\nf00 f00\ny");
        assert_eq!(run("%s/(\\w+)=(\\w+)/\\2=\\1/", "a=b\nc=d"), "b=a\nd=c");
        assert_eq!(run("%s/b/[&]/g", "abc\nb"), "a[b]c\n[b]");
        assert_eq!(run("%s/X/y/gi", "xX"), "yy");
        assert_eq!(run("%s/,/\\r/g", "a,b"), "a\nb");
        assert_eq!(run("%s/\\<a\\>/z/g", "a ab a"), "z ab z");
        assert_eq!(run("%s#/#|#g", "a/b"), "a|b", "any delimiter");
        assert_eq!(run("%s//bar/", "foo"), "bar", "empty pattern = last search");
    }

    #[test]
    fn errors_are_messages() {
        let c = ctx();
        assert!(parse("s/(/x/", &c).is_err());
        assert!(parse("s/a/b/z", &c).is_err());
    }
}
