//! `kludge slm dataset`: the user's own commits as mlx-lm chat lines.
//!
//! Per commit, `git diff <c>^ <c> --stat` and the diff (secret-looking
//! paths left out of both) go through the Git tab's own
//! `draft_prompt::commit_user_prompt` at the **local** budget (repeated
//! hunks collapsed, `[router.local] commit_budget` lines), so training
//! sees exactly what the local model is sent; the target is the commit
//! message with its trailers stripped.
//!
//! Skipped and counted: merges, root commits, other authors (`git config
//! user.email`, or `--author`), `wip` / `fixup!` / `squash!` / `Merge`
//! subjects, messages under 10 characters, commits that only touch secret
//! paths, changes past `[router.local] max_change_lines` (the local model
//! is never sent those) and prompts over `--max-chars` (skipped, never
//! re-truncated). The newest `--holdout` kept commits across repos go to
//! `eval.jsonl`; the rest split 90/10 into `train` / `valid` by a seeded
//! hash, so a rerun gives identical files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kludge_tab_git::draft_prompt::{COMMIT_SYSTEM_PROMPT, DiffBudget, change_size, commit_user_prompt};
use sha2::{Digest, Sha256};

use super::{SlmEnv, commit_change, git, percentile, private_dir, private_file};
use crate::cli_out::{Args, Out, Usage, table};

/// `slm dataset`'s flags.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DatasetArgs {
    /// `commits` (the default), `chat` (`dataset_chat.rs`) or `pr`
    /// (`dataset_pr.rs`).
    pub set: String,
    /// `--set chat`: how many items in all - the file items first, the key
    /// items fill what is left (default `dataset_chat::DEFAULT_N`).
    pub n: usize,
    /// `--set chat`: the guide items' file (default: the shipped one).
    pub guides: Option<PathBuf>,
    pub repos: Vec<PathBuf>,
    pub all: bool,
    pub since: Option<String>,
    pub author: Option<String>,
    pub holdout: usize,
    pub max_chars: usize,
    pub seed: u64,
    /// `--set chat` (hidden `--keep-miss`, 0..=1, default
    /// [`super::dataset_chat::KEEP_MISS`]): the share of the answerable
    /// items whose retrieval miss stays a miss (answering "not covered")
    /// instead of having its source injected.
    pub keep_miss: f64,
    /// `--set chat` (hidden `--questions all|queries`, default `queries`):
    /// the question index the dataset retrieves with - `queries` leaves
    /// the training questions out of it, `all` is the live index's.
    pub questions: super::dataset_chat::Questions,
    /// `--set chat`: v3's rule (`--refuse-answerable`, or a `--keep-miss`
    /// given): a share of the answerable misses keeps the refusal. Off by
    /// default (`--no-refuse-answerable`): an answerable item never gets it.
    pub refuse_answerable: bool,
    /// `--set chat --absent-train <file>`: questions about features no tool
    /// has, answered with the refusal over their real excerpts.
    pub absent_train: Option<PathBuf>,
    /// `--set chat --tools-train <file>`: the tools' train items (default:
    /// the shipped `docs/slm/chat-train-tools.jsonl`, when the config names
    /// tools).
    pub tools_train: Option<PathBuf>,
    /// `--set chat|pr --gold <file>`: `{id, answer}` lines that replace
    /// targets.
    pub gold: Option<PathBuf>,
    /// `--set chat|pr --emit-prompts <file>`: `{id, system, user, ...}` per
    /// item, the prompts gold answers are written from.
    pub emit_prompts: Option<PathBuf>,
    /// `--set pr`: release ranges (`vPREV..vX`, the CHANGELOG section the
    /// description target) as well as commit ranges (`--no-releases`: off).
    pub from_releases: bool,
    /// `--set pr --catch-releases 3`: how many releases after a range its
    /// later fix commits are looked for in.
    pub catch_releases: usize,
    /// `--set pr --catch-commits 40`: how many first-parent commits after a
    /// range its later fix commits are looked for in (the longer window of
    /// the two counts).
    pub catch_commits: usize,
    /// `--set pr --ranges 400`: commit-range candidates cut per repo.
    pub ranges: usize,
    /// `--set pr --max-items 150`: small and mid commit-range items kept
    /// per repo (two a range); the rest of its candidates are not built.
    pub max_items: usize,
    /// `--set pr --eval-ranges <file>`: the eval ranges pinned (a dataset's
    /// `eval-ranges.jsonl`, `docs/slm/pr-eval-ranges.jsonl`).
    pub eval_ranges: Option<PathBuf>,
}

pub(super) fn parse(a: &mut Args) -> Result<DatasetArgs, Usage> {
    let set = a.value(&["--set"])?.unwrap_or_else(|| "commits".into());
    if !matches!(set.as_str(), "commits" | "chat" | "pr") {
        return Err(Usage(format!("--set: `{set}` is not commits, chat or pr")));
    }
    let repos: Vec<PathBuf> = a.values(&["--repo"])?.into_iter().map(PathBuf::from).collect();
    let all = a.flag(&["--all"]);
    if set != "chat" && repos.is_empty() && !all {
        return Err(Usage("name a repo (--repo <root>) or --all".into()));
    }
    let refuse = a.flag(&["--refuse-answerable"]);
    let no_refuse = a.flag(&["--no-refuse-answerable"]);
    let keep_given = a.value(&["--keep-miss"])?;
    if no_refuse && (refuse || keep_given.is_some()) {
        return Err(Usage(
            "--no-refuse-answerable (the default) takes neither --refuse-answerable nor --keep-miss".into(),
        ));
    }
    let holdout = a.value(&["--holdout"])?;
    let holdout = match holdout {
        None => if set == "pr" { super::dataset_pr::EVAL_PER_BUCKET } else { 30 },
        Some(v) => v
            .trim()
            .parse::<usize>()
            .map_err(|_| Usage(format!("--holdout: `{v}` is not a number")))?,
    };
    Ok(DatasetArgs {
        refuse_answerable: refuse || keep_given.is_some(),
        absent_train: a.value(&["--absent-train"])?.map(PathBuf::from),
        tools_train: a.value(&["--tools-train"])?.map(PathBuf::from),
        gold: a.value(&["--gold"])?.map(PathBuf::from),
        emit_prompts: a.value(&["--emit-prompts"])?.map(PathBuf::from),
        from_releases: !a.flag(&["--no-releases"]),
        catch_releases: a.number(&["--catch-releases"], super::dataset_pr::CATCH_RELEASES)?,
        catch_commits: a.number(&["--catch-commits"], super::dataset_pr::CATCH_COMMITS)?,
        ranges: a.number(&["--ranges"], super::dataset_pr::RANGES_PER_REPO)?,
        max_items: a.number(&["--max-items"], super::dataset_pr::MAX_ITEMS_PER_REPO)?,
        eval_ranges: a.value(&["--eval-ranges"])?.map(PathBuf::from),
        n: a.number(
            &["--n", "-n"],
            if set == "chat" {
                super::dataset_chat::DEFAULT_N
            } else {
                400
            },
        )?,
        guides: a.value(&["--guides"])?.map(PathBuf::from),
        set,
        repos,
        all,
        since: a.value(&["--since"])?,
        author: a.value(&["--author"])?,
        holdout,
        max_chars: a.number(&["--max-chars"], 12_000)?,
        seed: a.number(&["--seed"], 7)? as u64,
        keep_miss: match keep_given {
            None => super::dataset_chat::KEEP_MISS,
            Some(v) => match v.trim().parse::<f64>() {
                Ok(f) if (0.0..=1.0).contains(&f) => f,
                _ => {
                    return Err(Usage(format!(
                        "--keep-miss: `{v}` is not a share from 0 to 1"
                    )));
                }
            },
        },
        questions: match a.value(&["--questions"])? {
            None => super::dataset_chat::Questions::default(),
            Some(v) => super::dataset_chat::Questions::parse(v.trim()).ok_or_else(|| {
                Usage(format!("--questions: `{v}` is not all or queries"))
            })?,
        },
    })
}

/// One kept commit.
#[derive(Debug, Clone)]
pub(crate) struct Example {
    pub repo: PathBuf,
    pub commit: String,
    pub time: i64,
    pub prompt: String,
    pub target: String,
}

/// What `collect` found.
#[derive(Debug, Default)]
pub(crate) struct Built {
    pub examples: Vec<Example>,
    pub skips: BTreeMap<String, usize>,
    pub repos: Vec<PathBuf>,
    pub seen: usize,
}

/// A commit as `git log` lists it.
struct RawCommit {
    hash: String,
    parents: usize,
    email: String,
    time: i64,
    message: String,
}

fn log(repo: &Path, since: Option<&str>) -> Result<Vec<RawCommit>, String> {
    let since_arg = since.map(|s| format!("--since={s}"));
    let mut args = vec!["log", "--format=%H%x1f%P%x1f%ae%x1f%ct%x1f%B%x1e"];
    if let Some(s) = &since_arg {
        args.push(s);
    }
    let out = git(repo, &args)?;
    Ok(out
        .split('\x1e')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches('\n');
            let mut f = rec.splitn(5, '\x1f');
            let hash = f.next()?.trim().to_string();
            if hash.is_empty() {
                return None;
            }
            let parents = f.next()?.split_whitespace().count();
            let email = f.next()?.trim().to_string();
            let time = f.next()?.trim().parse().unwrap_or(0);
            let message = f.next().unwrap_or("").to_string();
            Some(RawCommit {
                hash,
                parents,
                email,
                time,
                message,
            })
        })
        .collect())
}

/// The trailer keys stripped from targets: the model must never learn to
/// invent them.
const TRAILERS: [&str; 3] = ["co-authored-by:", "signed-off-by:", "change-id:"];

/// `msg` without its trailers (`Co-Authored-By:`, `Signed-off-by:`,
/// `Change-Id:`) and trailing blank lines.
pub(crate) fn strip_trailers(msg: &str) -> String {
    let kept: Vec<&str> = msg
        .lines()
        .filter(|l| {
            let low = l.trim_start().to_ascii_lowercase();
            !TRAILERS.iter().any(|t| low.starts_with(t))
        })
        .collect();
    kept.join("\n").trim_end().to_string()
}

/// A subject the dataset never learns from.
pub(crate) fn skip_subject(subject: &str) -> bool {
    let s = subject.trim();
    let low = s.to_ascii_lowercase();
    low == "wip"
        || low.starts_with("wip ")
        || low.starts_with("wip:")
        || s.starts_with("fixup!")
        || s.starts_with("squash!")
        || s.starts_with("Merge")
}

fn bump(skips: &mut BTreeMap<String, usize>, why: &str) {
    *skips.entry(why.to_string()).or_default() += 1;
}

/// Every kept commit of `repos`, the skips counted by reason.
pub(crate) fn collect(
    repos: &[PathBuf],
    args: &DatasetArgs,
    local: &kludge_config::LocalLlmConfig,
) -> Result<Built, String> {
    let mut b = Built {
        repos: repos.to_vec(),
        ..Default::default()
    };
    let budget = DiffBudget::local(local.commit_budget);
    for repo in repos {
        let me = match &args.author {
            Some(a) => a.clone(),
            None => git(repo, &["config", "user.email"])
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
        };
        for c in log(repo, args.since.as_deref())? {
            b.seen += 1;
            if c.parents > 1 {
                bump(&mut b.skips, "merge");
                continue;
            }
            if c.parents == 0 {
                bump(&mut b.skips, "root commit");
                continue;
            }
            if !me.is_empty() && !c.email.eq_ignore_ascii_case(&me) {
                bump(&mut b.skips, "another author");
                continue;
            }
            let target = strip_trailers(&c.message);
            if skip_subject(target.lines().next().unwrap_or("")) {
                bump(&mut b.skips, "wip / fixup / squash / merge subject");
                continue;
            }
            if target.chars().count() < 10 {
                bump(&mut b.skips, "message under 10 characters");
                continue;
            }
            let (stat, diff) = commit_change(repo, &c.hash, true)?;
            if stat.is_empty() {
                bump(&mut b.skips, "only secret paths changed");
                continue;
            }
            if local.max_change_lines > 0 && change_size(&diff).lines > local.max_change_lines {
                bump(&mut b.skips, "over the local size limit");
                continue;
            }
            let prompt = commit_user_prompt(&stat, &diff, budget);
            if prompt.chars().count() > args.max_chars {
                bump(&mut b.skips, "prompt over --max-chars");
                continue;
            }
            b.examples.push(Example {
                repo: repo.clone(),
                commit: c.hash,
                time: c.time,
                prompt,
                target,
            });
        }
    }
    Ok(b)
}

/// The split: (eval newest first, train, valid).
pub(crate) fn split(mut ex: Vec<Example>, holdout: usize, seed: u64) -> (Vec<Example>, Vec<Example>, Vec<Example>) {
    ex.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.commit.cmp(&b.commit)));
    let rest = ex.split_off(holdout.min(ex.len()));
    let eval = ex;
    let mut rest: Vec<(String, Example)> = rest
        .into_iter()
        .map(|e| {
            let k = Sha256::digest(format!("{seed}:{}", e.commit).as_bytes());
            (format!("{k:x}"), e)
        })
        .collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    let n_valid = if rest.len() >= 2 {
        (rest.len() / 10).max(1)
    } else {
        0
    };
    let mut it = rest.into_iter().map(|(_, e)| e);
    let valid: Vec<Example> = it.by_ref().take(n_valid).collect();
    let train: Vec<Example> = it.collect();
    (eval, train, valid)
}

/// One mlx-lm chat line; `with_source` adds `commit` and `repo` (eval).
pub(crate) fn line(e: &Example, with_source: bool) -> String {
    let mut v = serde_json::json!({
        "messages": [
            {"role": "system", "content": COMMIT_SYSTEM_PROMPT},
            {"role": "user", "content": e.prompt},
            {"role": "assistant", "content": e.target},
        ]
    });
    if with_source {
        v["commit"] = e.commit.clone().into();
        v["repo"] = e.repo.display().to_string().into();
    }
    v.to_string()
}

fn lines(ex: &[Example], with_source: bool) -> String {
    let mut s = String::new();
    for e in ex {
        s.push_str(&line(e, with_source));
        s.push('\n');
    }
    s
}

/// Write the dataset into `out` (0700; files 0600); the manifest.
pub(crate) fn write(out: &Path, b: Built, args: &DatasetArgs, local: &kludge_config::LocalLlmConfig) -> Result<serde_json::Value, String> {
    private_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let lens: Vec<f64> = b.examples.iter().map(|e| e.prompt.chars().count() as f64).collect();
    let kept = b.examples.len();
    let (eval, train, valid) = split(b.examples, args.holdout, args.seed);
    for (name, ex, src) in [
        ("train.jsonl", &train, false),
        ("valid.jsonl", &valid, false),
        ("eval.jsonl", &eval, true),
    ] {
        private_file(&out.join(name), &lines(ex, src)).map_err(|e| format!("{name}: {e}"))?;
    }
    let manifest = serde_json::json!({
        "repos": b.repos.iter().map(|r| r.display().to_string()).collect::<Vec<_>>(),
        "commits_seen": b.seen,
        "kept": kept,
        "train": train.len(),
        "valid": valid.len(),
        "eval": eval.len(),
        "skipped": b.skips,
        "holdout": eval.iter().map(|e| e.commit.clone()).collect::<Vec<_>>(),
        "seed": args.seed,
        "max_chars": args.max_chars,
        "commit_budget": local.commit_budget,
        "max_change_lines": local.max_change_lines,
        "prompt_chars_p50": percentile(&lens, 50.0),
        "prompt_chars_p95": percentile(&lens, 95.0),
        "system_prompt_sha256": format!("{:x}", Sha256::digest(COMMIT_SYSTEM_PROMPT.as_bytes())),
    });
    private_file(
        &out.join("manifest.json"),
        &serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    )
    .map_err(|e| format!("manifest.json: {e}"))?;
    Ok(manifest)
}

/// The repos under `[git] repos` (a repo itself, or a folder of them up to
/// four levels deep; hidden dirs, `node_modules`, `target` skipped).
pub(crate) fn configured_repos(roots: &[String]) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if d.join(".git").exists() {
            out.push(d.to_path_buf());
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut kids: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                !n.starts_with('.') && !matches!(n, "node_modules" | "target" | "build")
            })
            .collect();
        kids.sort();
        for k in kids {
            walk(&k, depth - 1, out);
        }
    }
    let mut out = Vec::new();
    for r in roots {
        let p = match r.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
            None => PathBuf::from(r),
        };
        walk(&p, 4, &mut out);
    }
    out.dedup();
    out
}

pub(super) fn exec(env: &SlmEnv, a: &DatasetArgs, json: bool) -> Out {
    if a.set == "chat" {
        return super::dataset_chat::exec(env, a, json);
    }
    if a.set == "pr" {
        return super::dataset_pr::exec(env, a, json);
    }
    let started = std::time::Instant::now();
    let mut repos = a.repos.clone();
    if a.all {
        repos.extend(configured_repos(&env.config.git.repos));
    }
    if repos.is_empty() {
        return Out::failure("slm dataset: no repos (`[git] repos` lists none)");
    }
    let local = &env.config.router.local;
    let built = match collect(&repos, a, local) {
        Ok(b) => b,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let out_dir = env.dir.join("data").join(&env.stamp);
    let manifest = match write(&out_dir, built, a, local) {
        Ok(m) => m,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let mut rows = vec![
        vec!["seen".to_string(), manifest["commits_seen"].to_string()],
        vec!["kept".to_string(), manifest["kept"].to_string()],
        vec![
            "train / valid / eval".to_string(),
            format!("{} / {} / {}", manifest["train"], manifest["valid"], manifest["eval"]),
        ],
    ];
    if let Some(skips) = manifest["skipped"].as_object() {
        for (why, n) in skips {
            rows.push(vec![format!("skipped: {why}"), n.to_string()]);
        }
    }
    rows.push(vec![
        "prompt chars p50 / p95".to_string(),
        format!("{} / {}", manifest["prompt_chars_p50"], manifest["prompt_chars_p95"]),
    ]);
    rows.push(vec![
        "took".to_string(),
        format!("{:.1} s", started.elapsed().as_secs_f64()),
    ]);
    rows.push(vec!["written".to_string(), out_dir.display().to_string()]);
    let mut value = manifest;
    value["path"] = out_dir.display().to_string().into();
    Out::data(json, value, table(&rows))
}
