//! `kludge slm eval`: a blind 1-3 human rating of commit drafts (the
//! chat and tests sets: `eval_chat.rs`).
//!
//! The items are a repo's newest commits (`--repo <root> --n 30`: any
//! repo, so at work they are commits the model never saw) or a dataset's
//! held-back `eval.jsonl` (`--data <dir>`, else the newest dataset). Every
//! `--agent` drafts every item through the Git tab's own path
//! (`draft_prompt::draft_once` with `COMMIT_SYSTEM_PROMPT`): a `local`
//! agent gets the local-budget prompt, every other the tab's - what the
//! tab would send each. The drafts are shown as `A` / `B` / `C` in a
//! seeded order per item, never with an agent's name; `3` would commit
//! as-is, `2` needs small edits, `1` is unusable. Results go to
//! `<slm dir>/evals/<stamp>.json`; the summary is per agent and per size
//! bucket (1-50, 51-150, 151-300, over 300 changed lines).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kludge_tab_git::draft_prompt::{COMMIT_SYSTEM_PROMPT, DiffBudget, change_size, commit_user_prompt};
use sha2::{Digest, Sha256};

use super::{Io, SlmEnv, commit_change, git, percentile, private_dir, private_file};
use crate::cli_out::{Args, Out, Usage, table};

/// `slm eval`'s flags.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EvalArgs {
    pub set: String,
    pub agents: Vec<String>,
    pub repo: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub n: usize,
    pub no_rate: bool,
    pub seed: u64,
    /// `--items <file>`: a chat / tests / tools / absent set in place of
    /// the shipped one, or (`--set pr`) a ranges file.
    pub items: Option<PathBuf>,
    /// `--set pr --gold <file>`: the `reference` agent's drafts.
    pub gold: Option<PathBuf>,
    /// `--rescore <eval.json>`: score a saved chat / tools / absent eval
    /// file's drafts again (no agent runs; `--set` / `--agent` not needed).
    pub rescore: Option<PathBuf>,
}

pub(super) fn parse(a: &mut Args) -> Result<EvalArgs, Usage> {
    if let Some(file) = a.value(&["--rescore"])? {
        return Ok(EvalArgs {
            set: String::new(),
            agents: Vec::new(),
            repo: None,
            data: None,
            n: usize::MAX,
            no_rate: true,
            seed: 7,
            items: None,
            gold: None,
            rescore: Some(PathBuf::from(file)),
        });
    }
    let set = a
        .value(&["--set"])?
        .ok_or_else(|| Usage("--set commits|chat|tools|absent|tests|pr is required".into()))?;
    if !matches!(set.as_str(), "commits" | "chat" | "tools" | "absent" | "tests" | "pr") {
        return Err(Usage(format!(
            "--set: `{set}` is not commits, chat, tools, absent, tests or pr"
        )));
    }
    let agents = a.values(&["--agent"])?;
    if agents.is_empty() {
        return Err(Usage("name at least one --agent".into()));
    }
    Ok(EvalArgs {
        agents,
        repo: a.value(&["--repo"])?.map(PathBuf::from),
        data: a.value(&["--data"])?.map(PathBuf::from),
        // Commits: the newest 30; a chat / tests set: all of it.
        n: a.number(&["--n", "-n"], if set == "commits" { 30 } else { usize::MAX })?,
        no_rate: a.flag(&["--no-rate"]),
        seed: a.number(&["--seed"], 7)? as u64,
        items: a.value(&["--items"])?.map(PathBuf::from),
        gold: a.value(&["--gold"])?.map(PathBuf::from),
        rescore: None,
        set,
    })
}

/// One commit to rate.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub repo: PathBuf,
    pub commit: String,
    pub stat: String,
    pub diff: String,
    /// The real message (trailers stripped), shown as the reference.
    pub reference: String,
}

/// A repo's newest `n` commits with one parent (a merge or the root has
/// no single diff).
pub(crate) fn items_from_repo(repo: &Path, n: usize) -> Result<Vec<Item>, String> {
    let out = git(repo, &["log", "--format=%H%x1f%P", "-n", &(n * 4).max(n + 8).to_string()])?;
    let mut items = Vec::new();
    for l in out.lines() {
        if items.len() >= n {
            break;
        }
        let mut f = l.split('\x1f');
        let (Some(h), Some(p)) = (f.next(), f.next()) else { continue };
        if p.split_whitespace().count() != 1 {
            continue;
        }
        items.push(item(repo, h.trim())?);
    }
    Ok(items)
}

fn item(repo: &Path, commit: &str) -> Result<Item, String> {
    let (stat, diff) = commit_change(repo, commit, false)?;
    let msg = git(repo, &["log", "-1", "--format=%B", commit])?;
    Ok(Item {
        repo: repo.to_path_buf(),
        commit: commit.to_string(),
        stat,
        diff,
        reference: super::dataset::strip_trailers(&msg),
    })
}

/// A dataset's `eval.jsonl` (its `commit` / `repo` per line), re-read
/// from git; at most `n`.
pub(crate) fn items_from_dataset(dir: &Path, n: usize) -> Result<Vec<Item>, String> {
    let text = std::fs::read_to_string(dir.join("eval.jsonl"))
        .map_err(|e| format!("{}: {e}", dir.join("eval.jsonl").display()))?;
    let mut items = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()).take(n) {
        let v: serde_json::Value = serde_json::from_str(l).map_err(|e| format!("eval.jsonl: {e}"))?;
        let (Some(c), Some(r)) = (v["commit"].as_str(), v["repo"].as_str()) else {
            return Err("eval.jsonl: a line without commit / repo".into());
        };
        items.push(item(Path::new(r), c)?);
    }
    Ok(items)
}

/// The newest dataset under `<slm dir>/data`.
fn latest_dataset(dir: &Path) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("data"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("eval.jsonl").exists())
        .collect();
    v.sort();
    v.pop()
}

/// The bucket a change of `lines` changed lines rates in.
pub(crate) fn bucket(lines: usize) -> &'static str {
    match lines {
        0..=50 => "1-50",
        51..=150 => "51-150",
        151..=300 => "151-300",
        _ => "over 300",
    }
}

const BUCKETS: [&str; 4] = ["1-50", "51-150", "151-300", "over 300"];

/// Item `i`'s order of the agents (seeded, so a rerun shows the same).
pub(super) fn order(agents: &[String], seed: u64, i: usize) -> Vec<usize> {
    let mut idx: Vec<(String, usize)> = (0..agents.len())
        .map(|k| {
            let h = Sha256::digest(format!("{seed}:{i}:{k}").as_bytes());
            (format!("{h:x}"), k)
        })
        .collect();
    idx.sort();
    idx.into_iter().map(|(_, k)| k).collect()
}

pub(super) fn label(n: usize) -> String {
    ((b'A' + (n % 26) as u8) as char).to_string()
}

/// Read one rating (`1`..`3`) for `label`; `None` at the end of input.
pub(super) fn rate(io: &mut Io, label: &str) -> Option<u8> {
    for _ in 0..3 {
        let _ = write!(io.display, "{label}: ");
        let _ = io.display.flush();
        let mut s = String::new();
        if io.input.read_line(&mut s).ok()? == 0 {
            return None;
        }
        if let Ok(r @ 1..=3) = s.trim().parse::<u8>() {
            return Some(r);
        }
        let _ = writeln!(io.display, "  1, 2 or 3");
    }
    None
}

/// Per agent: rated count, mean, share of 3s, share of 2s and 3s, p50
/// latency (ms).
pub(super) fn tally(ratings: &[u8], latencies: &[f64]) -> serde_json::Value {
    let n = ratings.len();
    let f = |pred: &dyn Fn(u8) -> bool| {
        if n == 0 {
            0.0
        } else {
            ratings.iter().filter(|&&r| pred(r)).count() as f64 / n as f64
        }
    };
    serde_json::json!({
        "rated": n,
        "mean": if n == 0 { 0.0 } else { ratings.iter().map(|&r| r as f64).sum::<f64>() / n as f64 },
        "share_3": f(&|r| r == 3),
        "share_2_3": f(&|r| r >= 2),
        "p50_ms": percentile(latencies, 50.0),
    })
}

pub(super) fn exec(env: &SlmEnv, a: &EvalArgs, json: bool, io: &mut Io) -> Out {
    if let Some(file) = &a.rescore {
        return super::eval_chat::rescore(env, file, json);
    }
    if a.set == "pr" {
        return super::eval_pr::exec(env, a, json, io);
    }
    if a.set != "commits" {
        return super::eval_chat::exec(env, a, json, io);
    }
    let mut agents = Vec::new();
    for name in &a.agents {
        match env.config.agent(name) {
            Some(c) => agents.push(c.clone()),
            None => {
                return Out::usage_error(
                    super::usage_of("eval"),
                    format!("--agent: no agent `{name}` in [[agents]]"),
                );
            }
        }
    }
    let items = match (&a.repo, &a.data) {
        (Some(r), _) => items_from_repo(r, a.n),
        (None, Some(d)) => items_from_dataset(d, a.n),
        (None, None) => match latest_dataset(&env.dir) {
            Some(d) => items_from_dataset(&d, a.n),
            None => Err("no dataset under the slm dir - pass --repo <root> or run `kludge slm dataset`".into()),
        },
    };
    let items = match items {
        Ok(i) if !i.is_empty() => i,
        Ok(_) => return Out::failure("slm eval: no commits to rate"),
        Err(e) => return Out::failure(format!("slm eval: {e}")),
    };
    let local_budget = DiffBudget::local(env.config.router.local.commit_budget);
    let mut ratings: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut by_bucket: BTreeMap<(String, &'static str), Vec<u8>> = BTreeMap::new();
    let mut latency: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut rows = Vec::new();
    let mut rating_open = !a.no_rate;
    for (i, it) in items.iter().enumerate() {
        let size = change_size(&it.diff).lines;
        let general = commit_user_prompt(&it.stat, &it.diff, DiffBudget::COPILOT);
        let local = commit_user_prompt(&it.stat, &it.diff, local_budget);
        let mut drafts = serde_json::Map::new();
        let mut texts: Vec<String> = Vec::new();
        for cfg in &agents {
            let prompt = if cfg.kind == "local" { &local } else { &general };
            let t0 = Instant::now();
            let got = env.rt.block_on(kludge_tab_git::draft_prompt::draft_once(
                cfg,
                COMMIT_SYSTEM_PROMPT,
                prompt,
                &env.ctx,
            ));
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            latency.entry(cfg.name.clone()).or_default().push(ms);
            let (text, err) = match got {
                Ok(t) => (t.trim().to_string(), None),
                Err(e) => (String::new(), Some(e)),
            };
            drafts.insert(
                cfg.name.clone(),
                serde_json::json!({"text": text, "latency_ms": ms.round(), "error": err}),
            );
            texts.push(if err_shown(&text) { "(no draft)".into() } else { text });
        }
        let ord = order(&a.agents, a.seed, i);
        let labels: serde_json::Map<String, serde_json::Value> = ord
            .iter()
            .enumerate()
            .map(|(n, &k)| (label(n), a.agents[k].clone().into()))
            .collect();
        let repo_name = it
            .repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = writeln!(
            io.display,
            "\n=== {} of {}: {repo_name} {} ({size} changed lines, {}) ===\n-- files --\n{}\n-- reference (the real message) --\n{}",
            i + 1,
            items.len(),
            &it.commit[..it.commit.len().min(8)],
            bucket(size),
            it.stat,
            it.reference
        );
        for (n, &k) in ord.iter().enumerate() {
            let _ = writeln!(io.display, "-- {} --\n{}", label(n), texts[k]);
        }
        let mut item_ratings = serde_json::Map::new();
        if rating_open {
            let _ = writeln!(io.display, "rate each 1-3 (3 commit as-is, 2 small edits, 1 unusable):");
            for (n, &k) in ord.iter().enumerate() {
                match rate(io, &label(n)) {
                    Some(r) => {
                        let name = a.agents[k].clone();
                        ratings.entry(name.clone()).or_default().push(r);
                        by_bucket.entry((name.clone(), bucket(size))).or_default().push(r);
                        item_ratings.insert(name, r.into());
                    }
                    None => {
                        rating_open = false;
                        break;
                    }
                }
            }
        }
        rows.push(serde_json::json!({
            "repo": it.repo.display().to_string(),
            "commit": it.commit,
            "changed_lines": size,
            "bucket": bucket(size),
            "reference": it.reference,
            "labels": labels,
            "drafts": drafts,
            "ratings": item_ratings,
        }));
    }
    let mut summary = serde_json::Map::new();
    let mut table_rows = vec![vec![
        "agent".to_string(),
        "rated".into(),
        "mean".into(),
        "3s".into(),
        "2s+3s".into(),
        "p50".into(),
    ]];
    for name in &a.agents {
        let r = ratings.get(name).cloned().unwrap_or_default();
        let l = latency.get(name).cloned().unwrap_or_default();
        let mut t = tally(&r, &l);
        let buckets: serde_json::Map<String, serde_json::Value> = BUCKETS
            .iter()
            .filter_map(|b| {
                by_bucket
                    .get(&(name.clone(), *b))
                    .map(|v| (b.to_string(), tally(v, &[])))
            })
            .collect();
        t["buckets"] = buckets.into();
        table_rows.push(vec![
            name.clone(),
            t["rated"].to_string(),
            format!("{:.2}", t["mean"].as_f64().unwrap_or(0.0)),
            pct(t["share_3"].as_f64()),
            pct(t["share_2_3"].as_f64()),
            format!("{:.1} s", t["p50_ms"].as_f64().unwrap_or(0.0) / 1000.0),
        ]);
        summary.insert(name.clone(), t);
    }
    let value = serde_json::json!({
        "set": a.set,
        "agents": a.agents,
        "seed": a.seed,
        "rated": !a.no_rate,
        "items": rows,
        "summary": summary,
    });
    let evals = env.dir.join("evals");
    let path = evals.join(format!("{}.json", env.stamp));
    if let Err(e) = private_dir(&evals).and_then(|_| {
        private_file(&path, &serde_json::to_string_pretty(&value).unwrap_or_default())
    }) {
        return Out::failure(format!("slm eval: {}: {e}", path.display()));
    }
    let mut text = table(&table_rows);
    text.push_str(&format!("written {}\n", path.display()));
    let mut v = value;
    v["path"] = path.display().to_string().into();
    Out::data(json, v, text)
}

fn err_shown(text: &str) -> bool {
    text.trim().is_empty()
}

pub(super) fn pct(v: Option<f64>) -> String {
    format!("{:.0}%", v.unwrap_or(0.0) * 100.0)
}
