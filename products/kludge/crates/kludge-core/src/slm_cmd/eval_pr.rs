//! `kludge slm eval --set pr`: the GitHub-comments set, headless
//! (docs/plans/local-model-v4.md, "GitHub comments").
//!
//! The items are a PR dataset's held-out `eval.jsonl` (`--data <dir>`,
//! else the newest `*-pr` dataset) or a ranges file (`--items`, the
//! `eval-ranges.jsonl` format: `docs/slm/pr-eval-ranges.jsonl`); each is
//! rebuilt from git with the Git tab's own builders (`dataset_pr::
//! items_of`), so every agent gets exactly what the tab sends the
//! `pr_comment` holder. Every `--agent` drafts every item through the tab's
//! path (`draft_prompt::draft_once`); the agent named `reference` (when no
//! `[[agents]]` entry has that name) answers from `--gold <file>` - the
//! Opus reference, rated blind next to the models.
//!
//! Measured per agent, per bucket (small / mid):
//! - **grounding**: the share of drafts naming no file or identifier the
//!   diff and its stat lack (`pr_grounded`), and those references;
//! - **catches**: of the review items with a later fix on record, the
//!   share whose review names the fixed file and the fix (`dataset_pr::
//!   review_catches`);
//! - the blind 1-3 rating (`A` / `B` / `C`, never a name), as the other
//!   sets.
//!
//! Written to `<slm dir>/evals/<stamp>.json` with the per-draft grounding
//! and catches beside the blind sheet's labels and ratings.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::dataset_pr::{self, Catch, Item};
use super::eval::{EvalArgs, label, order, pct, rate, tally};
use super::{Io, SlmEnv, private_dir, private_file};
use crate::cli_out::{Out, table};

/// The agent name a `--gold` file drafts for.
pub(crate) const REFERENCE: &str = "reference";

/// Who drafts: a configured agent, or the gold reference.
enum Drafter {
    Agent(Box<kludge_config::AgentConfig>),
    Reference,
}

/// One eval item and what grades it.
struct EvalItem {
    item: Item,
    catches: Vec<Catch>,
    reference: Option<String>,
}

/// The newest PR dataset under `<slm dir>/data`.
fn latest_pr_dataset(dir: &Path) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("data"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with("-pr"))
                && p.join("eval.jsonl").exists()
        })
        .collect();
    v.sort();
    v.pop()
}

/// Items from a dataset's `eval.jsonl`: each line's range rebuilt, its
/// kind picked, its catches and reference kept.
fn items_from_eval(env: &SlmEnv, text: &str, file: &str) -> Result<Vec<EvalItem>, String> {
    let max = env.config.router.local.max_change_lines;
    let mut out = Vec::new();
    for (n, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(l).map_err(|e| format!("{file}:{}: {e}", n + 1))?;
        let ranges = dataset_pr::read_ranges(&v["range"].to_string(), file)?;
        let range = ranges
            .into_iter()
            .next()
            .ok_or_else(|| format!("{file}:{}: no range", n + 1))?;
        let kind = v["kind"].as_str().unwrap_or("");
        let catches: Vec<Catch> = serde_json::from_value(v["catches"].clone()).unwrap_or_default();
        let Some(items) = dataset_pr::items_of(&env.rt, &range, max)? else {
            continue;
        };
        let Some(item) = items.into_iter().find(|i| i.kind == kind) else {
            return Err(format!(
                "{file}:{}: `kind` is `{kind}`, not pr_desc or pr_review",
                n + 1
            ));
        };
        out.push(EvalItem {
            item,
            catches,
            reference: v["reference"].as_str().map(str::to_string),
        });
    }
    Ok(out)
}

/// Items from a ranges file: both kinds of each range, the catches looked
/// up in its repo's history.
fn items_from_ranges(
    env: &SlmEnv,
    text: &str,
    file: &str,
    catch_releases: usize,
) -> Result<Vec<EvalItem>, String> {
    let max = env.config.router.local.max_change_lines;
    let ranges = dataset_pr::read_ranges(text, file)?;
    let mut fixes: HashMap<PathBuf, (Vec<dataset_pr::Fix>, Vec<i64>, Vec<i64>)> = HashMap::new();
    let mut out = Vec::new();
    for r in ranges {
        if !fixes.contains_key(&r.repo) {
            let f = dataset_pr::fixes(&r.repo)?;
            let t = dataset_pr::version_tags(&r.repo)?
                .into_iter()
                .map(|t| t.2)
                .collect();
            let c = dataset_pr::commit_times(&r.repo)?;
            fixes.insert(r.repo.clone(), (f, t, c));
        }
        let (f, t, c) = &fixes[&r.repo];
        let window = dataset_pr::CatchWindow {
            tag_times: t,
            releases: catch_releases,
            commit_times: c,
            commits: dataset_pr::CATCH_COMMITS,
        };
        let catches = dataset_pr::find_catches(&r, f, &window);
        let Some(items) = dataset_pr::items_of(&env.rt, &r, max)? else {
            continue;
        };
        for item in items {
            out.push(EvalItem {
                reference: item.target.as_ref().map(|t| t.0.clone()),
                item,
                catches: catches.clone(),
            });
        }
    }
    Ok(out)
}

/// The grounding and catch tallies of one agent.
#[derive(Default)]
struct Measures {
    drafts: usize,
    grounded: usize,
    by_bucket: BTreeMap<&'static str, (usize, usize)>,
    ungrounded: BTreeMap<String, usize>,
    catchable: usize,
    caught: usize,
}

impl Measures {
    fn json(&self) -> serde_json::Value {
        let share = |g: usize, n: usize| if n == 0 { 0.0 } else { g as f64 / n as f64 };
        serde_json::json!({
            "drafts": self.drafts,
            "grounded_share": share(self.grounded, self.drafts),
            "buckets": self.by_bucket.iter().map(|(b, (g, n))| (b.to_string(), serde_json::json!({"drafts": n, "grounded_share": share(*g, *n)}))).collect::<serde_json::Map<_, _>>(),
            "ungrounded": self.ungrounded,
            "catchable": self.catchable,
            "caught": self.caught,
            "catch_rate": share(self.caught, self.catchable),
        })
    }
}

pub(super) fn exec(env: &SlmEnv, a: &EvalArgs, json: bool, io: &mut Io) -> Out {
    let mut drafters: Vec<Drafter> = Vec::new();
    for name in &a.agents {
        match env.config.agent(name) {
            Some(c) => drafters.push(Drafter::Agent(Box::new(c.clone()))),
            None if name == REFERENCE => drafters.push(Drafter::Reference),
            None => {
                return Out::usage_error(
                    super::usage_of("eval"),
                    format!("--agent: no agent `{name}` in [[agents]]"),
                );
            }
        }
    }
    let gold: HashMap<String, String> = match &a.gold {
        None if drafters.iter().any(|d| matches!(d, Drafter::Reference)) => {
            return Out::usage_error(
                super::usage_of("eval"),
                "--agent reference drafts from --gold <file>",
            );
        }
        None => HashMap::new(),
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => match super::dataset_chat::parse_gold(&t, &p.display().to_string()) {
                Ok(g) => g,
                Err(e) => return Out::failure(format!("slm eval: {e}")),
            },
            Err(e) => return Out::failure(format!("slm eval: {}: {e}", p.display())),
        },
    };
    let items = match (&a.items, &a.data) {
        (Some(p), _) => std::fs::read_to_string(p)
            .map_err(|e| format!("{}: {e}", p.display()))
            .and_then(|t| items_from_ranges(env, &t, &p.display().to_string(), dataset_pr::CATCH_RELEASES)),
        (None, d) => match d.clone().or_else(|| latest_pr_dataset(&env.dir)) {
            Some(d) => {
                let f = d.join("eval.jsonl");
                std::fs::read_to_string(&f)
                    .map_err(|e| format!("{}: {e}", f.display()))
                    .and_then(|t| items_from_eval(env, &t, &f.display().to_string()))
            }
            None => Err("no PR dataset under the slm dir - pass --data <dir> or --items <ranges file>, or run \
                         `kludge slm dataset --set pr`"
                .into()),
        },
    };
    let mut items = match items {
        Ok(i) if !i.is_empty() => i,
        Ok(_) => return Out::failure("slm eval --set pr: no items"),
        Err(e) => return Out::failure(format!("slm eval: {e}")),
    };
    items.truncate(a.n);
    let mut ratings: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut by_bucket: BTreeMap<(String, &'static str), Vec<u8>> = BTreeMap::new();
    let mut latency: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut measures: BTreeMap<String, Measures> = BTreeMap::new();
    let mut rows = Vec::new();
    let mut rating_open = !a.no_rate;
    for (i, e) in items.iter().enumerate() {
        let it = &e.item;
        let mut drafts = serde_json::Map::new();
        let mut texts: Vec<String> = Vec::new();
        for (name, d) in a.agents.iter().zip(&drafters) {
            let t0 = Instant::now();
            let got = match d {
                Drafter::Agent(cfg) => env.rt.block_on(kludge_tab_git::draft_prompt::draft_once(
                    cfg, it.system, &it.prompt, &env.ctx,
                )),
                Drafter::Reference => gold
                    .get(&it.id)
                    .cloned()
                    .ok_or_else(|| format!("no gold for {}", it.id)),
            };
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let (text, err) = match got {
                Ok(t) => (t.trim().to_string(), None),
                Err(e) => (String::new(), Some(e)),
            };
            if matches!(d, Drafter::Agent(_)) {
                latency.entry(name.clone()).or_default().push(ms);
            }
            let ungrounded = kludge_tab_git::draft_prompt::pr_grounded(&text, &it.diff, &it.stat);
            let catchable = it.kind == "pr_review" && !e.catches.is_empty();
            let caught = catchable
                && e.catches
                    .iter()
                    .any(|c| dataset_pr::review_catches(&text, c));
            let m = measures.entry(name.clone()).or_default();
            if err.is_none() {
                m.drafts += 1;
                let b = m.by_bucket.entry(it.bucket.word()).or_default();
                b.1 += 1;
                if ungrounded.is_empty() {
                    m.grounded += 1;
                    b.0 += 1;
                }
                for r in &ungrounded {
                    *m.ungrounded.entry(r.clone()).or_default() += 1;
                }
            }
            if catchable {
                m.catchable += 1;
                m.caught += usize::from(caught);
            }
            drafts.insert(
                name.clone(),
                serde_json::json!({
                    "text": text,
                    "latency_ms": ms.round(),
                    "error": err,
                    "ungrounded": ungrounded,
                    "caught": catchable.then_some(caught),
                }),
            );
            texts.push(if text.is_empty() {
                "(no draft)".into()
            } else {
                text
            });
        }
        let ord = order(&a.agents, a.seed, i);
        let labels: serde_json::Map<String, serde_json::Value> = ord
            .iter()
            .enumerate()
            .map(|(n, &k)| (label(n), a.agents[k].clone().into()))
            .collect();
        let _ = writeln!(
            io.display,
            "\n=== {} of {}: {} {} ({}, {} changed lines) ===\n-- files --\n{}",
            i + 1,
            items.len(),
            it.range.repo_name(),
            it.kind,
            it.bucket.word(),
            it.lines,
            it.stat.trim_end()
        );
        if let Some(r) = &e.reference {
            let _ = writeln!(io.display, "-- the CHANGELOG entry for this range --\n{r}");
        }
        for (n, &k) in ord.iter().enumerate() {
            let _ = writeln!(io.display, "-- {} --\n{}", label(n), texts[k]);
        }
        let mut item_ratings = serde_json::Map::new();
        if rating_open {
            let _ = writeln!(
                io.display,
                "rate each 1-3 (3 true and a reviewer keeps it, 2 small fixes, 1 wrong claims or useless):"
            );
            for (n, &k) in ord.iter().enumerate() {
                match rate(io, &label(n)) {
                    Some(r) => {
                        let name = a.agents[k].clone();
                        ratings.entry(name.clone()).or_default().push(r);
                        by_bucket
                            .entry((name.clone(), it.bucket.word()))
                            .or_default()
                            .push(r);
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
            "id": it.id,
            "kind": it.kind,
            "range": it.range.range_json(),
            "bucket": it.bucket.word(),
            "lines": it.lines,
            "catches": e.catches,
            "reference": e.reference,
            "labels": labels,
            "drafts": drafts,
            "ratings": item_ratings,
        }));
    }
    let mut summary = serde_json::Map::new();
    let mut table_rows = vec![vec![
        "agent".to_string(),
        "rated".into(),
        "2s+3s".into(),
        "grounded".into(),
        "small".into(),
        "mid".into(),
        "catches".into(),
        "p50".into(),
    ]];
    for name in &a.agents {
        let r = ratings.get(name).cloned().unwrap_or_default();
        let l = latency.get(name).cloned().unwrap_or_default();
        let mut t = tally(&r, &l);
        let buckets: serde_json::Map<String, serde_json::Value> = ["small", "mid", "large"]
            .iter()
            .filter_map(|b| {
                by_bucket
                    .get(&(name.clone(), *b))
                    .map(|v| (b.to_string(), tally(v, &[])))
            })
            .collect();
        t["buckets"] = buckets.into();
        let m = measures.get(name).map(Measures::json).unwrap_or_default();
        t["grounding"] = m.clone();
        let bshare = |b: &str| pct(m["buckets"][b]["grounded_share"].as_f64());
        table_rows.push(vec![
            name.clone(),
            t["rated"].to_string(),
            pct(t["share_2_3"].as_f64()),
            pct(m["grounded_share"].as_f64()),
            bshare("small"),
            bshare("mid"),
            format!("{}/{}", m["caught"], m["catchable"]),
            format!("{:.1} s", t["p50_ms"].as_f64().unwrap_or(0.0) / 1000.0),
        ]);
        summary.insert(name.clone(), t);
    }
    let value = serde_json::json!({
        "set": "pr",
        "agents": a.agents,
        "seed": a.seed,
        "rated": !a.no_rate,
        "gold": a.gold.as_ref().map(|p| p.display().to_string()),
        "items": rows,
        "summary": summary,
    });
    let evals = env.dir.join("evals");
    let path = evals.join(format!("{}.json", env.stamp));
    if let Err(e) = private_dir(&evals).and_then(|_| {
        private_file(
            &path,
            &serde_json::to_string_pretty(&value).unwrap_or_default(),
        )
    }) {
        return Out::failure(format!("slm eval: {}: {e}", path.display()));
    }
    let mut text = table(&table_rows);
    text.push_str(&format!("written {}\n", path.display()));
    let mut v = value;
    v["path"] = path.display().to_string().into();
    Out::data(json, v, text)
}
