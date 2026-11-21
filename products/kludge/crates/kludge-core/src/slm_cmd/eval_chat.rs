//! `kludge slm eval --set chat | tests`: the chat's own turn, headless.
//!
//! Every `--agent` answers every item through an `AgentManager` set up as
//! the chat pane's is: a `full` agent gets the whole key reference (the
//! shipped `docs/guides/keys.md` under the prompt's head - the prompt of
//! a session with every tab built), a `retrieved` one the fixed compact prompt plus the item's
//! excerpts from `HelpIndex` over the shipped corpus (the bundled /
//! configured embedder, built in this process) - the same functions a
//! live turn calls. A `help`-less agent gets neither, as in the chat.
//! Each item starts a fresh session (no history between items).
//!
//! - `chat`: `docs/slm/chat-eval.jsonl`; the display shows the question,
//!   the reference answer and its source, the answers as `A` / `B` / `C`.
//! - `tests`: `docs/slm/tests-eval.jsonl`, each function sent as the
//!   selection with "write unit tests for this"; the display shows the
//!   function and, for Python, whether the tests ran green (`pytest` in a
//!   temp dir when it is on `PATH`, else `not run`) - information for the
//!   rater, not a score.
//!
//! - `tools` / `absent`: `docs/slm/tools-eval.jsonl` /
//!   `absent-eval.jsonl` the same way (`--items` another file of the
//!   format), with the run's `[[chat.help_docs]]` tools.
//!
//! **The automatic score** (the primary metric for chat / tools / absent,
//! v4): every answer gets one `score::Label` - `correct` / `wrong_key` /
//! `invented` / `refused` (`score::score_help_in` against the item's gold
//! answer, its source section, the excerpts that agent was sent and the
//! fixed prompt) - printed per agent and per kind (`kludge`, each tool,
//! `absent`) and written per draft and per agent into the eval JSON, with
//! each item's `required` and its excerpts' texts (`excerpts.texts`), so
//! `--rescore <eval.json>` scores a run again offline. The blind sheet
//! stays, second.
//!
//! Ratings, the blind labels, the file and the summary are the commits
//! set's (`eval.rs`); the chat summary is also split by kind (`kludge` /
//! `absent`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use kludge_agents::AgentManager;
use kludge_tab_api::Attachment;

use super::eval::{EvalArgs, label, order, pct, rate, tally};
use super::score::{Grounds, Label, score_help_in};
use super::sets::{self, Answer};
use super::{Io, SlmEnv, percentile, private_dir, private_file};
use crate::cli_out::{Out, table};

/// How long one answer may take before it counts as none.
const ANSWER_LIMIT: Duration = Duration::from_secs(300);

/// One item of either set, as the loop needs it.
struct Item {
    id: String,
    /// `kludge` / `absent` (chat), the language (tests).
    kind: String,
    /// What is sent.
    question: String,
    atts: Vec<Attachment>,
    /// What the rater sees above the answers.
    shown: String,
    record: serde_json::Value,
    /// Python tests get run.
    python: Option<String>,
    /// The automatic score's inputs (chat-format sets): the gold answer,
    /// the source section's text, whether the item is about a feature
    /// that does not exist.
    score: Option<(String, Option<Vec<String>>, String, bool)>,
}

pub(super) fn exec(env: &SlmEnv, a: &EvalArgs, json: bool, io: &mut Io) -> Out {
    let mut cfgs = Vec::new();
    for name in &a.agents {
        match env.config.agent(name) {
            Some(c) => cfgs.push(c.clone()),
            None => {
                return Out::usage_error(
                    super::usage_of("eval"),
                    format!("--agent: no agent `{name}` in [[agents]]"),
                );
            }
        }
    }
    // The `[[chat.help_docs]]` tools the run's config names, read now: the
    // corpus a server with this config builds, and what a tools set's
    // sources resolve against.
    let help_docs = &env.config.chat.help_docs;
    let tools = sets::tools_corpus(help_docs);
    if let Some(s) = &tools.status {
        let _ = writeln!(io.display, "slm eval: {s}");
    }
    for p in &tools.problems {
        let _ = writeln!(io.display, "slm eval: {p}");
    }
    let fixed_prompt = crate::help_corpus::compact_system_prompt_for(help_docs);
    let items = match load_items(a, &tools) {
        Ok(i) if !i.is_empty() => i,
        Ok(_) => return Out::failure(format!("slm eval --set {}: no items", a.set)),
        Err(e) => return Out::failure(format!("slm eval: {e}")),
    };
    // The help the chat pane hands its agents.
    let mut mgr = AgentManager::new(env.config.clone(), env.rt.clone(), env.ctx.clone());
    mgr.set_help_text(Arc::new(crate::app::shipped_help_text()));
    mgr.set_help_compact(Arc::new(crate::help_corpus::compact_system_prompt_for(
        help_docs,
    )));
    let retrieves = cfgs.iter().any(|c| takes_excerpts(&env.config, &c.name));
    let (ix, lexical) = if retrieves {
        let _ = writeln!(io.display, "slm eval: building the help index...");
        let (ix, why) = sets::cli_index_with(env.embedder.as_ref(), &tools);
        (Some(ix), why)
    } else {
        (None, None)
    };
    if let Some(why) = &lexical {
        let _ = writeln!(io.display, "slm eval: excerpts are lexical only ({why})");
    }
    // Counted, never named: the display stays blind.
    let helpless = cfgs
        .iter()
        .filter(|c| !c.roles.iter().any(|r| r == "help"))
        .count();
    if helpless > 0 {
        let _ = writeln!(
            io.display,
            "slm eval: {helpless} agent(s) have no `help` role and answer without the key reference, \
             as in the chat (the file names them)"
        );
    }
    let no_help: Vec<String> = cfgs
        .iter()
        .filter(|c| !c.roles.iter().any(|r| r == "help"))
        .map(|c| c.name.clone())
        .collect();
    let budget = env.config.router.local.chat_budget_tokens;
    let mut ratings: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut by_kind: BTreeMap<(String, String), Vec<u8>> = BTreeMap::new();
    let mut latency: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut first: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut labels_by: BTreeMap<(String, String), BTreeMap<Label, usize>> = BTreeMap::new();
    let mut rows = Vec::new();
    let mut rating_open = !a.no_rate;
    for (i, it) in items.iter().enumerate() {
        let excerpt = ix.as_ref().and_then(|ix| {
            sets::excerpts(
                ix,
                env.embedder.as_ref(),
                &it.question,
                !it.atts.is_empty(),
                budget,
                &Default::default(),
            )
        });
        // What the packed excerpts said, chunk by chunk, as the model read
        // them: they ground a key for an agent that was sent them, and go
        // into the file so a run can be scored again offline.
        let excerpt_texts: Vec<String> = match (&excerpt, &ix) {
            (Some(p), Some(ix)) => p.chunks.iter().map(|&c| ix.chunks[c].excerpt()).collect(),
            _ => Vec::new(),
        };
        let mut drafts = serde_json::Map::new();
        let mut texts: Vec<String> = Vec::new();
        for c in &cfgs {
            let mut atts = it.atts.clone();
            let sent = excerpt.is_some() && takes_excerpts(&env.config, &c.name);
            if let Some(p) = excerpt.as_ref().filter(|_| sent) {
                atts.push(p.attachment.clone());
            }
            // A fresh session per item: no history between items.
            mgr.reset(&c.name);
            let ans = sets::ask(&mut mgr, &c.name, &it.question, atts, ANSWER_LIMIT);
            let ms = ans.total.as_secs_f64() * 1000.0;
            latency.entry(c.name.clone()).or_default().push(ms);
            if let Some(f) = ans.first {
                first
                    .entry(c.name.clone())
                    .or_default()
                    .push(f.as_secs_f64() * 1000.0);
            }
            let pytest = it
                .python
                .as_ref()
                .filter(|_| ans.error.is_none())
                .map(|code| pytest_check(env, code, &ans.text));
            let mut d = serde_json::json!({
                "text": ans.text,
                "latency_ms": ms.round(),
                "first_ms": ans.first.map(|f| (f.as_secs_f64() * 1000.0).round()),
                "error": ans.error,
            });
            if let Some(p) = &pytest {
                d["pytest"] = p.clone().into();
            }
            if let Some((gold, required, source, absent)) = &it.score {
                let g = Grounds {
                    source,
                    excerpts: if sent { &excerpt_texts } else { &[] },
                    fixed: &fixed_prompt,
                };
                let l = score_help_in(&ans.text, gold, required.as_deref(), &g, *absent).label;
                d["label"] = l.word().into();
                d["excerpts_sent"] = sent.into();
                *labels_by
                    .entry((c.name.clone(), it.kind.clone()))
                    .or_default()
                    .entry(l)
                    .or_default() += 1;
            }
            drafts.insert(c.name.clone(), d);
            texts.push(shown_answer(&ans, pytest.as_deref()));
        }
        let ord = order(&a.agents, a.seed, i);
        let labels: serde_json::Map<String, serde_json::Value> = ord
            .iter()
            .enumerate()
            .map(|(n, &k)| (label(n), a.agents[k].clone().into()))
            .collect();
        let _ = writeln!(
            io.display,
            "\n=== {} of {}: {} ({}) ===\n{}",
            i + 1,
            items.len(),
            it.id,
            it.kind,
            it.shown
        );
        if let Some(p) = &excerpt {
            let _ = writeln!(
                io.display,
                "-- excerpts sent to retrieved agents: {} --",
                p.chunks.len()
            );
        }
        for (n, &k) in ord.iter().enumerate() {
            let _ = writeln!(io.display, "-- {} --\n{}", label(n), texts[k]);
        }
        let mut item_ratings = serde_json::Map::new();
        if rating_open {
            let _ = writeln!(
                io.display,
                "rate each 1-3 (3 right as it is, 2 small fixes, 1 wrong or useless):"
            );
            for (n, &k) in ord.iter().enumerate() {
                match rate(io, &label(n)) {
                    Some(r) => {
                        let name = a.agents[k].clone();
                        ratings.entry(name.clone()).or_default().push(r);
                        by_kind
                            .entry((name.clone(), it.kind.clone()))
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
        let mut row = it.record.clone();
        row["labels"] = labels.into();
        row["drafts"] = drafts.into();
        row["ratings"] = item_ratings.into();
        if let Some(p) = &excerpt {
            row["excerpts"] = serde_json::json!({
                "chunks": p.chunks.iter().map(|&c| ix.as_ref().map(|x| x.chunks[c].source.clone())).collect::<Vec<_>>(),
                "tokens": p.tokens,
                "texts": excerpt_texts,
            });
        }
        rows.push(row);
    }
    let kinds: Vec<String> = {
        let mut k: Vec<String> = items.iter().map(|i| i.kind.clone()).collect();
        k.sort();
        k.dedup();
        k
    };
    let mut summary = serde_json::Map::new();
    let mut table_rows = vec![vec![
        "agent".to_string(),
        "rated".into(),
        "mean".into(),
        "3s".into(),
        "2s+3s".into(),
        "p50".into(),
        "first p50".into(),
    ]];
    for name in &a.agents {
        let r = ratings.get(name).cloned().unwrap_or_default();
        let l = latency.get(name).cloned().unwrap_or_default();
        let f = first.get(name).cloned().unwrap_or_default();
        let mut t = tally(&r, &l);
        t["first_p50_ms"] = percentile(&f, 50.0).into();
        let per_kind: serde_json::Map<String, serde_json::Value> = kinds
            .iter()
            .filter_map(|k| {
                by_kind
                    .get(&(name.clone(), k.clone()))
                    .map(|v| (k.clone(), tally(v, &[])))
            })
            .collect();
        t["kinds"] = per_kind.into();
        if !labels_by.is_empty() {
            t["labels"] = label_json(&labels_by, name, &kinds);
        }
        table_rows.push(vec![
            name.clone(),
            t["rated"].to_string(),
            format!("{:.2}", t["mean"].as_f64().unwrap_or(0.0)),
            pct(t["share_3"].as_f64()),
            pct(t["share_2_3"].as_f64()),
            format!("{:.1} s", t["p50_ms"].as_f64().unwrap_or(0.0) / 1000.0),
            format!("{:.1} s", percentile(&f, 50.0) / 1000.0),
        ]);
        summary.insert(name.clone(), t);
    }
    let value = serde_json::json!({
        "set": a.set,
        "agents": a.agents,
        "seed": a.seed,
        "rated": !a.no_rate,
        "chat_budget_tokens": budget,
        "excerpts_lexical_only": lexical,
        "agents_without_help_role": no_help,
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
    let mut text = String::new();
    if !labels_by.is_empty() {
        text.push_str(&label_table(&labels_by, &a.agents, &kinds));
        text.push('\n');
    }
    text.push_str(&table(&table_rows));
    text.push_str(&format!("written {}\n", path.display()));
    let mut v = value;
    v["path"] = path.display().to_string().into();
    Out::data(json, v, text)
}

/// The labels of `agent` per kind and in all, as counts and shares.
fn label_json(by: &BTreeMap<(String, String), BTreeMap<Label, usize>>, agent: &str, kinds: &[String]) -> serde_json::Value {
    let one = |counts: &BTreeMap<Label, usize>| {
        let n: usize = counts.values().sum();
        let mut v = serde_json::json!({"n": n});
        for l in Label::ALL {
            let c = counts.get(&l).copied().unwrap_or(0);
            v[l.word()] = c.into();
            v[format!("{}_share", l.word())] = (if n == 0 { 0.0 } else { c as f64 / n as f64 }).into();
        }
        v
    };
    let mut all: BTreeMap<Label, usize> = BTreeMap::new();
    let mut out = serde_json::Map::new();
    for k in kinds {
        if let Some(c) = by.get(&(agent.to_string(), k.clone())) {
            for (l, n) in c {
                *all.entry(*l).or_default() += n;
            }
            out.insert(k.clone(), one(c));
        }
    }
    out.insert("all".into(), one(&all));
    out.into()
}

/// `agent  kind  n  correct  wrong_key  invented  refused`, a row per
/// agent and kind and one for all its items.
fn label_table(by: &BTreeMap<(String, String), BTreeMap<Label, usize>>, agents: &[String], kinds: &[String]) -> String {
    let mut rows = vec![vec![
        "agent".to_string(),
        "kind".into(),
        "n".into(),
        "correct".into(),
        "wrong_key".into(),
        "invented".into(),
        "refused".into(),
    ]];
    for a in agents {
        let mut all: BTreeMap<Label, usize> = BTreeMap::new();
        let mut row = |k: &str, c: &BTreeMap<Label, usize>| {
            let n: usize = c.values().sum();
            let mut r = vec![a.clone(), k.to_string(), n.to_string()];
            for l in Label::ALL {
                let x = c.get(&l).copied().unwrap_or(0);
                r.push(format!("{x} ({})", pct(Some(if n == 0 { 0.0 } else { x as f64 / n as f64 }))));
            }
            rows.push(r);
        };
        for k in kinds {
            if let Some(c) = by.get(&(a.clone(), k.clone())) {
                for (l, n) in c {
                    *all.entry(*l).or_default() += n;
                }
                row(k, c);
            }
        }
        if !all.is_empty() {
            row("all", &all);
        }
    }
    table(&rows)
}

/// The text a set's source names, headings included (the model sees each
/// excerpt under its heading): every part of the section, in `full_corpus`
/// for a kludge source, the tools' chunks for a tool's; empty for none.
pub(crate) fn source_text(source: Option<&str>, tools: &sets::ToolsCorpus) -> String {
    let Some(src) = source else {
        return String::new();
    };
    let chunks = if crate::help_corpus::tool_of_source(src).is_some() {
        tools.chunks.as_slice()
    } else {
        sets::full_corpus()
    };
    match crate::help_corpus::resolve_source(chunks, src) {
        Ok(idx) => idx
            .iter()
            .map(|&i| format!("{}\n{}", chunks[i].heading, chunks[i].text))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(_) => String::new(),
    }
}

fn load_items(a: &EvalArgs, tools: &sets::ToolsCorpus) -> Result<Vec<Item>, String> {
    let shipped = match a.set.as_str() {
        "chat" => Some((sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl")),
        "tools" => Some((sets::TOOLS_EVAL, "docs/slm/tools-eval.jsonl")),
        "absent" => Some((sets::ABSENT_EVAL, "docs/slm/absent-eval.jsonl")),
        _ => None,
    };
    if let Some((shipped, name)) = shipped {
        let (text, file) = sets::read_set(a.items.as_deref(), shipped)?;
        let file = if file.is_empty() { name.into() } else { file };
        let items = sets::parse_chat_eval_in(&text, &file, tools)?;
        return Ok(items
            .into_iter()
            .take(a.n)
            .map(|c| Item {
                shown: format!(
                    "-- question --\n{}\n-- reference answer ({}) --\n{}",
                    c.q,
                    c.source.clone().unwrap_or_else(|| match c.kind.as_str() {
                        "absent" | "kludge" => "not in kludge".to_string(),
                        tool => format!("not in {tool}"),
                    }),
                    c.a
                ),
                record: serde_json::json!({
                    "id": c.id, "kind": c.kind, "question": c.q, "reference": c.a, "source": c.source,
                    "required": c.required,
                }),
                score: Some((
                    c.a.clone(),
                    c.required.clone(),
                    source_text(c.source.as_deref(), tools),
                    c.kind == "absent" || c.source.is_none(),
                )),
                id: c.id,
                kind: c.kind,
                question: c.q,
                atts: Vec::new(),
                python: None,
            })
            .collect());
    }
    let (text, file) = sets::read_set(a.items.as_deref(), sets::TESTS_EVAL)?;
    let file = if file.is_empty() {
        "docs/slm/tests-eval.jsonl".into()
    } else {
        file
    };
    let items = sets::parse_tests_eval(&text, &file)?;
    Ok(items
        .into_iter()
        .take(a.n)
        .map(|t| Item {
            shown: format!(
                "-- function ({}, {}) --\n{}",
                t.lang,
                t.name,
                t.code.trim_end()
            ),
            record: serde_json::json!({"id": t.id, "lang": t.lang, "name": t.name, "code": t.code}),
            atts: vec![selection(&t)],
            python: (t.lang == "python").then(|| t.code.clone()),
            score: None,
            id: t.id,
            kind: t.lang,
            question: sets::TESTS_PROMPT.to_string(),
        })
        .collect())
}

/// A tests item's function as the editor's `<leader> t a` queues a
/// selection.
pub(crate) fn selection(t: &sets::TestItem) -> Attachment {
    let ext = match t.lang.as_str() {
        "python" => "py",
        "javascript" => "js",
        _ => "rs",
    };
    let n = t.code.lines().count().max(1);
    Attachment::Text {
        label: format!("selection | {}.{ext}:1-{n}", t.name),
        body: t.code.clone(),
    }
}

fn shown_answer(a: &Answer, pytest: Option<&str>) -> String {
    let mut s = if a.text.trim().is_empty() {
        format!(
            "(no answer{})",
            a.error
                .as_deref()
                .map(|e| format!(": {e}"))
                .unwrap_or_default()
        )
    } else {
        a.text.trim().to_string()
    };
    if let Some(p) = pytest {
        s.push_str(&format!("\n  [pytest: {p}]"));
    }
    s
}

/// The first fenced code block of `reply` (else the whole reply).
pub(crate) fn code_block(reply: &str) -> String {
    let mut lines = reply.lines();
    let mut out = Vec::new();
    let mut inside = false;
    for l in lines.by_ref() {
        if l.trim_start().starts_with("```") {
            if inside {
                return out.join("\n");
            }
            inside = true;
            continue;
        }
        if inside {
            out.push(l);
        }
    }
    if inside {
        out.join("\n")
    } else {
        reply.to_string()
    }
}

/// The test file `pytest` runs: the function, then the generated tests
/// without their imports of the function (it is defined above them).
pub(crate) fn pytest_file(function: &str, reply: &str) -> String {
    let tests = code_block(reply);
    let kept: Vec<&str> = tests
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("from ") && t.contains(" import ") && !t.starts_with("from __future__"))
                || t.starts_with("from typing")
                || t.starts_with("from collections")
                || t.starts_with("from math")
        })
        .collect();
    format!("{}\n\n{}\n", function.trim_end(), kept.join("\n"))
}

/// Run the generated tests with `pytest` (when the environment found one
/// on `PATH`): `passed: 4 passed in 0.01s` / `failed: ...` / `not run`.
fn pytest_check(env: &SlmEnv, function: &str, reply: &str) -> String {
    let Some(pytest) = &env.pytest else {
        return "not run (no pytest on PATH)".into();
    };
    let dir = std::env::temp_dir().join(format!(
        "kludge-slm-pytest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if std::fs::create_dir_all(&dir).is_err() {
        return "not run (no temp dir)".into();
    }
    let file = dir.join("test_generated.py");
    if std::fs::write(&file, pytest_file(function, reply)).is_err() {
        return "not run (could not write the test file)".into();
    }
    let out = run_with_limit(
        std::process::Command::new(pytest)
            .args(["-q", "-p", "no:cacheprovider", "test_generated.py"])
            .current_dir(&dir),
        Duration::from_secs(60),
    );
    let _ = std::fs::remove_dir_all(&dir);
    match out {
        Ok((ok, text)) => {
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            let last = last.trim_matches('=').trim();
            if ok {
                format!("passed: {last}")
            } else {
                format!("failed: {last}")
            }
        }
        Err(e) => format!("not run ({e})"),
    }
}

/// Run `cmd` (stdout captured to a file, so a chatty test cannot fill a
/// pipe), killing it past `limit`: whether it succeeded, and its output.
fn run_with_limit(
    cmd: &mut std::process::Command,
    limit: Duration,
) -> Result<(bool, String), String> {
    let out_path =
        std::env::temp_dir().join(format!("kludge-slm-pytest-{}.out", std::process::id()));
    let out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break Some(s),
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let text = std::fs::read_to_string(&out_path).unwrap_or_default();
    let _ = std::fs::remove_file(&out_path);
    match status {
        Some(s) => Ok((s.success(), text)),
        None => Ok((false, format!("timed out after {} s", limit.as_secs()))),
    }
}

/// `kludge slm eval --rescore <eval.json>`: the drafts of a saved chat /
/// tools / absent eval scored again with today's scorer, the corpus and
/// the run's config's tools; nothing runs, nothing is written.
pub(super) fn rescore(env: &SlmEnv, path: &std::path::Path, json: bool) -> Out {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Out::failure(format!("slm eval --rescore: {}: {e}", path.display())),
    };
    let saved: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return Out::failure(format!("slm eval --rescore: {}: {e}", path.display())),
    };
    let help_docs = &env.config.chat.help_docs;
    let tools = sets::tools_corpus(help_docs);
    let fixed = crate::help_corpus::compact_system_prompt_for(help_docs);
    match rescore_value(&saved, &tools, &fixed) {
        Ok(mut r) => {
            let mut out_text = String::new();
            for n in &r.notes {
                out_text.push_str(n);
                out_text.push('\n');
            }
            out_text.push_str(&r.table);
            r.value["path"] = path.display().to_string().into();
            Out::data(json, r.value, out_text)
        }
        Err(e) => Out::failure(format!("slm eval --rescore: {}: {e}", path.display())),
    }
}

/// What [`rescore_value`] gives back: the label table, one line per thing
/// it had to make up for (an old file), and the JSON.
pub(crate) struct Rescored {
    pub table: String,
    pub notes: Vec<String>,
    pub value: serde_json::Value,
}

/// A saved eval file's drafts scored again ([`super::score::score_help_in`]):
/// each item's gold (`reference`), `required` (recorded, else the shipped
/// set's item of that id), source section (`tools` for a tool's), the
/// excerpts it recorded (`excerpts.texts`; an older file's recorded
/// sections rebuilt from the current corpus, said in a note) and `fixed`.
pub(crate) fn rescore_value(
    saved: &serde_json::Value,
    tools: &sets::ToolsCorpus,
    fixed: &str,
) -> Result<Rescored, String> {
    let set = saved["set"].as_str().unwrap_or_default();
    let shipped = match set {
        "chat" => (sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl"),
        "tools" => (sets::TOOLS_EVAL, "docs/slm/tools-eval.jsonl"),
        "absent" => (sets::ABSENT_EVAL, "docs/slm/absent-eval.jsonl"),
        other => {
            return Err(format!(
                "set `{other}`: only a chat, tools or absent eval file is scored"
            ));
        }
    };
    let rows = saved["items"]
        .as_array()
        .ok_or_else(|| "no `items` list".to_string())?;
    let agents: Vec<String> = saved["agents"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    // The shipped set's `required` lists by id, for a file that predates them.
    let by_id: BTreeMap<String, Option<Vec<String>>> =
        sets::parse_chat_eval_in(shipped.0, shipped.1, tools)
            .map(|v| v.into_iter().map(|c| (c.id, c.required)).collect())
            .unwrap_or_default();
    let mut notes = Vec::new();
    let (mut req_from_set, mut req_unknown, mut rebuilt) = (0usize, 0usize, 0usize);
    let mut labels_by: BTreeMap<(String, String), BTreeMap<Label, usize>> = BTreeMap::new();
    let mut changed = 0usize;
    let mut out_items = Vec::new();
    for row in rows {
        let (Some(id), Some(gold)) = (row["id"].as_str(), row["reference"].as_str()) else {
            continue;
        };
        let kind = row["kind"].as_str().unwrap_or_default().to_string();
        let source = row["source"].as_str();
        let absent = kind == "absent" || source.is_none();
        let required: Option<Vec<String>> = match row.get("required") {
            Some(serde_json::Value::Array(a)) => Some(
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect(),
            ),
            Some(serde_json::Value::Null) => None,
            _ => match by_id.get(id) {
                Some(r) => {
                    req_from_set += 1;
                    r.clone()
                }
                None => {
                    req_unknown += 1;
                    None
                }
            },
        };
        let source_text = source_text(source, tools);
        let excerpts: Vec<String> = match row["excerpts"]["texts"].as_array() {
            Some(t) => t
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
            None => match row["excerpts"]["chunks"].as_array() {
                Some(c) => {
                    rebuilt += 1;
                    rebuild_excerpts(c, tools)
                }
                None => Vec::new(),
            },
        };
        let mut drafts = serde_json::Map::new();
        if let Some(d) = row["drafts"].as_object() {
            for (agent, draft) in d {
                let Some(answer) = draft["text"].as_str() else {
                    continue;
                };
                let sent = draft["excerpts_sent"].as_bool().unwrap_or(true);
                let g = super::score::Grounds {
                    source: &source_text,
                    excerpts: if sent { &excerpts } else { &[] },
                    fixed,
                };
                let s = super::score::score_help_in(answer, gold, required.as_deref(), &g, absent);
                let was = draft["label"].as_str().map(str::to_string);
                if was.as_deref() != Some(s.label.word()) {
                    changed += 1;
                }
                *labels_by
                    .entry((agent.clone(), kind.clone()))
                    .or_default()
                    .entry(s.label)
                    .or_default() += 1;
                drafts.insert(
                    agent.clone(),
                    serde_json::json!({
                        "label": s.label.word(), "was": was, "keys": s.keys,
                        "ungrounded": s.ungrounded, "missing": s.missing,
                    }),
                );
            }
        }
        out_items.push(serde_json::json!({"id": id, "kind": kind, "drafts": drafts}));
    }
    if req_from_set > 0 {
        notes.push(format!(
            "rescore: {req_from_set} item(s) recorded no `required`: taken from {} by id{}",
            shipped.1,
            if req_unknown > 0 {
                format!(" ({req_unknown} not there: every gold key required)")
            } else {
                String::new()
            }
        ));
    } else if req_unknown > 0 {
        notes.push(format!(
            "rescore: {req_unknown} item(s) recorded no `required` and {} has none for them: every gold key required",
            shipped.1
        ));
    }
    if rebuilt > 0 {
        notes.push(format!(
            "rescore: {rebuilt} item(s) have no excerpts.texts: rebuilt from their recorded sections \
             against the current corpus (every part of each section, which can be more than was packed)"
        ));
    }
    let mut kinds: Vec<String> = labels_by.keys().map(|(_, k)| k.clone()).collect();
    kinds.sort();
    kinds.dedup();
    let mut names = agents;
    for (a, _) in labels_by.keys() {
        if !names.contains(a) {
            names.push(a.clone());
        }
    }
    let n: usize = labels_by.values().flat_map(|c| c.values()).sum();
    notes.push(format!(
        "rescore: {changed} of {n} label(s) differ from the file's"
    ));
    let summary: serde_json::Map<String, serde_json::Value> = names
        .iter()
        .map(|a| (a.clone(), label_json(&labels_by, a, &kinds)))
        .collect();
    Ok(Rescored {
        table: label_table(&labels_by, &names, &kinds),
        notes,
        value: serde_json::json!({
            "set": set, "agents": names, "changed": changed, "rebuilt_excerpts": rebuilt,
            "required_from_set": req_from_set, "items": out_items, "summary": summary,
        }),
    })
}

/// An older eval file's recorded excerpt sections (`excerpts.chunks`:
/// sources, one per packed part) as excerpt texts from the current corpus:
/// every part of each section, once.
fn rebuild_excerpts(chunks: &[serde_json::Value], tools: &sets::ToolsCorpus) -> Vec<String> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for src in chunks.iter().filter_map(|c| c.as_str()) {
        if seen.contains(&src) {
            continue;
        }
        seen.push(src);
        let corpus = if crate::help_corpus::tool_of_source(src).is_some() {
            tools.chunks.as_slice()
        } else {
            sets::full_corpus()
        };
        if let Ok(idx) = crate::help_corpus::resolve_source(corpus, src) {
            out.extend(idx.iter().map(|&i| corpus[i].excerpt()));
        }
    }
    out
}

/// Whether the eval sends `agent` the retrieved excerpts: a `retrieved`
/// agent, or a `search` one (7.6's local default) - the eval measures
/// the model's answer, which a search agent's chat turn no longer asks
/// for; its model is asked as a retrieved one would be.
fn takes_excerpts(config: &kludge_config::Config, agent: &str) -> bool {
    crate::chat::wants_help_excerpts(config, agent) || crate::chat::wants_key_search(config, agent)
}
