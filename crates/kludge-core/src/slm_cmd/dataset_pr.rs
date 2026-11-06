//! `kludge slm dataset --set pr`: the GitHub-comments set
//! (docs/plans/local-model-v4.md, "GitHub comments" and "Where the PR data
//! comes from"). Two kinds per range of history, each built with the Git
//! tab's own builders, so training and eval see byte for byte what the tab
//! sends the `pr_comment` holder:
//!
//! - `pr_desc`: `pr_draft::build_prompt` over `pr_draft::gather(repo,
//!   "main", <head label>, (base, head))` (the review's range), with
//!   [`PR_DESCRIPTION_SYSTEM_PROMPT`];
//! - `pr_review`: `draft_prompt::pr_comment_user_prompt(<number>, <the
//!   range's diff>)` with [`PR_COMMENT_SYSTEM_PROMPT`] (the diff `gh pr
//!   diff` would give).
//!
//! Every prompt and target goes through `kludge_storage::mask_text` (7.0);
//! the builders already withhold a secret file's hunks.
//!
//! **Ranges.** Per repo (`--repo` / `--all`, as the commits set):
//! - *releases* (`--no-releases` turns them off): each pair of version tags
//!   `vPREV..vX`; the `pr_desc` target is `CHANGELOG.md`'s `## [X.Y.Z]`
//!   section at `vX`, masked ([`changelog_section`]);
//! - *commit ranges*: the first-parent history cut into consecutive
//!   segments of [`MIN_COMMITS`]..=[`MAX_COMMITS`] commits, seeded
//!   ([`cut_ranges`]); their targets are Opus gold (`--gold`).
//!
//! **Buckets** (`draft_prompt::size_bucket` over `change_size`: secret files
//! withheld, lockfile / min / map skipped): small (<= 150 lines), mid (<=
//! `[router.local] max_change_lines`), large. A large range is a routing
//! example (`large.jsonl`), never a train or eval item.
//!
//! **Held out:** per kind `--holdout` (20) small and as many mid ranges,
//! the newest first, taken round-robin across the repos (or the ranges of
//! `--eval-ranges <file>`); a train range sharing any commit with an eval
//! range is dropped, so no eval range overlaps a train one.
//!
//! **Catches** ([`find_catches`]): a later commit within the next
//! `--catch-releases` (3) releases whose subject says `fix` and whose
//! change touches lines the range wrote (`git blame` of the lines it
//! changes, at its parent) is recorded on the range's items as `{file,
//! commit, subject, function}`; `slm eval --set pr` scores a review that
//! names that file and a word of the subject (or the function) a catch.
//!
//! **Gold** (`--emit-prompts` / `--gold`): as the chat set; a gold answer
//! naming a file or identifier the range's diff and stat lack
//! (`pr_grounded`) is refused and logged.
//!
//! Output: `<slm dir>/data/<stamp>-pr/{train,valid}.jsonl` (mlx chat lines,
//! the targeted train items, 90 / 10 by a seeded hash), `eval.jsonl` (each
//! eval item with its range, bucket, catches and reference),
//! `eval-ranges.jsonl` (the eval ranges, `--eval-ranges`'s format - what
//! `docs/slm/pr-eval-ranges.jsonl` pins), `large.jsonl`, `manifest.json`;
//! 0700 / 0600.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use kludge_tab_git::draft_prompt::{
    PR_COMMENT_SYSTEM_PROMPT, PR_DESCRIPTION_SYSTEM_PROMPT, SizeBucket, change_size,
    pr_comment_user_prompt, pr_description_prompt, pr_gather, pr_grounded, size_bucket,
};
use sha2::{Digest, Sha256};

use super::{SlmEnv, git, private_dir, private_file};
use crate::cli_out::{Out, table};

/// `--holdout`'s default for this set: eval ranges per bucket and kind.
pub(crate) const EVAL_PER_BUCKET: usize = 20;
/// `--catch-releases`' default.
pub(crate) const CATCH_RELEASES: usize = 3;
/// The shortest commit range.
pub(crate) const MIN_COMMITS: usize = 3;
/// The longest commit range.
pub(crate) const MAX_COMMITS: usize = 15;
/// The base branch a range's description prompt names.
pub(crate) const BASE_LABEL: &str = "main";

fn seeded(seed: u64, s: &str) -> [u8; 32] {
    Sha256::digest(format!("{seed}:{s}").as_bytes()).into()
}

// ------------------------------------------------------- pure helpers

/// `v7.1.0` -> (7, 1, 0); any other tag `None`.
pub(crate) fn tag_version(tag: &str) -> Option<(u64, u64, u64)> {
    let v = tag.strip_prefix('v')?;
    let mut it = v.split('.');
    let x = it.next()?.parse().ok()?;
    let y = it.next()?.parse().ok()?;
    let z = it.next()?.parse().ok()?;
    it.next().is_none().then_some((x, y, z))
}

/// The version tags of `tags` in version order, as consecutive pairs
/// `(vPREV, vX)`.
pub(crate) fn release_pairs(tags: &[String]) -> Vec<(String, String)> {
    let mut v: Vec<(&String, (u64, u64, u64))> = tags
        .iter()
        .filter_map(|t| tag_version(t.trim()).map(|n| (t, n)))
        .collect();
    v.sort_by_key(|(_, n)| *n);
    v.windows(2)
        .map(|w| (w[0].0.trim().to_string(), w[1].0.trim().to_string()))
        .collect()
}

/// `CHANGELOG.md`'s section for `version` (`X.Y.Z`): the lines under its
/// `## [X.Y.Z]` heading up to the next `## ` heading, trimmed; `None`
/// when there is none or it is empty.
pub(crate) fn changelog_section(text: &str, version: &str) -> Option<String> {
    let want = format!("## [{version}]");
    let mut out: Vec<&str> = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if l.starts_with("## ") {
            if inside {
                break;
            }
            inside = l.starts_with(&want);
            continue;
        }
        if inside {
            out.push(l);
        }
    }
    let s = out.join("\n").trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// `commits` (oldest first) cut into consecutive `[start, end]` segments
/// of [`MIN_COMMITS`]..=[`MAX_COMMITS`] commits (lengths seeded per
/// `salt`); a tail shorter than [`MIN_COMMITS`] is left out.
pub(crate) fn cut_ranges(n: usize, seed: u64, salt: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    let span = (MAX_COMMITS - MIN_COMMITS + 1) as u8;
    while i < n {
        let len = MIN_COMMITS + (seeded(seed, &format!("cut:{salt}:{i}"))[0] % span) as usize;
        if i + MIN_COMMITS > n {
            break;
        }
        let end = (i + len).min(n) - 1;
        out.push((i, end));
        i = end + 1;
    }
    out
}

/// One hunk of a `-U0` diff on its old side: the file and the lines it
/// changes there (`len` 0: a pure insertion), and the function git's hunk
/// header names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OldHunk {
    pub file: String,
    pub start: usize,
    pub len: usize,
    pub function: Option<String>,
}

/// The old-side hunks of a unified diff.
pub(crate) fn old_hunks(diff: &str) -> Vec<OldHunk> {
    let mut out = Vec::new();
    let mut file: Option<String> = None;
    for l in diff.lines() {
        if l.starts_with("diff --git ") {
            file = None;
        } else if let Some(p) = l.strip_prefix("--- ") {
            file = p.strip_prefix("a/").map(str::to_string);
        } else if let Some(rest) = l.strip_prefix("@@ -") {
            let Some(f) = &file else { continue };
            let range = rest.split_whitespace().next().unwrap_or("");
            let (start, len) = match range.split_once(',') {
                Some((s, n)) => (s.parse().unwrap_or(0), n.parse().unwrap_or(0)),
                None => (range.parse().unwrap_or(0), 1),
            };
            let ctx = rest.split_once("@@").map(|x| x.1.trim()).unwrap_or("");
            out.push(OldHunk {
                file: f.clone(),
                start,
                len,
                function: hunk_function(ctx),
            });
        }
    }
    out
}

/// The function or type a hunk header's context names: the identifier
/// before its first `(`, else the one after `fn` / `def` / `class` /
/// `struct` / `impl` / `function` / `func`.
pub(crate) fn hunk_function(ctx: &str) -> Option<String> {
    let ident = |s: &str| -> Option<String> {
        let t: String = s
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        (t.len() >= 2 && t.starts_with(|c: char| c.is_alphabetic() || c == '_')).then_some(t)
    };
    if let Some(i) = ctx.find('(') {
        if let Some(t) = ident(ctx[..i].trim_end()) {
            return Some(t);
        }
    }
    let words: Vec<&str> = ctx.split_whitespace().collect();
    for (k, w) in words.iter().enumerate() {
        if matches!(
            *w,
            "fn" | "def" | "class" | "struct" | "impl" | "function" | "func" | "enum" | "trait"
        ) {
            if let Some(n) = words.get(k + 1) {
                let n: String = n
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if n.len() >= 2 {
                    return Some(n);
                }
            }
        }
    }
    None
}

/// A later fix that points at a range: its file, the fix commit, its
/// subject and the function its hunk names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Catch {
    pub file: String,
    pub commit: String,
    pub subject: String,
    pub function: Option<String>,
}

const SUBJECT_STOP: &[&str] = &[
    "fix", "fixes", "fixed", "fixing", "bugfix", "hotfix", "with", "from", "that", "this", "when",
    "into", "than", "then", "they", "them", "were", "have", "been", "does", "dont", "only", "also",
    "more", "less", "after", "before", "again", "still", "every", "never", "about", "release",
    "small",
];

/// The subject's words a catch may match: four letters or more, not a
/// stop word, lower case.
pub(crate) fn subject_words(subject: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in subject.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let w = w.to_lowercase();
        if w.chars().count() >= 4 && !SUBJECT_STOP.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Whether `review` catches `c`: it names the file (its path or its file
/// name, a whole word) and a word of the fix's subject or the function the
/// fix touched.
pub(crate) fn review_catches(review: &str, c: &Catch) -> bool {
    use kludge_tab_git::grounding::has_whole;
    let name = c.file.rsplit('/').next().unwrap_or(&c.file);
    if !(has_whole(review, &c.file) || has_whole(review, name)) {
        return false;
    }
    let low = review.to_lowercase();
    subject_words(&c.subject).iter().any(|w| has_whole(&low, w))
        || c.function.as_deref().is_some_and(|f| has_whole(review, f))
}

// ------------------------------------------------------------- ranges

/// Where a range came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Origin {
    Release { prev: String, tag: String },
    Commits { n: usize },
}

impl Origin {
    fn json(&self) -> serde_json::Value {
        match self {
            Self::Release { prev, tag } => {
                serde_json::json!({"type": "release", "prev": prev, "tag": tag})
            }
            Self::Commits { n } => serde_json::json!({"type": "commits", "n": n}),
        }
    }

    fn from_json(v: &serde_json::Value) -> Option<Self> {
        match v["type"].as_str()? {
            "release" => Some(Self::Release {
                prev: v["prev"].as_str()?.to_string(),
                tag: v["tag"].as_str()?.to_string(),
            }),
            "commits" => Some(Self::Commits {
                n: v["n"].as_u64()? as usize,
            }),
            _ => None,
        }
    }
}

/// One range of a repo's history: `base..head`.
#[derive(Debug, Clone)]
pub(crate) struct Range {
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub origin: Origin,
    /// `git rev-list base..head`.
    pub commits: Vec<String>,
    /// The head commit's time.
    pub time: i64,
}

impl Range {
    /// The repo's directory name.
    pub(crate) fn repo_name(&self) -> String {
        self.repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The branch the description prompt merges: `release/vX` or
    /// `topic/<head>`.
    pub(crate) fn head_label(&self) -> String {
        match &self.origin {
            Origin::Release { tag, .. } => format!("release/{tag}"),
            Origin::Commits { .. } => format!("topic/{}", &self.head[..self.head.len().min(7)]),
        }
    }

    /// The range's key: `<repo>:<base10>..<head10>`.
    pub(crate) fn key(&self) -> String {
        format!(
            "{}:{}..{}",
            self.repo_name(),
            &self.base[..self.base.len().min(10)],
            &self.head[..self.head.len().min(10)]
        )
    }

    /// The PR number the review prompt names: seeded by the key, 1..=999.
    pub(crate) fn number(&self) -> u64 {
        let h = seeded(0, &self.key());
        1 + (u16::from_be_bytes([h[0], h[1]]) as u64 % 999)
    }

    /// `eval-ranges.jsonl`'s line.
    pub(crate) fn range_json(&self) -> serde_json::Value {
        serde_json::json!({
            "repo": self.repo_name(),
            "repo_path": self.repo.display().to_string(),
            "base": self.base,
            "head": self.head,
            "origin": self.origin.json(),
        })
    }
}

fn rev_list(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    Ok(git(repo, &["rev-list", &format!("{base}..{head}")])?
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

fn commit_time(repo: &Path, rev: &str) -> i64 {
    git(repo, &["log", "-1", "--format=%ct", rev])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

fn rev_parse(repo: &Path, rev: &str) -> Result<String, String> {
    Ok(git(repo, &["rev-parse", &format!("{rev}^{{commit}}")])?
        .trim()
        .to_string())
}

/// The version tags of `repo`, in version order: (tag, commit, time).
pub(crate) fn version_tags(repo: &Path) -> Result<Vec<(String, String, i64)>, String> {
    let tags: Vec<String> = git(repo, &["tag", "--list", "v*"])?
        .lines()
        .map(str::to_string)
        .collect();
    let mut v: Vec<(String, (u64, u64, u64))> = tags
        .into_iter()
        .filter_map(|t| tag_version(t.trim()).map(|n| (t.trim().to_string(), n)))
        .collect();
    v.sort_by_key(|(_, n)| *n);
    let mut out = Vec::new();
    for (t, _) in v {
        let c = rev_parse(repo, &t)?;
        let time = commit_time(repo, &c);
        out.push((t, c, time));
    }
    Ok(out)
}

/// The release ranges of `repo`: one per consecutive pair of version tags.
pub(crate) fn release_ranges(repo: &Path) -> Result<Vec<Range>, String> {
    let tags: Vec<String> = version_tags(repo)?.into_iter().map(|t| t.0).collect();
    let mut out = Vec::new();
    for (prev, tag) in release_pairs(&tags) {
        let base = rev_parse(repo, &prev)?;
        let head = rev_parse(repo, &tag)?;
        let commits = rev_list(repo, &base, &head)?;
        if commits.is_empty() {
            continue;
        }
        out.push(Range {
            repo: repo.to_path_buf(),
            time: commit_time(repo, &head),
            base,
            head,
            origin: Origin::Release { prev, tag },
            commits,
        });
    }
    Ok(out)
}

/// The commit ranges of `repo`: its first-parent history cut by
/// [`cut_ranges`] (a segment starts after a commit with a parent).
pub(crate) fn commit_ranges(repo: &Path, seed: u64) -> Result<Vec<Range>, String> {
    let log = git(
        repo,
        &[
            "log",
            "--reverse",
            "--first-parent",
            "--format=%H%x1f%P%x1f%ct",
            "HEAD",
        ],
    )?;
    let rows: Vec<(String, Option<String>, i64)> = log
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\x1f');
            let h = f.next()?.trim().to_string();
            let p = f.next()?.split_whitespace().next().map(str::to_string);
            let t = f.next()?.trim().parse().unwrap_or(0);
            (!h.is_empty()).then_some((h, p, t))
        })
        .collect();
    // Commits with a parent only: the root has no diff to cut.
    let rows: Vec<&(String, Option<String>, i64)> = rows.iter().filter(|r| r.1.is_some()).collect();
    let salt = repo.display().to_string();
    let mut out = Vec::new();
    for (a, b) in cut_ranges(rows.len(), seed, &salt) {
        let base = rows[a].1.clone().unwrap_or_default();
        let head = rows[b].0.clone();
        let commits = rev_list(repo, &base, &head)?;
        out.push(Range {
            repo: repo.to_path_buf(),
            base,
            head,
            origin: Origin::Commits { n: b - a + 1 },
            commits,
            time: rows[b].2,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------ catches

/// A fix commit and what it touched: per old-side hunk, the file, the
/// function and the commits that wrote those lines.
#[derive(Debug, Clone)]
pub(crate) struct Fix {
    pub commit: String,
    pub subject: String,
    pub time: i64,
    pub touched: Vec<(String, Option<String>, HashSet<String>)>,
}

/// Whether a subject says it fixes something (`fix` anywhere, any case).
pub(crate) fn is_fix_subject(subject: &str) -> bool {
    subject.to_lowercase().contains("fix")
}

/// The commits `git blame --porcelain` names for its lines.
pub(crate) fn blame_commits(porcelain: &str) -> HashSet<String> {
    porcelain
        .lines()
        .filter_map(|l| {
            let h = l.split_whitespace().next()?;
            (h.len() == 40
                && h.bytes().all(|b| b.is_ascii_hexdigit())
                && l.split_whitespace().count() >= 3)
                .then(|| h.to_string())
        })
        .collect()
}

/// Every fix commit of `repo` (non-merge, a subject with `fix`), with the
/// commits that wrote the lines it changes.
pub(crate) fn fixes(repo: &Path) -> Result<Vec<Fix>, String> {
    let log = git(
        repo,
        &["log", "--no-merges", "--format=%H%x1f%P%x1f%ct%x1f%s"],
    )?;
    let mut out = Vec::new();
    for l in log.lines() {
        let f: Vec<&str> = l.splitn(4, '\x1f').collect();
        if f.len() < 4 || f[1].split_whitespace().count() != 1 || !is_fix_subject(f[3]) {
            continue;
        }
        let (c, parent) = (f[0].trim(), f[1].trim());
        let diff = git(
            repo,
            &["diff", "-U0", "--no-color", "--no-ext-diff", parent, c],
        )?;
        let mut touched: Vec<(String, Option<String>, HashSet<String>)> = Vec::new();
        for h in old_hunks(&diff) {
            if h.len == 0
                || kludge_storage::is_secret_path(&h.file)
                || kludge_tab_git::draft_prompt::is_lockfile(&h.file)
            {
                continue;
            }
            let span = format!("{},+{}", h.start, h.len);
            let Ok(p) = git(
                repo,
                &["blame", "--porcelain", "-L", &span, parent, "--", &h.file],
            ) else {
                continue;
            };
            touched.push((h.file, h.function, blame_commits(&p)));
        }
        if !touched.is_empty() {
            out.push(Fix {
                commit: c.to_string(),
                subject: f[3].trim().to_string(),
                time: f[2].trim().parse().unwrap_or(0),
                touched,
            });
        }
    }
    Ok(out)
}

/// The catches of `range`: the fixes after its head and before the end of
/// its window (the `n`-th release tag after the head; fewer tags: no end)
/// that change lines one of its commits wrote. `tag_times`: the repo's
/// version tags' commit times, in order.
pub(crate) fn find_catches(
    range: &Range,
    fixes: &[Fix],
    tag_times: &[i64],
    n: usize,
) -> Vec<Catch> {
    let mut after: Vec<i64> = tag_times
        .iter()
        .copied()
        .filter(|t| *t > range.time)
        .collect();
    after.sort();
    let end = (n > 0).then(|| after.get(n - 1).copied()).flatten();
    let own: HashSet<&str> = range.commits.iter().map(String::as_str).collect();
    let mut out: Vec<Catch> = Vec::new();
    for f in fixes {
        if f.time <= range.time
            || end.is_some_and(|e| f.time > e)
            || own.contains(f.commit.as_str())
        {
            continue;
        }
        for (file, function, by) in &f.touched {
            if by.iter().any(|c| own.contains(c.as_str())) {
                let c = Catch {
                    file: file.clone(),
                    commit: f.commit[..f.commit.len().min(12)].to_string(),
                    subject: f.subject.clone(),
                    function: function.clone(),
                };
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    }
    out
}

// -------------------------------------------------------------- items

/// One PR item: a range drafted one way.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub id: String,
    /// `pr_desc` / `pr_review`.
    pub kind: &'static str,
    pub range: Range,
    pub system: &'static str,
    /// The user prompt, masked.
    pub prompt: String,
    /// The changed lines and their bucket.
    pub lines: usize,
    pub bucket: SizeBucket,
    /// The target and where it came from (`changelog` / `gold`).
    pub target: Option<(String, &'static str)>,
    pub catches: Vec<Catch>,
    /// The diff (secret files withheld) and stat a draft is grounded in.
    pub diff: String,
    pub stat: String,
}

/// The two items of `range` (`None`: an empty diff), built with the Git
/// tab's own builders over `pr_gather`'s input.
pub(crate) fn items_of(
    rt: &tokio::runtime::Handle,
    range: &Range,
    max_change_lines: usize,
) -> Result<Option<[Item; 2]>, String> {
    let head_label = range.head_label();
    let input = rt.block_on(pr_gather(
        &range.repo,
        BASE_LABEL,
        &head_label,
        Some((range.base.as_str(), range.head.as_str())),
    ))?;
    if input.diff.trim().is_empty() {
        return Ok(None);
    }
    let desc = pr_description_prompt(&input);
    let Ok(review) = pr_comment_user_prompt(range.number(), &input.diff) else {
        return Ok(None);
    };
    let lines = change_size(&input.diff).lines;
    let bucket = size_bucket(lines, max_change_lines);
    let mask = |s: &str| kludge_storage::mask_text(s).0;
    let target = match &range.origin {
        Origin::Release { tag, .. } => git(&range.repo, &["show", &format!("{tag}:CHANGELOG.md")])
            .ok()
            .and_then(|t| changelog_section(&t, tag.trim_start_matches('v')))
            .map(|s| (mask(&s), "changelog")),
        Origin::Commits { .. } => None,
    };
    let diff = kludge_tab_git::draft_prompt::withhold_secret_files(&input.diff).into_owned();
    let make = |kind: &'static str,
                system: &'static str,
                prompt: String,
                target: Option<(String, &'static str)>| Item {
        id: format!("{kind}:{}", range.key()),
        kind,
        range: range.clone(),
        system,
        prompt: mask(&prompt),
        lines,
        bucket,
        target,
        catches: Vec::new(),
        diff: diff.clone(),
        stat: input.stat.clone(),
    };
    Ok(Some([
        make("pr_desc", PR_DESCRIPTION_SYSTEM_PROMPT, desc, target),
        make("pr_review", PR_COMMENT_SYSTEM_PROMPT, review, None),
    ]))
}

/// The eval ranges: per bucket (small, mid) up to `per_bucket`, newest
/// first, round-robin across the repos, none sharing a commit with
/// another.
pub(crate) fn choose_eval(ranges: &[(Range, SizeBucket)], per_bucket: usize) -> Vec<usize> {
    let mut by_repo: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, (r, b)) in ranges.iter().enumerate() {
        if *b != SizeBucket::Large {
            by_repo
                .entry(r.repo.display().to_string())
                .or_default()
                .push(i);
        }
    }
    for v in by_repo.values_mut() {
        v.sort_by(|&a, &b| {
            ranges[b]
                .0
                .time
                .cmp(&ranges[a].0.time)
                .then(ranges[a].0.head.cmp(&ranges[b].0.head))
        });
    }
    let mut chosen: Vec<usize> = Vec::new();
    let mut taken: HashSet<&str> = HashSet::new();
    let mut count: HashMap<SizeBucket, usize> = HashMap::new();
    let mut cursors: Vec<(String, usize)> = by_repo.keys().map(|k| (k.clone(), 0)).collect();
    loop {
        let mut moved = false;
        for (repo, at) in cursors.iter_mut() {
            let list = &by_repo[repo];
            while *at < list.len() {
                let i = list[*at];
                *at += 1;
                let (r, b) = &ranges[i];
                if count.get(b).copied().unwrap_or(0) >= per_bucket {
                    continue;
                }
                if r.commits.iter().any(|c| taken.contains(c.as_str())) {
                    continue;
                }
                taken.extend(r.commits.iter().map(String::as_str));
                *count.entry(*b).or_default() += 1;
                chosen.push(i);
                moved = true;
                break;
            }
        }
        let full = [SizeBucket::Small, SizeBucket::Mid]
            .iter()
            .all(|b| count.get(b).copied().unwrap_or(0) >= per_bucket);
        if !moved || full {
            break;
        }
    }
    chosen
}

/// An `eval-ranges.jsonl` file's ranges, rebuilt from git.
pub(crate) fn read_ranges(text: &str, file: &str) -> Result<Vec<Range>, String> {
    let mut out = Vec::new();
    for (n, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(l).map_err(|e| format!("{file}:{}: {e}", n + 1))?;
        let (Some(repo), Some(base), Some(head)) = (
            v["repo_path"].as_str(),
            v["base"].as_str(),
            v["head"].as_str(),
        ) else {
            return Err(format!(
                "{file}:{}: a range line needs repo_path, base and head",
                n + 1
            ));
        };
        let origin = Origin::from_json(&v["origin"])
            .ok_or_else(|| format!("{file}:{}: a bad `origin`", n + 1))?;
        let repo = PathBuf::from(repo);
        let commits = rev_list(&repo, base, head).map_err(|e| format!("{file}:{}: {e}", n + 1))?;
        out.push(Range {
            time: commit_time(&repo, head),
            repo,
            base: base.to_string(),
            head: head.to_string(),
            origin,
            commits,
        });
    }
    Ok(out)
}

/// One mlx-lm chat line of a targeted item.
pub(crate) fn line(it: &Item, target: &str) -> String {
    serde_json::json!({
        "messages": [
            {"role": "system", "content": it.system},
            {"role": "user", "content": it.prompt},
            {"role": "assistant", "content": target},
        ]
    })
    .to_string()
}

/// One `eval.jsonl` line: the item, its range and what grades it.
pub(crate) fn eval_line(it: &Item) -> String {
    serde_json::json!({
        "id": it.id,
        "kind": it.kind,
        "range": it.range.range_json(),
        "number": it.range.number(),
        "bucket": it.bucket.word(),
        "lines": it.lines,
        "catches": it.catches,
        "reference": it.target.as_ref().map(|t| &t.0),
        "reference_from": it.target.as_ref().map(|t| t.1),
        "messages": [
            {"role": "system", "content": it.system},
            {"role": "user", "content": it.prompt},
        ],
    })
    .to_string()
}

/// One `--emit-prompts` line.
fn prompt_line(it: &Item, set: &str) -> String {
    serde_json::json!({
        "id": it.id,
        "kind": it.kind,
        "set": set,
        "bucket": it.bucket.word(),
        "lines": it.lines,
        "range": it.range.range_json(),
        "system": it.system,
        "user": it.prompt,
        "reference": it.target.as_ref().map(|t| &t.0),
    })
    .to_string()
}

pub(super) fn exec(env: &SlmEnv, a: &super::DatasetArgs, json: bool) -> Out {
    let started = std::time::Instant::now();
    let fail = |e: String| Out::failure(format!("slm dataset --set pr: {e}"));
    let mut repos = a.repos.clone();
    if a.all {
        repos.extend(super::dataset::configured_repos(&env.config.git.repos));
    }
    if repos.is_empty() {
        return fail("no repos (`[git] repos` lists none)".into());
    }
    let max_lines = env.config.router.local.max_change_lines;
    let gold = match &a.gold {
        None => HashMap::new(),
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => match super::dataset_chat::parse_gold(&t, &p.display().to_string()) {
                Ok(g) => g,
                Err(e) => return fail(e),
            },
            Err(e) => return fail(format!("{}: {e}", p.display())),
        },
    };
    // Every range of every repo, with its bucket and catches.
    let mut ranges: Vec<Range> = Vec::new();
    let mut fix_index: HashMap<PathBuf, (Vec<Fix>, Vec<i64>)> = HashMap::new();
    for repo in &repos {
        if a.from_releases {
            match release_ranges(repo) {
                Ok(r) => ranges.extend(r),
                Err(e) => return fail(e),
            }
        }
        match commit_ranges(repo, a.seed) {
            Ok(r) => ranges.extend(r),
            Err(e) => return fail(e),
        }
        let f = match fixes(repo) {
            Ok(f) => f,
            Err(e) => return fail(e),
        };
        let times = match version_tags(repo) {
            Ok(t) => t.into_iter().map(|t| t.2).collect(),
            Err(e) => return fail(e),
        };
        fix_index.insert(repo.clone(), (f, times));
    }
    let pinned = match &a.eval_ranges {
        None => None,
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => match read_ranges(&t, &p.display().to_string()) {
                Ok(r) => Some(r),
                Err(e) => return fail(e),
            },
            Err(e) => return fail(format!("{}: {e}", p.display())),
        },
    };
    // Build the items (both kinds) for the eval ranges and the rest.
    let mut built: Vec<(Range, [Item; 2])> = Vec::new();
    let mut empty = 0usize;
    let all_ranges: Vec<Range> = match &pinned {
        Some(p) => p.iter().cloned().chain(ranges.iter().cloned()).collect(),
        None => ranges.clone(),
    };
    let mut seen_keys: HashSet<String> = HashSet::new();
    for r in all_ranges {
        if !seen_keys.insert(r.key()) {
            continue;
        }
        match items_of(&env.rt, &r, max_lines) {
            Ok(Some(mut items)) => {
                if let Some((f, times)) = fix_index.get(&r.repo) {
                    let c = find_catches(&r, f, times, a.catch_releases);
                    for it in items.iter_mut() {
                        it.catches = c.clone();
                    }
                }
                built.push((r, items));
            }
            Ok(None) => empty += 1,
            Err(e) => return fail(e),
        }
    }
    let buckets: Vec<(Range, SizeBucket)> = built
        .iter()
        .map(|(r, i)| (r.clone(), i[0].bucket))
        .collect();
    let eval_idx: Vec<usize> = match &pinned {
        Some(p) => {
            let keys: HashSet<String> = p.iter().map(Range::key).collect();
            (0..built.len())
                .filter(|&i| keys.contains(&built[i].0.key()))
                .collect()
        }
        None => choose_eval(&buckets, a.holdout),
    };
    let eval_set: HashSet<usize> = eval_idx.iter().copied().collect();
    let eval_commits: HashSet<&str> = eval_idx
        .iter()
        .flat_map(|&i| built[i].0.commits.iter().map(String::as_str))
        .collect();
    let mut eval_items: Vec<&Item> = Vec::new();
    let mut train_items: Vec<Item> = Vec::new();
    let mut large: Vec<&Range> = Vec::new();
    let mut large_lines: Vec<usize> = Vec::new();
    let mut overlap_dropped = 0usize;
    for (i, (r, items)) in built.iter().enumerate() {
        if eval_set.contains(&i) {
            eval_items.extend(items.iter());
        } else if items[0].bucket == SizeBucket::Large {
            large.push(r);
            large_lines.push(items[0].lines);
        } else if r.commits.iter().any(|c| eval_commits.contains(c.as_str())) {
            overlap_dropped += 1;
        } else {
            train_items.extend(items.iter().cloned());
        }
    }
    let out = env.dir.join("data").join(format!("{}-pr", env.stamp));
    if let Err(e) = private_dir(&out) {
        return fail(format!("{}: {e}", out.display()));
    }
    let mut notes: Vec<String> = Vec::new();
    if let Some(p) = &a.emit_prompts {
        let mut s = String::new();
        for it in &train_items {
            s.push_str(&prompt_line(it, "train"));
            s.push('\n');
        }
        for it in &eval_items {
            s.push_str(&prompt_line(it, "eval"));
            s.push('\n');
        }
        if let Err(e) = private_file(p, &s) {
            return fail(format!("{}: {e}", p.display()));
        }
        notes.push(format!(
            "slm dataset: {} prompts written to {}",
            train_items.len() + eval_items.len(),
            p.display()
        ));
    }
    // Gold fills (or replaces) the train targets; an ungrounded one is
    // refused.
    let mut gold_applied = 0usize;
    let mut gold_refused: Vec<serde_json::Value> = Vec::new();
    for it in train_items.iter_mut() {
        if let Some(g) = gold.get(&it.id) {
            let bad = pr_grounded(g, &it.diff, &it.stat);
            if bad.is_empty() {
                it.target = Some((kludge_storage::mask_text(g.trim()).0, "gold"));
                gold_applied += 1;
            } else {
                notes.push(format!(
                    "slm dataset: gold {} refused: names {} - not in the diff",
                    it.id,
                    bad.join(", ")
                ));
                gold_refused.push(serde_json::json!({"id": it.id, "refs": bad}));
            }
        }
    }
    let ids: HashSet<&str> = train_items
        .iter()
        .map(|i| i.id.as_str())
        .chain(eval_items.iter().map(|i| i.id.as_str()))
        .collect();
    let gold_unmatched = gold.keys().filter(|k| !ids.contains(k.as_str())).count();
    let targeted: Vec<&Item> = train_items.iter().filter(|i| i.target.is_some()).collect();
    let mut keyed: Vec<([u8; 32], &Item)> = targeted
        .iter()
        .map(|i| (seeded(a.seed, &format!("split:{}", i.id)), *i))
        .collect();
    keyed.sort_by(|x, y| x.0.cmp(&y.0));
    let n_valid = if keyed.len() >= 2 {
        (keyed.len() / 10).max(1)
    } else {
        0
    };
    let (valid, train) = keyed.split_at(n_valid);
    let mut eval_ranges_text = String::new();
    let mut seen_eval: HashSet<String> = HashSet::new();
    for it in &eval_items {
        if seen_eval.insert(it.range.key()) {
            let mut v = it.range.range_json();
            v["bucket"] = it.bucket.word().into();
            v["lines"] = it.lines.into();
            eval_ranges_text.push_str(&v.to_string());
            eval_ranges_text.push('\n');
        }
    }
    let lines_of = |part: &[([u8; 32], &Item)]| {
        let mut s = String::new();
        for (_, it) in part {
            s.push_str(&line(
                it,
                &it.target.as_ref().map(|t| t.0.clone()).unwrap_or_default(),
            ));
            s.push('\n');
        }
        s
    };
    let mut eval_text = String::new();
    for it in &eval_items {
        eval_text.push_str(&eval_line(it));
        eval_text.push('\n');
    }
    let mut large_text = String::new();
    for (r, n) in large.iter().zip(&large_lines) {
        let mut v = r.range_json();
        v["lines"] = (*n).into();
        v["bucket"] = "large".into();
        large_text.push_str(&v.to_string());
        large_text.push('\n');
    }
    for (name, text) in [
        ("train.jsonl", lines_of(train)),
        ("valid.jsonl", lines_of(valid)),
        ("eval.jsonl", eval_text),
        ("eval-ranges.jsonl", eval_ranges_text),
        ("large.jsonl", large_text),
    ] {
        if let Err(e) = private_file(&out.join(name), &text) {
            return fail(format!("{name}: {e}"));
        }
    }
    let count = |items: &[&Item], kind: &str, b: SizeBucket| {
        items
            .iter()
            .filter(|i| i.kind == kind && i.bucket == b)
            .count()
    };
    let train_refs: Vec<&Item> = train_items.iter().collect();
    let mut per = serde_json::Map::new();
    for kind in ["pr_desc", "pr_review"] {
        per.insert(
            kind.into(),
            serde_json::json!({
                "eval_small": count(&eval_items, kind, SizeBucket::Small),
                "eval_mid": count(&eval_items, kind, SizeBucket::Mid),
                "train_small": count(&train_refs, kind, SizeBucket::Small),
                "train_mid": count(&train_refs, kind, SizeBucket::Mid),
                "train_targeted": targeted.iter().filter(|i| i.kind == kind).count(),
            }),
        );
    }
    let changelog_targets = targeted
        .iter()
        .filter(|i| i.target.as_ref().is_some_and(|t| t.1 == "changelog"))
        .count();
    let changelog_ungrounded = targeted
        .iter()
        .filter(|i| {
            i.target.as_ref().is_some_and(|t| {
                t.1 == "changelog" && !pr_grounded(&t.0, &i.diff, &i.stat).is_empty()
            })
        })
        .count();
    let with_catches = eval_items
        .iter()
        .filter(|i| i.kind == "pr_review" && !i.catches.is_empty())
        .count();
    let manifest = serde_json::json!({
        "set": "pr",
        "repos": repos.iter().map(|r| r.display().to_string()).collect::<Vec<_>>(),
        "seed": a.seed,
        "from_releases": a.from_releases,
        "ranges": built.len(),
        "empty_ranges": empty,
        "eval_ranges": seen_eval.len(),
        "eval_pinned": a.eval_ranges.as_ref().map(|p| p.display().to_string()),
        "eval_per_bucket": a.holdout,
        "eval_review_items_with_catches": with_catches,
        "large_ranges": large.len(),
        "train_dropped_overlapping_eval": overlap_dropped,
        "kinds": per,
        "train": train.len(),
        "valid": valid.len(),
        "train_untargeted": train_items.len() - targeted.len(),
        "changelog_targets": changelog_targets,
        "changelog_targets_ungrounded": changelog_ungrounded,
        "gold": {
            "file": a.gold.as_ref().map(|p| p.display().to_string()),
            "applied": gold_applied,
            "refused": gold_refused,
            "unmatched": gold_unmatched,
        },
        "max_change_lines": max_lines,
        "catch_releases": a.catch_releases,
        "emit_prompts": a.emit_prompts.as_ref().map(|p| p.display().to_string()),
        "system_prompt_sha256": {
            "pr_desc": format!("{:x}", Sha256::digest(PR_DESCRIPTION_SYSTEM_PROMPT.as_bytes())),
            "pr_review": format!("{:x}", Sha256::digest(PR_COMMENT_SYSTEM_PROMPT.as_bytes())),
        },
    });
    if let Err(e) = private_file(
        &out.join("manifest.json"),
        &serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    ) {
        return fail(format!("manifest.json: {e}"));
    }
    let k = |kind: &str, f: &str| manifest["kinds"][kind][f].to_string();
    let rows = vec![
        vec![
            "ranges (empty, large)".to_string(),
            format!("{} ({empty}, {})", built.len(), large.len()),
        ],
        vec![
            "eval pr_desc small / mid".to_string(),
            format!(
                "{} / {}",
                k("pr_desc", "eval_small"),
                k("pr_desc", "eval_mid")
            ),
        ],
        vec![
            "eval pr_review small / mid".to_string(),
            format!(
                "{} / {}",
                k("pr_review", "eval_small"),
                k("pr_review", "eval_mid")
            ),
        ],
        vec![
            "eval reviews with catches".to_string(),
            with_catches.to_string(),
        ],
        vec![
            "train items (targeted)".to_string(),
            format!("{} ({})", train_items.len(), targeted.len()),
        ],
        vec![
            "train / valid lines".to_string(),
            format!("{} / {}", train.len(), valid.len()),
        ],
        vec![
            "changelog targets (ungrounded)".to_string(),
            format!("{changelog_targets} ({changelog_ungrounded})"),
        ],
        vec![
            "gold: applied / refused / unmatched".to_string(),
            format!("{gold_applied} / {} / {gold_unmatched}", gold_refused.len()),
        ],
        vec![
            "dropped: train overlapping eval".to_string(),
            overlap_dropped.to_string(),
        ],
        vec![
            "took".to_string(),
            format!("{:.1} s", started.elapsed().as_secs_f64()),
        ],
        vec!["written".to_string(), out.display().to_string()],
    ];
    let mut value = manifest;
    value["path"] = out.display().to_string().into();
    let mut o = Out::data(json, value, table(&rows));
    for n in notes {
        o = o.note(n);
    }
    o
}
