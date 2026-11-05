//! `kludge slm dataset --set chat`: mlx-lm chat lines for the local
//! model's chat (docs/plans/local-chat.md, decision 10), each built the
//! way a live `retrieved` turn is: the fixed system prompt
//! (`help_corpus::compact_system_prompt`), and as the user message the
//! excerpts `HelpIndex` retrieves for the question, then the question
//! (`kludge_agents::local::user_message`) - no copy of either.
//!
//! - **Keys**, generated from the shipped reference: a binding gives a
//!   question phrased from its description ("How do I fold one / all /
//!   none in the Git tab's Preview pane?") or the inverse ("What does
//!   `zM` do in ...?"), and the templated answer "In the Git tab's Preview
//!   pane, press `zM`: <description>.". Correct by construction.
//! - **Guides and not-in-kludge items** from `docs/slm/chat-train-
//!   guides.jsonl` (`--guides <file>`): an answer naming a backticked key
//!   its source section lacks is refused.
//! - **Excerpts:** the item's source chunk replaces the lowest hit when
//!   retrieval missed it (counted as injected); in about 10% of the items
//!   with a source it is left out on purpose and the answer says the
//!   excerpts don't cover it and points to `?`.
//! - **Held out:** a question that near-duplicates a `chat-eval.jsonl`
//!   one (token Jaccard 0.8 or more) is refused, naming both; a generated
//!   key question that does is skipped and counted.
//!
//! Output: `<slm dir>/data/<stamp>-chat/{train,valid}.jsonl` (90 / 10 by a
//! seeded hash) and `manifest.json`; 0700 / 0600.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::sets::{self, ChatItem, GuideItem};
use super::{SlmEnv, private_dir, private_file};
use crate::cli_out::{Out, table};
use crate::help_corpus::{self, Chunk, HelpIndex, PackAdjust};

/// What a turn whose excerpts left its source out is taught to answer.
pub(crate) const NOT_COVERED: &str = "The excerpts I have don't cover that. Press `?` to search \
kludge's key help, or see the guides (docs/guides/).";

/// Near-duplicate threshold against the eval questions.
pub(crate) const NEAR_DUP: f64 = 0.8;

/// One training item before its excerpts.
#[derive(Debug, Clone)]
pub(crate) struct Raw {
    /// `keys` / `guide` / `absent`.
    pub kind: &'static str,
    pub q: String,
    pub a: String,
    /// The source's chunks in the index (empty: none).
    pub source: Vec<usize>,
}

/// One finished line.
#[derive(Debug, Clone)]
pub(crate) struct Example {
    pub kind: &'static str,
    pub q: String,
    pub system: String,
    pub user: String,
    pub answer: String,
    pub injected: bool,
    pub excluded: bool,
}

/// What the build did.
#[derive(Debug, Default)]
pub(crate) struct Built {
    pub examples: Vec<Example>,
    pub near_dup_keys: usize,
    pub lexical_only: Option<String>,
}

fn seeded(seed: u64, s: &str) -> [u8; 32] {
    Sha256::digest(format!("{seed}:{s}").as_bytes()).into()
}

/// Where a key-table section is, as a question names it.
fn place(c: &Chunk) -> String {
    let (top, title) = (&c.path[0], &c.path[1]);
    if top == help_corpus::GLOBAL_TOP {
        return if title == "Global" {
            "any tab".into()
        } else {
            format!("the {title}")
        };
    }
    let tab = top.strip_suffix(" tab").unwrap_or(top);
    for prefix in [format!("{tab} tab - "), format!("{tab} - ")] {
        if let Some(rest) = title.strip_prefix(&prefix) {
            return format!("the {tab} tab's {rest}");
        }
    }
    format!("the {tab} tab ({title})")
}

/// `Open the file` -> `open the file`: a description as the rest of a
/// question (its first clause, no closing period).
fn as_clause(desc: &str) -> String {
    let cut = desc
        .find("; ")
        .or_else(|| desc.find(" ("))
        .unwrap_or(desc.len());
    let d = desc[..cut].trim().trim_end_matches('.');
    let mut ch = d.chars();
    match ch.next() {
        Some(f) if !d.chars().nth(1).is_some_and(|c| c.is_uppercase()) => {
            f.to_lowercase().collect::<String>() + ch.as_str()
        }
        _ => d.to_string(),
    }
}

fn capitalized(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
        None => String::new(),
    }
}

/// Every binding of the index's key tables as a question and answer.
pub(crate) fn key_items(ix: &HelpIndex, seed: u64) -> Vec<Raw> {
    let mut out = Vec::new();
    for (i, c) in ix.chunks.iter().enumerate() {
        if c.guide.is_some() || c.path.len() < 2 {
            continue;
        }
        let at = place(c);
        for line in c.text.lines() {
            let Some((key, desc)) = help_corpus::binding(line) else {
                continue;
            };
            if key.trim().is_empty() || desc.is_empty() || key.contains('`') {
                continue;
            }
            let inverse = seeded(seed, line)[0] % 2 == 1;
            let q = if inverse {
                format!("What does `{key}` do in {at}?")
            } else {
                format!("How do I {} in {at}?", as_clause(desc))
            };
            let a = format!(
                "{}, press `{key}`: {}{}",
                capitalized(&format!("in {at}")),
                desc.trim_end_matches('.'),
                "."
            );
            out.push(Raw {
                kind: "keys",
                q,
                a,
                source: vec![i],
            });
        }
    }
    out
}

/// The guide / absent items over `ix` (sources resolved in this build's
/// corpus), refused when one near-duplicates an eval question.
pub(crate) fn file_items(
    ix: &HelpIndex,
    guides: &[GuideItem],
    eval: &[ChatItem],
    file: &str,
) -> Result<Vec<Raw>, String> {
    let mut out = Vec::new();
    for g in guides {
        if let Some(e) = eval.iter().find(|e| sets::jaccard(&g.q, &e.q) >= NEAR_DUP) {
            return Err(format!(
                "{file}:{}: \"{}\" near-duplicates chat-eval {} \"{}\" (token Jaccard {:.2} >= {NEAR_DUP}): \
                 the eval set is held out",
                g.line,
                g.q,
                e.id,
                e.q,
                sets::jaccard(&g.q, &e.q)
            ));
        }
        let source = match &g.source {
            Some(s) => help_corpus::resolve_source(&ix.chunks, s)
                .map_err(|e| format!("{file}:{}: {e} (in this build's corpus)", g.line))?,
            None => Vec::new(),
        };
        out.push(Raw {
            kind: if g.kind == "absent" {
                "absent"
            } else {
                "guide"
            },
            q: g.q.clone(),
            a: g.a.clone(),
            source,
        });
    }
    Ok(out)
}

/// The system and user messages of a live retrieved turn asking `q` -
/// `adjust` as the dataset needs it (none: exactly the live turn).
pub(crate) fn messages(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    q: &str,
    budget: usize,
    adjust: &PackAdjust,
) -> (String, String, Option<Vec<usize>>) {
    let packed = sets::excerpts(ix, embedder, q, false, budget, adjust);
    let atts: Vec<kludge_tab_api::Attachment> =
        packed.iter().map(|p| p.attachment.clone()).collect();
    let user = kludge_agents::local::user_message(&None, &atts, q);
    (
        help_corpus::compact_system_prompt(),
        user,
        packed.map(|p| p.chunks),
    )
}

/// One raw item made a line: the excerpts, the injection or the
/// deliberate exclusion.
fn example(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    r: &Raw,
    budget: usize,
    seed: u64,
) -> Example {
    let has_source = !r.source.is_empty() && !r.source.iter().any(|&i| ix.chunks[i].in_system);
    // About one item in ten with a source goes without it.
    let exclude = has_source && seeded(seed, &format!("exclude:{}", r.q))[0] % 10 == 0;
    if exclude {
        let adjust = PackAdjust {
            include: None,
            exclude: r.source.clone(),
        };
        let (system, user, _) = messages(ix, embedder, &r.q, budget, &adjust);
        return Example {
            kind: r.kind,
            q: r.q.clone(),
            system,
            user,
            answer: NOT_COVERED.into(),
            injected: false,
            excluded: true,
        };
    }
    let (system, user, got) = messages(ix, embedder, &r.q, budget, &PackAdjust::default());
    let found = got
        .as_ref()
        .is_some_and(|g| r.source.iter().any(|s| g.contains(s)));
    if !has_source || found {
        return Example {
            kind: r.kind,
            q: r.q.clone(),
            system,
            user,
            answer: r.a.clone(),
            injected: false,
            excluded: false,
        };
    }
    // Retrieval missed it: the part that ranks best takes the lowest
    // hit's place, so the model learns to answer from the excerpts.
    let qv = match (ix.vectors(), embedder) {
        (Some(_), Some(e)) => e.embed(&r.q).ok(),
        _ => None,
    };
    let rank = ix.rank(&r.q, qv.as_deref());
    let best = rank
        .order
        .iter()
        .copied()
        .find(|i| r.source.contains(i))
        .unwrap_or(r.source[0]);
    let adjust = PackAdjust {
        include: Some(best),
        exclude: Vec::new(),
    };
    let (system, user, _) = messages(ix, embedder, &r.q, budget, &adjust);
    Example {
        kind: r.kind,
        q: r.q.clone(),
        system,
        user,
        answer: r.a.clone(),
        injected: true,
        excluded: false,
    }
}

/// Build the set: the file items, then key items up to `n` in all (in a
/// seeded order), each made a line.
pub(crate) fn build(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    guides: &[GuideItem],
    guides_file: &str,
    eval: &[ChatItem],
    n: usize,
    seed: u64,
    budget: usize,
) -> Result<Built, String> {
    let (ix, lexical_only) = sets::cli_index(embedder);
    let mut raw = file_items(&ix, guides, eval, guides_file)?;
    let mut keys = key_items(&ix, seed);
    keys.sort_by_key(|k| seeded(seed, &k.q));
    let want = n.saturating_sub(raw.len());
    let mut near_dup_keys = 0;
    for k in keys {
        if raw.len() >= n.max(guides.len()) || want == 0 {
            break;
        }
        if eval.iter().any(|e| sets::jaccard(&k.q, &e.q) >= NEAR_DUP) {
            near_dup_keys += 1;
            continue;
        }
        raw.push(k);
    }
    let examples = raw
        .iter()
        .map(|r| example(&ix, embedder, r, budget, seed))
        .collect();
    Ok(Built {
        examples,
        near_dup_keys,
        lexical_only,
    })
}

/// One mlx-lm chat line.
pub(crate) fn line(e: &Example) -> String {
    serde_json::json!({
        "messages": [
            {"role": "system", "content": e.system},
            {"role": "user", "content": e.user},
            {"role": "assistant", "content": e.answer},
        ]
    })
    .to_string()
}

pub(super) fn exec(env: &SlmEnv, a: &super::DatasetArgs, json: bool) -> Out {
    let started = std::time::Instant::now();
    let (gtext, gfile) = match sets::read_set(a.guides.as_deref(), sets::TRAIN_GUIDES) {
        Ok(x) => x,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let gfile = if gfile.is_empty() {
        "docs/slm/chat-train-guides.jsonl".to_string()
    } else {
        gfile
    };
    let guides = match sets::parse_train_guides(&gtext, &gfile) {
        Ok(g) => g,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let eval = match sets::parse_chat_eval(sets::CHAT_EVAL, "docs/slm/chat-eval.jsonl") {
        Ok(e) => e,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let budget = env.config.router.local.chat_budget_tokens;
    let built = match build(
        env.embedder.as_ref(),
        &guides,
        &gfile,
        &eval,
        a.n,
        a.seed,
        budget,
    ) {
        Ok(b) => b,
        Err(e) => return Out::failure(format!("slm dataset: {e}")),
    };
    let out: PathBuf = env.dir.join("data").join(format!("{}-chat", env.stamp));
    if let Err(e) = private_dir(&out) {
        return Out::failure(format!("slm dataset: {}: {e}", out.display()));
    }
    // 90 / 10 by a seeded hash of the question.
    let mut keyed: Vec<([u8; 32], &Example)> = built
        .examples
        .iter()
        .map(|e| (seeded(a.seed, &format!("split:{}", e.q)), e))
        .collect();
    keyed.sort_by(|x, y| x.0.cmp(&y.0));
    let n_valid = if keyed.len() >= 2 {
        (keyed.len() / 10).max(1)
    } else {
        0
    };
    let (valid, train) = keyed.split_at(n_valid);
    for (name, part) in [("train.jsonl", train), ("valid.jsonl", valid)] {
        let mut s = String::new();
        for (_, e) in part {
            s.push_str(&line(e));
            s.push('\n');
        }
        if let Err(e) = private_file(&out.join(name), &s) {
            return Out::failure(format!("slm dataset: {name}: {e}"));
        }
    }
    let count = |k: &str| built.examples.iter().filter(|e| e.kind == k).count();
    let mut by_kind: HashMap<&str, usize> = HashMap::new();
    for k in ["keys", "guide", "absent"] {
        by_kind.insert(k, count(k));
    }
    let manifest = serde_json::json!({
        "set": "chat",
        "n": a.n,
        "seed": a.seed,
        "items": built.examples.len(),
        "keys": by_kind["keys"],
        "guides": by_kind["guide"],
        "absent": by_kind["absent"],
        "train": train.len(),
        "valid": valid.len(),
        "injected": built.examples.iter().filter(|e| e.injected).count(),
        "excluded": built.examples.iter().filter(|e| e.excluded).count(),
        "skipped_near_duplicate_keys": built.near_dup_keys,
        "chat_budget_tokens": budget,
        "excerpts_lexical_only": built.lexical_only,
        "guides_file": gfile,
        "system_prompt_sha256": format!("{:x}", Sha256::digest(help_corpus::compact_system_prompt().as_bytes())),
    });
    if let Err(e) = private_file(
        &out.join("manifest.json"),
        &serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    ) {
        return Out::failure(format!("slm dataset: manifest.json: {e}"));
    }
    let rows = vec![
        vec![
            "items (keys / guides / absent)".to_string(),
            format!(
                "{} ({} / {} / {})",
                manifest["items"], manifest["keys"], manifest["guides"], manifest["absent"]
            ),
        ],
        vec![
            "train / valid".to_string(),
            format!("{} / {}", manifest["train"], manifest["valid"]),
        ],
        vec![
            "source injected / left out".to_string(),
            format!("{} / {}", manifest["injected"], manifest["excluded"]),
        ],
        vec![
            "skipped: key questions near the eval".to_string(),
            manifest["skipped_near_duplicate_keys"].to_string(),
        ],
        vec![
            "excerpts".to_string(),
            match &built.lexical_only {
                Some(why) => format!("lexical only ({why})"),
                None => "lexical + vectors".into(),
            },
        ],
        vec![
            "took".to_string(),
            format!("{:.1} s", started.elapsed().as_secs_f64()),
        ],
        vec!["written".to_string(), out.display().to_string()],
    ];
    let mut value = manifest;
    value["path"] = out.display().to_string().into();
    Out::data(json, value, table(&rows))
}
