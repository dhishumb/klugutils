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
//! - **Held out:** a question that near-duplicates an eval one
//!   (`chat-eval.jsonl`, `tools-eval.jsonl`, `absent-eval.jsonl`; token
//!   Jaccard 0.8 or more) is refused, naming both; a generated key question
//!   that does is skipped and counted.
//!
//! **v4 (docs/plans/local-model-v4.md, pass 1):**
//! - **Answerable items never refuse** (`--no-refuse-answerable`, the
//!   default): `--keep-miss` is 0, so every answerable miss gets its source
//!   part injected and keeps its own answer; `--refuse-answerable` (or a
//!   `--keep-miss` share) is v3's rule.
//! - **The other tools** (`[[chat.help_docs]]` of the run's config): their
//!   chunks join the index, the fixed prompt is the live one naming them
//!   (`compact_system_prompt_for`), and `docs/slm/chat-train-tools.jsonl`
//!   (`--tools-train <file>`) adds their train items - a tool the config
//!   does not name is skipped and counted.
//! - **`--absent-train <file>`**: questions about features no tool has,
//!   each with its real packed excerpts and the refusal ([`NOT_COVERED`])
//!   as its target - the only place the refusal is trained by default.
//! - Every line has an **id** (the file's, else `k-` / `g-` and a hash of
//!   the question). **`--emit-prompts <file>`** writes `{id, kind, tool, q,
//!   system, user, reference, target, source}` per line, the exact prompt
//!   a gold answer is written from; **`--gold <file>`** (`{id, answer}`
//!   lines) replaces those lines' targets, refusing (and logging) a gold
//!   answer whose backticked keys are not all whole keys of its own
//!   excerpts or the fixed prompt (`keys_grounded`).
//! - **The automatic check**: a line whose target does not score `correct`
//!   ([`super::score::score_help`], no expected keys) against its own
//!   excerpts and the fixed prompt is never written; the count and ids are
//!   in the manifest.
//!
//! Output: `<slm dir>/data/<stamp>-chat/{train,valid}.jsonl` (90 / 10 by a
//! seeded hash) and `manifest.json`; 0700 / 0600.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::sets::{self, ChatItem, GuideItem, ToolsCorpus};
use super::{SlmEnv, private_dir, private_file};
use crate::cli_out::{Out, table};
use crate::help_corpus::{self, Chunk, HelpIndex, PackAdjust, RetrievalParams};

/// What a turn whose excerpts left its source out is taught to answer:
/// the local session's own string, so the trained refusal and the one the
/// second look listens for cannot drift.
pub(crate) use kludge_agents::local::NOT_COVERED;

/// Near-duplicate threshold against the eval questions.
pub(crate) const NEAR_DUP: f64 = 0.8;

/// `--set chat`'s default `--n`. `--n` counts every item: the file items
/// (guides, tools train, absent train) come first and the generated key
/// items fill what is left, so 400 left none once the files held 522.
pub(crate) const DEFAULT_N: usize = 800;

/// The stderr line when the file items fill `--n` while the reference has
/// key items to offer (`{n}`, `{files}` filled in by [`no_room_line`]).
pub const NO_ROOM_FOR_KEYS: &str =
    "slm dataset: --n {n} leaves no room for key items (the files hold {files}); raise --n";

/// [`NO_ROOM_FOR_KEYS`] for an `--n` and a file item count.
pub(crate) fn no_room_line(n: usize, files: usize) -> String {
    NO_ROOM_FOR_KEYS
        .replace("{n}", &n.to_string())
        .replace("{files}", &files.to_string())
}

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
    /// `keys` / `guide` / `absent` / `tools` / `absent_train`.
    pub kind: &'static str,
    /// The file's id, else `k-` (keys) / `g-` (the rest) and a hash of `q`.
    pub id: String,
    /// A tool's name (`tools`, a tool's `absent_train` item).
    pub tool: Option<String>,
    pub q: String,
    pub a: String,
    /// The source's chunks in the index (empty: none).
    pub source: Vec<usize>,
    /// The source as the file names it.
    pub source_text: Option<String>,
}

/// One finished line.
#[derive(Debug, Clone)]
pub(crate) struct Example {
    pub kind: &'static str,
    pub id: String,
    pub tool: Option<String>,
    pub q: String,
    pub system: String,
    pub user: String,
    pub answer: String,
    pub state: Excerpts,
    pub source: Option<String>,
}

impl Example {
    /// An answerable item: a key, guide or tools item (absent ones never
    /// are).
    pub(crate) fn answerable(&self) -> bool {
        !matches!(self.kind, "absent" | "absent_train")
    }

    /// The excerpts the model is given: the user message before the
    /// question.
    pub(crate) fn excerpt_text(&self) -> &str {
        self.user.strip_suffix(self.q.as_str()).unwrap_or(&self.user)
    }

    fn of(r: &Raw, system: String, user: String, answer: String, state: Excerpts) -> Self {
        Example {
            kind: r.kind,
            id: r.id.clone(),
            tool: r.tool.clone(),
            q: r.q.clone(),
            system,
            user,
            answer,
            state,
            source: r.source_text.clone(),
        }
    }
}

/// `<prefix>-` and 12 hex digits of the question's hash: a line's id when
/// its file gives none.
pub(crate) fn derived_id(prefix: &str, q: &str) -> String {
    let h = Sha256::digest(q.as_bytes());
    format!("{prefix}-{}", &format!("{h:x}")[..12])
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
    /// Tools train items whose tool the run's config does not name.
    pub tools_skipped: usize,
    /// `(n, file items)` when the file items left no room for key items
    /// while the reference had some to offer ([`NO_ROOM_FOR_KEYS`]).
    pub no_room_for_keys: Option<(usize, usize)>,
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
                id: derived_id("k", &q),
                tool: None,
                q,
                a,
                source: vec![i],
                source_text: Some(c.source.clone()),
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
            id: g.id.clone().unwrap_or_else(|| derived_id("g", &g.q)),
            tool: None,
            q: g.q.clone(),
            a: g.a.clone(),
            source,
            source_text: g.source.clone(),
        });
    }
    Ok(out)
}

/// The near-duplicate refusal for a file item, or `None`.
fn near_eval(q: &str, eval: &[ChatItem], file: &str, line: &str) -> Option<String> {
    eval.iter().find(|e| sets::jaccard(q, &e.q) >= NEAR_DUP).map(|e| {
        format!(
            "{file}:{line}: \"{q}\" near-duplicates eval {} \"{}\" (token Jaccard {:.2} >= {NEAR_DUP}): \
             the eval sets are held out",
            e.id,
            e.q,
            sets::jaccard(q, &e.q)
        )
    })
}

/// The tools train items (`chat-train-tools.jsonl`) over `ix`: sources
/// resolved in its chunks (the tools'), every backticked key of an answer
/// a whole key of its source section, none near an eval question. A
/// source that does not resolve or an answer naming a key its source
/// lacks does not stop the read: the error names every such item.
pub(crate) fn tools_items(ix: &HelpIndex, items: &[ChatItem], eval: &[ChatItem], file: &str) -> Result<Vec<Raw>, String> {
    let mut out = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for it in items {
        if let Some(e) = near_eval(&it.q, eval, file, &it.id) {
            return Err(e);
        }
        let src = it.source.as_deref().ok_or_else(|| format!("{file}:{}: a tools train item needs a source", it.id))?;
        let source = match help_corpus::resolve_source(&ix.chunks, src) {
            Ok(s) => s,
            Err(e) => {
                bad.push(format!("{file}:{}: {e}", it.id));
                continue;
            }
        };
        let text = sets::loose(&sets::section_text(&ix.chunks, &source));
        let missing: Vec<String> = sets::backticks(&it.a)
            .into_iter()
            .filter(|k| !super::recall::has_key(&text, &sets::loose(k)))
            .collect();
        if !missing.is_empty() {
            bad.push(format!(
                "{file}:{}: the answer names {}, which its source ({src}) does not",
                it.id,
                missing.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ")
            ));
            continue;
        }
        out.push(Raw {
            kind: "tools",
            id: it.id.clone(),
            tool: Some(it.kind.clone()),
            q: it.q.clone(),
            a: it.a.clone(),
            source,
            source_text: Some(src.to_string()),
        });
    }
    if !bad.is_empty() {
        return Err(format!("{} item(s) name keys their source lacks:\n{}", bad.len(), bad.join("\n")));
    }
    Ok(out)
}

/// The absent train items (`absent-train.jsonl`), none near an eval
/// question: answered with the refusal.
pub(crate) fn absent_items(items: &[ChatItem], eval: &[ChatItem], file: &str) -> Result<Vec<Raw>, String> {
    let mut out = Vec::new();
    for it in items {
        if let Some(e) = near_eval(&it.q, eval, file, &it.id) {
            return Err(e);
        }
        out.push(Raw {
            kind: "absent_train",
            id: it.id.clone(),
            tool: (it.kind != "absent").then(|| it.kind.clone()),
            q: it.q.clone(),
            a: NOT_COVERED.into(),
            source: Vec::new(),
            source_text: None,
        });
    }
    Ok(out)
}

/// The system and user messages of a live retrieved turn asking `q` -
/// `adjust` as the dataset needs it (none: exactly the live turn).
#[cfg(test)]
pub(crate) fn messages(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    q: &str,
    budget: usize,
    adjust: &PackAdjust,
) -> (String, String, Option<Vec<usize>>) {
    messages_with(ix, embedder, q, budget, adjust, &help_corpus::compact_system_prompt())
}

/// [`messages`] under the fixed prompt `system` (a config with tools:
/// `compact_system_prompt_for` its `[[chat.help_docs]]`).
pub(crate) fn messages_with(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    q: &str,
    budget: usize,
    adjust: &PackAdjust,
    system: &str,
) -> (String, String, Option<Vec<usize>>) {
    let packed = sets::excerpts(ix, embedder, q, false, budget, adjust);
    let atts: Vec<kludge_tab_api::Attachment> =
        packed.iter().map(|p| p.attachment.clone()).collect();
    let user = kludge_agents::local::user_message(&None, &atts, q);
    (system.to_string(), user, packed.map(|p| p.chunks))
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
    system_prompt: &str,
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
    let (system, user, _) = messages_with(ix, embedder, &r.q, budget, &adjust, system_prompt);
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
    system_prompt: &str,
) -> Example {
    let has_source = !r.source.is_empty() && !in_prompt(ix, r);
    let exclude = has_source && seeded(seed, &format!("exclude:{}", r.q))[0] % 10 == 0;
    if exclude {
        let adjust = PackAdjust {
            include: None,
            exclude: r.source.clone(),
        };
        let (system, user, _) = messages_with(ix, embedder, &r.q, budget, &adjust, system_prompt);
        return Example::of(r, system, user, NOT_COVERED.into(), Excerpts::LeftOut);
    }
    let (system, user, got) = messages_with(ix, embedder, &r.q, budget, &PackAdjust::default(), system_prompt);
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
        let (system, user) = injected(ix, embedder, r, budget, None, system_prompt);
        return Example::of(r, system, user, r.a.clone(), Excerpts::Injected);
    };
    Example::of(r, system, user, r.a.clone(), state)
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
#[cfg(test)]
pub(crate) fn dataset_index(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    questions: Questions,
) -> (HelpIndex, Option<String>) {
    dataset_index_with(embedder, questions, &ToolsCorpus::default())
}

/// [`dataset_index`] with `tools`' chunks after kludge's, as a server with
/// the same `[[chat.help_docs]]` builds its corpus.
pub(crate) fn dataset_index_with(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    questions: Questions,
    tools: &ToolsCorpus,
) -> (HelpIndex, Option<String>) {
    if questions == Questions::All {
        return sets::cli_index_with(embedder, tools);
    }
    let params = questions.params();
    let mut chunks = help_corpus::shipped_chunks(&params);
    chunks.extend(tools.chunks.iter().cloned());
    let ix = HelpIndex::with_params(chunks, &tools.names, params);
    let Some(e) = embedder else {
        return (ix, Some("no embedder".into()));
    };
    match ix.embed_now(e.as_ref()) {
        Ok(()) => (ix, None),
        Err(why) => (ix, Some(why)),
    }
}

/// What [`build_with`] builds from (tests: [`build`]'s kludge-only set).
pub(crate) struct Opts<'a> {
    pub embedder: Option<&'a Arc<dyn kludge_kg::Embedder>>,
    pub guides: &'a [GuideItem],
    pub guides_file: &'a str,
    /// Every held-out question: chat, tools and absent eval.
    pub eval: &'a [ChatItem],
    pub n: usize,
    pub seed: u64,
    pub budget: usize,
    /// The effective share of kept misses (0 with `--no-refuse-answerable`).
    pub keep_miss: f64,
    pub questions: Questions,
    /// The run's `[[chat.help_docs]]` tools, read.
    pub tools: &'a ToolsCorpus,
    /// Tools train items (every tool's; those of a tool `tools` lacks are
    /// skipped and counted).
    pub tools_train: &'a [ChatItem],
    pub tools_file: &'a str,
    pub absent_train: &'a [ChatItem],
    pub absent_file: &'a str,
    /// The fixed prompt of a live turn under the run's config.
    pub system: String,
}

/// Build the set: the file items, then key items up to `n` in all (in a
/// seeded order), each made a line - its excerpts what retrieval over
/// [`dataset_index`] returns, a miss injected or kept (`keep_miss`, see
/// the module docs). Kludge only: [`build_with`] takes the tools and the
/// absent train items too.
#[cfg(test)]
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
    let tools = ToolsCorpus::default();
    build_with(&Opts {
        embedder,
        guides,
        guides_file,
        eval,
        n,
        seed,
        budget,
        keep_miss,
        questions,
        tools: &tools,
        tools_train: &[],
        tools_file: "",
        absent_train: &[],
        absent_file: "",
        system: help_corpus::compact_system_prompt(),
    })
}

/// [`build`] with the tools, their train items and the absent train items
/// (the module docs' v4 list).
pub(crate) fn build_with(o: &Opts) -> Result<Built, String> {
    let embedder = o.embedder;
    let (budget, seed) = (o.budget, o.seed);
    let (ix, lexical_only) = dataset_index_with(embedder, o.questions, o.tools);
    let mut raw = file_items(&ix, o.guides, o.eval, o.guides_file)?;
    let configured: Vec<ChatItem> = o
        .tools_train
        .iter()
        .filter(|t| o.tools.names.contains(&t.kind))
        .cloned()
        .collect();
    let tools_skipped = o.tools_train.len() - configured.len();
    raw.extend(tools_items(&ix, &configured, o.eval, o.tools_file)?);
    raw.extend(absent_items(o.absent_train, o.eval, o.absent_file)?);
    let file_count = raw.len();
    let mut keys = key_items(&ix, seed);
    keys.sort_by_key(|k| seeded(seed, &k.q));
    let no_room_for_keys = (o.n <= file_count && !keys.is_empty()).then_some((o.n, file_count));
    let want = o.n.saturating_sub(raw.len());
    let mut near_dup_keys = 0;
    for k in keys {
        if raw.len() >= o.n.max(file_count) || want == 0 {
            break;
        }
        if o.eval.iter().any(|e| sets::jaccard(&k.q, &e.q) >= NEAR_DUP) {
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
    let system_text = sets::loose(&o.system);
    for r in &raw {
        if r.kind == "absent" {
            examples.push(absent_example(&ix, embedder, r, budget, seed, &o.system));
            continue;
        }
        let (system, user, got) = messages_with(&ix, embedder, &r.q, budget, &PackAdjust::default(), &o.system);
        if r.kind == "absent_train" {
            // The real excerpts, the refusal.
            examples.push(Example::of(r, system, user, NOT_COVERED.into(), Excerpts::NoSource));
            continue;
        }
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
        examples.push(Example::of(r, system, user, r.a.clone(), state));
    }
    let answerable = examples.iter().filter(|e| e.answerable()).count();
    let qs: Vec<&str> = missed.iter().map(|(i, _)| raw[*i].q.as_str()).collect();
    let keep = kept_misses(&qs, answerable, o.keep_miss, seed);
    for (j, (at, got)) in missed.iter().enumerate() {
        let ex = &mut examples[*at];
        if keep.contains(&j) {
            // The real excerpts, without the answer: what the eval sees.
            ex.state = Excerpts::KeptMissing;
            ex.answer = NOT_COVERED.into();
        } else {
            let (system, user) = injected(&ix, embedder, &raw[*at], budget, Some(got), &o.system);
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
        questions: o.questions,
        tools_skipped,
        no_room_for_keys,
    })
}

/// What [`finish`] did to the built lines.
#[derive(Debug, Default)]
pub(crate) struct Finished {
    /// Gold answers that replaced a target.
    pub gold_applied: usize,
    /// Gold answers refused: (id, the keys its excerpts lack).
    pub gold_refused: Vec<(String, Vec<String>)>,
    /// Gold ids no line has.
    pub gold_unmatched: Vec<String>,
    /// Lines dropped because their target does not score `correct`
    /// against their own excerpts: (id, the label).
    pub dropped: Vec<(String, &'static str)>,
}

/// The backticked keys of `answer` that are no whole key of `texts`
/// (each through `loose`).
fn ungrounded_keys(answer: &str, texts: &[&str]) -> Vec<String> {
    sets::backticks(answer)
        .into_iter()
        .filter(|k| {
            let k = sets::loose(k);
            !texts.iter().any(|t| super::recall::has_key(t, &k))
        })
        .collect()
}

/// The last steps over the built lines: `gold` (id -> answer) replaces a
/// line's target unless one of its keys is not in that line's excerpts or
/// its fixed prompt (`keys_grounded`); then every line whose target does
/// not score `correct` against its own excerpts and fixed prompt
/// (`score_help` with no expected keys; the refusal is right where it is
/// the target) is dropped.
pub(crate) fn finish(examples: &mut Vec<Example>, gold: &HashMap<String, String>) -> Finished {
    let mut f = Finished::default();
    let mut seen = std::collections::HashSet::new();
    for e in examples.iter_mut() {
        let Some(g) = gold.get(&e.id) else { continue };
        seen.insert(e.id.clone());
        let excerpts = sets::loose(e.excerpt_text());
        let system = sets::loose(&e.system);
        if kludge_agents::local::keys_grounded(g, &[&excerpts, &system]) == Some(false) {
            f.gold_refused.push((e.id.clone(), ungrounded_keys(g, &[&excerpts, &system])));
            continue;
        }
        e.answer = g.trim().to_string();
        f.gold_applied += 1;
    }
    let mut unmatched: Vec<String> = gold.keys().filter(|k| !seen.contains(*k)).cloned().collect();
    unmatched.sort();
    f.gold_unmatched = unmatched;
    examples.retain(|e| {
        let refusal = kludge_agents::local::is_refusal(&e.answer);
        let label = super::score::score_help(&e.answer, "", e.excerpt_text(), &e.system, refusal);
        if label == super::score::Label::Correct {
            true
        } else {
            f.dropped.push((e.id.clone(), label.word()));
            false
        }
    });
    f
}

/// A gold file's `{id, answer}` lines.
pub(crate) fn parse_gold(text: &str, file: &str) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(l).map_err(|e| format!("{file}:{}: {e}", i + 1))?;
        let (Some(id), Some(a)) = (v["id"].as_str(), v["answer"].as_str()) else {
            return Err(format!("{file}:{}: a gold line is {{\"id\", \"answer\"}}", i + 1));
        };
        if a.trim().is_empty() {
            return Err(format!("{file}:{}: `answer` is empty", i + 1));
        }
        if out.insert(id.to_string(), a.to_string()).is_some() {
            return Err(format!("{file}:{}: id `{id}` again", i + 1));
        }
    }
    Ok(out)
}

/// One `--emit-prompts` line: the prompt a gold answer is written from.
pub(crate) fn prompt_line(e: &Example) -> String {
    serde_json::json!({
        "id": e.id,
        "kind": e.kind,
        "tool": e.tool,
        "q": e.q,
        "system": e.system,
        "user": e.user,
        "reference": e.answer,
        "target": if kludge_agents::local::is_refusal(&e.answer) { "refusal" } else { "answer" },
        "source": e.source,
    })
    .to_string()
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

/// A JSONL set from `path`, else the shipped `text` (`what` names it).
fn chat_items_from(
    path: Option<&std::path::Path>,
    shipped: &'static str,
    default_name: &str,
    tools: &ToolsCorpus,
    all_tools: bool,
) -> Result<(Vec<ChatItem>, String), String> {
    let (text, file) = sets::read_set(path, shipped)?;
    let file = if file.is_empty() { default_name.to_string() } else { file };
    let items = if all_tools {
        sets::parse_chat_items_any_tool(&text, &file)?
    } else {
        sets::parse_chat_eval_in(&text, &file, tools)?
    };
    Ok((items, file))
}

pub(super) fn exec(env: &SlmEnv, a: &super::DatasetArgs, json: bool) -> Out {
    let started = std::time::Instant::now();
    let fail = |e: String| Out::failure(format!("slm dataset: {e}"));
    let (gtext, gfile) = match sets::read_set(a.guides.as_deref(), sets::TRAIN_GUIDES) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let gfile = if gfile.is_empty() {
        "docs/slm/chat-train-guides.jsonl".to_string()
    } else {
        gfile
    };
    let guides = match sets::parse_train_guides(&gtext, &gfile) {
        Ok(g) => g,
        Err(e) => return fail(e),
    };
    // Every held-out question: the chat, tools and absent eval sets (the
    // tools' by shape: their sources resolve only where the tools are).
    let eval = match sets::all_eval_questions() {
        Ok(e) => e,
        Err(e) => return fail(e),
    };
    let help_docs = &env.config.chat.help_docs;
    let tools = sets::tools_corpus(help_docs);
    let (tools_train, tools_file) = if tools.names.is_empty() && a.tools_train.is_none() {
        (Vec::new(), String::new())
    } else {
        match chat_items_from(a.tools_train.as_deref(), sets::TOOLS_TRAIN, "docs/slm/chat-train-tools.jsonl", &tools, true) {
            Ok(x) => x,
            Err(e) => return fail(e),
        }
    };
    let (absent_train, absent_file) = match &a.absent_train {
        None => (Vec::new(), String::new()),
        Some(p) => match chat_items_from(Some(p), "", "", &tools, true) {
            Ok(x) => x,
            Err(e) => return fail(e),
        },
    };
    if absent_train.iter().any(|t| t.source.is_some()) {
        return fail(format!("{absent_file}: an absent train item has a source"));
    }
    let gold = match &a.gold {
        None => HashMap::new(),
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => match parse_gold(&t, &p.display().to_string()) {
                Ok(g) => g,
                Err(e) => return fail(e),
            },
            Err(e) => return fail(format!("{}: {e}", p.display())),
        },
    };
    let budget = env.config.router.local.chat_budget_tokens;
    let keep_miss = if a.refuse_answerable { a.keep_miss } else { 0.0 };
    let system = help_corpus::compact_system_prompt_for(help_docs);
    let built = match build_with(&Opts {
        embedder: env.embedder.as_ref(),
        guides: &guides,
        guides_file: &gfile,
        eval: &eval,
        n: a.n,
        seed: a.seed,
        budget,
        keep_miss,
        questions: a.questions,
        tools: &tools,
        tools_train: &tools_train,
        tools_file: &tools_file,
        absent_train: &absent_train,
        absent_file: &absent_file,
        system: system.clone(),
    }) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    let mut built = built;
    let out: PathBuf = env.dir.join("data").join(format!("{}-chat", env.stamp));
    if let Err(e) = private_dir(&out) {
        return Out::failure(format!("slm dataset: {}: {e}", out.display()));
    }
    let mut notes: Vec<String> = Vec::new();
    if let Some((n, files)) = built.no_room_for_keys {
        notes.push(no_room_line(n, files));
    }
    if let Some(p) = &a.emit_prompts {
        let mut s = String::new();
        for e in &built.examples {
            s.push_str(&prompt_line(e));
            s.push('\n');
        }
        if let Err(e) = private_file(p, &s) {
            return fail(format!("{}: {e}", p.display()));
        }
        notes.push(format!("slm dataset: {} prompts written to {}", built.examples.len(), p.display()));
    }
    let fin = finish(&mut built.examples, &gold);
    for (id, keys) in &fin.gold_refused {
        notes.push(format!("slm dataset: gold {id} refused: names {} - not in its excerpts", keys.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ")));
    }
    if !fin.gold_unmatched.is_empty() {
        notes.push(format!("slm dataset: {} gold id(s) match no line (first: {})", fin.gold_unmatched.len(), fin.gold_unmatched[0]));
    }
    if !fin.dropped.is_empty() {
        notes.push(format!(
            "slm dataset: {} line(s) dropped: the target does not score correct against its own excerpts",
            fin.dropped.len()
        ));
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
    for k in ["keys", "guide", "absent", "tools", "absent_train"] {
        by_kind.insert(k, count(k));
    }
    let mut by_tool: std::collections::BTreeMap<String, usize> = Default::default();
    for e in &built.examples {
        let t = e.tool.clone().unwrap_or_else(|| "kludge".into());
        *by_tool.entry(t).or_default() += 1;
    }
    let embedder = env.embedder_label(false);
    let c = Counts::of(&built);
    let absent_in = |s: Excerpts| {
        built
            .examples
            .iter()
            .filter(|e| e.kind == "absent" && e.state == s)
            .count()
    };
    let summary = summary_line(&built, keep_miss, &embedder);
    let refusals = built.examples.iter().filter(|e| kludge_agents::local::is_refusal(&e.answer)).count();
    let manifest = serde_json::json!({
        "set": "chat",
        "n": a.n,
        "seed": a.seed,
        "items": built.examples.len(),
        "keys": by_kind["keys"],
        "guides": by_kind["guide"],
        "absent": by_kind["absent"],
        "tools": by_kind["tools"],
        "absent_train": by_kind["absent_train"],
        "by_tool": by_tool,
        "tools_configured": tools.names,
        "tools_train_skipped": built.tools_skipped,
        "refusal_targets": refusals,
        "refuse_answerable": a.refuse_answerable,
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
        "keep_miss": keep_miss,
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
            .map(|e| serde_json::json!({"id": e.id, "kind": e.kind, "q": e.q, "state": e.state.word()}))
            .collect::<Vec<_>>(),
        "gold": {
            "file": a.gold.as_ref().map(|p| p.display().to_string()),
            "applied": fin.gold_applied,
            "refused": fin.gold_refused.iter().map(|(id, k)| serde_json::json!({"id": id, "keys": k})).collect::<Vec<_>>(),
            "unmatched": fin.gold_unmatched,
        },
        "dropped_by_score": fin.dropped.iter().map(|(id, l)| serde_json::json!({"id": id, "label": l})).collect::<Vec<_>>(),
        "emit_prompts": a.emit_prompts.as_ref().map(|p| p.display().to_string()),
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
        "tools_file": tools_file,
        "absent_file": absent_file,
        "system_prompt_sha256": format!("{:x}", Sha256::digest(system.as_bytes())),
    });
    if let Err(e) = private_file(
        &out.join("manifest.json"),
        &serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    ) {
        return Out::failure(format!("slm dataset: manifest.json: {e}"));
    }
    let rows = vec![
        vec![
            "items (keys / guides / absent / tools / absent train)".to_string(),
            format!(
                "{} ({} / {} / {} / {} / {})",
                manifest["items"], manifest["keys"], manifest["guides"], manifest["absent"], manifest["tools"], manifest["absent_train"]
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
                c.answerable, c.retrieved, c.injected, c.kept_missing, built.misses, keep_miss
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
        vec!["refusal targets".to_string(), refusals.to_string()],
        vec![
            "by tool".to_string(),
            by_tool.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(", "),
        ],
        vec![
            "gold: applied / refused / unmatched".to_string(),
            format!("{} / {} / {}", fin.gold_applied, fin.gold_refused.len(), fin.gold_unmatched.len()),
        ],
        vec!["dropped by the automatic check".to_string(), fin.dropped.len().to_string()],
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
    let mut o = Out::data(json, value, format!("{summary}\n\n{}", table(&rows)));
    for n in notes {
        o = o.note(n);
    }
    o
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
    let absent = b.examples.iter().filter(|e| e.kind == "absent").count();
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
