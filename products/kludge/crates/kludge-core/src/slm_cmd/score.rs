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
//!
//! A key is grounded when it is a whole key of the item's source section,
//! of any packed excerpt the model was sent, of the fixed prompt, or one
//! of the gold answer's own keys ([`Grounds`], [`score_help_in`]): a real
//! key from a neighbouring excerpt is a wrong key, not an invented one. A
//! backticked span holding several keys (`zz / zt / zb`, `/  n  N  *`:
//! ` / `, `, `, ` or ` or a run of spaces between them) is split into them
//! when the span is not a key whole ([`compound_parts`]); `<leader> r d`
//! and `kludge db list` stay one key.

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

/// A backticked span holding several keys - separated by ` / `, `, `,
/// ` or `, or a run of two or more spaces (`zz / zt / zb`, `/  n  N  *`) -
/// as its keys, normalized; a span with no separator is one key (`<leader>
/// r d`, `ctrl + r`, `kludge db list`: single spaces never split). Read on
/// the span as written: [`norm`] folds the space runs.
pub(crate) fn compound_parts(span: &str) -> Vec<String> {
    let mut marked = span.trim().to_string();
    for sep in [" / ", ", ", " or "] {
        marked = marked.replace(sep, "\u{1}");
    }
    let mut cut = String::with_capacity(marked.len());
    let mut run = 0usize;
    for c in marked.chars() {
        if c.is_whitespace() {
            run += 1;
            continue;
        }
        match run {
            0 => {}
            1 => cut.push(' '),
            _ => cut.push('\u{1}'),
        }
        run = 0;
        cut.push(c);
    }
    cut.split('\u{1}')
        .map(norm)
        .filter(|p| !p.is_empty())
        .collect()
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

/// Every alternative a gold or required key (as written) may be named by:
/// its compound parts ([`compound_parts`]), each through [`alternatives`]
/// (`s/u`), else the key's own alternatives.
fn alternatives_of(raw: &str) -> Vec<String> {
    let parts = compound_parts(raw);
    let parts = if parts.len() > 1 {
        parts
    } else {
        vec![norm(raw)]
    };
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        for a in alternatives(&p) {
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

/// What grounds a key: the item's source section, the packed excerpts the
/// model was sent (every one), the fixed system prompt. The gold answer's
/// own keys ground too (passed to the scorer separately).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Grounds<'a> {
    pub source: &'a str,
    pub excerpts: &'a [String],
    pub fixed: &'a str,
}

/// One answer's score with the reasons: its keys as judged (a compound
/// span that is not a key whole, as its parts), the ungrounded ones, and
/// the required (or gold) keys it does not name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scored {
    pub label: Label,
    pub keys: Vec<String>,
    pub ungrounded: Vec<String>,
    pub missing: Vec<String>,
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
    let g = Grounds {
        source: source_text,
        excerpts: &[],
        fixed: fixed_prompt,
    };
    score_help_in(answer, gold, required, &g, absent).label
}

/// [`score_help_with`] over every text in front of the model ([`Grounds`]:
/// the source section, the packed excerpts, the fixed prompt), with the
/// reasons. A key is grounded when it is a whole key of one of them or of
/// the gold answer; `invented` means in neither what the model was sent
/// nor the truth. A compound span (`zz / zt / zb`) that is not a key whole
/// is judged key by key; a required key written as alternatives is named
/// by any of them.
pub(crate) fn score_help_in(
    answer: &str,
    gold: &str,
    required: Option<&[String]>,
    g: &Grounds,
    absent: bool,
) -> Scored {
    let scored = |label, keys, ungrounded, missing| Scored {
        label,
        keys,
        ungrounded,
        missing,
    };
    let refused = is_refusal(answer);
    if refused {
        let label = if absent {
            Label::Correct
        } else {
            Label::Refused
        };
        return scored(label, Vec::new(), Vec::new(), Vec::new());
    }
    let gold_spans = backticks(gold);
    let gold_keys = keys_of(gold);
    let expected: Vec<String> = match required {
        Some(r) => r.iter().filter(|k| !norm(k).is_empty()).cloned().collect(),
        None => gold_spans.clone(),
    };
    let texts: Vec<String> = std::iter::once(g.source)
        .chain(g.excerpts.iter().map(String::as_str))
        .chain(std::iter::once(g.fixed))
        .map(norm)
        .collect();
    let truth: Vec<String> = gold_keys
        .iter()
        .cloned()
        .chain(expected.iter().map(|k| norm(k)))
        .chain(gold_spans.iter().flat_map(|s| alternatives_of(s)))
        .collect();
    let one = |k: &str| truth.iter().any(|t| t == k) || texts.iter().any(|t| has_key(t, k));
    let grounded = |k: &str| one(k) || alternatives(k).iter().all(|p| one(p));
    let mut keys: Vec<String> = Vec::new();
    let mut ungrounded: Vec<String> = Vec::new();
    let push = |v: &mut Vec<String>, k: String| {
        if !v.contains(&k) {
            v.push(k);
        }
    };
    for span in backticks(answer) {
        let whole = norm(&span);
        if whole.is_empty() {
            continue;
        }
        if one(&whole) {
            push(&mut keys, whole);
            continue;
        }
        let parts = compound_parts(&span);
        if parts.len() > 1 {
            for p in parts {
                if !grounded(&p) {
                    push(&mut ungrounded, p.clone());
                }
                push(&mut keys, p);
            }
        } else {
            if !grounded(&whole) {
                push(&mut ungrounded, whole.clone());
            }
            push(&mut keys, whole);
        }
    }
    if !ungrounded.is_empty() {
        return scored(Label::Invented, keys, ungrounded, Vec::new());
    }
    if absent {
        // An answer where the refusal belongs, inventing nothing.
        return scored(Label::WrongKey, keys, ungrounded, Vec::new());
    }
    let text = norm(answer);
    let named_in_answer = |k: &str| keys.iter().any(|s| s == k) || has_key(&text, k);
    let missing: Vec<String> = expected
        .iter()
        .filter(|raw| {
            let k = norm(raw);
            !named_in_answer(&k) && !alternatives_of(raw).iter().any(|p| named_in_answer(p))
        })
        .map(|raw| norm(raw))
        .collect();
    let label = if missing.is_empty() {
        Label::Correct
    } else {
        Label::WrongKey
    };
    scored(label, keys, ungrounded, missing)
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

    /// c01 of the v3 baseline: real keys from the other packed excerpts,
    /// written as compound spans, are a wrong answer, not an invented one;
    /// with nothing but the source section in front of the model they are
    /// invented, and the scorer names them.
    #[test]
    fn keys_from_the_packed_excerpts_are_grounded_and_compounds_split() {
        let gold = "In the Editor tab press `zM` to close all folds and `zR` to open all of them.";
        let req = ["zM".to_string()];
        let source = "| `zM` | close all folds |\n| `zR` | open all folds |";
        let answer = "`zz / zt / zb` scroll the cursor line to centre / top / bottom, and \
                      `/  n  N  *  #  :N` lands inside a closed one.";
        let excerpts = [
            "--- Editor tab > Editor - buffers ---\n| `zz` `zt` `zb` | scroll the cursor line |".to_string(),
            "--- Editor tab > Editor - search ---\n| `/` `n` `N` `*` `#` | search |\n| `:N` | go to line N |".to_string(),
        ];
        let g = Grounds {
            source,
            excerpts: &excerpts,
            fixed: FIXED,
        };
        let s = score_help_in(answer, gold, Some(&req), &g, false);
        assert_eq!(s.label, Label::WrongKey, "{s:?}");
        assert_eq!(s.keys, ["zz", "zt", "zb", "/", "n", "N", "*", "#", ":N"]);
        assert!(s.ungrounded.is_empty());
        assert_eq!(s.missing, ["zM"]);
        // Without the excerpts: invented, each part judged on its own (no
        // fixed prompt either: a punctuation key such as `/` is a whole key
        // of any text holding the character).
        let g = Grounds {
            source,
            excerpts: &[],
            fixed: "",
        };
        let s = score_help_in(answer, gold, Some(&req), &g, false);
        assert_eq!(s.label, Label::Invented);
        assert_eq!(
            s.ungrounded,
            ["zz", "zt", "zb", "/", "n", "N", "*", "#", ":N"]
        );
        // One ungrounded part of a compound: only that part is named.
        let g = Grounds {
            source,
            excerpts: &excerpts[..1],
            fixed: FIXED,
        };
        let s = score_help_in("Press `zM`, or `zz, zq`.", gold, Some(&req), &g, false);
        assert_eq!(s.label, Label::Invented);
        assert_eq!(s.ungrounded, ["zq"]);
        // ` or ` and runs of spaces split too.
        assert_eq!(compound_parts("zz or zt"), ["zz", "zt"]);
        assert_eq!(compound_parts("/  n  N"), ["/", "n", "N"]);
        assert_eq!(compound_parts("zz / zt, zb"), ["zz", "zt", "zb"]);
        // A key with single spaces is one key.
        assert_eq!(compound_parts("<leader> r d"), ["space r d"]);
        assert_eq!(compound_parts("ctrl + r"), ["ctrl+r"]);
        assert_eq!(compound_parts("kludge db list"), ["kludge db list"]);
    }

    /// A key that holds spaces or a separator stays whole when the texts
    /// have it whole: `<leader> r d`, `ctrl + r`, `kludge db list`, and a
    /// TOML list whose `, ` is not a separator.
    #[test]
    fn a_whole_key_with_spaces_is_matched_before_any_split() {
        let source = "| `<leader> r d` | go to definition |\n`kludge db list` lists the tables; \
                      redo with `Ctrl+R`; `[\"kitty\", \"nvim\"]` as the editor.";
        let g = Grounds {
            source,
            excerpts: &[],
            fixed: "",
        };
        for (answer, keys) in [
            ("Press `<leader> r d`.", vec!["space r d"]),
            ("Press `Space r d`.", vec!["space r d"]),
            ("Use `ctrl + r`.", vec!["ctrl+r"]),
            ("Run `kludge db list`.", vec!["kludge db list"]),
            (
                "Set `[\"kitty\", \"nvim\"]`.",
                vec!["[\"kitty\", \"nvim\"]"],
            ),
        ] {
            let s = score_help_in(answer, "", None, &g, false);
            assert_eq!(s.label, Label::Correct, "{answer}: {s:?}");
            assert_eq!(s.keys, keys, "{answer}");
        }
        // Not in the texts whole, and no separator: one invented key.
        let s = score_help_in("Run `kludge db drop`.", "", None, &g, false);
        assert_eq!(s.label, Label::Invented);
        assert_eq!(s.ungrounded, ["kludge db drop"]);
    }

    /// A required key written as alternatives is named by any of them; a
    /// compound span in the answer names a required key it holds.
    #[test]
    fn a_required_alternative_counts_and_a_compound_names_its_keys() {
        let g = Grounds {
            source: SRC,
            excerpts: &[],
            fixed: FIXED,
        };
        let gold = "`zM` or `zR`";
        for req in [["zM or zR".to_string()], ["zM / zR".to_string()]] {
            assert_eq!(
                score_help_in("Press `zR`.", gold, Some(&req), &g, false).label,
                Label::Correct
            );
            assert_eq!(
                score_help_in("Press `zM`.", gold, Some(&req), &g, false).label,
                Label::Correct
            );
        }
        let req = ["zR".to_string()];
        let s = score_help_in("Use `zM / zR`.", "`zR` opens all", Some(&req), &g, false);
        assert_eq!(s.label, Label::Correct, "{s:?}");
        assert_eq!(s.keys, ["zM", "zR"]);
        // The refusal is labelled before any key.
        let s = score_help_in(NOT_COVERED, gold, None, &g, false);
        assert_eq!((s.label, s.keys.len()), (Label::Refused, 0));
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
