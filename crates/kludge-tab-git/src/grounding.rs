//! PR draft grounding: does a PR description or review comment name only
//! files and code the change holds? (docs/plans/local-model-v4.md,
//! "GitHub comments"). The same idea as the chat's `keys_grounded`: the
//! references a draft makes are pulled out mechanically, and each must
//! appear in the PR's diff or its `--stat`. [`pr_grounded`] is what the
//! Git tab's `pr_guard` and `kludge slm eval --set pr` both call.
//!
//! A **reference** is one of:
//! - a backticked span with no whitespace (`` `change_size` ``, `` `--stat` ``,
//!   `` `src/lib.rs:42` ``), or a backticked call with arguments
//!   (`` `run(a, b)` `` -> `run`); a version or a bare number is not one;
//! - a file path: a word holding a `/` whose last part has a known file
//!   extension (or that ends in `/`, a directory), or a bare `name.ext`
//!   with a known extension (`Cargo.toml`, `README.md`); a `:line` or
//!   `:a-b` suffix is dropped (`path:line`); URLs are not paths;
//! - a code name: a word that looks like code - a snake_case or CamelCase
//!   identifier with `(` after it (`load_user(`), or identifiers joined by
//!   `::` or `.` of which one is snake_case or CamelCase (`Config::load`,
//!   `self.max_lines`). Plain words (`e.g.`, `GitHub`, `std::fs`) are not.
//!
//! A reference is **grounded** when it is a whole word of the diff or the
//! stat (`s` is not in `stash`), or - a qualified name - when each of its
//! snake_case / CamelCase parts is (`Config::load` against `impl Config` and
//! `fn load`).

/// File extensions a bare `name.ext` must end in to count as a path.
pub const CODE_EXTENSIONS: &[&str] = &[
    "rs", "py", "pyi", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "kts", "swift",
    "c", "h", "cc", "cpp", "hpp", "m", "mm", "cs", "rb", "php", "lua", "sh", "bash", "zsh", "fish",
    "toml", "yaml", "yml", "json", "jsonl", "md", "txt", "lock", "html", "css", "scss", "sql",
    "groovy", "gradle", "xml", "cfg", "ini", "conf", "proto", "mk", "cmake", "vue", "svelte",
    "dart", "ex", "exs", "erl", "hs", "ml", "nix", "tf", "env", "csv", "svg", "png", "gguf",
];

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `hay` holds `needle` as a whole word: no word character
/// against an edge of `needle` that is itself a word character.
pub fn has_whole(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let first = needle.chars().next().unwrap_or(' ');
    let last = needle.chars().next_back().unwrap_or(' ');
    hay.match_indices(needle).any(|(i, _)| {
        let before = hay[..i].chars().next_back();
        let after = hay[i + needle.len()..].chars().next();
        (!is_word_char(first) || !before.is_some_and(is_word_char))
            && (!is_word_char(last) || !after.is_some_and(is_word_char))
    })
}

fn is_ident(s: &str) -> bool {
    let mut ch = s.chars();
    matches!(ch.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && ch.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// snake_case (letters around an `_`, `SCREAMING_CASE` too) or CamelCase
/// (an upper-case letter first with a lower-case one after it, or a
/// lower-case start with an upper-case one inside: `fooBar`).
fn looks_like_code(seg: &str) -> bool {
    if !is_ident(seg) || seg.len() < 2 {
        return false;
    }
    let core = seg.trim_matches('_');
    let snake = core.contains('_') && core.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 2;
    let first = seg.chars().next().unwrap_or(' ');
    let camel = (first.is_ascii_uppercase() && seg.chars().skip(1).any(|c| c.is_ascii_lowercase()))
        || (first.is_ascii_lowercase()
            && seg.chars().any(|c| c.is_ascii_uppercase())
            && seg.chars().skip(1).any(|c| c.is_ascii_lowercase()));
    snake || camel
}

/// The parts of a qualified name (`a::b.c` -> `a`, `b`, `c`).
fn segments(name: &str) -> Vec<&str> {
    name.split("::").flat_map(|p| p.split('.')).collect()
}

/// `v1.2.3`, `0.5`, `42`, `1e3`: a number or a version, never a reference.
fn is_number_like(s: &str) -> bool {
    let t = s.trim_start_matches(['v', 'V']);
    !t.is_empty()
        && t.starts_with(|c: char| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// `path:12` / `path:12-30` -> `path`.
fn strip_line_suffix(s: &str) -> &str {
    if let Some((head, tail)) = s.rsplit_once(':') {
        if !tail.is_empty()
            && tail.chars().all(|c| c.is_ascii_digit() || c == '-')
            && !head.is_empty()
        {
            return head;
        }
    }
    s
}

/// A path as the rules above read one, or `None`.
fn as_path(word: &str) -> Option<String> {
    if word.contains("://") || word.starts_with("www.") {
        return None;
    }
    let w = strip_line_suffix(word);
    let w = w.trim_start_matches("./");
    let has_ext = |name: &str| {
        name.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty()
                && stem.chars().any(|c| c.is_ascii_alphabetic())
                && CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        }) || matches!(
            name,
            "Makefile" | "Dockerfile" | "Justfile" | "Gemfile" | "Rakefile"
        )
    };
    let ok_chars = w
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '@' | '+' | '~'));
    if !ok_chars || w.len() < 2 {
        return None;
    }
    if w.contains('/') {
        let parts: Vec<&str> = w.trim_end_matches('/').split('/').collect();
        if parts.iter().any(|p| p.is_empty() && !w.starts_with('/')) {
            return None;
        }
        let last = parts.last().copied().unwrap_or("");
        if has_ext(last) || (w.ends_with('/') && parts.iter().all(|p| p.len() >= 2)) {
            return Some(w.to_string());
        }
        return None;
    }
    has_ext(w).then(|| w.to_string())
}

/// A code name as the rules above read one, or `None`: `name(` with a
/// snake / Camel `name`, or a qualified name with one such part.
fn as_code_name(word: &str) -> Option<String> {
    let (name, called) = match word.find('(') {
        Some(i) => (&word[..i], true),
        None => (word, false),
    };
    let name = name.trim_end_matches(['.', ':']);
    if name.is_empty() {
        return None;
    }
    let segs = segments(name);
    if segs.iter().any(|s| !is_ident(s)) {
        return None;
    }
    let qualified = segs.len() > 1;
    if !(called || qualified) {
        return None;
    }
    segs.iter()
        .any(|s| looks_like_code(s))
        .then(|| name.to_string())
}

/// One backticked span as a reference, or `None`.
fn backtick_ref(span: &str) -> Option<String> {
    let s = span.trim();
    if s.is_empty() {
        return None;
    }
    let s = if s.chars().any(char::is_whitespace) {
        // `run(a, b)`: the callee; any other span with spaces is prose or
        // a command line, not one name.
        let i = s.find('(')?;
        let head = &s[..i];
        if head.is_empty() || head.chars().any(char::is_whitespace) {
            return None;
        }
        head
    } else {
        s
    };
    let s = s.trim_end_matches("()");
    let s = strip_line_suffix(s);
    let s = s.trim_end_matches([',', ';']);
    if s.chars().count() < 2 || !s.chars().any(|c| c.is_alphanumeric()) || is_number_like(s) {
        return None;
    }
    Some(s.to_string())
}

/// Every reference `draft` makes, in order, each once.
pub fn pr_refs(draft: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |r: String, out: &mut Vec<String>| {
        if !out.contains(&r) {
            out.push(r);
        }
    };
    let mut prose = String::new();
    for (i, part) in draft.split('`').enumerate() {
        if i % 2 == 1 {
            if let Some(r) = backtick_ref(part) {
                push(r, &mut out);
            }
            prose.push(' ');
        } else {
            prose.push_str(part);
        }
    }
    // An odd backtick leaves its tail as prose: nothing lost.
    for raw in prose.split_whitespace() {
        let w = raw
            .trim_start_matches(|c: char| {
                matches!(c, '(' | '[' | '{' | '<' | '"' | '\'' | '*' | '_')
            })
            .trim_end_matches(|c: char| {
                matches!(
                    c,
                    ')' | ']' | '}' | '>' | '"' | '\'' | ',' | ';' | ':' | '!' | '?' | '*'
                )
            });
        // A sentence's full stop, but not a path's or a name's dot.
        let w = w.strip_suffix('.').unwrap_or(w);
        let w = w.strip_suffix(')').unwrap_or(w);
        if w.is_empty() {
            continue;
        }
        if let Some(p) = as_path(w) {
            push(p, &mut out);
        } else if let Some(n) = as_code_name(w) {
            push(n, &mut out);
        }
    }
    out
}

/// Whether one reference is in the change (`hay`: the diff, then the stat).
fn grounded_in(hay: &str, r: &str) -> bool {
    if has_whole(hay, r) {
        return true;
    }
    // `./x`, `a/x`, `b/x` spellings of a path all name `x`.
    if let Some(p) = r.strip_prefix("a/").or_else(|| r.strip_prefix("b/")) {
        if has_whole(hay, p) {
            return true;
        }
    }
    let r = r.trim_end_matches("()");
    let segs = segments(r);
    if segs.len() > 1 && segs.iter().all(|s| is_ident(s)) {
        let wanted: Vec<&&str> = segs.iter().filter(|s| looks_like_code(s)).collect();
        return !wanted.is_empty() && wanted.iter().all(|s| has_whole(hay, s));
    }
    false
}

/// The references of `draft` ([`pr_refs`]) that neither `diff` nor `stat`
/// holds: empty when the draft is grounded. The Git tab's `pr_guard` and
/// `kludge slm eval --set pr`'s grounding share.
pub fn pr_grounded(draft: &str, diff: &str, stat: &str) -> Vec<String> {
    let hay = format!("{diff}\n{stat}");
    pr_refs(draft)
        .into_iter()
        .filter(|r| !grounded_in(&hay, r))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/crates/kludge-tab-git/src/pr_draft.rs b/crates/kludge-tab-git/src/pr_draft.rs\n\
--- a/crates/kludge-tab-git/src/pr_draft.rs\n+++ b/crates/kludge-tab-git/src/pr_draft.rs\n\
@@ -10,3 +10,4 @@ impl DraftInput {\n pub fn build_prompt(input: &DraftInput) -> String {\n\
+    let room = PROMPT_MAX.saturating_sub(head.len());\n+    self.max_lines = 3;\n }\n\
diff --git a/Cargo.toml b/Cargo.toml\n--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1 +1 @@\n-x\n+y\n";
    const STAT: &str = " crates/kludge-tab-git/src/pr_draft.rs | 2 ++\n .../src/review/mod.rs | 1 +\n 2 files changed";

    #[test]
    fn references_are_paths_backticks_and_code_names() {
        let d = "Cap the prompt in `build_prompt` (crates/kludge-tab-git/src/pr_draft.rs:12) \
                 and Cargo.toml; `PROMPT_MAX` now bounds it. Calls Vec::new() and \
                 self.max_lines, see src/lib.rs:40-52, e.g. on GitHub (https://x.io/a.rs).";
        assert_eq!(
            pr_refs(d),
            [
                "build_prompt",
                "PROMPT_MAX",
                "crates/kludge-tab-git/src/pr_draft.rs",
                "Cargo.toml",
                "Vec::new",
                "self.max_lines",
                "src/lib.rs",
            ]
        );
    }

    #[test]
    fn plain_prose_names_nothing() {
        for d in [
            "Tightens the budget so long histories fit, e.g. a 500-commit branch.",
            "Bumps v7.1.0 to v7.2.0 and keeps 0.5s latency; read/write paths unchanged.",
            "Uses std::fs and GitHub's API. Notes for reviewers:\n- test it",
            "`cargo test --workspace` passes; `-` bullets and `Notes for reviewers:`.",
            "Version `7.1.0`, `42` lines.",
        ] {
            assert!(pr_refs(d).is_empty(), "{d}: {:?}", pr_refs(d));
        }
    }

    #[test]
    fn grounded_against_the_diff_and_the_stat() {
        let ok = "Caps `build_prompt` with PROMPT_MAX.saturating_sub() in \
                  crates/kludge-tab-git/src/pr_draft.rs and Cargo.toml; `DraftInput::build_prompt` \
                  and self.max_lines change; review/mod.rs too.";
        assert_eq!(pr_grounded(ok, DIFF, STAT), Vec::<String>::new());
        let bad = "Adds `retry_count` to src/client.rs and calls Http::send(); \
                   `build_prompt` stays.";
        assert_eq!(
            pr_grounded(bad, DIFF, STAT),
            ["retry_count", "src/client.rs", "Http::send"]
        );
    }

    #[test]
    fn whole_words_only() {
        // `max` is not `max_lines`; `pr_draft` is a whole word of the path.
        assert_eq!(pr_grounded("`max`", DIFF, STAT), ["max"]);
        assert!(pr_grounded("`pr_draft`", DIFF, STAT).is_empty());
        assert!(has_whole("a s b", "s") && !has_whole("stash", "s"));
        assert!(has_whole("x --stat y", "--stat"));
    }

    #[test]
    fn a_qualified_name_is_grounded_by_its_parts() {
        let diff = "+impl Config {\n+    pub fn load_all() {}\n+}\n";
        assert!(pr_grounded("calls Config::load_all()", diff, "").is_empty());
        assert_eq!(
            pr_grounded("calls Config::save_all()", diff, ""),
            ["Config::save_all"]
        );
    }

    #[test]
    fn the_stat_counts_and_a_and_b_prefixes_too() {
        assert!(pr_grounded("touches `a/Cargo.toml`", DIFF, "").is_empty());
        assert!(pr_grounded("and review/mod.rs", "", STAT).is_empty());
        assert_eq!(
            pr_grounded("and review/lib.rs", "", STAT),
            ["review/lib.rs"]
        );
    }

    #[test]
    fn a_backticked_call_with_arguments_names_its_callee() {
        assert_eq!(pr_refs("`load_user(id, true)` now"), ["load_user"]);
        assert!(pr_refs("`git log --oneline`").is_empty());
    }
}
