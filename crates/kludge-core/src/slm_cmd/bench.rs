//! `kludge slm bench --model <gguf>`: the plan's runtime rows for one
//! model, in this process (docs/plans/local-model.md, Measurement):
//!
//! - load time: the first load in the process ("cold" - the OS page
//!   cache may still hold the file; purging it needs root), then a reload;
//! - prompt reading (tokens/s) on the commit prompt nearest 3,000 tokens
//!   (the Copilot budget, the K/V cache emptied before each run);
//! - per prompt budget (`--budgets`, default 800 / 400 / 200 diff lines,
//!   the local prompt shape): over the newest `--n` commits within
//!   `[router.local] max_changed_lines` of `--commits`, time to first text
//!   and the whole draft, p50 / p95 across commits of each commit's median
//!   over `--runs`; generation tokens/s; the drafts run in order, so each
//!   reuses the shared system prompt's K/V from the one before, as the tab
//!   does;
//! - a chat-sized prompt (a question over ~300 tokens of key reference) as
//!   the chat bar's stand-in (the chat path itself is not headless);
//! - resident bytes while loaded, and this process's RSS before any load,
//!   after configuring `[router.local]` (no load), while loaded and after
//!   the model is dropped;
//! - each of the Metal and the portable path (`--compute both`).
//!
//! `--set chat` / `--set tests` (docs/plans/local-chat.md, Measurement)
//! time the local chat turn instead, over `docs/slm/chat-eval.jsonl` /
//! `tests-eval.jsonl` (`--items` another file, `--n` the first n): the
//! fixed system prompt and the user message a live `retrieved` turn
//! sends (the same functions), per `--budgets` (`[router.local]
//! chat_budget_tokens` values, default 700; the sweep is `400,700,1000`)
//! - time to first text and to the whole answer, p50 / p95 across items
//! of each item's median over `--runs`; the prompt tokens per turn split
//! into fixed (reused from the last prompt) and new; retrieval (the query
//! embedded, ranked, packed); the cold costs - the help index's build
//! (the corpus embedded) and its cached size, the first turn after a load
//! - and the RSS the index adds.

use std::path::PathBuf;

use super::{Io, SlmEnv};
use crate::cli_out::{Args, Out, Usage};

/// `slm bench`'s flags.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BenchArgs {
    /// `commits` (the default), `chat` or `tests`.
    pub set: String,
    /// `--items <file>`: a chat / tests set in place of the shipped one.
    pub items: Option<PathBuf>,
    /// `--n` as given (`None`: 20 commits, every chat / tests item).
    pub n_given: Option<usize>,
    pub model: PathBuf,
    pub commits: Option<PathBuf>,
    pub n: usize,
    pub runs: usize,
    pub compute: String,
    pub budgets: Vec<usize>,
}

pub(super) fn parse(a: &mut Args) -> Result<BenchArgs, Usage> {
    let model = a
        .value(&["--model"])?
        .map(PathBuf::from)
        .ok_or_else(|| Usage("--model <gguf> is required".into()))?;
    let set = a.value(&["--set"])?.unwrap_or_else(|| "commits".into());
    if !matches!(set.as_str(), "commits" | "chat" | "tests") {
        return Err(Usage(format!("--set: `{set}` is not commits, chat or tests")));
    }
    let compute = a.value(&["--compute"])?.unwrap_or_else(|| "both".into());
    if !matches!(compute.as_str(), "both" | "auto" | "metal" | "cpu") {
        return Err(Usage(format!("--compute: `{compute}` is not both, auto, metal or cpu")));
    }
    let budgets = match a.value(&["--budgets"])? {
        None if set == "chat" => vec![700],
        None if set == "tests" => vec![700],
        None => vec![800, 400, 200],
        Some(s) => s
            .split(',')
            .map(|x| {
                x.trim()
                    .parse::<usize>()
                    .map_err(|_| Usage(format!("--budgets: not a number: {x}")))
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    let n_given = match a.value(&["--n", "-n"])? {
        None => None,
        Some(v) => Some(v.parse().map_err(|_| Usage(format!("--n: not a number: {v}")))?),
    };
    Ok(BenchArgs {
        set,
        items: a.value(&["--items"])?.map(PathBuf::from),
        n_given,
        model,
        commits: a.value(&["--commits"])?.map(PathBuf::from),
        n: n_given.unwrap_or(20),
        runs: a.number(&["--runs"], 3)?.max(1),
        compute,
        budgets,
    })
}

#[cfg(not(feature = "bundled-llm"))]
pub(super) fn exec(_: &SlmEnv, _: &BenchArgs, _: bool, _: &mut Io) -> Out {
    Out::failure("slm bench: this kludge was built without bundled-llm")
}

#[cfg(feature = "bundled-llm")]
pub(super) fn exec(env: &SlmEnv, a: &BenchArgs, json: bool, io: &mut Io) -> Out {
    match real::run(env, a, io) {
        Ok((value, text)) => Out::data(json, value, text),
        Err(e) => Out::failure(format!("slm bench: {e}")),
    }
}

#[cfg(feature = "bundled-llm")]
pub(crate) mod real {
    use std::time::Instant;

    use kludge_agents::aalpaca_lite::model::ComputeChoice;
    use kludge_agents::aalpaca_lite::{ChatMessage, GenOpts, LoadOpts, Model};
    use kludge_tab_git::draft_prompt::{COMMIT_SYSTEM_PROMPT, DiffBudget, change_size, commit_user_prompt};

    use super::super::eval::{Item, items_from_repo};
    use super::super::{Io, SlmEnv, percentile};
    use super::BenchArgs;
    use crate::cli_out::table;

    /// This process's resident set, in bytes.
    pub(crate) fn rss() -> u64 {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let pid = sysinfo::Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::new().with_memory(),
        );
        sys.process(pid).map(|p| p.memory()).unwrap_or(0)
    }

    /// This process's physical footprint (what the OS charges it, as
    /// Activity Monitor's Memory column): unlike RSS it leaves out pages
    /// the allocator has freed and marked reusable, which macOS's malloc
    /// keeps mapped after a big free.
    #[cfg(target_os = "macos")]
    pub(super) fn footprint() -> u64 {
        // SAFETY: `info` is a plain C struct, zeroed; the call fills it
        // for this process's own pid and the matching flavor.
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as libc::c_int,
                libc::RUSAGE_INFO_V2,
                &mut info as *mut libc::rusage_info_v2 as *mut libc::rusage_info_t,
            )
        };
        if rc == 0 { info.ri_phys_footprint } else { 0 }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn footprint() -> u64 {
        rss()
    }

    /// RSS once a drop has been given back: macOS releases a dropped
    /// model's Metal buffers and mapping over a second or two, so the RSS
    /// read right after the drop still counts them. Polled every 500 ms
    /// until it stops falling (at most 10 s): a measurement, not a test.
    fn settled_rss() -> u64 {
        let mut last = rss();
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let now = rss();
            if now + (1 << 20) >= last {
                return now.min(last);
            }
            last = now;
        }
        last
    }

    pub(crate) fn mb(b: u64) -> String {
        format!("{} MB", b >> 20)
    }

    fn median(v: &mut [f64]) -> f64 {
        percentile(v, 50.0)
    }

    pub(crate) struct Draft {
        pub first: f64,
        pub total: f64,
        pub decode_tps: f64,
        pub prompt_tokens: usize,
        pub reused: usize,
        pub text: String,
    }

    pub(crate) fn draft(m: &mut Model, system: &str, user: &str, max_tokens: usize) -> Result<Draft, String> {
        let msgs = [ChatMessage::system(system), ChatMessage::user(user)];
        let opts = GenOpts {
            max_tokens,
            ..Default::default()
        };
        let t0 = Instant::now();
        let text = m.generate(&msgs, &opts, &mut |_| true).map_err(|e| e.to_string())?;
        let total = t0.elapsed().as_secs_f64();
        let s = m.last_stats();
        Ok(Draft {
            first: s.first_token.map_or(total, |d| d.as_secs_f64()),
            total,
            decode_tps: s.decode_tps(),
            prompt_tokens: s.prompt_tokens,
            reused: s.reused_tokens,
            text,
        })
    }

    /// The `n` newest commits within the local size limit.
    fn commits(env: &SlmEnv, a: &BenchArgs) -> Result<Vec<Item>, String> {
        let Some(repo) = &a.commits else {
            return Ok(Vec::new());
        };
        let limit = env.config.router.local.max_changed_lines;
        let all = items_from_repo(repo, (a.n * 6).max(60))?;
        let mut keep: Vec<Item> = all
            .iter()
            .filter(|i| limit == 0 || change_size(&i.diff).lines <= limit)
            .take(a.n)
            .cloned()
            .collect();
        if keep.is_empty() {
            keep = all.into_iter().take(a.n).collect();
        }
        Ok(keep)
    }

    /// The commit prompt (Copilot budget) nearest 3,000 tokens.
    fn three_k_prompt(m: &Model, env: &SlmEnv, a: &BenchArgs) -> Option<String> {
        let repo = a.commits.as_ref()?;
        let items = items_from_repo(repo, 200).ok()?;
        let _ = env;
        items
            .iter()
            .map(|i| commit_user_prompt(&i.stat, &i.diff, DiffBudget::COPILOT))
            .min_by_key(|p| {
                let n = m.encode_prompt(
                    &[ChatMessage::system(COMMIT_SYSTEM_PROMPT), ChatMessage::user(p.clone())],
                    false,
                )
                .len();
                n.abs_diff(3000)
            })
    }

    /// ~300 tokens of key reference and a question: the chat bar's
    /// stand-in.
    const CHAT_SYSTEM: &str = "You answer questions about kludge, a terminal workbench, from the key reference below. Answer in one or two sentences; say so when the reference does not cover it.\n\n\
        Global keys: ? opens the keybinding modal on Here; F1 does the same from tabs that capture input; <leader> ? too. q quits (asks first). Tab / S-Tab cycle tabs. 1..9 jump to tab N. <leader> 1..9 jump to tab N. <leader> <leader> e / g / h / c / n / s / f bring Editor / Git / HTTP / Cloud / Notes / Settings / Files forward. <leader> <leader> <leader> opens the session switcher. F4 opens the command palette. <leader> f / F3 open workspace search in Files mode; Tab cycles Files / Text / RAG / Ask. <leader> / opens Text search. i focuses the chat input; <leader> i from every tab. Esc returns to the tab. <leader> c cycles chat collapsed / normal / maximized. <leader> s cycles the inline terminal. <leader> p opens the profile picker. ! suspends to $SHELL. ~ toggles the system / process popup.\n\
        Git tab: c commits with an LLM draft in an inline editor; :wq commits, :q! aborts. s / u stage / unstage, + stages all, U unstages all, d discards. P pushes, p pulls. Enter opens the review view. W opens the ship pipeline.";

    struct PathResult {
        rows: Vec<Vec<String>>,
        value: serde_json::Value,
    }

    pub(super) fn run(env: &SlmEnv, a: &BenchArgs, io: &mut Io) -> Result<(serde_json::Value, String), String> {
        if !a.model.is_file() {
            return Err(format!("no model at {}", a.model.display()));
        }
        if a.set != "commits" {
            return crate::slm_cmd::chat_bench::run(env, a, io);
        }
        let rss_start = rss();
        let fp_start = footprint();
        // `Services` configures `[router.local]` at start; nothing loads.
        crate::slm_cmd::configure_local(&env.config);
        let rss_configured = rss();
        let fp_configured = footprint();
        let items = commits(env, a)?;
        let paths: Vec<(&str, ComputeChoice)> = match a.compute.as_str() {
            "metal" => vec![("metal", ComputeChoice::Metal)],
            "cpu" => vec![("cpu", ComputeChoice::Cpu)],
            "auto" => vec![("auto", ComputeChoice::Auto)],
            _ if cfg!(target_os = "macos") => {
                vec![("metal", ComputeChoice::Metal), ("cpu", ComputeChoice::Cpu)]
            }
            _ => vec![("cpu", ComputeChoice::Cpu)],
        };
        let mut all_rows = vec![vec!["row".to_string(), "value".to_string()]];
        all_rows.push(vec![
            "model".into(),
            a.model.display().to_string(),
        ]);
        all_rows.push(vec![
            "commits".into(),
            format!("{} (within {} changed lines), {} run(s) each", items.len(), env.config.router.local.max_changed_lines, a.runs),
        ]);
        all_rows.push(vec![
            "rss: start / after configure (no load)".into(),
            format!("{} / {}", mb(rss_start), mb(rss_configured)),
        ]);
        let mut paths_json = serde_json::Map::new();
        for (name, choice) in paths {
            let _ = writeln!(io.display, "bench: {name} path...");
            match one_path(env, a, &items, choice, io) {
                Ok(r) => {
                    for mut row in r.rows {
                        row[0] = format!("{name}: {}", row[0]);
                        all_rows.push(row);
                    }
                    paths_json.insert(name.to_string(), r.value);
                }
                Err(e) => {
                    all_rows.push(vec![format!("{name}"), format!("failed: {e}")]);
                    paths_json.insert(name.to_string(), serde_json::json!({"error": e}));
                }
            }
        }
        let rss_end = settled_rss();
        let fp_end = footprint();
        all_rows.push(vec![
            "rss: end (every model dropped)".into(),
            format!("{} ({:+} MB vs start)", mb(rss_end), (rss_end as i64 - rss_start as i64) >> 20),
        ]);
        all_rows.push(vec![
            "footprint: start / after configure / end".into(),
            format!("{} / {} / {}", mb(fp_start), mb(fp_configured), mb(fp_end)),
        ]);
        let value = serde_json::json!({
            "model": a.model.display().to_string(),
            "commits": items.len(),
            "runs": a.runs,
            "rss_start": rss_start,
            "rss_configured": rss_configured,
            "rss_end": rss_end,
            "footprint_start": fp_start,
            "footprint_configured": fp_configured,
            "footprint_end": fp_end,
            "paths": paths_json,
        });
        Ok((value, table(&all_rows)))
    }

    fn one_path(
        env: &SlmEnv,
        a: &BenchArgs,
        items: &[Item],
        choice: ComputeChoice,
        io: &mut Io,
    ) -> Result<PathResult, String> {
        let local = &env.config.router.local;
        let opts = LoadOpts {
            ctx: local.ctx,
            threads: local.threads,
            compute: choice,
            ..Default::default()
        };
        let rss_before = rss();
        let fp_before = footprint();
        let t0 = Instant::now();
        let m = Model::load(&a.model, &opts).map_err(|e| e.to_string())?;
        let load_cold = t0.elapsed().as_secs_f64();
        drop(m);
        let t0 = Instant::now();
        let mut m = Model::load(&a.model, &opts).map_err(|e| e.to_string())?;
        let load_warm = t0.elapsed().as_secs_f64();
        let path = m.compute_path().as_str();
        let template = m.template().to_string();
        let mut rows = Vec::new();
        let mut v = serde_json::Map::new();
        rows.push(vec!["path / template".into(), format!("{path} / {template}")]);
        rows.push(vec![
            "load first / reload".into(),
            format!("{load_cold:.2} s / {load_warm:.2} s"),
        ]);
        v.insert("path".into(), path.into());
        v.insert("load_first_s".into(), load_cold.into());
        v.insert("load_reload_s".into(), load_warm.into());

        // Prompt reading on the ~3,000-token prompt, the cache emptied.
        if let Some(p) = three_k_prompt(&m, env, a) {
            let mut tps = Vec::new();
            let mut n_tok = 0;
            for _ in 0..a.runs {
                m.reset();
                let d = draft(&mut m, COMMIT_SYSTEM_PROMPT, &p, 1)?;
                n_tok = d.prompt_tokens;
                tps.push(m.last_stats().prefill_tps());
            }
            let t = median(&mut tps);
            rows.push(vec![
                format!("prompt reading ({n_tok} tokens, cache empty)"),
                format!("{t:.0} tok/s ({:.2} s)", n_tok as f64 / t.max(1e-9)),
            ]);
            v.insert("prefill_3k_tokens".into(), n_tok.into());
            v.insert("prefill_3k_tps".into(), t.into());
        }

        // The drafts, per budget.
        let mut sweep = serde_json::Map::new();
        let mut first_text = None;
        for &b in &a.budgets {
            if items.is_empty() {
                break;
            }
            let budget = DiffBudget::local(b);
            let prompts: Vec<String> = items
                .iter()
                .map(|i| commit_user_prompt(&i.stat, &i.diff, budget))
                .collect();
            let mut per: Vec<Vec<(f64, f64)>> = vec![Vec::new(); items.len()];
            let mut dec = Vec::new();
            let mut toks = Vec::new();
            let mut thinks = 0usize;
            let _ = writeln!(io.display, "  budget {b}: {} commits x {} runs", items.len(), a.runs);
            for _ in 0..a.runs {
                for (k, p) in prompts.iter().enumerate() {
                    let d = draft(&mut m, COMMIT_SYSTEM_PROMPT, p, local.max_tokens)?;
                    per[k].push((d.first, d.total));
                    dec.push(d.decode_tps);
                    toks.push((d.prompt_tokens - d.reused) as f64);
                    if d.text.contains("<think>") || d.text.contains("</think>") {
                        thinks += 1;
                    }
                    if first_text.is_none() {
                        first_text = Some(d.text.clone());
                    }
                }
            }
            let mut firsts: Vec<f64> = per
                .iter()
                .map(|r| median(&mut r.iter().map(|x| x.0).collect::<Vec<_>>()))
                .collect();
            let mut totals: Vec<f64> = per
                .iter()
                .map(|r| median(&mut r.iter().map(|x| x.1).collect::<Vec<_>>()))
                .collect();
            let row = serde_json::json!({
                "first_p50_s": percentile(&firsts, 50.0),
                "first_p95_s": percentile(&firsts, 95.0),
                "total_p50_s": percentile(&totals, 50.0),
                "total_p95_s": percentile(&totals, 95.0),
                "decode_tps_p50": median(&mut dec),
                "prompt_tokens_read_p50": median(&mut toks),
                "replies_with_think_tags": thinks,
            });
            rows.push(vec![
                format!("budget {b}: first text p50 / p95"),
                format!(
                    "{:.2} s / {:.2} s",
                    median(&mut firsts),
                    percentile(&firsts, 95.0)
                ),
            ]);
            rows.push(vec![
                format!("budget {b}: whole draft p50 / p95"),
                format!(
                    "{:.2} s / {:.2} s",
                    median(&mut totals),
                    percentile(&totals, 95.0)
                ),
            ]);
            rows.push(vec![
                format!("budget {b}: generation, prompt tokens read p50"),
                format!(
                    "{:.1} tok/s, {:.0}",
                    row["decode_tps_p50"].as_f64().unwrap_or(0.0),
                    row["prompt_tokens_read_p50"].as_f64().unwrap_or(0.0)
                ),
            ]);
            if thinks > 0 {
                rows.push(vec![
                    format!("budget {b}: replies with <think> tags"),
                    format!("{thinks}"),
                ]);
            }
            sweep.insert(b.to_string(), row);
        }
        v.insert("budgets".into(), sweep.into());
        if let Some(t) = first_text {
            v.insert("first_draft".into(), t.into());
        }

        // The chat stand-in.
        let mut chat = Vec::new();
        for q in [
            "How do I open the command palette from inside an editor buffer?",
            "Which key stages all files in the Git tab?",
            "How do I switch to another session?",
        ]
        .iter()
        .cycle()
        .take(3 * a.runs)
        {
            let d = draft(&mut m, CHAT_SYSTEM, q, 96)?;
            chat.push(d.total);
        }
        let chat_p50 = median(&mut chat);
        rows.push(vec![
            "chat-sized prompt: whole answer p50".into(),
            format!("{chat_p50:.2} s"),
        ]);
        v.insert("chat_p50_s".into(), chat_p50.into());

        let resident = m.resident_bytes();
        let rss_loaded = rss();
        let fp_loaded = footprint();
        drop(m);
        let rss_after = settled_rss();
        let fp_after = footprint();
        rows.push(vec![
            "resident (model's own count) / process rss loaded".into(),
            format!("{} / {}", mb(resident), mb(rss_loaded)),
        ]);
        rows.push(vec![
            "rss before load / after drop".into(),
            format!(
                "{} / {} ({:+} MB)",
                mb(rss_before),
                mb(rss_after),
                (rss_after as i64 - rss_before as i64) >> 20
            ),
        ]);
        v.insert("resident_bytes".into(), resident.into());
        v.insert("rss_before".into(), rss_before.into());
        v.insert("rss_loaded".into(), rss_loaded.into());
        v.insert("rss_after_drop".into(), rss_after.into());
        v.insert("footprint_before".into(), fp_before.into());
        v.insert("footprint_loaded".into(), fp_loaded.into());
        v.insert("footprint_after_drop".into(), fp_after.into());
        rows.push(vec![
            "footprint before load / loaded / after drop".into(),
            format!("{} / {} / {}", mb(fp_before), mb(fp_loaded), mb(fp_after)),
        ]);
        Ok(PathResult {
            rows,
            value: v.into(),
        })
    }
}
