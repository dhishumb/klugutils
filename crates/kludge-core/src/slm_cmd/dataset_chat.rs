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
//! - **Excerpts (v3, docs/plans/help-accuracy.md design 6):** every item's
//!   excerpts are first what retrieval returns - the live turn's ranking
//!   and packing over the shipped corpus with the live tunables, but (by
//!   default, hidden `--questions queries`) a question index without the
//!   training items' own questions: in the live index every train-guide
//!   question finds its own section (9 misses in 360 at 6.9), which no
//!   unseen question does. `--questions all` is the live index. An
//!   answerable item
//!   (a key or guide item with a source outside the fixed prompt) whose
//!   answer misses the model ([`answer_missed`]: an answer naming keys
//!   misses when one of them is not in the excerpts or the fixed prompt
//!   as a whole key - `slm recall`'s `keys` - whatever section carries
//!   it; one naming none when its section is not packed) either keeps the
//!   miss - the real excerpts,
//!   and the answer [`NOT_COVERED`] - or has the source part that ranks
//!   best (and holds the answer's keys) injected in place of the lowest
//!   hit. `--keep-miss` (hidden,
//!   [`KEEP_MISS`] 0.10) is the share of the answerable items that keep
//!   their miss (the eval's real rate: a miss stays a miss in about one
//!   item in ten), chosen among the misses by a seeded hash and capped by
//!   how many there are: `0` injects every miss (6.3's rule), `1` keeps
//!   every one. 6.3's deliberate exclusion (one item in ten built without
//!   a source retrieval had found) is gone for answerable items: the real
//!   misses teach "not covered" now, and both would train it twice the
//!   eval's rate. Absent items are built as in 6.3 (injection and that
//!   exclusion included).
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
use crate::help_corpus::{self, Chunk, HelpIndex, PackAdjust, RetrievalParams};

/// What a turn whose excerpts left its source out is taught to answer:
/// the local session's own string, so the trained refusal and the one the
/// second look listens for cannot drift.
pub(crate) use kludge_agents::local::NOT_COVERED;

/// Near-duplicate threshold against the eval questions.
pub(crate) const NEAR_DUP: f64 = 0.8;

/// `--keep-miss`'s default: the share of the answerable items that keep a
/// retrieval miss (dev's miss rate, about one in ten).
pub(crate) const KEEP_MISS: f64 = 0.10;

/// How a line's excerpts came to hold its source, or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Excerpts {
    /// The answer reaches the model: retrieval packed a part of the
    /// source (and every key of the answer, when it names any).
    Retrieved,
    /// Retrieval missed the source section, but every key of the answer
    /// reached the model from another one: not a miss, the real answer.
    KeysElsewhere,
    /// The source is in the fixed system prompt (`Global` keys).
    InPrompt,
    /// Retrieval missed it; the best part took the lowest hit's place.
    Injected,
    /// Retrieval missed it and the line keeps the real excerpts, answering
    /// [`NOT_COVERED`] (answerable items, `--keep-miss`).
    KeptMissing,
    /// 6.3's deliberate exclusion, absent items only: built without a
    /// source retrieval found.
    LeftOut,
    /// No source (most absent items).
    NoSource,
}

impl Excerpts {
    /// The manifest's word for it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Retrieved => "retrieved",
            Self::KeysElsewhere => "keys_elsewhere",
            Self::InPrompt => "in_prompt",
            Self::Injected => "injected",
            Self::KeptMissing => "kept_missing",
            Self::LeftOut => "left_out",
            Self::NoSource => "no_source",
        }
    }
}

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
    pub state: Excerpts,
}

impl Example {
    /// An answerable item: a key or guide item (absent ones never are).
    pub(crate) fn answerable(&self) -> bool {
        self.kind != "absent"
    }
}

/// What the build did.
#[derive(Debug, Default)]
pub(crate) struct Built {
    pub examples: Vec<Example>,
    pub near_dup_keys: usize,
    pub lexical_only: Option<String>,
    /// Answerable items whose answer does not reach the model (the misses
    /// acted on: injected + kept) - see [`answer_missed`].
    pub misses: usize,
    /// Answerable items whose source section retrieval left out (outside
    /// the fixed prompt), whatever their keys.
    pub section_misses: usize,
    /// The index the excerpts came from: its tunables and corpus hash
    /// (the live tunables, the shipped corpus; `questions` says which
    /// question index).
    pub params: RetrievalParams,
    pub corpus_sha: String,
    pub questions: Questions,
}

impl Built {
    /// Answerable lines in `state`.
    pub(crate) fn answerable_in(&self, state: Excerpts) -> usize {
        self.examples
            .iter()
            .filter(|e| e.answerable() && e.state == state)
            .count()
    }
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
            if key.trim().is_empty() || desc.is_empty() || key.contains('`') || desc.contains('`') {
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

/// `r`'s source sits in the fixed system prompt (a `Global` key): the
/// model has it whatever the excerpts hold.
fn in_prompt(ix: &HelpIndex, r: &Raw) -> bool {
    r.source.iter().any(|&i| ix.chunks[i].in_system)
}

/// The messages with the part of `r`'s source that ranks best in place of
/// the lowest hit, so the model learns to answer from the excerpts.
/// `packed` (answerable items: the chunks the plain turn packed): prefer,
/// in rank order, a part not packed yet that holds every key of `r`'s
/// answer the excerpts lack, then one holding any of them, then any part
/// not packed (a section whose packed parts lack a key gets the part
/// that has it); `None` (absent items, 6.3's rule) takes the best part.
fn injected(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    r: &Raw,
    budget: usize,
    packed: Option<&[usize]>,
) -> (String, String) {
    let qv = match (ix.vectors(), embedder) {
        (Some(_), Some(e)) => e.embed(&r.q).ok(),
        _ => None,
    };
    let rank = ix.rank(&r.q, qv.as_deref());
    let parts: Vec<usize> = rank
        .order
        .iter()
        .copied()
        .filter(|i| r.source.contains(i))
        .collect();
    let best = packed
        .and_then(|got| {
            let system = super::recall::loose_system();
            let text = sets::loose(&sets::section_text(&ix.chunks, got));
            let lacking: Vec<String> = sets::backticks(&r.a)
                .iter()
                .map(|k| sets::loose(k))
                .filter(|k| {
                    !super::recall::has_key(&text, k) && !super::recall::has_key(&system, k)
                })
                .collect();
            let fresh: Vec<usize> = parts.iter().copied().filter(|i| !got.contains(i)).collect();
            let held = |i: usize| {
                let t = sets::loose(&ix.chunks[i].text);
                lacking
                    .iter()
                    .filter(|k| super::recall::has_key(&t, k))
                    .count()
            };
            fresh
                .iter()
                .copied()
                .find(|&i| !lacking.is_empty() && held(i) == lacking.len())
                .or_else(|| fresh.iter().copied().find(|&i| held(i) > 0))
                .or_else(|| fresh.first().copied())
        })
        .or_else(|| parts.first().copied())
        .unwrap_or(r.source[0]);
    let adjust = PackAdjust {
        include: Some(best),
        exclude: Vec::new(),
    };
    let (system, user, _) = messages(ix, embedder, &r.q, budget, &adjust);
    (system, user)
}

/// An absent item made a line exactly as 6.3 built every line: about one
/// in ten with a source goes without it (answering [`NOT_COVERED`]), a
/// source retrieval missed is injected.
fn absent_example(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    r: &Raw,
    budget: usize,
    seed: u64,
) -> Example {
    let has_source = !r.source.is_empty() && !in_prompt(ix, r);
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
            state: Excerpts::LeftOut,
        };
    }
    let (system, user, got) = messages(ix, embedder, &r.q, budget, &PackAdjust::default());
    let found = got
        .as_ref()
        .is_some_and(|g| r.source.iter().any(|s| g.contains(s)));
    let state = if r.source.is_empty() {
        Excerpts::NoSource
    } else if !has_source {
        Excerpts::InPrompt
    } else if found {
        Excerpts::Retrieved
    } else {
        let (system, user) = injected(ix, embedder, r, budget, None);
        return Example {
            kind: r.kind,
            q: r.q.clone(),
            system,
            user,
            answer: r.a.clone(),
            state: Excerpts::Injected,
        };
    };
    Example {
        kind: r.kind,
        q: r.q.clone(),
        system,
        user,
        answer: r.a.clone(),
        state,
    }
}

/// Whether an answerable item's answer misses the model: an answer naming
/// backticked keys misses when any of them is not in the excerpts or the
/// fixed prompt as a whole key (`keys`, [`super::recall::keys_reach`] -
/// all there is no miss even with the section left out); one naming none
/// misses when its source section is not there (`section`).
pub(crate) fn answer_missed(section: bool, keys: Option<bool>) -> bool {
    match keys {
        Some(all) => !all,
        None => !section,
    }
}

/// Which of the `missed` questions keep their miss: `keep_miss` of the
/// `answerable` items (rounded), at most every miss, picked by a seeded
/// hash of the question - indices into `missed`.
pub(crate) fn kept_misses(
    missed: &[&str],
    answerable: usize,
    keep_miss: f64,
    seed: u64,
) -> std::collections::HashSet<usize> {
    let want = (keep_miss.clamp(0.0, 1.0) * answerable as f64).round() as usize;
    let mut order: Vec<usize> = (0..missed.len()).collect();
    order.sort_by_key(|&i| seeded(seed, &format!("keep:{}", missed[i])));
    order.into_iter().take(want.min(missed.len())).collect()
}

/// Which questions the dataset's index attaches as retrieval text
/// (hidden `--questions`, `slm recall`'s flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Questions {
    /// The live index's: `help-queries.jsonl` and the train guides' own
    /// questions (`all` - every guide item then finds itself).
    All,
    /// `help-queries.jsonl` only (`queries`, the default): no training
    /// question is a retrieval question, so a training item's retrieval
    /// is as honest as an unseen question's.
    #[default]
    Queries,
}

impl Questions {
    /// `all` / `queries` (the flag's words).
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "all" => Some(Self::All),
            "queries" => Some(Self::Queries),
            _ => None,
        }
    }

    /// The flag's word for it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Queries => "queries",
        }
    }

    /// The live tunables with this question choice.
    pub(crate) fn params(self) -> RetrievalParams {
        RetrievalParams {
            guide_questions: self == Self::All,
            ..RetrievalParams::default()
        }
    }
}

/// The index the dataset retrieves from: the shipped corpus with the
/// live tunables and `questions`' question index (`All`: exactly the
/// CLI's live index, `sets::cli_index`), embedded now; the reason when
/// it is lexical only.
pub(crate) fn dataset_index(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    questions: Questions,
) -> (HelpIndex, Option<String>) {
    if questions == Questions::All {
        return sets::cli_index(embedder);
    }
    let params = questions.params();
    let ix = HelpIndex::with_params(help_corpus::shipped_chunks(&params), &[], params);
    let Some(e) = embedder else {
        return (ix, Some("no embedder".into()));
    };
    match ix.embed_now(e.as_ref()) {
        Ok(()) => (ix, None),
        Err(why) => (ix, Some(why)),
    }
}

/// Build the set: the file items, then key items up to `n` in all (in a
/// seeded order), each made a line - its excerpts what retrieval over
/// [`dataset_index`] returns, a miss injected or kept (`keep_miss`, see
/// the module docs).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    guides: &[GuideItem],
    guides_file: &str,
    eval: &[ChatItem],
    n: usize,
    seed: u64,
    budget: usize,
    keep_miss: f64,
    questions: Questions,
) -> Result<Built, String> {
    let (ix, lexical_only) = dataset_index(embedder, questions);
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
    // First the live turn's excerpts for every item; the misses wait for
    // the choice below (one line per raw item, so the indices agree).
    let mut examples = Vec::with_capacity(raw.len());
    let mut missed: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut section_misses = 0;
    let system_text = super::recall::loose_system();
    for r in &raw {
        if r.kind == "absent" {
            examples.push(absent_example(&ix, embedder, r, budget, seed));
            continue;
        }
        let (system, user, got) = messages(&ix, embedder, &r.q, budget, &PackAdjust::default());
        let got = got.unwrap_or_default();
        let prompt = in_prompt(&ix, r);
        let section = prompt || r.source.iter().any(|s| got.contains(s));
        section_misses += usize::from(!r.source.is_empty() && !section);
        let keys = super::recall::keys_reach(&ix, &got, &r.a, &system_text);
        let state = if r.source.is_empty() {
            Excerpts::NoSource
        } else if answer_missed(section, keys) {
            missed.push((examples.len(), got.clone()));
            Excerpts::Injected
        } else if prompt {
            Excerpts::InPrompt
        } else if section {
            Excerpts::Retrieved
        } else {
            Excerpts::KeysElsewhere
        };
        examples.push(Example {
            kind: r.kind,
            q: r.q.clone(),
            system,
            user,
            answer: r.a.clone(),
            state,
        });
    }
    let answerable = examples.iter().filter(|e| e.answerable()).count();
    let qs: Vec<&str> = missed.iter().map(|(i, _)| raw[*i].q.as_str()).collect();
    let keep = kept_misses(&qs, answerable, keep_miss, seed);
    for (j, (at, got)) in missed.iter().enumerate() {
        let ex = &mut examples[*at];
        if keep.contains(&j) {
            // The real excerpts, without the answer: what the eval sees.
            ex.state = Excerpts::KeptMissing;
            ex.answer = NOT_COVERED.into();
        } else {
            let (system, user) = injected(&ix, embedder, &raw[*at], budget, Some(got));
            ex.system = system;
            ex.user = user;
        }
    }
    Ok(Built {
        examples,
        near_dup_keys,
        lexical_only,
        misses: missed.len(),
        section_misses,
        params: ix.params.clone(),
        corpus_sha: ix.sha.clone(),
        questions,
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
        a.keep_miss,
        a.questions,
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
    let embedder = env.embedder_label(false);
    let c = Counts::of(&built);
    let absent_in = |s: Excerpts| {
        built
            .examples
            .iter()
            .filter(|e| !e.answerable() && e.state == s)
            .count()
    };
    let summary = summary_line(&built, a.keep_miss, &embedder);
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
        "summary": summary,
        "answerable": c.answerable,
        "retrieved": c.retrieved,
        "in_prompt": c.in_prompt,
        "injected": c.injected,
        "kept_missing": c.kept_missing,
        "keys_elsewhere": c.keys_elsewhere,
        "answer_misses": built.misses,
        "section_misses": built.section_misses,
        "keep_miss": a.keep_miss,
        "absent_excerpts": {
            "retrieved": absent_in(Excerpts::Retrieved),
            "injected": absent_in(Excerpts::Injected),
            "left_out": absent_in(Excerpts::LeftOut),
            "no_source": absent_in(Excerpts::NoSource),
            "in_prompt": absent_in(Excerpts::InPrompt),
        },
        "missed": built
            .examples
            .iter()
            .filter(|e| e.answerable() && matches!(e.state, Excerpts::Injected | Excerpts::KeptMissing | Excerpts::KeysElsewhere))
            .map(|e| serde_json::json!({"kind": e.kind, "q": e.q, "state": e.state.word()}))
            .collect::<Vec<_>>(),
        "embedder": embedder,
        "retrieval": {
            "params": super::recall::params_json(&built.params),
            "questions": built.questions.word(),
            // The live tunables but for the question choice.
            "live_tunables": RetrievalParams {
                guide_questions: true,
                ..built.params.clone()
            } == RetrievalParams::default(),
            "live_index": built.params == RetrievalParams::default(),
            "corpus_sha256": built.corpus_sha,
        },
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
            "answerable: retrieved / injected / kept missing".to_string(),
            format!(
                "{} ({} / {} / {}; {} answer misses, keep-miss {})",
                c.answerable, c.retrieved, c.injected, c.kept_missing, built.misses, a.keep_miss
            ),
        ],
        vec![
            "section misses (keys elsewhere)".to_string(),
            format!("{} ({})", built.section_misses, c.keys_elsewhere),
        ],
        vec![
            "absent: injected / left out".to_string(),
            format!(
                "{} ({} / {})",
                by_kind["absent"],
                absent_in(Excerpts::Injected),
                absent_in(Excerpts::LeftOut)
            ),
        ],
        vec!["embedder".to_string(), embedder.clone()],
        vec![
            "skipped: key questions near the eval".to_string(),
            manifest["skipped_near_duplicate_keys"].to_string(),
        ],
        vec![
            "excerpts".to_string(),
            format!(
                "{}; questions: {}",
                match &built.lexical_only {
                    Some(why) => format!("lexical only ({why})"),
                    None => "lexical + vectors".into(),
                },
                built.questions.word()
            ),
        ],
        vec![
            "took".to_string(),
            format!("{:.1} s", started.elapsed().as_secs_f64()),
        ],
        vec!["written".to_string(), out.display().to_string()],
    ];
    let mut value = manifest;
    value["path"] = out.display().to_string().into();
    Out::data(json, value, format!("{summary}\n\n{}", table(&rows)))
}

/// The answerable items' excerpt counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub answerable: usize,
    /// The answer reached the model: the source retrieved, in the fixed
    /// prompt, or every key from another section (`keys_elsewhere`).
    pub retrieved: usize,
    pub in_prompt: usize,
    pub keys_elsewhere: usize,
    pub injected: usize,
    pub kept_missing: usize,
}

impl Counts {
    /// Count `b`'s answerable lines.
    pub(crate) fn of(b: &Built) -> Self {
        let in_prompt = b.answerable_in(Excerpts::InPrompt);
        let keys_elsewhere = b.answerable_in(Excerpts::KeysElsewhere);
        Self {
            answerable: b.examples.iter().filter(|e| e.answerable()).count(),
            retrieved: b.answerable_in(Excerpts::Retrieved) + in_prompt + keys_elsewhere,
            in_prompt,
            keys_elsewhere,
            injected: b.answerable_in(Excerpts::Injected),
            kept_missing: b.answerable_in(Excerpts::KeptMissing),
        }
    }
}

/// The dataset's one-line summary: `answerable 360 (retrieved 330,
/// injected 0, kept missing 30; 30 answer misses (45 section misses),
/// keep-miss 0.1); absent 40; embedder ollama:nomic-embed-text`.
pub(crate) fn summary_line(b: &Built, keep_miss: f64, embedder: &str) -> String {
    let c = Counts::of(b);
    let absent = b.examples.iter().filter(|e| !e.answerable()).count();
    format!(
        "answerable {} (retrieved {}, injected {}, kept missing {}; {} answer misses ({} section \
         misses), keep-miss {keep_miss}); absent {absent}; embedder {embedder}{}",
        c.answerable,
        c.retrieved,
        c.injected,
        c.kept_missing,
        b.misses,
        b.section_misses,
        match &b.lexical_only {
            Some(why) => format!(" (lexical only: {why})"),
            None => String::new(),
        }
    )
}
