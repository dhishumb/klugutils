//! The draft prompts, as one public module: the Git tab and `kludge slm`
//! (dataset, eval, bench) build them through the same functions, so what
//! a model is trained and measured on is byte-for-byte what the tab sends
//! (golden-tested in `draft_prompt_tests.rs` against the builders as they
//! were before the move).
//!
//! - Commit: [`COMMIT_SYSTEM_PROMPT`] and [`commit_user_prompt`]`(stat,
//!   diff, budget)`. [`DiffBudget::COPILOT`] is the tab's prompt as it
//!   always was (50 lines a file, 800 in all); [`DiffBudget::local`]
//!   collapses repeated hunks ([`collapse_repeated_hunks`]) and caps the
//!   diff at `[router.local] commit_budget` lines.
//! - PR description: [`PR_DESCRIPTION_SYSTEM_PROMPT`] and
//!   [`pr_description_prompt`] (`pr_draft::build_prompt`).
//! - PR review comment / approval: [`PR_COMMENT_SYSTEM_PROMPT`],
//!   [`pr_comment_user_prompt`], [`PR_APPROVE_SYSTEM_PROMPT`].
//! - Size routing: [`change_size`] (secret files withheld, identical
//!   hunks counted once, lockfiles, generated and binary files left out),
//!   [`size_bucket`] and [`local_skip_reason`] (`[router.local]
//!   max_change_lines`).
//! - PR draft grounding: [`pr_grounded`] (`crate::grounding`).
//! - [`draft_once`]: one draft through an agent, the text collected -
//!   the tab's own agent path (`try_primary_agent`).

use std::collections::HashMap;

use kludge_config::{AgentConfig, LocalLlmConfig};
use kludge_tab_api::SessionCtx;

pub use crate::grounding::{pr_grounded, pr_refs};
pub use crate::pr_draft::{DraftInput, build_prompt as pr_description_prompt, gather as pr_gather, skipped_reason};

/// System prompt used for *every* commit-message draft, regardless of
/// which agent the router picked. Ollama agents see this as a proper
/// `system` role message; ACP agents see it prefixed with `[system]`
/// in front of the user prompt (see `acp::run_acp_loop`).
pub const COMMIT_SYSTEM_PROMPT: &str =
    "You write git commit messages. Output ONLY the commit \
     message itself - nothing else. Never write \"Here is\", \
     \"Below is\", \"The body could be\", \"Subject:\", \
     \"Body:\", or any explanation about what you're \
     writing. Never wrap the message in backticks or code \
     fences. Never use markdown. Never quote the diff back.\n\n\
     Format exactly:\n\
     - Line 1: subject <=72 chars, imperative mood, \
     lowercase first word unless a proper noun, no trailing period.\n\
     - Line 2: blank.\n\
     - Line 3+: body wrapping at 72 columns, explaining *what* \
     changed and *why*.\n\n\
     WHEN TO INCLUDE A BODY:\n\
     - If more than ONE file changed, you MUST include a body.\n\
     - If a new feature or non-trivial behaviour change \
     landed, you MUST include a body.\n\
     - The body should summarise the change as a short \
     paragraph or 3-6 bullet lines starting with `- `, \
     each naming the area that changed (e.g. `- git tab: ...`, \
     `- chat: ...`). Use the file list at the top of the \
     user message to make sure you cover every significant \
     area - don't fixate on whichever file appears first \
     in the diff slice.\n\
     - Skip the body ONLY for genuinely trivial single-file \
     changes (typo fixes, dependency bumps).";

/// Open-ended PR review comment. Constructive, observational, doesn't
/// claim to be approving anything.
pub const PR_COMMENT_SYSTEM_PROMPT: &str =
    "You write a brief PR review comment based on the staged diff. \
     Output ONLY the comment text - no preamble, no \"Here is\", no \
     markdown headings, no backticks around the whole comment. Keep it \
     SHORT (1 short paragraph or 3-5 bullets max). Tone: constructive, \
     specific, observational. Highlight one or two notable areas; don't \
     summarise every file. If you spot something genuinely concerning, \
     say so - otherwise note what looks good.";

/// PR approval comment. Should be terse — usually 1–3 sentences with
/// what's being approved. Never invents concerns.
pub const PR_APPROVE_SYSTEM_PROMPT: &str =
    "You write a brief PR approval comment. Output ONLY the approval \
     text - no preamble, no \"Here is\", no markdown headings, no \
     backticks around the whole comment. Tone: positive but specific. \
     Keep it TERSE: 1-3 sentences. Start by acknowledging what the PR \
     does (one line), then optionally add one sentence about \
     what was done well. Don't invent concerns; this is an approval.";

/// The system prompt for a PR description (the review's `p` and the ship
/// pipeline's PR step). No `#` headings: the PR-create path drops every
/// line starting with `#` before `gh pr create`.
pub const PR_DESCRIPTION_SYSTEM_PROMPT: &str = "You write GitHub pull-request descriptions from a diff. \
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

/// How much of a diff a commit prompt carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffBudget {
    /// Lines kept from each file's section.
    pub per_file: usize,
    /// Lines kept in all.
    pub total: usize,
    /// Collapse hunks repeated across files first.
    pub collapse: bool,
}

impl DiffBudget {
    /// The Git tab's prompt for every agent but a local one, unchanged
    /// since before the local model: 50 lines a file, 800 in all.
    pub const COPILOT: DiffBudget = DiffBudget {
        per_file: 50,
        total: 800,
        collapse: false,
    };

    /// The local model's: repeated hunks collapsed, `total` lines
    /// (`[router.local] commit_budget`), 50 a file.
    pub fn local(total: usize) -> Self {
        DiffBudget {
            per_file: 50,
            total: total.max(1),
            collapse: true,
        }
    }
}

/// The line that stands in for a secret file's hunks in a draft prompt.
pub const SECRET_DIFF_WITHHELD: &str = "(secret file - diff withheld)";

/// `diff` with every secret file's section (`kludge_storage::
/// is_secret_path` on either side's path: `.env`, a key, `*password*`)
/// cut to its `diff --git` header and [`SECRET_DIFF_WITHHELD`]: its
/// hunks never reach a model, while `--stat` still names it. A diff with
/// no such file comes back as it is (the goldens are byte-identical).
pub fn withhold_secret_files(diff: &str) -> std::borrow::Cow<'_, str> {
    let secret_header = |line: &str| {
        let rest = line.trim_start_matches("diff --git ");
        let (a, b) = match rest.rfind(" b/") {
            Some(i) => (&rest[..i], &rest[i + 3..]),
            None => (rest, rest),
        };
        kludge_storage::is_secret_path(a.trim_start_matches("a/"))
            || kludge_storage::is_secret_path(b)
    };
    if !diff
        .lines()
        .any(|l| l.starts_with("diff --git ") && secret_header(l))
    {
        return std::borrow::Cow::Borrowed(diff);
    }
    let mut out = String::with_capacity(diff.len());
    let mut skipping = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            skipping = secret_header(line);
            out.push_str(line);
            out.push('\n');
            if skipping {
                out.push_str(SECRET_DIFF_WITHHELD);
                out.push('\n');
            }
            continue;
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !diff.ends_with('\n') {
        out.pop();
    }
    std::borrow::Cow::Owned(out)
}

/// The commit draft's user prompt: the `--stat` summary and the diff,
/// sliced per file to `budget`. `stat` and `diff` are `git diff --cached
/// --stat` (trimmed) and `git diff --cached` as the tab reads them. A
/// secret file's hunks are withheld ([`withhold_secret_files`]).
pub fn commit_user_prompt(stat: &str, diff: &str, budget: DiffBudget) -> String {
    let withheld = withhold_secret_files(diff);
    let diff: &str = &withheld;
    let collapsed;
    let diff = if budget.collapse {
        collapsed = collapse_repeated_hunks(diff);
        collapsed.as_str()
    } else {
        diff
    };
    let total_lines = diff.lines().count();
    // Per-file slice rather than naive total truncation. A 12-file
    // commit with 2500 diff lines would otherwise spend the entire
    // budget on the alphabetically-first 2-3 files and the model
    // would never see the others.
    let (truncated, kept_lines, file_count) =
        truncate_diff_per_file(diff, budget.per_file, budget.total);
    let trunc_note = if kept_lines < total_lines {
        format!(
            "\n\n(diff truncated: {kept_lines} of {total_lines} lines shown, \
             ~first {} lines from each of {file_count} files - the file list \
             above covers every changed file, rely on it to make sure your \
             body mentions every area)",
            budget.per_file
        )
    } else {
        String::new()
    };
    format!(
        "Write a commit message for the staged change.\n\n\
         === FILES CHANGED ({}) ===\n\
         {stat}\n\n\
         === DIFF ===\n\
         ```diff\n{truncated}\n```{trunc_note}",
        stat.lines().count().saturating_sub(1) // last line of --stat is "N files changed, ..."
    )
}

/// The PR review comment's user prompt over `gh pr diff <number>`'s text:
/// 20 lines from each file, 300 in all.
pub fn pr_comment_user_prompt(number: u64, diff: &str) -> Result<String, String> {
    let withheld = withhold_secret_files(diff);
    let diff: &str = &withheld;
    let total_lines = diff.lines().count();
    if total_lines == 0 {
        return Err(format!("PR #{number}: empty diff"));
    }
    let (truncated, kept_lines, file_count) = truncate_diff_per_file(diff, 20, 300);
    let trunc_note = if kept_lines < total_lines {
        format!(
            "\n\n(diff truncated: {kept_lines} of {total_lines} lines, \
             ~first 20 lines from each of {file_count} files - enough \
             to spot patterns, not enough to review every line)"
        )
    } else {
        String::new()
    };
    Ok(format!(
        "Write a brief review comment for PR #{number} based on the diff sample.\n\n\
         === PR #{number} DIFF SAMPLE ===\n\
         ```diff\n{truncated}\n```{trunc_note}"
    ))
}

/// Where a section of a diff starts: a file's `diff --git` header, or a
/// collapsed group's `same change in` header.
fn starts_section(line: &str) -> bool {
    line.starts_with("diff --git ") || line.starts_with(SAME_CHANGE)
}

/// Slice a unified diff so each section contributes at most `per_file`
/// lines, with the whole thing capped at `total_cap`. Returns
/// `(truncated_diff, kept_line_count, sections_seen)`.
///
/// This biases toward **coverage**: a 12-file commit always shows every
/// file's header + first hunk, instead of dumping all the budget into
/// the first 2-3 alphabetical files.
pub fn truncate_diff_per_file(diff: &str, per_file: usize, total_cap: usize) -> (String, usize, usize) {
    let mut kept: Vec<&str> = Vec::new();
    let mut file_lines_taken = 0usize;
    let mut files = 0usize;
    for line in diff.lines() {
        if starts_section(line) {
            files += 1;
            file_lines_taken = 0;
        }
        if file_lines_taken < per_file {
            kept.push(line);
            file_lines_taken += 1;
        }
        if kept.len() >= total_cap {
            break;
        }
    }
    let kept_count = kept.len();
    (kept.join("\n"), kept_count, files)
}

/// The header of a collapsed group of identical hunks.
pub const SAME_CHANGE: &str = "same change in ";

/// One file of a unified diff: its header lines and its hunks.
struct FileSection<'a> {
    path: String,
    header: Vec<&'a str>,
    hunks: Vec<Vec<&'a str>>,
}

fn split_files(diff: &str) -> (Vec<&str>, Vec<FileSection<'_>>) {
    let mut preamble = Vec::new();
    let mut files: Vec<FileSection> = Vec::new();
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            files.push(FileSection {
                path: header_path(line),
                header: vec![line],
                hunks: Vec::new(),
            });
            continue;
        }
        let Some(f) = files.last_mut() else {
            preamble.push(line);
            continue;
        };
        if line.starts_with("@@") {
            f.hunks.push(vec![line]);
        } else if let Some(h) = f.hunks.last_mut() {
            h.push(line);
        } else {
            if let Some(p) = line.strip_prefix("+++ b/") {
                f.path = p.to_string();
            } else if let Some(p) = line.strip_prefix("rename to ") {
                f.path = p.to_string();
            }
            f.header.push(line);
        }
    }
    (preamble, files)
}

/// The new-side path of a `diff --git a/<x> b/<y>` line.
fn header_path(line: &str) -> String {
    let rest = line.trim_start_matches("diff --git ");
    match rest.rfind(" b/") {
        Some(i) => rest[i + 3..].to_string(),
        None => rest.trim_start_matches("a/").to_string(),
    }
}

/// A hunk's changed lines (`+` / `-`), the key it is grouped by.
fn change_key(hunk: &[&str]) -> Vec<String> {
    hunk.iter()
        .skip(1)
        .filter(|l| l.starts_with('+') || l.starts_with('-'))
        .map(|l| l.to_string())
        .collect()
}

/// The group header: `same change in 30 files: a.py, b.py, c.py, ... (+27)`.
fn group_header(paths: &[&str]) -> String {
    let shown: Vec<&str> = paths.iter().take(3).copied().collect();
    let more = paths.len().saturating_sub(3);
    let tail = if more > 0 {
        format!(", ... (+{more})")
    } else {
        String::new()
    };
    format!(
        "{SAME_CHANGE}{} files: {}{tail}",
        paths.len(),
        shown.join(", ")
    )
}

/// Hunks whose `+` / `-` lines are identical across two or more files
/// become one hunk under a [`group_header`] (the first file's hunk header
/// and lines), in the place of its first occurrence; a file left with no
/// hunk of its own loses its header too. Different hunks are never
/// merged. A diff with nothing repeated comes back unchanged.
pub fn collapse_repeated_hunks(diff: &str) -> String {
    let (preamble, files) = split_files(diff);
    // key -> the files (in order, distinct) whose hunks carry it.
    let mut owners: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
    for (fi, f) in files.iter().enumerate() {
        for h in &f.hunks {
            let key = change_key(h);
            if key.is_empty() {
                continue;
            }
            let list = owners.entry(key).or_default();
            if list.last() != Some(&fi) {
                list.push(fi);
            }
        }
    }
    let repeated = |key: &Vec<String>| owners.get(key).is_some_and(|o| o.len() >= 2);
    if !owners.values().any(|o| o.len() >= 2) {
        return diff.to_string();
    }
    let mut out: Vec<String> = preamble.iter().map(|l| l.to_string()).collect();
    let mut emitted: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    for f in &files {
        let mut own: Vec<&Vec<&str>> = Vec::new();
        let mut groups: Vec<(Vec<String>, &Vec<&str>)> = Vec::new();
        for h in &f.hunks {
            let key = change_key(h);
            if !key.is_empty() && repeated(&key) {
                if emitted.insert(key.clone()) {
                    groups.push((key, h));
                }
            } else {
                own.push(h);
            }
        }
        if !own.is_empty() || f.hunks.is_empty() {
            out.extend(f.header.iter().map(|l| l.to_string()));
            for h in own {
                out.extend(h.iter().map(|l| l.to_string()));
            }
        }
        for (key, h) in groups {
            let paths: Vec<&str> = owners[&key].iter().map(|&i| files[i].path.as_str()).collect();
            out.push(group_header(&paths));
            out.extend(h.iter().map(|l| l.to_string()));
        }
    }
    let mut s = out.join("\n");
    if diff.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// How big a change is for the size routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeSize {
    /// Changed lines (`+` and `-`), identical hunks counted once.
    pub lines: usize,
    /// Files counted (lockfiles and binaries left out).
    pub files: usize,
}

/// A lockfile: changed lines that say nothing about the change.
pub fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock")
        || matches!(name, "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "npm-shrinkwrap.json")
}

/// A section the size leaves out: a lockfile, a lock / generated file the
/// PR prompt skips (`*.min.js`, `*.map`, `*.snap`), a secret file.
fn uncounted(path: &str) -> bool {
    is_lockfile(path) || crate::pr_draft::skipped_reason(path).is_some() || kludge_storage::is_secret_path(path)
}

/// The size of `diff` (a unified diff): secret files' hunks withheld
/// ([`withhold_secret_files`]), repeated hunks collapsed, lockfiles,
/// generated and binary files left out of both counts. The size routing
/// (`[router.local] max_change_lines`) and the PR sets' buckets count
/// this way.
pub fn change_size(diff: &str) -> ChangeSize {
    let withheld = withhold_secret_files(diff);
    let collapsed = collapse_repeated_hunks(&withheld);
    let mut size = ChangeSize::default();
    let mut counting = false;
    let mut in_header = false;
    for line in collapsed.lines() {
        if line.starts_with("diff --git ") {
            let path = header_path(line);
            let old_side = line
                .trim_start_matches("diff --git ")
                .split(" b/")
                .next()
                .unwrap_or("")
                .trim_start_matches("a/");
            counting = !uncounted(&path) && !kludge_storage::is_secret_path(old_side);
            in_header = true;
            if counting {
                size.files += 1;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(SAME_CHANGE) {
            // `same change in N files: first, ...`: the first path decides.
            let first = rest.split(": ").nth(1).and_then(|p| p.split(", ").next()).unwrap_or("");
            counting = !uncounted(first);
            in_header = false;
            if counting {
                size.files += rest.split(' ').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
            }
            continue;
        }
        if in_header && (line.starts_with("Binary files ") || line == "GIT binary patch") {
            if counting {
                size.files -= 1;
            }
            counting = false;
            continue;
        }
        if line.starts_with("@@") {
            in_header = false;
            continue;
        }
        if counting && !in_header && (line.starts_with('+') || line.starts_with('-')) {
            size.lines += 1;
        }
    }
    size
}

/// Prompt tokens, estimated as characters / 4 (`[router.local]
/// max_prompt_tokens` is in these).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// The PR sets' size buckets: up to [`SMALL_LINES`] changed lines, up to
/// `[router.local] max_change_lines` (the local model's limit), past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SizeBucket {
    Small,
    Mid,
    Large,
}

/// The top of the small bucket.
pub const SMALL_LINES: usize = 150;

impl SizeBucket {
    /// `small` / `mid` / `large`.
    pub fn word(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Mid => "mid",
            Self::Large => "large",
        }
    }
}

/// The bucket of a change of `lines` changed lines ([`change_size`]) under
/// `max_change_lines` (0: no limit, so nothing is large).
pub fn size_bucket(lines: usize, max_change_lines: usize) -> SizeBucket {
    if lines <= SMALL_LINES {
        SizeBucket::Small
    } else if max_change_lines == 0 || lines <= max_change_lines {
        SizeBucket::Mid
    } else {
        SizeBucket::Large
    }
}

/// Why a `local` holder of a draft role is passed over for this change
/// (`412 lines > 400 local`: [`change_size`] over `[router.local]
/// max_change_lines`), or `None` to let it draft. `size` is `None` for a
/// draft with no diff (an approval).
pub fn local_skip_reason(size: Option<ChangeSize>, cfg: &LocalLlmConfig) -> Option<String> {
    let s = size?;
    (cfg.max_change_lines > 0 && s.lines > cfg.max_change_lines)
        .then(|| format!("{} lines > {} local", s.lines, cfg.max_change_lines))
}

/// One draft through `cfg`, the streamed text collected: the Git tab's
/// own agent path (`try_primary_agent`: direct HTTP for ollama, a
/// one-shot session for every other kind, 120 s cap). `Err` when the
/// agent produced nothing.
pub async fn draft_once(
    cfg: &AgentConfig,
    system: &str,
    prompt: &str,
    ctx: &SessionCtx,
) -> Result<String, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    crate::try_primary_agent(cfg, system, prompt, &tx, ctx).await?;
    let mut text = String::new();
    while let Ok(m) = rx.try_recv() {
        match m {
            crate::DraftMsg::Delta(d) => text.push_str(&d),
            crate::DraftMsg::Done => break,
            crate::DraftMsg::Notice(_) | crate::DraftMsg::Error(_) => {}
        }
    }
    Ok(text)
}
