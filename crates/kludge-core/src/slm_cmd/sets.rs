//! The chat / tests item sets of `kludge slm eval` and `slm dataset --set
//! chat` (`docs/slm/*.jsonl`, read into the binary; `--items` / `--guides`
//! read another file of the same format), and what eval and the dataset
//! share: the headless retrieval and the agent call.
//!
//! - `chat-eval.jsonl`: `{"id", "kind": "kludge" | "absent", "q", "a",
//!   "source"}` - `absent` = not in kludge, the right answer says so.
//! - `tests-eval.jsonl`: `{"id", "lang": "python" | "javascript" |
//!   "rust", "name", "code"}` - sent as the selection with "write unit
//!   tests for this".
//! - `chat-train-guides.jsonl`: `{"kind": "guide" | "absent", "q", "a",
//!   "source"}`.
//!
//! A `source` is `docs/guides/<file>.md#<heading text>` (every part of the
//! guide sections whose heading path ends with that heading) or
//! `ref:<tab> tab > <section>` (`ref:Global keys > <section>` for the
//! global keys): a key-table section of the shipped reference. It may be
//! null only for `absent`; one that resolves to nothing is refused,
//! naming the line.
//! - `tools-eval.jsonl` (`--items`, help-other-tools): the chat format
//!   with `kind` a `[[chat.help_docs]]` tool's name (or `absent`) and the
//!   source `<tool>:<path under the tool's docs root>#<heading>`, resolved
//!   against the tools the run's config reads ([`tools_corpus`]).
//! - `chat-train-tools.jsonl` (v4): the tools' train items, the
//!   tools-eval format with ids `pt` / `et` / `tt`; `absent-train.jsonl`
//!   (`slm dataset --set chat --absent-train`): questions about features no
//!   tool has, `kind` `absent` or a tool's name, no source.
//! - `absent-eval.jsonl` (`--items`, help design 7): held-out questions
//!   about features that do not exist, the chat format with no sources -
//!   `kind` `absent` for kludge's, the tool's name for a tool's (a tool
//!   item may have a null source: what the tool lacks). No question is
//!   near a training guide's or the question index's (checked by
//!   `the_shipped_slm_sets_parse`).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kludge_agents::{AgentEvent, AgentManager};
use kludge_tab_api::Attachment;

use crate::help_corpus::{self, Chunk, HelpIndex, PackAdjust, Packed};

/// The shipped chat eval set.
pub(crate) const CHAT_EVAL: &str = include_str!("../../../../docs/slm/chat-eval.jsonl");
/// The shipped tests eval set.
pub(crate) const TESTS_EVAL: &str = include_str!("../../../../docs/slm/tests-eval.jsonl");
/// The guide and not-in-kludge training items.
pub(crate) const TRAIN_GUIDES: &str = help_corpus::TRAIN_GUIDES;
/// The other tools' held-out eval set (`--set tools`).
pub(crate) const TOOLS_EVAL: &str = include_str!("../../../../docs/slm/tools-eval.jsonl");
/// The held-out features-that-do-not-exist set (`--set absent`).
pub(crate) const ABSENT_EVAL: &str = include_str!("../../../../docs/slm/absent-eval.jsonl");
/// The other tools' train items (`slm dataset --set chat`, the tools the
/// run's config names).
pub(crate) const TOOLS_TRAIN: &str = include_str!("../../../../docs/slm/chat-train-tools.jsonl");
/// The absent train items (`--absent-train docs/slm/absent-train.jsonl`).
#[cfg(test)]
pub(crate) const ABSENT_TRAIN: &str = include_str!("../../../../docs/slm/absent-train.jsonl");

/// The question a tests item is sent with (the function is the
/// selection).
pub(crate) const TESTS_PROMPT: &str = "write unit tests for this";

/// One chat eval item.
#[derive(Debug, Clone)]
pub(crate) struct ChatItem {
    pub id: String,
    /// `kludge` / `absent`.
    pub kind: String,
    pub q: String,
    pub a: String,
    pub source: Option<String>,
    /// The keys or commands that answer the question (`"required"`, v4):
    /// the automatic score requires only these; `None` - all of the gold
    /// answer's keys.
    pub required: Option<Vec<String>>,
}

/// One tests eval item.
#[derive(Debug, Clone)]
pub(crate) struct TestItem {
    pub id: String,
    /// `python` / `javascript` / `rust`.
    pub lang: String,
    pub name: String,
    pub code: String,
}

/// One guide or not-in-kludge training item.
#[derive(Debug, Clone)]
pub(crate) struct GuideItem {
    /// The line's own `id`, when it has one.
    pub id: Option<String>,
    /// `guide` / `absent`.
    pub kind: String,
    pub q: String,
    pub a: String,
    pub source: Option<String>,
    /// 1-based, for messages.
    pub line: usize,
}

/// Every chunk of the shipped corpus, whatever this build has: what a
/// set's sources are checked against.
pub(crate) fn full_corpus() -> &'static [Chunk] {
    static C: OnceLock<Vec<Chunk>> = OnceLock::new();
    C.get_or_init(|| help_corpus::corpus_chunks_in(&HashMap::new(), &|_| true))
}

/// The JSON lines of `text` with their 1-based numbers (blank lines
/// skipped).
fn lines(text: &str, file: &str) -> Result<Vec<(usize, serde_json::Value)>, String> {
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(l).map_err(|e| format!("{file}:{}: {e}", i + 1))?;
        out.push((i + 1, v));
    }
    Ok(out)
}

fn field(v: &serde_json::Value, k: &str, file: &str, line: usize) -> Result<String, String> {
    match v.get(k).and_then(|x| x.as_str()) {
        Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
        _ => Err(format!("{file}:{line}: `{k}` is missing or empty")),
    }
}

/// `source` checked: null only for the not-in-kludge kind, else one that
/// resolves - a `<tool>:<path>#<heading>` against `tools`' chunks, any
/// other against the full shipped corpus.
fn source(
    v: &serde_json::Value,
    absent: bool,
    file: &str,
    line: usize,
    tools: &ToolsCorpus,
) -> Result<Option<String>, String> {
    match v.get("source") {
        None | Some(serde_json::Value::Null) if absent => Ok(None),
        None | Some(serde_json::Value::Null) => Err(format!(
            "{file}:{line}: `source` may be null only for a not-in-kludge item"
        )),
        Some(serde_json::Value::String(s)) => {
            let corpus = if help_corpus::tool_of_source(s).is_some() {
                tools.chunks.as_slice()
            } else {
                full_corpus()
            };
            help_corpus::resolve_source(corpus, s).map_err(|e| format!("{file}:{line}: {e}"))?;
            Ok(Some(s.clone()))
        }
        Some(_) => Err(format!("{file}:{line}: `source` is not a string")),
    }
}

/// `chat-eval.jsonl`'s items, checked (kinds, sources, unique ids).
pub(crate) fn parse_chat_eval(text: &str, file: &str) -> Result<Vec<ChatItem>, String> {
    parse_chat_eval_in(text, file, &ToolsCorpus::default())
}

/// [`parse_chat_eval`] with the `[[chat.help_docs]]` tools read: an item's
/// kind may also be a tool's name, its source `<tool>:<path>#<heading>`
/// (`docs/slm/tools-eval.jsonl`; it resolves only where the tools are
/// cloned and configured).
pub(crate) fn parse_chat_eval_in(
    text: &str,
    file: &str,
    tools: &ToolsCorpus,
) -> Result<Vec<ChatItem>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, v) in lines(text, file)? {
        let id = field(&v, "id", file, n)?;
        let kind = field(&v, "kind", file, n)?;
        if !matches!(kind.as_str(), "kludge" | "absent") && !tools.names.contains(&kind) {
            return Err(if tools.names.is_empty() {
                format!(
                    "{file}:{n}: `kind` is `{kind}`, not kludge or absent (a tool's items need its \
                     [[chat.help_docs]] table)"
                )
            } else {
                format!(
                    "{file}:{n}: `kind` is `{kind}`, not kludge, absent or a [[chat.help_docs]] \
                     tool ({})",
                    tools.names.join(", ")
                )
            });
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{file}:{n}: id `{id}` again"));
        }
        let a = field(&v, "a", file, n)?;
        let required = required(&v, &a, kind == "absent", file, n)?;
        out.push(ChatItem {
            required,
            // A tool's item with no source is one about something the
            // tool lacks (`docs/slm/absent-eval.jsonl`).
            source: source(&v, kind == "absent" || tools.names.contains(&kind), file, n, tools)?,
            q: field(&v, "q", file, n)?,
            a,
            id,
            kind,
        });
    }
    Ok(out)
}

/// An item's `required` list, checked: strings, each a whole key of the
/// gold answer (after the score's notation, `score::norm`); none on an
/// absent item.
fn required(
    v: &serde_json::Value,
    gold: &str,
    absent: bool,
    file: &str,
    line: usize,
) -> Result<Option<Vec<String>>, String> {
    let Some(r) = v.get("required") else {
        return Ok(None);
    };
    if absent {
        return Err(format!("{file}:{line}: an absent item has no `required` keys"));
    }
    let list = r
        .as_array()
        .ok_or_else(|| format!("{file}:{line}: `required` is not a list"))?;
    let g = super::score::norm(gold);
    let mut out = Vec::new();
    for k in list {
        let k = k
            .as_str()
            .filter(|k| !k.trim().is_empty())
            .ok_or_else(|| format!("{file}:{line}: a `required` entry is empty or not a string"))?;
        if !kludge_agents::local::has_key(&g, &super::score::norm(k)) {
            return Err(format!("{file}:{line}: required `{k}` is not in the gold answer"));
        }
        out.push(k.to_string());
    }
    Ok(Some(out))
}

/// A tools eval set (`docs/slm/tools-eval.jsonl`) checked for its shape
/// only - its sources resolve only where the tools are cloned, so `slm
/// eval` resolves them: unique ids; `kind` a tool's name (`[a-z0-9-]+`,
/// not kludge) or `absent`; a tool item's source `<kind>:<path>#<heading>`,
/// null only for `absent`.
#[cfg(test)]
pub(crate) fn parse_tools_eval_shape(text: &str, file: &str) -> Result<Vec<ChatItem>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, v) in lines(text, file)? {
        let id = field(&v, "id", file, n)?;
        let kind = field(&v, "kind", file, n)?;
        let tool_name = kind != "kludge"
            && kind
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !tool_name {
            return Err(format!(
                "{file}:{n}: `kind` is `{kind}`, not a tool's name or absent"
            ));
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{file}:{n}: id `{id}` again"));
        }
        let source = match v.get("source") {
            None | Some(serde_json::Value::Null) if kind == "absent" => None,
            Some(serde_json::Value::String(s))
                if help_corpus::tool_of_source(s) == Some(kind.as_str()) =>
            {
                Some(s.clone())
            }
            Some(serde_json::Value::String(s)) if kind == "absent" => Some(s.clone()),
            _ => {
                return Err(format!(
                    "{file}:{n}: `source` must be `{kind}:<path>#<heading>`"
                ));
            }
        };
        let a = field(&v, "a", file, n)?;
        let required = required(&v, &a, kind == "absent", file, n)?;
        out.push(ChatItem {
            source,
            required,
            q: field(&v, "q", file, n)?,
            a,
            id,
            kind,
        });
    }
    Ok(out)
}

/// A chat-format set whose kinds may be any tool's (`kludge`, `absent` or
/// a `[a-z0-9-]+` name), checked for its shape only - unique ids, the
/// fields, a source a string or null: the train sets of every tool, which
/// the dataset resolves against the tools a run's config reads, skipping
/// the rest.
pub(crate) fn parse_chat_items_any_tool(text: &str, file: &str) -> Result<Vec<ChatItem>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, v) in lines(text, file)? {
        let id = field(&v, "id", file, n)?;
        let kind = field(&v, "kind", file, n)?;
        if !kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("{file}:{n}: `kind` is `{kind}`, not kludge, absent or a tool's name"));
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{file}:{n}: id `{id}` again"));
        }
        let source = match v.get("source") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(src)) => Some(src.clone()),
            Some(_) => return Err(format!("{file}:{n}: `source` is not a string")),
        };
        let a = field(&v, "a", file, n)?;
        let required = required(&v, &a, kind == "absent", file, n)?;
        out.push(ChatItem {
            source,
            required,
            q: field(&v, "q", file, n)?,
            a,
            id,
            kind,
        });
    }
    Ok(out)
}

/// Every held-out help question - `chat-eval`, `tools-eval`, `absent-eval`
/// (the last two by shape) - for the train sets' near-duplicate check.
pub(crate) fn all_eval_questions() -> Result<Vec<ChatItem>, String> {
    let mut v = parse_chat_eval(CHAT_EVAL, "docs/slm/chat-eval.jsonl")?;
    v.extend(parse_chat_items_any_tool(TOOLS_EVAL, "docs/slm/tools-eval.jsonl")?);
    v.extend(parse_chat_items_any_tool(ABSENT_EVAL, "docs/slm/absent-eval.jsonl")?);
    Ok(v)
}

/// `tests-eval.jsonl`'s items, checked.
pub(crate) fn parse_tests_eval(text: &str, file: &str) -> Result<Vec<TestItem>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, v) in lines(text, file)? {
        let id = field(&v, "id", file, n)?;
        let lang = field(&v, "lang", file, n)?;
        if !matches!(lang.as_str(), "python" | "javascript" | "rust") {
            return Err(format!(
                "{file}:{n}: `lang` is `{lang}`, not python, javascript or rust"
            ));
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{file}:{n}: id `{id}` again"));
        }
        out.push(TestItem {
            name: field(&v, "name", file, n)?,
            code: field(&v, "code", file, n)?,
            id,
            lang,
        });
    }
    Ok(out)
}

/// `chat-train-guides.jsonl`'s items, checked: kinds, sources, and every
/// backticked key or command of a guide item's answer present in its
/// source section (all its parts).
pub(crate) fn parse_train_guides(text: &str, file: &str) -> Result<Vec<GuideItem>, String> {
    let mut out = Vec::new();
    for (n, v) in lines(text, file)? {
        let kind = field(&v, "kind", file, n)?;
        if !matches!(kind.as_str(), "guide" | "absent") {
            return Err(format!(
                "{file}:{n}: `kind` is `{kind}`, not guide or absent"
            ));
        }
        let src = source(&v, kind == "absent", file, n, &ToolsCorpus::default())?;
        let a = field(&v, "a", file, n)?;
        if let Some(s) = &src {
            let chunks = full_corpus();
            let idx =
                help_corpus::resolve_source(chunks, s).map_err(|e| format!("{file}:{n}: {e}"))?;
            let text = loose(&section_text(chunks, &idx));
            for k in backticks(&a) {
                if !text.contains(&loose(&k)) {
                    return Err(format!(
                        "{file}:{n}: the answer names `{k}`, which its source ({s}) does not"
                    ));
                }
            }
        }
        out.push(GuideItem {
            id: v.get("id").and_then(|x| x.as_str()).map(str::to_string),
            kind,
            q: field(&v, "q", file, n)?,
            a,
            source: src,
            line: n,
        });
    }
    Ok(out)
}

/// One line of the question index (`docs/slm/help-queries.jsonl`).
#[derive(Debug, Clone)]
pub(crate) struct QueryLine {
    pub source: String,
    pub q: Vec<String>,
}

/// `help-queries.jsonl`'s lines, checked: every source resolves against
/// the full shipped corpus, every line has a question, and no question
/// near-duplicates an `eval` one (token Jaccard >= 0.8: the eval set is
/// held out), the error naming both.
pub(crate) fn parse_queries(
    text: &str,
    file: &str,
    eval: &[ChatItem],
) -> Result<Vec<QueryLine>, String> {
    let mut out = Vec::new();
    for (n, v) in lines(text, file)? {
        let src = field(&v, "source", file, n)?;
        help_corpus::resolve_source(full_corpus(), &src).map_err(|e| format!("{file}:{n}: {e}"))?;
        let qs: Vec<String> = match v.get("q").and_then(|q| q.as_array()) {
            Some(a) => a
                .iter()
                .map(|q| match q.as_str() {
                    Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
                    _ => Err(format!("{file}:{n}: a `q` entry is empty or not a string")),
                })
                .collect::<Result<_, _>>()?,
            None => return Err(format!("{file}:{n}: `q` is not a list of questions")),
        };
        if qs.is_empty() {
            return Err(format!("{file}:{n}: `q` is empty"));
        }
        for q in &qs {
            let near = super::dataset_chat::NEAR_DUP;
            if let Some(e) = eval.iter().find(|e| jaccard(q, &e.q) >= near) {
                return Err(format!(
                    "{file}:{n}: \"{q}\" near-duplicates chat-eval {} \"{}\" (token Jaccard {:.2} >= \
                     {near}): the eval set is held out",
                    e.id,
                    e.q,
                    jaccard(q, &e.q)
                ));
            }
        }
        out.push(QueryLine { source: src, q: qs });
    }
    Ok(out)
}

/// The backticked spans of `text` (`` `zM` `` -> `zM`); the local
/// session's, so the key check here and its second look's guard agree.
pub(crate) use kludge_agents::local::backticks;

/// Text as the key check compares it (runs of whitespace as one space, a
/// table's `\|` as `|`); the local session's.
pub(crate) use kludge_agents::local::loose;

/// A section's whole text: its parts joined.
pub(crate) fn section_text(chunks: &[Chunk], idx: &[usize]) -> String {
    idx.iter()
        .map(|&i| chunks[i].text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Token Jaccard of two questions: lowercase words, any order.
pub(crate) fn jaccard(a: &str, b: &str) -> f64 {
    let words = |s: &str| -> BTreeSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (x, y) = (words(a), words(b));
    let union = x.union(&y).count();
    if union == 0 {
        return 0.0;
    }
    x.intersection(&y).count() as f64 / union as f64
}

/// Read a set: the file given, else the shipped text.
pub(crate) fn read_set(
    path: Option<&Path>,
    shipped: &'static str,
) -> Result<(String, String), String> {
    match path {
        Some(p) => std::fs::read_to_string(p)
            .map(|t| (t, p.display().to_string()))
            .map_err(|e| format!("{}: {e}", p.display())),
        None => Ok((shipped.to_string(), String::new())),
    }
}

/// The help corpus a CLI verb retrieves from, its vectors embedded now on
/// this thread (`embedder` `None`, or a failed embed: lexical only, the
/// reason returned).
#[cfg(test)]
pub(crate) fn cli_index(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
) -> (HelpIndex, Option<String>) {
    cli_index_with(embedder, &ToolsCorpus::default())
}

/// The `[[chat.help_docs]]` tools' docs as the CLI reads them (now, on
/// this thread): their chunks, names, `kludge server status`'s line and
/// the files left out.
#[derive(Default)]
pub(crate) struct ToolsCorpus {
    pub names: Vec<String>,
    pub chunks: Vec<Chunk>,
    /// `help docs: plyterm 4 files, ...`; `None` with no tools.
    pub status: Option<String>,
    /// One line per missing / unreadable / oversized / capped file.
    pub problems: Vec<String>,
}

/// Read `docs` (the run's config's `[[chat.help_docs]]`) into a
/// [`ToolsCorpus`].
pub(crate) fn tools_corpus(docs: &[kludge_config::HelpDocs]) -> ToolsCorpus {
    if docs.is_empty() {
        return ToolsCorpus::default();
    }
    let read = help_corpus::DocsReader::default().read(docs);
    ToolsCorpus {
        names: read.tools.iter().map(|t| t.name.clone()).collect(),
        chunks: help_corpus::tool_chunks(&read.tools),
        status: Some(help_corpus::docs_status_line(&read.counts)),
        problems: read.problems,
    }
}

/// [`cli_index`] over the shipped corpus and `tools`' chunks after it -
/// the corpus a server with the same `[[chat.help_docs]]` builds.
pub(crate) fn cli_index_with(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    tools: &ToolsCorpus,
) -> (HelpIndex, Option<String>) {
    let mut chunks = help_corpus::corpus_chunks(&HashMap::new());
    chunks.extend(tools.chunks.iter().cloned());
    let ix = HelpIndex::with_tools(chunks, &tools.names);
    let Some(e) = embedder else {
        return (ix, Some("no embedder".into()));
    };
    match ix.embed_now(e.as_ref()) {
        Ok(()) => (ix, None),
        Err(why) => (ix, Some(why)),
    }
}

/// A question's excerpts as a live retrieved turn builds them (the same
/// rank and pack), with the query embedded when the vectors are in.
/// `with_context`: the turn carries a selection (a tests item).
pub(crate) fn excerpts(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    q: &str,
    with_context: bool,
    budget: usize,
    adjust: &PackAdjust,
) -> Option<Packed> {
    let qv = match (ix.vectors(), embedder) {
        (Some(_), Some(e)) => e.embed(q).ok(),
        _ => None,
    };
    ix.excerpts(q, qv.as_deref(), with_context, budget, adjust)
}

/// One agent's answer to one turn, through the chat's own agent path.
#[derive(Debug, Default, Clone)]
pub(crate) struct Answer {
    pub text: String,
    pub first: Option<Duration>,
    pub total: Duration,
    pub error: Option<String>,
}

/// Send `text` (with `atts`) to `agent` through `mgr` - the system prompt
/// and the user message the chat would build - and collect the reply.
/// `limit` is a hang-catcher.
pub(crate) fn ask(
    mgr: &mut AgentManager,
    agent: &str,
    text: &str,
    atts: Vec<Attachment>,
    limit: Duration,
) -> Answer {
    let t0 = Instant::now();
    let mut a = Answer::default();
    if let Err(e) = mgr.prompt_framed(agent, None, text.to_string(), None, atts, None) {
        a.error = Some(e);
        a.total = t0.elapsed();
        return a;
    }
    loop {
        let mut done = false;
        for (name, ev) in mgr.drain_events() {
            if name != agent {
                continue;
            }
            match ev {
                AgentEvent::Token(t) => {
                    a.first.get_or_insert_with(|| t0.elapsed());
                    a.text.push_str(&t);
                }
                AgentEvent::Done { .. } => done = true,
                AgentEvent::Error(e) => a.error = Some(e),
                AgentEvent::System(_) => {}
            }
        }
        if done {
            break;
        }
        if t0.elapsed() > limit {
            mgr.cancel(agent);
            a.error = Some(format!("no answer within {} s", limit.as_secs()));
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    a.total = t0.elapsed();
    a
}
