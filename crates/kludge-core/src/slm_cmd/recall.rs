//! `kludge slm recall`: how often the help retrieval brings the section
//! holding the answer into the packed excerpts (docs/plans/help-
//! accuracy.md, design 1). Measured before any change to retrieval, so
//! every change is a number before it is a release.
//!
//! - **The index** is built as the server builds it (the shipped corpus,
//!   no live tab help, no `[[chat.help_docs]]`), its vectors from the
//!   run's `[router.embeddings]` (`SlmEnv::embedder`), embedded now.
//! - **The sets:** `eval` = `chat-eval.jsonl`'s kludge items (held out:
//!   reported, never tuned on); `dev` = the sourced lines of
//!   `chat-train-guides.jsonl` and `--keys` (200) key items generated as
//!   `slm dataset --set chat` does (seeded, a near-duplicate of an eval
//!   question skipped).
//! - **Per item:** a hit when any part of its source section is in the
//!   packed excerpts at `--budget` (a section already in the fixed system
//!   prompt counts as found), its best rank in the fused order (MRR@20),
//!   and whether it got no excerpt at all. The misses list what came
//!   instead. `keys`: every backticked key of the item's reference answer
//!   reached the model (the excerpts or the fixed prompt) - another
//!   section than the source may carry it.
//! - With no `--set`, both sets in one run (one index, one embedding pass).
//! - **Hidden tuning flags** (comma lists, every combination one row; the
//!   embeddings are memoised across rows): `--vec-weight`,
//!   `--chunk-words`, `--max-bindings`, `--max-excerpts`,
//!   `--max-per-section`, `--section-tokens`, `--question-weight`,
//!   `--floor`,
//!   `--questions all|queries|guides|none` (the question index's files;
//!   dev's guide items are its own questions, so tune dev on `queries`),
//!   `--attach all|best` (a question on every part of its section, or the
//!   part sharing most of its words),
//!   `--budget 700,1000`; `--skip <id,...>` adds an `eval-skip` row, the
//!   eval set without those items (the ones the question index
//!   paraphrases); `--lexical` measures BM25 alone.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::SlmEnv;
use super::dataset_chat::{self, NEAR_DUP};
use super::sets;
use crate::cli_out::{Args, Out, Usage, table};
use crate::help_corpus::{self, HelpIndex, PackAdjust, RetrievalParams};

/// How deep the reciprocal rank looks.
const MRR_DEPTH: usize = 20;

/// `slm recall`'s flags.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RecallArgs {
    /// `dev` / `eval`; `None`: both.
    pub set: Option<String>,
    /// Excerpt budgets (`None`: `[router.local] chat_budget_tokens`).
    pub budgets: Vec<usize>,
    pub seed: u64,
    /// Generated key items in `dev`.
    pub keys: usize,
    pub vec_weight: Vec<f32>,
    pub chunk_words: Vec<usize>,
    pub max_bindings: Vec<usize>,
    pub max_excerpts: Vec<usize>,
    pub max_per_section: Vec<usize>,
    pub section_tokens: Vec<usize>,
    pub question_weight: Vec<f32>,
    pub floor: Vec<f32>,
    /// The question index: `all` / `queries` / `guides` / `none`.
    pub questions: Vec<String>,
    /// Where a question goes: `all` parts of its section / the `best`.
    pub attach: Vec<String>,
    /// Eval ids left out.
    pub skip: Vec<String>,
    /// BM25 alone, no vectors.
    pub lexical: bool,
}

fn list<T: std::str::FromStr>(a: &mut Args, name: &str) -> Result<Vec<T>, Usage> {
    let mut out = Vec::new();
    for v in a.values(&[name])? {
        for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            out.push(
                part.parse()
                    .map_err(|_| Usage(format!("{name}: not a number: {part}")))?,
            );
        }
    }
    Ok(out)
}

pub(super) fn parse(a: &mut Args) -> Result<RecallArgs, Usage> {
    let set = a.value(&["--set"])?;
    if let Some(set) = &set
        && !matches!(set.as_str(), "dev" | "eval")
    {
        return Err(Usage(format!("--set: `{set}` is not dev or eval")));
    }
    let skip = a
        .values(&["--skip"])?
        .iter()
        .flat_map(|v| v.split(',').map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    Ok(RecallArgs {
        budgets: list(a, "--budget")?,
        seed: a.number(&["--seed"], 7)? as u64,
        keys: a.number(&["--keys"], 200)?,
        vec_weight: list(a, "--vec-weight")?,
        chunk_words: list(a, "--chunk-words")?,
        max_bindings: list(a, "--max-bindings")?,
        max_excerpts: list(a, "--max-excerpts")?,
        max_per_section: list(a, "--max-per-section")?,
        section_tokens: list(a, "--section-tokens")?,
        question_weight: list(a, "--question-weight")?,
        floor: list(a, "--floor")?,
        questions: {
            let q: Vec<String> = a
                .values(&["--questions"])?
                .iter()
                .flat_map(|v| v.split(',').map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(bad) = q
                .iter()
                .find(|q| !matches!(q.as_str(), "all" | "queries" | "guides" | "none"))
            {
                return Err(Usage(format!(
                    "--questions: `{bad}` is not all, queries, guides or none"
                )));
            }
            q
        },
        attach: {
            let v: Vec<String> = a
                .values(&["--attach"])?
                .iter()
                .flat_map(|v| v.split(',').map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(bad) = v.iter().find(|x| !matches!(x.as_str(), "all" | "best")) {
                return Err(Usage(format!("--attach: `{bad}` is not all or best")));
            }
            v
        },
        lexical: a.flag(&["--lexical"]),
        skip,
        set,
    })
}

/// One question whose answer lives in `source`.
#[derive(Debug, Clone)]
pub(crate) struct RecallItem {
    pub id: String,
    pub q: String,
    pub source: String,
    /// The reference answer (its backticked keys are looked for in the
    /// excerpts); empty: none.
    pub answer: String,
}

/// One item's outcome.
#[derive(Debug, Clone)]
pub(crate) struct ItemResult {
    pub item: RecallItem,
    /// A part of its source section was packed (or is in the fixed
    /// prompt).
    pub hit: bool,
    /// The best rank (1-based) of any part in the fused order.
    pub rank: Option<usize>,
    /// No excerpt at all.
    pub empty: bool,
    /// What was packed instead (headings, best first).
    pub got: Vec<String>,
    /// The source names no section of this index.
    pub unresolved: bool,
    /// Every backticked key of the reference answer is in the packed
    /// excerpts or the fixed prompt (`None`: the answer names none) - the
    /// answer is there even when another section than the source brought
    /// it.
    pub keys_found: Option<bool>,
}

/// One measurement: the items' outcomes and their totals.
#[derive(Debug, Clone)]
pub(crate) struct Report {
    pub results: Vec<ItemResult>,
    pub hits: usize,
    pub empty: usize,
    pub mrr: f64,
    pub semantic: bool,
    /// Items whose answer names keys, and those whose keys all reached
    /// the model.
    pub keys_items: usize,
    pub keys_hits: usize,
}

impl Report {
    /// The hit share (0 with no items).
    pub(crate) fn recall(&self) -> f64 {
        if self.results.is_empty() {
            return 0.0;
        }
        self.hits as f64 / self.results.len() as f64
    }
}

/// Measure `items` against `ix` at `budget`: `embed` gives a question's
/// vector (used only when the index has its vectors).
pub(crate) fn measure(
    ix: &HelpIndex,
    items: &[RecallItem],
    embed: &dyn Fn(&str) -> Option<Vec<f32>>,
    budget: usize,
) -> Report {
    let mut results = Vec::with_capacity(items.len());
    let (mut hits, mut empty, mut rr, mut semantic) = (0, 0, 0.0, false);
    let (mut keys_items, mut keys_hits) = (0, 0);
    let system = loose_system();
    for it in items {
        let qv = ix.vectors().and_then(|_| embed(&it.q));
        let ranked = ix.rank(&it.q, qv.as_deref());
        semantic |= ranked.semantic;
        let packed = ix.pack(&ranked, budget, &PackAdjust::default());
        let got_idx: Vec<usize> = packed
            .as_ref()
            .map(|p| p.chunks.clone())
            .unwrap_or_default();
        let src = help_corpus::resolve_source(&ix.chunks, &it.source).unwrap_or_default();
        let in_system = !src.is_empty() && src.iter().all(|&i| ix.chunks[i].in_system);
        let hit = in_system || src.iter().any(|i| got_idx.contains(i));
        let rank = ranked
            .order
            .iter()
            .position(|i| src.contains(i))
            .map(|p| p + 1);
        if let Some(r) = rank.filter(|&r| r <= MRR_DEPTH) {
            rr += 1.0 / r as f64;
        }
        hits += usize::from(hit);
        empty += usize::from(packed.is_none());
        let keys_found = keys_reach(ix, &got_idx, &it.answer, &system);
        keys_items += usize::from(keys_found.is_some());
        keys_hits += usize::from(keys_found == Some(true));
        results.push(ItemResult {
            item: it.clone(),
            hit,
            rank,
            empty: packed.is_none(),
            got: got_idx
                .iter()
                .map(|&i| ix.chunks[i].heading.clone())
                .collect(),
            unresolved: src.is_empty(),
            keys_found,
        });
    }
    let mrr = if items.is_empty() {
        0.0
    } else {
        rr / items.len() as f64
    };
    Report {
        results,
        hits,
        empty,
        mrr,
        semantic,
        keys_items,
        keys_hits,
    }
}

/// The fixed system prompt as [`keys_reach`] reads it (`sets::loose`).
pub(crate) fn loose_system() -> String {
    sets::loose(&help_corpus::compact_system_prompt())
}

/// Whether every backticked key of `answer` reaches the model: each a
/// whole key ([`has_key`]) in the `packed` chunks' text or the fixed
/// prompt (`system`, from [`loose_system`]); `None` when the answer names
/// no key. `keys` in `slm recall`; `slm dataset --set chat`'s miss test.
pub(crate) fn keys_reach(
    ix: &HelpIndex,
    packed: &[usize],
    answer: &str,
    system: &str,
) -> Option<bool> {
    let keys = sets::backticks(answer);
    (!keys.is_empty()).then(|| {
        let text = sets::loose(&sets::section_text(&ix.chunks, packed));
        keys.iter().all(|k| {
            let k = sets::loose(k);
            has_key(&text, &k) || has_key(system, &k)
        })
    })
}

/// Whether `text` holds `key` as a whole key: not inside a word (`s` is
/// not in "stage", but is in `` `s/u` ``).
pub(crate) fn has_key(text: &str, key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(key).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + key.len()..].chars().next();
        let first = key.chars().next();
        let last = key.chars().next_back();
        // A boundary is needed only where the key itself is a word char.
        (!word(first) || !word(before)) && (!word(last) || !word(after))
    })
}

/// The eval set's kludge items (those in `skip` left out).
pub(crate) fn eval_items(skip: &[String]) -> Result<Vec<RecallItem>, String> {
    let items = sets::parse_chat_eval(sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl")?;
    Ok(items
        .into_iter()
        .filter(|c| c.kind == "kludge" && !skip.contains(&c.id))
        .filter_map(|c| {
            Some(RecallItem {
                source: c.source?,
                id: c.id,
                q: c.q,
                answer: c.a,
            })
        })
        .collect())
}

/// The dev set: the train guides' sourced lines, then `keys` generated
/// key items (seeded order; one near an eval question skipped).
pub(crate) fn dev_items(keys: usize, seed: u64) -> Result<Vec<RecallItem>, String> {
    let guides = sets::parse_train_guides(sets::TRAIN_GUIDES, "docs/slm/chat-train-guides.jsonl")?;
    let eval = sets::parse_chat_eval(sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl")?;
    let mut out: Vec<RecallItem> = guides
        .iter()
        .filter_map(|g| {
            Some(RecallItem {
                id: format!("g{}", g.line),
                q: g.q.clone(),
                source: g.source.clone()?,
                answer: g.a.clone(),
            })
        })
        .collect();
    let ix = HelpIndex::with_tools(
        help_corpus::shipped_chunks(&RetrievalParams::default()),
        &[],
    );
    let mut generated = dataset_chat::key_items(&ix, seed);
    generated.sort_by_key(|k| Sha256::digest(format!("{seed}:{}", k.q).as_bytes()));
    let mut n = 0;
    for k in generated {
        if n >= keys {
            break;
        }
        if eval.iter().any(|e| sets::jaccard(&k.q, &e.q) >= NEAR_DUP) {
            continue;
        }
        let Some(&i) = k.source.first() else { continue };
        n += 1;
        out.push(RecallItem {
            id: format!("k{n}"),
            q: k.q,
            source: ix.chunks[i].source.clone(),
            answer: k.a,
        });
    }
    Ok(out)
}

/// An embedder that remembers every vector it made (a sweep re-embeds
/// only what changed).
struct Memo {
    inner: Arc<dyn kludge_kg::Embedder>,
    seen: Mutex<HashMap<String, Vec<f32>>>,
}

impl kludge_kg::Embedder for Memo {
    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        if let Some(v) = self
            .seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(text)
        {
            return Ok(v.clone());
        }
        let v = self.inner.embed(text)?;
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(text.to_string(), v.clone());
        Ok(v)
    }
    fn embed_if_resident(&self, text: &str) -> Result<Vec<f32>, String> {
        self.embed(text)
    }
    fn is_resident(&self) -> bool {
        self.inner.is_resident()
    }
    fn unavailable_reason(&self) -> Option<String> {
        self.inner.unavailable_reason()
    }
}

/// Every combination of the swept values (an empty list: the default).
fn combinations(a: &RecallArgs) -> Vec<RetrievalParams> {
    /// Each setting in `out` once per value (none: unchanged).
    fn expand<T: Copy>(
        out: Vec<RetrievalParams>,
        vals: &[T],
        set: impl Fn(&mut RetrievalParams, T),
    ) -> Vec<RetrievalParams> {
        if vals.is_empty() {
            return out;
        }
        let mut next = Vec::with_capacity(out.len() * vals.len());
        for p in &out {
            for &v in vals {
                let mut q = p.clone();
                set(&mut q, v);
                next.push(q);
            }
        }
        next
    }
    let questions: Vec<(bool, bool)> = a
        .questions
        .iter()
        .map(|q| {
            (
                matches!(q.as_str(), "all" | "queries"),
                matches!(q.as_str(), "all" | "guides"),
            )
        })
        .collect();
    let mut out = vec![RetrievalParams::default()];
    out = expand(out, &questions, |p, (q, g)| {
        p.queries = q;
        p.guide_questions = g;
    });
    let attach: Vec<bool> = a.attach.iter().map(|x| x == "all").collect();
    out = expand(out, &attach, |p, v| p.questions_all_parts = v);
    out = expand(out, &a.chunk_words, |p, v| p.chunk_words = v);
    out = expand(out, &a.max_bindings, |p, v| p.max_bindings = v);
    out = expand(out, &a.vec_weight, |p, v| p.vec_weight = v);
    out = expand(out, &a.max_excerpts, |p, v| p.max_excerpts = v);
    out = expand(out, &a.max_per_section, |p, v| p.max_per_section = v);
    out = expand(out, &a.section_tokens, |p, v| p.section_tokens = v);
    out = expand(out, &a.question_weight, |p, v| p.question_weight = v);
    out = expand(out, &a.floor, |p, v| p.floor = v);
    out
}

/// The retrieval tunables as `slm recall` / `slm dataset` report them.
pub(crate) fn params_json(p: &RetrievalParams) -> serde_json::Value {
    serde_json::json!({
        "vec_weight": p.vec_weight,
        "chunk_words": p.chunk_words,
        "max_bindings": p.max_bindings,
        "max_excerpts": p.max_excerpts,
        "max_per_section": (p.max_per_section != usize::MAX).then_some(p.max_per_section),
        "section_tokens": p.section_tokens,
        "question_weight": p.question_weight,
        "floor": p.floor,
        "questions": questions_name(p),
        "attach": if p.questions_all_parts { "all" } else { "best" },
    })
}

fn questions_name(p: &RetrievalParams) -> &'static str {
    match (p.queries, p.guide_questions) {
        (true, true) => "all",
        (true, false) => "queries",
        (false, true) => "guides",
        (false, false) => "none",
    }
}

fn params_text(p: &RetrievalParams) -> String {
    format!(
        "vw {:.2} cw {} kb {} mx {} ps {} st {} fl {:.2} q {} at {} qw {:.2}",
        p.vec_weight,
        p.chunk_words,
        p.max_bindings,
        p.max_excerpts,
        if p.max_per_section == usize::MAX {
            "-".to_string()
        } else {
            p.max_per_section.to_string()
        },
        p.section_tokens,
        p.floor,
        questions_name(p),
        if p.questions_all_parts { "all" } else { "best" },
        p.question_weight
    )
}

/// One run's JSON: totals, then the misses with what came instead.
pub(crate) fn report_json(
    r: &Report,
    params: &RetrievalParams,
    budget: usize,
    chunks: usize,
) -> serde_json::Value {
    let misses: Vec<serde_json::Value> = r
        .results
        .iter()
        .filter(|x| !x.hit)
        .map(|x| {
            serde_json::json!({
                "id": x.item.id,
                "q": x.item.q,
                "source": x.item.source,
                "rank": x.rank,
                "empty": x.empty,
                "unresolved": x.unresolved,
                "keys_found": x.keys_found,
                "got": x.got,
            })
        })
        .collect();
    serde_json::json!({
        "params": params_json(params),
        "budget": budget,
        "chunks": chunks,
        "items": r.results.len(),
        "hits": r.hits,
        "recall": r.recall(),
        "mrr20": r.mrr,
        "empty": r.empty,
        "semantic": r.semantic,
        "keys_items": r.keys_items,
        "keys_hits": r.keys_hits,
        "misses": misses,
        "hit_ids": r.results.iter().filter(|x| x.hit).map(|x| x.item.id.clone()).collect::<Vec<_>>(),
    })
}

pub(super) fn exec(env: &SlmEnv, a: &RecallArgs, json: bool) -> Out {
    let unknown: BTreeSet<&String> = a
        .skip
        .iter()
        .filter(|s| !sets::CHAT_EVAL.contains(&format!("\"id\": \"{s}\"")))
        .collect();
    if !unknown.is_empty() {
        return Out::failure(format!(
            "slm recall: --skip names no eval item: {}",
            unknown.into_iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    // The question index this build ships, checked as its test checks it
    // (sources resolve, nothing near an eval question).
    let queries =
        sets::parse_chat_eval(sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl").and_then(|eval| {
            sets::parse_queries(
                help_corpus::HELP_QUERIES,
                "docs/slm/help-queries.jsonl",
                &eval,
            )
        });
    let queries = match queries {
        Ok(q) => q,
        Err(e) => return Out::failure(format!("slm recall: {e}")),
    };
    let q_sections = queries
        .iter()
        .map(|l| l.source.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let q_count: usize = queries.iter().map(|l| l.q.len()).sum();
    // The sets measured: the one `--set` names, else both; dev's guide
    // items (users' questions) apart too, the key items being the
    // reference's own words; with `--skip`, the eval set without those
    // items as well.
    let mut measured: Vec<(String, Vec<RecallItem>)> = Vec::new();
    let wants = |name: &str| a.set.as_deref().is_none_or(|s| s == name);
    if wants("dev") {
        match dev_items(a.keys, a.seed) {
            Ok(i) => {
                let guides: Vec<RecallItem> = i
                    .iter()
                    .filter(|x| x.id.starts_with('g'))
                    .cloned()
                    .collect();
                measured.push(("dev".into(), i));
                measured.push(("dev-guides".into(), guides));
            }
            Err(e) => return Out::failure(format!("slm recall: {e}")),
        }
    }
    if wants("eval") {
        let all = match eval_items(&[]) {
            Ok(i) => i,
            Err(e) => return Out::failure(format!("slm recall: {e}")),
        };
        if !a.skip.is_empty() {
            let kept: Vec<RecallItem> = all
                .iter()
                .filter(|i| !a.skip.contains(&i.id))
                .cloned()
                .collect();
            measured.push(("eval".into(), all));
            measured.push(("eval-skip".into(), kept));
        } else {
            measured.push(("eval".into(), all));
        }
    }
    let budgets = if a.budgets.is_empty() {
        vec![env.config.router.local.chat_budget_tokens]
    } else {
        a.budgets.clone()
    };
    let embedder: Option<Arc<dyn kludge_kg::Embedder>> = if a.lexical {
        None
    } else {
        env.embedder.clone().map(|inner| {
            Arc::new(Memo {
                inner,
                seen: Mutex::new(HashMap::new()),
            }) as Arc<dyn kludge_kg::Embedder>
        })
    };
    let started = std::time::Instant::now();
    let mut runs = Vec::new();
    let mut rows = vec![vec![
        "set".to_string(),
        "params".into(),
        "budget".into(),
        "recall".into(),
        "mrr@20".into(),
        "empty".into(),
        "keys".into(),
    ]];
    let mut lexical_only: Option<String> = a.lexical.then(|| "--lexical".to_string());
    let combos = combinations(a);
    let single = combos.len() == 1 && budgets.len() == 1;
    let mut miss_text = String::new();
    for params in combos {
        let chunks = help_corpus::shipped_chunks(&params);
        let ix = HelpIndex::with_params(chunks, &[], params.clone());
        if let Some(e) = &embedder
            && let Err(why) = ix.embed_now(e.as_ref())
        {
            lexical_only.get_or_insert(why);
        }
        let embed = |q: &str| embedder.as_ref().and_then(|e| e.embed(q).ok());
        for &budget in &budgets {
            for (set, items) in &measured {
                let r = measure(&ix, items, &embed, budget);
                rows.push(vec![
                    set.clone(),
                    params_text(&params),
                    budget.to_string(),
                    format!(
                        "{:.1}% ({}/{})",
                        r.recall() * 100.0,
                        r.hits,
                        r.results.len()
                    ),
                    format!("{:.3}", r.mrr),
                    r.empty.to_string(),
                    format!(
                        "{:.1}% ({}/{})",
                        r.keys_hits as f64 * 100.0 / r.keys_items.max(1) as f64,
                        r.keys_hits,
                        r.keys_items
                    ),
                ]);
                let mut run = report_json(&r, &params, budget, ix.chunks.len());
                run["set"] = set.clone().into();
                runs.push(run);
                // One setting: each set's misses, with what came instead
                // (the skipped-eval row repeats the eval's).
                if single && set != "eval-skip" && set != "dev-guides" {
                    miss_text.push_str(&misses_text(set, &r));
                }
            }
        }
    }
    let embedder_name = env.embedder_label(a.lexical);
    let mut text = format!(
        "slm recall ({}; question index {q_count} questions over {q_sections} sections; embedder \
         {embedder_name}{})\n\n",
        measured
            .iter()
            .map(|(s, i)| format!("{s} {} items", i.len()))
            .collect::<Vec<_>>()
            .join(", "),
        match &lexical_only {
            Some(why) => format!(", lexical only: {why}"),
            None => String::new(),
        }
    );
    text.push_str(&table(&rows));
    text.push_str(&miss_text);
    text.push_str(&format!(
        "\ntook {:.1} s\n",
        started.elapsed().as_secs_f64()
    ));
    let value = serde_json::json!({
        "sets": measured.iter().map(|(s, i)| serde_json::json!({"set": s, "items": i.len()})).collect::<Vec<_>>(),
        "skipped": a.skip,
        "embedder": embedder_name,
        "lexical_only": lexical_only,
        "question_index": {"sections": q_sections, "questions": q_count},
        "runs": runs,
    });
    Out::data(json, value, text)
}

/// A set's misses as text: the question, its source and rank, and the
/// first three headings packed instead.
fn misses_text(set: &str, r: &Report) -> String {
    let misses: Vec<&ItemResult> = r.results.iter().filter(|x| !x.hit).collect();
    if misses.is_empty() {
        return String::new();
    }
    let mut text = format!("\n{set} misses:\n");
    for x in misses {
        text.push_str(&format!(
            "  {} {:?} -> {} (rank {}){}\n",
            x.item.id,
            x.item.q,
            x.item.source,
            x.rank.map_or("-".into(), |r| r.to_string()),
            if x.empty { ", no excerpt" } else { "" }
        ));
        for h in x.got.iter().take(3) {
            text.push_str(&format!("      got: {h}\n"));
        }
    }
    text
}
