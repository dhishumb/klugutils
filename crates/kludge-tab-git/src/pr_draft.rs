//! The PR description draft: its prompt, shared by `p` in the review of
//! a PR-to-be and the ship pipeline's PR step. The prompt is built from
//! **what changed** - `git diff <merge base>..<head>`, each file's hunks
//! capped at [`FILE_LINES`] lines inside a [`DIFF_BUDGET`] - plus the
//! diff stat; lock / generated / binary files and files past the budget
//! are named with their size instead. The commit subjects come last, as
//! context only, so the description is not a retelling of the history.
//! The whole user prompt stays under [`PROMPT_MAX`] (the work agent has
//! an 8k-token context).

use std::path::Path;

use crate::ops;

/// Lines of one file's diff the prompt keeps.
pub const FILE_LINES: usize = 80;
/// Characters of diff the prompt carries at most.
pub const DIFF_BUDGET: usize = 12_000;
/// The whole user prompt stays under this many bytes.
pub const PROMPT_MAX: usize = 16_000;
/// Commit subjects listed (`... and N more` after).
pub const MAX_COMMITS: usize = 30;
/// Lines of `git diff --stat` kept (its summary line always).
const STAT_LINES: usize = 40;
/// A diff line longer than this is cut (a minified line can't eat the
/// budget on its own).
const LINE_CHARS: usize = 240;
/// Room kept for the files the diff leaves out.
const LEFT_OUT_ROOM: usize = 1_500;
/// A commit subject longer than this is cut.
const SUBJECT_CHARS: usize = 100;

/// The system prompt for a PR description (the review's `p` and the ship
/// pipeline's PR step). No `#` headings: the PR-create path drops every
/// line starting with `#` before `gh pr create`.
pub const SYSTEM_PROMPT: &str = "You write GitHub pull-request descriptions from a diff. \
     Output ONLY the description itself - no preamble (never \"Here is\", \"Below is\", \
     \"Title:\"), no meta-explanation, no code fences, no backticks around the whole text, \
     and no markdown headings: never start a line with the hash character.\n\n\
     Format exactly:\n\
     - Line 1: the PR title, at most 72 characters, imperative mood, no trailing period.\n\
     - Line 2: blank.\n\
     - Then one summary paragraph: what the change does and why.\n\
     - Then a blank line and 3-6 bullet lines starting with `- `, describing the changes \
     by area in terms of behaviour - what now happens differently - taken from the diff. \
     Do not list or restate the commit messages; they are context only.\n\
     - Then a blank line, the plain line `Notes for reviewers:`, and 2-4 bullet lines \
     starting with `- `: risky spots, what to test, follow-ups.\n\n\
     Cover every significant area in the file list, not only the first file of the diff. \
     Files named as left out of the diff changed too: mention them from their names and \
     sizes when they matter.";

/// What the prompt is built from ([`gather`] fetches it).
#[derive(Clone, Debug, Default)]
pub struct DraftInput {
    /// The branch the PR merges into, and the one it comes from.
    pub base: String,
    pub head: String,
    /// `abc1234 subject`, oldest first, no merge commits.
    pub commits: Vec<String>,
    /// `git diff --stat <range>`.
    pub stat: String,
    /// `git diff <range>`; empty without a range.
    pub diff: String,
    /// There was no base to measure against: no diff, recent commits.
    pub no_range: bool,
}

fn git_args(parts: &[&str]) -> Vec<String> {
    ops::argv(parts)
}

/// `git log --reverse --no-merges --format=%h %s <mb>..<head>` - the
/// review's commit list ([`ops::pr::range_log_argv`]).
fn commits_of(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Fetch the prompt's input for `base` <- `head`: with `range` (`(merge
/// base, head rev)`, the same range the review shows) the commits, the
/// stat and the diff over it; without one, the last 20 commits and no
/// diff. Every `git` goes through `ops::run` (the session's child env).
pub async fn gather(
    repo: &Path,
    base: &str,
    head: &str,
    range: Option<(&str, &str)>,
) -> Result<DraftInput, String> {
    let mut input = DraftInput {
        base: base.to_string(),
        head: head.to_string(),
        ..Default::default()
    };
    let Some((mb, head_rev)) = range else {
        let log = git_args(&["log", "-20", "--reverse", "--no-merges", "--format=%h %s"]);
        input.commits = commits_of(&ops::run(repo, &log, &[]).await?);
        input.no_range = true;
        return Ok(input);
    };
    let span = format!("{mb}..{head_rev}");
    let log = ops::pr::range_log_argv(mb, head_rev);
    input.commits = commits_of(&ops::run(repo, &log, &[]).await?);
    let stat = git_args(&["diff", "--no-color", "--stat=72", &span]);
    input.stat = ops::run(repo, &stat, &[]).await?;
    let diff = git_args(&[
        "-c",
        "core.quotepath=off",
        "diff",
        "--no-color",
        "--no-ext-diff",
        &span,
    ]);
    input.diff = ops::run(repo, &diff, &[]).await?;
    Ok(input)
}

/// Why a file's hunks stay out of the prompt whatever the budget: a
/// lock file or a generated one.
pub fn skipped_reason(path: &str) -> Option<&'static str> {
    const LOCKS: [&str; 6] = [
        "Cargo.lock",
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "poetry.lock",
        "uv.lock",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    let generated = [".min.js", ".map", ".snap"]
        .iter()
        .any(|s| name.ends_with(s));
    (LOCKS.contains(&name) || generated).then_some("lock / generated file")
}

/// One file of a `git diff`.
#[derive(Debug, Default)]
struct FileDiff<'a> {
    path: String,
    lines: Vec<&'a str>,
    added: usize,
    removed: usize,
    binary: bool,
}

/// `git diff` output split per file, its path, counts and binary flag.
fn split_diff(diff: &str) -> Vec<FileDiff<'_>> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            files.push(FileDiff {
                path: header_path(line),
                lines: vec![line],
                ..Default::default()
            });
            in_hunk = false;
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if !in_hunk {
            if let Some(p) = line.strip_prefix("rename to ") {
                f.path = p.to_string();
            } else if let Some(p) = line.strip_prefix("+++ b/") {
                f.path = p.to_string();
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                f.binary = true;
            } else if line.starts_with("@@") {
                in_hunk = true;
            }
            // `index <a>..<b>` only costs room.
            if line.starts_with("index ") {
                continue;
            }
        } else if line.starts_with('+') {
            f.added += 1;
        } else if line.starts_with('-') {
            f.removed += 1;
        }
        f.lines.push(line);
    }
    files
}

/// The new-side path of a `diff --git a/<x> b/<y>` line.
fn header_path(line: &str) -> String {
    let rest = line.trim_start_matches("diff --git ");
    match rest.rfind(" b/") {
        Some(i) => rest[i + 3..].to_string(),
        None => rest.trim_start_matches("a/").to_string(),
    }
}

/// `line`, cut at [`LINE_CHARS`] characters.
fn cut(line: &str, max: usize) -> String {
    match line.char_indices().nth(max) {
        Some((i, _)) => format!("{}...", &line[..i]),
        None => line.to_string(),
    }
}

/// A file's diff as the prompt carries it: at most [`FILE_LINES`] lines,
/// each cut at [`LINE_CHARS`], then `... (N more lines in <path>)`.
fn sample(f: &FileDiff) -> String {
    let mut s = String::new();
    for l in f.lines.iter().take(FILE_LINES) {
        s.push_str(&cut(l, LINE_CHARS));
        s.push('\n');
    }
    if f.lines.len() > FILE_LINES {
        s.push_str(&format!(
            "... ({} more lines in {})\n",
            f.lines.len() - FILE_LINES,
            f.path
        ));
    }
    s
}

/// `git diff --stat` capped at [`STAT_LINES`] lines, its summary kept.
fn capped_stat(stat: &str) -> String {
    let lines: Vec<&str> = stat.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() <= STAT_LINES + 1 {
        return lines.join("\n");
    }
    let (files, summary) = lines.split_at(lines.len() - 1);
    let mut out: Vec<String> = files[..STAT_LINES].iter().map(|l| l.to_string()).collect();
    out.push(format!(" ... and {} more files", files.len() - STAT_LINES));
    out.push(summary[0].to_string());
    out.join("\n")
}

/// The draft's user prompt from `input`: what to write, the diff stat,
/// the sampled diff, the files left out of it (name, size, why), then the
/// commit subjects as context. Always under [`PROMPT_MAX`] bytes.
pub fn build_prompt(input: &DraftInput) -> String {
    let mut head = format!(
        "Write the GitHub pull request description for merging `{}` into `{}`.\n\
         Describe what the change does and why, from the diff below. The commit \
         subjects at the end are context only - do not list or restate them.\n\n",
        input.head, input.base
    );
    if !input.stat.trim().is_empty() {
        head.push_str("=== FILES CHANGED (git diff --stat) ===\n");
        head.push_str(&capped_stat(&input.stat));
        head.push_str("\n\n");
    }

    let mut commits = String::from("=== COMMIT SUBJECTS (context only, not the outline) ===\n");
    for c in input.commits.iter().take(MAX_COMMITS) {
        commits.push_str(&cut(c, SUBJECT_CHARS));
        commits.push('\n');
    }
    if input.commits.len() > MAX_COMMITS {
        commits.push_str(&format!(
            "... and {} more\n",
            input.commits.len() - MAX_COMMITS
        ));
    }
    if input.commits.is_empty() {
        commits.push_str("(none)\n");
    }

    let files = split_diff(&input.diff);
    let room = PROMPT_MAX
        .saturating_sub(head.len() + commits.len() + LEFT_OUT_ROOM + 200)
        .min(DIFF_BUDGET);
    let mut shown = String::new();
    let mut n_shown = 0usize;
    let mut left_out: Vec<String> = Vec::new();
    for f in &files {
        let why = if let Some(r) = skipped_reason(&f.path) {
            r
        } else if f.binary {
            "binary"
        } else {
            let s = sample(f);
            if shown.len() + s.len() <= room {
                shown.push_str(&s);
                n_shown += 1;
                continue;
            }
            "over the size budget"
        };
        left_out.push(if f.binary {
            format!("- {} ({why})", f.path)
        } else {
            format!("- {} (+{} -{}, {why})", f.path, f.added, f.removed)
        });
    }

    let mut p = head;
    if input.no_range {
        p.push_str("=== DIFF ===\n(no base branch to compare with - no diff)\n\n");
    } else {
        p.push_str(&format!(
            "=== DIFF ({n_shown} of {} files, at most {FILE_LINES} lines each) ===\n",
            files.len()
        ));
        p.push_str(&shown);
        p.push('\n');
    }
    if !left_out.is_empty() {
        p.push_str("=== CHANGED BUT NOT IN THE DIFF ABOVE ===\n");
        let mut used = 0usize;
        for (i, l) in left_out.iter().enumerate() {
            if used + l.len() + 1 > LEFT_OUT_ROOM - 40 {
                p.push_str(&format!("- ... and {} more files\n", left_out.len() - i));
                break;
            }
            used += l.len() + 1;
            p.push_str(l);
            p.push('\n');
        }
        p.push('\n');
    }
    p.push_str(&commits);
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::testutil::{dir, git, rt};

    #[test]
    fn the_system_prompt_asks_for_reviewer_notes_and_no_headings() {
        assert!(SYSTEM_PROMPT.contains("Notes for reviewers:"));
        assert!(SYSTEM_PROMPT.contains("Do not list or restate the commit messages"));
        assert!(
            !SYSTEM_PROMPT
                .lines()
                .any(|l| l.trim_start().starts_with('#')),
            "no heading in the instructions"
        );
        assert!(!SYSTEM_PROMPT.contains("## "), "no heading asked for");
        assert!(!SYSTEM_PROMPT.contains("narrate"));
    }

    #[test]
    fn lock_and_generated_files_are_skipped() {
        for p in [
            "Cargo.lock",
            "web/package-lock.json",
            "yarn.lock",
            "a/pnpm-lock.yaml",
            "poetry.lock",
            "uv.lock",
            "dist/app.min.js",
            "dist/app.js.map",
            "src/snapshots/x.snap",
        ] {
            assert!(skipped_reason(p).is_some(), "{p}");
        }
        for p in ["src/lock.rs", "Cargo.toml", "app.js", "map.rs"] {
            assert!(skipped_reason(p).is_none(), "{p}");
        }
    }

    #[test]
    fn a_long_history_and_a_huge_diff_stay_under_the_budget() {
        let mut diff = String::new();
        for i in 0..200 {
            diff.push_str(&format!(
                "diff --git a/f{i}.rs b/f{i}.rs\nindex 1..2 100644\n--- a/f{i}.rs\n+++ b/f{i}.rs\n@@ -1 +1,300 @@\n"
            ));
            for j in 0..300 {
                diff.push_str(&format!("+line {j} {}\n", "x".repeat(300)));
            }
        }
        let input = DraftInput {
            base: "main".into(),
            head: "feat".into(),
            commits: (0..500)
                .map(|i| format!("abc{i:04} {}", "s".repeat(150)))
                .collect(),
            stat: (0..200)
                .map(|i| format!(" f{i}.rs | 300 +++\n"))
                .chain([" 200 files changed, 60000 insertions(+)\n".to_string()])
                .collect(),
            diff,
            no_range: false,
        };
        let p = build_prompt(&input);
        assert!(p.len() <= PROMPT_MAX, "{} bytes", p.len());
        assert!(p.contains("... and 470 more\n"), "the commits are capped");
        assert!(p.contains("... and 160 more files"), "the stat is capped");
        assert!(p.contains("over the size budget"));
        assert!(p.contains("\n- ... and "), "the left-out list is capped");
        assert!(!p.contains("index 1..2"), "index lines dropped");
    }

    /// `main` with two commits; `feature` from the first with three
    /// commits (a real change, a `Cargo.lock` change, a large file) and a
    /// merge of `main`'s second commit into it. The prompt over the
    /// review's range has the real files' hunks, not the lock file's,
    /// names the large one as left out, stays under the budget, and lists
    /// exactly the review's commits: none of `main`'s, no merge commit.
    #[test]
    fn the_prompt_is_the_diff_of_the_reviews_range() {
        let d = dir("pr-draft");
        if git(&d, &["--version"]).is_none() {
            return;
        }
        git(&d, &["init", "-q", "-b", "main"]).expect("init");
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git(&d, &["config", k, v]).expect("config");
        }
        let write = |p: &str, s: &str| std::fs::write(d.join(p), s).unwrap();
        write("app.rs", "fn main() {}\n");
        write("Cargo.lock", "version = 3\n");
        git(&d, &["add", "."]).expect("add");
        git(&d, &["commit", "-qm", "main one"]).expect("commit");
        git(&d, &["checkout", "-qb", "feature"]).expect("branch");
        git(&d, &["checkout", "-q", "main"]).expect("main");
        write("other.rs", "pub fn only_on_main() {}\n");
        git(&d, &["add", "."]).expect("add");
        git(&d, &["commit", "-qm", "main two only on main"]).expect("commit");
        git(&d, &["checkout", "-q", "feature"]).expect("feature");
        write(
            "app.rs",
            "fn main() {\n    println!(\"retry three times\");\n}\n",
        );
        git(&d, &["commit", "-qam", "feature one"]).expect("commit");
        write(
            "Cargo.lock",
            "version = 3\n[[package]]\nname = \"lockonly\"\n",
        );
        git(&d, &["commit", "-qam", "feature two"]).expect("commit");
        let big: String = (0..400)
            .map(|i| format!("big line {i} {}\n", "y".repeat(180)))
            .collect();
        write("big.txt", &big);
        git(&d, &["add", "big.txt"]).expect("add");
        git(&d, &["commit", "-qm", "feature three"]).expect("commit");
        git(
            &d,
            &[
                "merge",
                "-q",
                "--no-edit",
                "-m",
                "merge main into feature",
                "main",
            ],
        )
        .expect("merge");

        let rt = rt();
        let range = rt.block_on(ops::pr::pr_range(&d)).expect("the range");
        let input = rt
            .block_on(gather(
                &d,
                &range.base_branch,
                &range.head_branch,
                Some((&range.merge_base, &range.head_sha)),
            ))
            .expect("gather");
        let p = build_prompt(&input);
        // `PR_DRAFT_DUMP=1` prints the prompt (eyeballing).
        if std::env::var_os("PR_DRAFT_DUMP").is_some() {
            println!("== {} bytes\n{p}", p.len());
        }
        assert!(p.len() <= PROMPT_MAX, "{} bytes", p.len());
        assert!(p.contains("println!(\"retry three times\")"), "{p}");
        assert!(p.contains("+++ b/app.rs"), "{p}");
        assert!(!p.contains("lockonly"), "no lock file hunk: {p}");
        assert!(
            p.contains("- Cargo.lock (+2 -0, lock / generated file)"),
            "{p}"
        );
        assert!(
            p.contains("- big.txt (+400 -0, over the size budget)"),
            "{p}"
        );
        assert!(!p.contains("big line 0"), "{p}");
        assert!(
            !p.contains("only_on_main") && !p.contains("main two"),
            "{p}"
        );
        assert!(!p.contains("merge main into feature"), "{p}");
        assert!(p.contains("merging `feature` into `main`"), "{p}");
        // The review's commits and the prompt's are the same list.
        assert_eq!(input.commits, range.commits);
        assert_eq!(range.commits.len(), 3, "{:?}", range.commits);
        let listed: Vec<&str> = p
            .split("=== COMMIT SUBJECTS (context only, not the outline) ===\n")
            .nth(1)
            .unwrap()
            .lines()
            .collect();
        assert_eq!(listed, range.commits);
        // The commits come after the diff: context, not the outline.
        assert!(p.find("=== DIFF").unwrap() < p.find("=== COMMIT SUBJECTS").unwrap());
        let _ = std::fs::remove_dir_all(d);
    }
}
