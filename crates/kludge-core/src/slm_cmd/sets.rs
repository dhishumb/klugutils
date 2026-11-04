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
pub(crate) const TRAIN_GUIDES: &str = include_str!("../../../../docs/slm/chat-train-guides.jsonl");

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
/// resolves.
fn source(
    v: &serde_json::Value,
    absent: bool,
    file: &str,
    line: usize,
) -> Result<Option<String>, String> {
    match v.get("source") {
        None | Some(serde_json::Value::Null) if absent => Ok(None),
        None | Some(serde_json::Value::Null) => Err(format!(
            "{file}:{line}: `source` may be null only for a not-in-kludge item"
        )),
        Some(serde_json::Value::String(s)) => {
            help_corpus::resolve_source(full_corpus(), s)
                .map_err(|e| format!("{file}:{line}: {e}"))?;
            Ok(Some(s.clone()))
        }
        Some(_) => Err(format!("{file}:{line}: `source` is not a string")),
    }
}

/// `chat-eval.jsonl`'s items, checked (kinds, sources, unique ids).
pub(crate) fn parse_chat_eval(text: &str, file: &str) -> Result<Vec<ChatItem>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, v) in lines(text, file)? {
        let id = field(&v, "id", file, n)?;
        let kind = field(&v, "kind", file, n)?;
        if !matches!(kind.as_str(), "kludge" | "absent") {
            return Err(format!(
                "{file}:{n}: `kind` is `{kind}`, not kludge or absent"
            ));
        }
        if !ids.insert(id.clone()) {
            return Err(format!("{file}:{n}: id `{id}` again"));
        }
        out.push(ChatItem {
            source: source(&v, kind == "absent", file, n)?,
            q: field(&v, "q", file, n)?,
            a: field(&v, "a", file, n)?,
            id,
            kind,
        });
    }
    Ok(out)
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
        let src = source(&v, kind == "absent", file, n)?;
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
            kind,
            q: field(&v, "q", file, n)?,
            a,
            source: src,
            line: n,
        });
    }
    Ok(out)
}

/// The backticked spans of `text` (`` `zM` `` -> `zM`).
pub(crate) fn backticks(text: &str) -> Vec<String> {
    text.split('`')
        .enumerate()
        .filter(|(i, s)| i % 2 == 1 && !s.trim().is_empty())
        .map(|(_, s)| s.to_string())
        .collect()
}

/// Text as the key check compares it: runs of whitespace as one space
/// (a table pads `auto_indent    = true`, a span wraps a line) and a
/// table's escaped `\|` as `|`.
fn loose(text: &str) -> String {
    text.replace("\\|", "|")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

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
pub(crate) fn cli_index(
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
) -> (HelpIndex, Option<String>) {
    let ix = HelpIndex::new(help_corpus::corpus_chunks(&HashMap::new()));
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
pub(crate) fn excerpts(
    ix: &HelpIndex,
    embedder: Option<&Arc<dyn kludge_kg::Embedder>>,
    q: &str,
    budget: usize,
    adjust: &PackAdjust,
) -> Option<Packed> {
    let qv = match (ix.vectors(), embedder) {
        (Some(_), Some(e)) => e.embed(q).ok(),
        _ => None,
    };
    ix.excerpts(q, qv.as_deref(), budget, adjust)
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
