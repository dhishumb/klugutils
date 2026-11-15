//! `kludge slm bench --set chat | tests` (feature `bundled-llm`): the
//! local chat turn's timings (docs/plans/local-chat.md, Measurement) - see
//! `bench.rs`'s module docs.

use std::time::Instant;

use kludge_agents::aalpaca_lite::model::ComputeChoice;
use kludge_agents::aalpaca_lite::{ChatMessage, LoadOpts, Model};

use super::bench::BenchArgs;
use super::bench::real::{draft, mb, rss};
use super::sets;
use super::{Io, SlmEnv, percentile};
use crate::cli_out::table;
use crate::help_corpus;

/// One turn to time: what is asked, with what.
struct Turn {
    q: String,
    fixed: Vec<kludge_tab_api::Attachment>,
}

fn turns(a: &BenchArgs, tools: &sets::ToolsCorpus) -> Result<Vec<Turn>, String> {
    let n = a.n_given.unwrap_or(usize::MAX);
    if a.set == "chat" {
        let (text, file) = sets::read_set(a.items.as_deref(), sets::CHAT_EVAL)?;
        let file = if file.is_empty() {
            "docs/slm/chat-eval.jsonl".into()
        } else {
            file
        };
        return Ok(sets::parse_chat_eval_in(&text, &file, tools)?
            .into_iter()
            .take(n)
            .map(|c| Turn {
                q: c.q,
                fixed: Vec::new(),
            })
            .collect());
    }
    let (text, file) = sets::read_set(a.items.as_deref(), sets::TESTS_EVAL)?;
    let file = if file.is_empty() {
        "docs/slm/tests-eval.jsonl".into()
    } else {
        file
    };
    Ok(sets::parse_tests_eval(&text, &file)?
        .into_iter()
        .take(n)
        .map(|t| Turn {
            q: sets::TESTS_PROMPT.to_string(),
            fixed: vec![super::eval_chat::selection(&t)],
        })
        .collect())
}

fn ms(s: f64) -> String {
    format!("{:.0} ms", s * 1000.0)
}

/// p50 / p95 of `v` (seconds) as `0.84 s / 1.20 s`.
fn p50_95(v: &[f64]) -> String {
    format!(
        "{:.2} s / {:.2} s",
        percentile(v, 50.0),
        percentile(v, 95.0)
    )
}

/// The rows, as `bench` prints them.
pub(super) fn run(
    env: &SlmEnv,
    a: &BenchArgs,
    io: &mut Io,
) -> Result<(serde_json::Value, String), String> {
    // The run's config's `[[chat.help_docs]]`: the corpus and the fixed
    // prompt a server with it uses (none: 6.3's).
    let tools = sets::tools_corpus(&env.config.chat.help_docs);
    let items = turns(a, &tools)?;
    if items.is_empty() {
        return Err("no items".into());
    }
    let local = &env.config.router.local;
    let mut rows = vec![vec!["row".to_string(), "value".to_string()]];
    rows.push(vec![
        "model / set".into(),
        format!("{} / {}", a.model.display(), a.set),
    ]);
    rows.push(vec![
        "items x runs".into(),
        format!("{} x {}", items.len(), a.runs),
    ]);
    let mut v = serde_json::Map::new();

    // Cold: the help index's build (the corpus embedded) and its size.
    let rss0 = rss();
    let _ = writeln!(io.display, "bench: building the help index...");
    let t0 = Instant::now();
    let (ix, lexical) = sets::cli_index_with(env.embedder.as_ref(), &tools);
    let build_s = t0.elapsed().as_secs_f64();
    let blob = ix
        .vectors()
        .map_or(0, |vs| 12 + vs.len() * vs.first().map_or(0, Vec::len) * 4);
    let rss_ix = rss();
    rows.push(vec![
        "cold: help index build / cached vectors".into(),
        format!(
            "{:.2} s ({} chunks{}) / {} KB",
            build_s,
            ix.chunks.len(),
            lexical
                .as_ref()
                .map(|w| format!(", lexical only: {w}"))
                .unwrap_or_default(),
            blob / 1024
        ),
    ]);
    rows.push(vec![
        "rss: before / after the index (vectors + BM25)".into(),
        format!(
            "{} / {} ({:+} MB)",
            mb(rss0),
            mb(rss_ix),
            (rss_ix as i64 - rss0 as i64) >> 20
        ),
    ]);
    v.insert("index_build_s".into(), build_s.into());
    v.insert("index_chunks".into(), ix.chunks.len().into());
    if let Some(status) = &tools.status {
        rows.push(vec![
            "help docs: tool chunks".into(),
            format!("{} ({status})", tools.chunks.len()),
        ]);
        v.insert("tool_chunks".into(), tools.chunks.len().into());
        v.insert("help_docs".into(), status.clone().into());
    }
    v.insert("index_blob_bytes".into(), blob.into());
    v.insert("rss_before_index".into(), rss0.into());
    v.insert("rss_after_index".into(), rss_ix.into());
    v.insert("lexical_only".into(), lexical.clone().into());

    let compute = match a.compute.as_str() {
        "cpu" => ComputeChoice::Cpu,
        "metal" => ComputeChoice::Metal,
        _ => ComputeChoice::Auto,
    };
    let opts = LoadOpts {
        ctx: local.ctx,
        threads: local.threads,
        compute,
        ..Default::default()
    };
    let t0 = Instant::now();
    let mut m = Model::load(&a.model, &opts).map_err(|e| e.to_string())?;
    let load_s = t0.elapsed().as_secs_f64();
    let system = help_corpus::compact_system_prompt_for(&env.config.chat.help_docs);
    let system_tokens = m
        .encode_prompt(&[ChatMessage::system(system.clone())], false)
        .len();
    rows.push(vec![
        "fixed system prompt (model tokens)".into(),
        system_tokens.to_string(),
    ]);
    v.insert("system_prompt_tokens".into(), system_tokens.into());
    let first_budget = a
        .budgets
        .first()
        .copied()
        .unwrap_or(local.chat_budget_tokens);
    let user_of = |t: &Turn, budget: usize| -> (String, f64, usize) {
        let t0 = Instant::now();
        let p = sets::excerpts(
            &ix,
            env.embedder.as_ref(),
            &t.q,
            !t.fixed.is_empty(),
            budget,
            &Default::default(),
        );
        let retrieval = t0.elapsed().as_secs_f64();
        let mut atts = t.fixed.clone();
        let tokens = p.as_ref().map_or(0, |p| p.tokens);
        atts.extend(p.map(|p| p.attachment));
        (
            kludge_agents::local::user_message(&None, &atts, &t.q),
            retrieval,
            tokens,
        )
    };
    // Cold: the first turn after the load reads the fixed prefix too.
    let (u, _, _) = user_of(&items[0], first_budget);
    let cold = draft(&mut m, &system, &u, local.max_tokens)?;
    rows.push(vec![
        "cold: load / first turn after it (first text, whole)".into(),
        format!(
            "{load_s:.2} s / {:.2} s, {:.2} s ({} prompt tokens)",
            cold.first, cold.total, cold.prompt_tokens
        ),
    ]);
    v.insert("load_s".into(), load_s.into());
    v.insert("cold_first_s".into(), cold.first.into());
    v.insert("cold_total_s".into(), cold.total.into());
    v.insert("path".into(), m.compute_path().as_str().into());

    let mut sweep = serde_json::Map::new();
    for &b in &a.budgets {
        let _ = writeln!(
            io.display,
            "  budget {b}: {} items x {} runs",
            items.len(),
            a.runs
        );
        let mut per: Vec<Vec<(f64, f64)>> = vec![Vec::new(); items.len()];
        let (mut fixed, mut new, mut retr, mut ex_tok) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut overflow = 0usize;
        for _ in 0..a.runs {
            for (k, t) in items.iter().enumerate() {
                let (u, r, et) = user_of(t, b);
                retr.push(r);
                ex_tok.push(et as f64);
                match draft(&mut m, &system, &u, local.max_tokens) {
                    Ok(d) => {
                        per[k].push((d.first, d.total));
                        fixed.push(d.reused as f64);
                        new.push((d.prompt_tokens - d.reused) as f64);
                    }
                    Err(_) => overflow += 1,
                }
            }
        }
        let med = |r: &[(f64, f64)], f: fn(&(f64, f64)) -> f64| {
            percentile(&r.iter().map(f).collect::<Vec<_>>(), 50.0)
        };
        let firsts: Vec<f64> = per
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| med(r, |x| x.0))
            .collect();
        let totals: Vec<f64> = per
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| med(r, |x| x.1))
            .collect();
        rows.push(vec![
            format!("budget {b}: first text p50 / p95"),
            p50_95(&firsts),
        ]);
        rows.push(vec![
            format!("budget {b}: whole answer p50 / p95"),
            p50_95(&totals),
        ]);
        rows.push(vec![
            format!("budget {b}: prompt tokens fixed (reused) / new, p50"),
            format!(
                "{:.0} / {:.0}",
                percentile(&fixed, 50.0),
                percentile(&new, 50.0)
            ),
        ]);
        rows.push(vec![
            format!("budget {b}: retrieval p50 / p95, excerpt tokens p50"),
            format!(
                "{} / {}, {:.0}",
                ms(percentile(&retr, 50.0)),
                ms(percentile(&retr, 95.0)),
                percentile(&ex_tok, 50.0)
            ),
        ]);
        if overflow > 0 {
            rows.push(vec![
                format!("budget {b}: turns over the window"),
                overflow.to_string(),
            ]);
        }
        sweep.insert(
            b.to_string(),
            serde_json::json!({
                "first_p50_s": percentile(&firsts, 50.0),
                "first_p95_s": percentile(&firsts, 95.0),
                "total_p50_s": percentile(&totals, 50.0),
                "total_p95_s": percentile(&totals, 95.0),
                "prompt_fixed_p50": percentile(&fixed, 50.0),
                "prompt_new_p50": percentile(&new, 50.0),
                "retrieval_p50_ms": percentile(&retr, 50.0) * 1000.0,
                "retrieval_p95_ms": percentile(&retr, 95.0) * 1000.0,
                "excerpt_tokens_p50": percentile(&ex_tok, 50.0),
                "over_window": overflow,
            }),
        );
    }
    v.insert("budgets".into(), sweep.into());
    let resident = m.resident_bytes();
    rows.push(vec![
        "resident (model) / process rss".into(),
        format!("{} / {}", mb(resident), mb(rss())),
    ]);
    v.insert("resident_bytes".into(), resident.into());
    drop(m);
    Ok((serde_json::Value::Object(v), table(&rows)))
}
