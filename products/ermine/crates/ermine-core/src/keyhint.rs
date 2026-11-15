//! What the keyhint sheet lists: given a pending key sequence and the bindings of a mode, the
//! keys that can follow it, with what they do.
//!
//! qutebrowser has this as its `keyhint` widget (`keyhint.delay`, `keyhint.blacklist`);
//! Ermine lays it out the way plyterm's which-key sheet does, one row per next key. A next
//! key that finishes a binding shows its command; one that opens a deeper group shows how
//! many bindings lie behind it, or the single binding itself. The clock that decides when
//! the sheet opens lives in `modeman` (`ModeEvent::KeyHint`).

use crate::keys::{KeyInfo, KeySequence, SequenceMatch};
use std::collections::BTreeMap;

/// One row of the sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// The next key, in binding syntax (`b`, `<Meta-p>`).
    pub key: String,
    /// What pressing it does: the command, `+3 keys` for a group, or `x  pane-close`
    /// (the remaining keys and the command) for a group of one.
    pub desc: String,
}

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

#[derive(Default)]
struct Next {
    command: Option<String>,
    /// Bindings longer than prefix + this key: `(remaining keys, command)`.
    deeper: Vec<(String, String)>,
}

/// The rows for `prefix` (the parser's pending sequence, count stripped). `counted` says a
/// count was typed: then only commands that take one are listed (`takes_count` decides, by
/// command line), as qutebrowser does. Blacklisted bindings and unbound (empty) commands
/// are left out. Rows are sorted by key, lowercase first within a letter.
pub fn hints<'a>(
    prefix: &KeySequence,
    counted: bool,
    bindings: impl IntoIterator<Item = (&'a KeySequence, &'a str)>,
    blacklist: &[String],
    takes_count: impl Fn(&str) -> bool,
) -> Vec<Hint> {
    if prefix.is_empty() {
        return Vec::new();
    }
    let n = prefix.len();
    let mut next: BTreeMap<KeyInfo, Next> = BTreeMap::new();
    for (seq, cmd) in bindings {
        if cmd.trim().is_empty()
            || prefix.matches(seq) != SequenceMatch::PartialMatch
            || blacklisted(&seq.to_string(), blacklist)
            || (counted && !takes_count(cmd))
        {
            continue;
        }
        let entry = next.entry(seq.keys()[n]).or_default();
        if seq.len() == n + 1 {
            entry.command = Some(cmd.to_string());
        } else {
            let rest = seq.slice(n + 1..seq.len()).to_string();
            entry.deeper.push((rest, cmd.to_string()));
        }
    }
    let mut rows: Vec<Hint> = next
        .into_iter()
        .map(|(key, n)| {
            let desc = match (n.command, n.deeper.len()) {
                (Some(c), 0) => c,
                (Some(c), more) => format!("{c}  (+{more})"),
                (None, 1) => {
                    let (rest, c) = &n.deeper[0];
                    format!("{rest}  {c}")
                }
                (None, more) => format!("+{more} keys"),
            };
            Hint {
                key: key.to_string(),
                desc,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        (
            a.key.to_lowercase(),
            a.key.chars().next().is_some_and(char::is_uppercase),
        )
            .cmp(&(
                b.key.to_lowercase(),
                b.key.chars().next().is_some_and(char::is_uppercase),
            ))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(s: &str) -> KeySequence {
        KeySequence::parse(s).unwrap()
    }

    fn table(pairs: &[(&str, &str)]) -> Vec<(KeySequence, String)> {
        pairs.iter().map(|(k, c)| (seq(k), c.to_string())).collect()
    }

    fn run(
        prefix: &str,
        counted: bool,
        b: &[(KeySequence, String)],
        bl: &[&str],
    ) -> Vec<(String, String)> {
        let bl: Vec<String> = bl.iter().map(|s| s.to_string()).collect();
        hints(
            &seq(prefix),
            counted,
            b.iter().map(|(k, c)| (k, c.as_str())),
            &bl,
            |c| c.starts_with("tab-focus") || c.starts_with("scroll"),
        )
        .into_iter()
        .map(|h| (h.key, h.desc))
        .collect()
    }

    fn rows(r: &[(&str, &str)]) -> Vec<(String, String)> {
        r.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn pane_group() -> Vec<(KeySequence, String)> {
        table(&[
            ("<Meta-p>b", "pane-break"),
            ("<Meta-p>n", "pane-new"),
            ("<Meta-p>x", "pane-close"),
            ("<Meta-p>=", "pane-masters +"),
            ("<Meta-t>n", "open -t"),
            ("<Meta-d>", "pane-new"),
            ("gt", "tab-next"),
            ("gT", "tab-prev"),
            ("gg", "scroll-to-perc 0"),
            ("ga", "open -t"),
            ("<Space>pb", "pane-break"),
            ("<Space>pm", "pane-move"),
            ("<Space>t", "pane-zoom"),
            ("<Space>x", "pane-close"),
            ("<Space>xx", "tab-close"),
            ("<Space>z", ""),
            ("ZQ", "quit"),
            ("ZZ", "quit --save"),
        ])
    }

    #[test]
    fn group_lists_next_keys() {
        assert_eq!(
            run("<Meta-p>", false, &pane_group(), &[]),
            rows(&[
                ("=", "pane-masters +"),
                ("b", "pane-break"),
                ("n", "pane-new"),
                ("x", "pane-close")
            ])
        );
        assert_eq!(
            run("Z", false, &pane_group(), &[]),
            rows(&[("Q", "quit"), ("Z", "quit --save")])
        );
    }

    #[test]
    fn lowercase_before_uppercase() {
        assert_eq!(
            run("g", false, &pane_group(), &[]),
            rows(&[
                ("a", "open -t"),
                ("g", "scroll-to-perc 0"),
                ("t", "tab-next"),
                ("T", "tab-prev")
            ])
        );
    }

    #[test]
    fn deeper_groups_and_unbound() {
        // `p` opens a group of two, `x` is a command with one more binding behind it, `z`
        // is unbound (an empty command).
        assert_eq!(
            run("<Space>", false, &pane_group(), &[]),
            rows(&[
                ("p", "+2 keys"),
                ("t", "pane-zoom"),
                ("x", "pane-close  (+1)")
            ])
        );
        let one = table(&[("<Space>pb", "pane-break")]);
        assert_eq!(
            run("<Space>", false, &one, &[]),
            rows(&[("p", "b  pane-break")])
        );
    }

    #[test]
    fn not_a_prefix_or_complete() {
        // An exact binding has nothing after it; an unknown prefix lists nothing.
        assert!(run("<Meta-d>", false, &pane_group(), &[]).is_empty());
        assert!(run("q", false, &pane_group(), &[]).is_empty());
        assert!(
            hints(&KeySequence::new(), false, std::iter::empty(), &[], |_| {
                true
            })
            .is_empty()
        );
    }

    #[test]
    fn blacklist_globs() {
        assert_eq!(
            run("<Meta-p>", false, &pane_group(), &["<Meta-p>x", "*="]),
            rows(&[("b", "pane-break"), ("n", "pane-new")])
        );
        assert!(run("<Meta-p>", false, &pane_group(), &["<Meta-p>*"]).is_empty());
        assert!(run("g", false, &pane_group(), &["*"]).is_empty());
        assert_eq!(
            run("g", false, &pane_group(), &["g?"]),
            Vec::<(String, String)>::new()
        );
        assert!(blacklisted(";b", &[";*".into()]));
        assert!(!blacklisted("gb", &[";*".into()]));
        assert!(blacklisted("[[", &["[[".into()]));
        assert!(blacklisted("<Meta+p>b", &["<Meta+p>*".into()]));
        assert!(blacklisted("<Meta+p>b", &["<Meta-p>*".into()]));
    }

    #[test]
    fn count_keeps_commands_that_take_one() {
        assert_eq!(
            run("g", true, &pane_group(), &[]),
            rows(&[("g", "scroll-to-perc 0")])
        );
    }
}
