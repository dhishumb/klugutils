//! The help sets' automatic score (docs/plans/local-model-v4.md, "Help is
//! scored against a known answer"): every chat / tools / absent eval item
//! gets exactly one [`Label`] from [`score_help`], the primary metric of
//! `kludge slm eval --set chat|tools|absent`; `slm dataset --set chat`
//! drops a train line whose own target does not score `correct` against
//! its own excerpts.
//!
//! Keys are the answer's backticked spans, compared after [`norm`]: runs
//! of whitespace as one space, the leader as `space` (`<leader> f` =
//! `Space f` = `<Space> f`), named keys in lower case (`Enter` = `enter`,
//! `PgDn` = `pgdn`, `F5` = `f5`), the aliases `Return` = `Enter`,
//! `Escape` = `Esc`, `PageDown` = `PgDn`, `Control` = `Ctrl`, `Option` /
//! `Meta` = `Alt`, `Command` = `Cmd`, and modifier chords as `ctrl+r`
//! (`Ctrl+R`, `Ctrl-R`, `ctrl + r`, `C-r`, `<C-r>`; `S-Tab` = `shift+tab`).
//! A single letter keeps its case: `G` is not `g`.

use kludge_agents::local::{backticks, has_key, is_refusal, loose};

/// One help answer's score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Label {
    /// Every key of the gold answer, and no key the source section, the
    /// fixed prompt and the gold answer lack; an absent item: the refusal.
    Correct,
    /// Every key grounded, but one the gold answer names is missing (an
    /// absent item: an answer in place of the refusal, naming no
    /// ungrounded key).
    WrongKey,
    /// A key that is in neither the source section, the fixed prompt nor
    /// the gold answer.
    Invented,
    /// The refusal on an answerable item.
    Refused,
}

impl Label {
    /// Every label, in report order.
    pub(crate) const ALL: [Label; 4] = [
        Label::Correct,
        Label::WrongKey,
        Label::Invented,
        Label::Refused,
    ];

    /// `correct` / `wrong_key` / `invented` / `refused`.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Correct => "correct",
            Self::WrongKey => "wrong_key",
            Self::Invented => "invented",
            Self::Refused => "refused",
        }
    }
}

/// A named key's canonical spelling, or `None` for any other word.
fn named(word: &str) -> Option<&'static str> {
    let w = word.to_ascii_lowercase();
    Some(match w.as_str() {
        "space" | "spc" => "space",
        "leader" => "space",
        "enter" | "return" | "cr" => "enter",
        "esc" | "escape" => "esc",
        "tab" => "tab",
        "backspace" => "backspace",
        "del" | "delete" => "delete",
        "insert" | "ins" => "insert",
        "pgup" | "pageup" => "pgup",
        "pgdn" | "pgdown" | "pagedown" => "pgdn",
        "home" => "home",
        "end" => "end",
        "up" => "up",
        "down" => "down",
        "left" => "left",
        "right" => "right",
        "ctrl" | "control" => "ctrl",
        "shift" => "shift",
        "alt" | "option" | "opt" | "meta" => "alt",
        "cmd" | "command" | "super" => "cmd",
        _ => {
            let f = w.strip_prefix('f')?;
            let n: u8 = f.parse().ok()?;
            return (1..=24).contains(&n).then(|| fkey(n));
        }
    })
}

fn fkey(n: u8) -> &'static str {
    const F: [&str; 24] = [
        "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14",
        "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24",
    ];
    F[(n - 1) as usize]
}

fn is_modifier(canon: &str) -> bool {
    matches!(canon, "ctrl" | "shift" | "alt" | "cmd")
}

/// A key or a text in the canonical notation (module docs). Text and keys
/// go through the same function, so a key is matched against a text with
/// [`has_key`] as written either way.
pub(crate) fn norm(s: &str) -> String {
    let mut t = loose(s);
    // Angle-bracket keys: `<leader>`, `<Space>`, `<CR>`, `<C-r>`.
    let mut out = String::with_capacity(t.len());
    let mut rest = t.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail.find('>') {
            Some(j) if j > 1 && !tail[1..j].contains([' ', '<']) => {
                let inner = &tail[1..j];
                let mapped = match inner.split_once('-') {
                    Some((m, k)) if !m.is_empty() && !k.is_empty() && m.len() == 1 => {
                        let m = match m.to_ascii_lowercase().as_str() {
                            "c" => Some("ctrl"),
                            "s" => Some("shift"),
                            "m" | "a" => Some("alt"),
                            "d" => Some("cmd"),
                            _ => None,
                        };
                        m.map(|m| format!("{m}+{k}"))
                    }
                    _ => named(inner).map(str::to_string),
                };
                match mapped {
                    Some(m) => out.push_str(&m),
                    None => out.push_str(&tail[..=j]),
                }
                rest = &tail[j + 1..];
            }
            _ => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    t = out.replace(" + ", "+");
    // Word runs: named keys lower-cased, `C-x` / `Ctrl-x` as `ctrl+x`, the
    // letter after a modifier lower-cased.
    let chars: Vec<char> = t.chars().collect();
    let mut res = String::with_capacity(t.len());
    let mut i = 0;
    let mut after_modifier = false;
    while i < chars.len() {
        let c = chars[i];
        if !c.is_alphanumeric() {
            res.push(c);
            after_modifier = false;
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_alphanumeric() {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();
        let before_word =
            start == 0 || !(chars[start - 1].is_alphanumeric() || chars[start - 1] == '_');
        let sep = chars.get(i).copied();
        let next_alnum = chars.get(i + 1).is_some_and(|c| c.is_alphanumeric());
        let one_letter_mod = match word.as_str() {
            "C" => Some("ctrl"),
            "S" => Some("shift"),
            "M" => Some("alt"),
            _ => None,
        };
        let canon = named(&word);
        let modifier = canon.filter(|c| is_modifier(c)).or(if sep == Some('-') {
            one_letter_mod
        } else {
            None
        });
        if let Some(m) =
            modifier.filter(|_| before_word && matches!(sep, Some('+') | Some('-')) && next_alnum)
        {
            res.push_str(m);
            res.push('+');
            i += 1; // the separator
            after_modifier = true;
            continue;
        }
        if let Some(c) = canon {
            res.push_str(c);
        } else if after_modifier && word.chars().count() == 1 {
            res.push_str(&word.to_lowercase());
        } else {
            res.push_str(&word);
        }
        after_modifier = false;
    }
    res
}

/// The normalized backticked keys of `text`, each once.
fn keys_of(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in backticks(text) {
        let k = norm(&k);
        if !k.is_empty() && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// A key written as alternatives - `s/u`, `? / F1`, `j/k` - as its parts
/// (a path such as `docs/guides` is one key: a part longer than two
/// characters that is not a named key keeps it whole).
fn alternatives(k: &str) -> Vec<String> {
    let parts: Vec<&str> = if k.contains(" / ") {
        k.split(" / ").collect()
    } else if k.contains('/') {
        let p: Vec<&str> = k.split('/').collect();
        if p.iter()
            .all(|x| !x.is_empty() && (x.chars().count() <= 2 || named(x).is_some()))
        {
            p
        } else {
            vec![k]
        }
    } else {
        vec![k]
    };
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Score one help answer: `answer` against the item's `gold` answer, with
/// the item's source section's text (`source_text`, empty for none) and
/// the fixed system prompt (`fixed_prompt`) as what grounds a key; `absent`
/// for an item about a feature that does not exist (correct only as the
/// refusal). The rules are the module docs'; the gold answer's own keys
/// count as grounded.
pub(crate) fn score_help(
    answer: &str,
    gold: &str,
    source_text: &str,
    fixed_prompt: &str,
    absent: bool,
) -> Label {
    score_help_with(answer, gold, None, source_text, fixed_prompt, absent)
}

/// [`score_help`] with the item's `required` keys (`"required"` in the
/// set): only those must be named (`None`: every key of the gold answer);
/// the gold answer's other keys still count as grounded, and are optional.
/// An answer naming the required keys and a grounded wrong one is still
/// `correct`: `invented` is the hard failure.
pub(crate) fn score_help_with(
    answer: &str,
    gold: &str,
    required: Option<&[String]>,
    source_text: &str,
    fixed_prompt: &str,
    absent: bool,
) -> Label {
    let refused = is_refusal(answer);
    if absent && refused {
        return Label::Correct;
    }
    if refused {
        return Label::Refused;
    }
    let gold_keys = keys_of(gold);
    let expected: Vec<String> = match required {
        Some(r) => r
            .iter()
            .map(|k| norm(k))
            .filter(|k| !k.is_empty())
            .collect(),
        None => gold_keys.clone(),
    };
    let src = norm(source_text);
    let fixed = norm(fixed_prompt);
    let gold_parts: Vec<String> = gold_keys.iter().flat_map(|g| alternatives(g)).collect();
    let one = |k: &str| {
        gold_keys.iter().any(|g| g == k)
            || expected.iter().any(|g| g == k)
            || gold_parts.iter().any(|g| g == k)
            || has_key(&src, k)
            || has_key(&fixed, k)
    };
    let grounded = |k: &str| one(k) || alternatives(k).iter().all(|p| one(p));
    let said = keys_of(answer);
    if said.iter().any(|k| !grounded(k)) {
        return Label::Invented;
    }
    if absent {
        // An answer where the refusal belongs, inventing nothing.
        return Label::WrongKey;
    }
    let text = norm(answer);
    // A gold key given as alternatives (`s/u`) is named by any of them.
    let named_in_answer = |g: &str| said.iter().any(|k| k == g) || has_key(&text, g);
    let missing = expected
        .iter()
        .any(|g| !named_in_answer(g) && !alternatives(g).iter().any(|p| named_in_answer(p)));
    if missing {
        Label::WrongKey
    } else {
        Label::Correct
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kludge_agents::local::NOT_COVERED;

    const SRC: &str = "| `zM` | Fold all | \n| `zR` | Unfold all |\n| `<leader> f` | Search files |\nPress `Ctrl+R` or `S-Tab`; `PgDn` pages.";
    const FIXED: &str = "- `? / F1` - Toggle this help\n- `q` - Quit";

    fn s(answer: &str, gold: &str) -> Label {
        score_help(answer, gold, SRC, FIXED, false)
    }

    #[test]
    fn the_notation_normalizes() {
        assert_eq!(norm("<leader> f"), "space f");
        assert_eq!(norm("Space f"), "space f");
        assert_eq!(norm("<Space>  f"), "space f");
        assert_eq!(norm("SPC f"), "space f");
        assert_eq!(norm("Ctrl+R"), "ctrl+r");
        assert_eq!(norm("ctrl + r"), "ctrl+r");
        assert_eq!(norm("Ctrl-R"), "ctrl+r");
        assert_eq!(norm("<C-r>"), "ctrl+r");
        assert_eq!(norm("C-r"), "ctrl+r");
        assert_eq!(norm("S-Tab"), "shift+tab");
        assert_eq!(norm("Shift+Tab"), "shift+tab");
        assert_eq!(norm("Return"), "enter");
        assert_eq!(norm("<CR>"), "enter");
        assert_eq!(norm("Escape"), "esc");
        assert_eq!(norm("PageDown"), "pgdn");
        assert_eq!(norm("F5"), "f5");
        assert_eq!(norm("Option+x"), "alt+x");
        // Case stays for letters; a flag, a command and `-` are untouched.
        assert_eq!(norm("G"), "G");
        assert_ne!(norm("G"), norm("g"));
        assert_eq!(norm("--stat"), "--stat");
        assert_eq!(norm("kludge kg index --all"), "kludge kg index --all");
        assert_eq!(norm("-"), "-");
        assert_eq!(norm("x-y"), "x-y");
        assert_eq!(norm("a < b"), "a < b");
    }

    #[test]
    fn every_gold_key_and_nothing_invented_is_correct() {
        assert_eq!(
            s(
                "Press `zM` to fold all, `zR` to unfold.",
                "`zM` folds all; `zR` unfolds."
            ),
            Label::Correct
        );
        // The notation differs: still the same keys.
        assert_eq!(
            s("Press `Space f`.", "`<leader> f` searches files."),
            Label::Correct
        );
        assert_eq!(s("Use `ctrl+r`.", "`Ctrl+R` redoes."), Label::Correct);
        // A gold key named without backticks counts.
        assert_eq!(s("Press zM, then `zR`.", "`zM` then `zR`."), Label::Correct);
        // No keys in the gold: correct unless something is invented.
        assert_eq!(
            s("It is the Files tab.", "The Files tab does it."),
            Label::Correct
        );
        // A key of the fixed prompt is grounded.
        assert_eq!(s("`zM`; `F1` shows the help.", "`zM`."), Label::Correct);
    }

    #[test]
    fn a_missing_gold_key_is_wrong_key_and_an_ungrounded_one_invented() {
        assert_eq!(s("Press `zR`.", "`zM` folds all."), Label::WrongKey);
        assert_eq!(s("Press `zM` or `zX`.", "`zM` folds all."), Label::Invented);
        // Invented wins over missing.
        assert_eq!(s("Press `zX`.", "`zM` folds all."), Label::Invented);
        // `G` is not `g`.
        assert_eq!(s("Press `g`.", "Press `G`."), Label::Invented);
        // A gold key is grounded even when the section lacks it.
        assert_eq!(
            s("Mark with `m`, then `zM`.", "`m` then `zM`."),
            Label::Correct
        );
    }

    #[test]
    fn the_refusal_is_correct_only_on_absent_items() {
        assert_eq!(s(NOT_COVERED, "`zM`."), Label::Refused);
        assert_eq!(
            score_help(NOT_COVERED, "No, kludge has none.", "", FIXED, true),
            Label::Correct
        );
        assert_eq!(
            score_help(&format!("  {NOT_COVERED}"), "No.", "", FIXED, true),
            Label::Correct
        );
        // An absent item answered: wrong unless it invents, then invented.
        assert_eq!(
            score_help(
                "No, there is no minimap.",
                "No minimap; `zM` is the nearest.",
                "",
                FIXED,
                true
            ),
            Label::WrongKey
        );
        assert_eq!(
            score_help(
                "Press `zM`.",
                "No minimap; `zM` is the nearest.",
                "",
                FIXED,
                true
            ),
            Label::WrongKey
        );
        assert_eq!(
            score_help(
                "Press `ctrl+m`.",
                "No minimap; `zM` is the nearest.",
                "",
                FIXED,
                true
            ),
            Label::Invented
        );
    }

    #[test]
    fn only_the_required_keys_must_be_named() {
        let gold = "`zM` folds all; `zR` unfolds; `za` toggles one.";
        let req = ["zM".to_string()];
        let w = |a: &str| score_help_with(a, gold, Some(&req), SRC, FIXED, false);
        assert_eq!(w("Press `zM`."), Label::Correct);
        assert_eq!(w("Press `zR`."), Label::WrongKey);
        // A grounded wrong key beside the required one: still correct.
        assert_eq!(w("Press `zM`, or `zR`."), Label::Correct);
        // Ungrounded stays invented.
        assert_eq!(w("Press `zM` or `zX`."), Label::Invented);
        // An empty list requires nothing; `None` is every gold key.
        assert_eq!(
            score_help_with("It folds.", gold, Some(&[]), SRC, FIXED, false),
            Label::Correct
        );
        assert_eq!(
            score_help_with("Press `zM`.", gold, None, SRC, FIXED, false),
            Label::WrongKey
        );
        // The notation still normalizes.
        let req = ["<leader> f".to_string()];
        assert_eq!(
            score_help_with(
                "`Space f`",
                "`<leader> f` or `zM`",
                Some(&req),
                SRC,
                FIXED,
                false
            ),
            Label::Correct
        );
    }

    #[test]
    fn whole_keys_only() {
        // `s` is not in "stage"; it is in `s/u`.
        let src = "stage the hunk with `s/u`";
        assert_eq!(
            score_help("`s`", "`s`", "stage the hunk", "", false),
            Label::Correct,
            "the gold grounds it"
        );
        assert_eq!(
            score_help("`s` or `t`", "`s`", "stage the hunk", "", false),
            Label::Invented
        );
        assert_eq!(
            score_help("`s` or `u`", "`s/u`", src, "", false),
            Label::Correct
        );
        assert_eq!(
            score_help("`s` stages", "`s/u`", src, "", false),
            Label::Correct,
            "one alternative"
        );
        assert_eq!(
            score_help("press `F1`", "`? / F1`", "", FIXED, false),
            Label::Correct
        );
        assert_eq!(alternatives("docs/guides"), ["docs/guides"]);
        assert_eq!(alternatives("j/k"), ["j", "k"]);
    }
}
