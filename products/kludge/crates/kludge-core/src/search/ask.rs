//! Ask mode of the workspace search modal: retrieve the code graph's
//! neighbourhood of the question (the RAG mode's retrieval, `rag::
//! run_query`), pack it to the modal's budget, number the sections as
//! sources in the prompt, and stream a one-shot agent answer into the
//! modal.
//!
//! Deliberately **not** routed through `ChatPane`: that would take the
//! shared chat lock and put this session's question into every attached
//! terminal's transcript. The session is spawned from the shared
//! `AgentRegistry` (so addon kinds like azure resolve), used for one
//! prompt, and dropped — the Git commit drafter's pattern.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use kludge_agents::{AgentEvent, AgentRegistry, UserMsg, index::Index};
use kludge_config::{AgentConfig, Config};
use kludge_kg::{Packed, Section};
use kludge_tab_api::SessionCtx;

use super::rag::{RagFilters, RagOutcome, run_query, title};

/// The neighbourhood's `top_k` for an Ask.
pub const ASK_HITS: usize = 8;
/// Most lines per source snippet.
pub const SNIPPET_LINES: usize = 60;
/// Upper bound on one answer.
const ASK_TIMEOUT: Duration = Duration::from_secs(180);

/// The message shown when no agent resolves.
pub const NO_AGENT: &str = "no agent for Ask | set [search] ask_agent";

/// Enter submits in Ask mode only when there is a question and it isn't
/// the one already answered — otherwise Enter opens the selected source.
pub fn should_submit(query: &str, last_asked: Option<&str>) -> bool {
    let q = query.trim();
    !q.is_empty() && last_asked.map(str::trim) != Some(q)
}

/// The prompt for one Ask: the question, then the packed sections as
/// numbered sources - `[n] <header>` (`rag::title`: `note: Decision: X
/// (decision, linked)`, `definitions`, `repo: api`, `api/x.py:4-9 method
/// X`) and the body, at most [`SNIPPET_LINES`] lines - then the
/// instruction to answer concisely and cite `[n]`.
pub fn build_ask_prompt(question: &str, packed: &Packed) -> String {
    build_ask_prompt_with(question, packed, &[])
}

/// [`build_ask_prompt`] with `extra` sources numbered after the packed
/// sections, each `(title, body)` in the same shape (`kludge ask`'s HTTP
/// history rows: `http: GET <url> -> 200 (#id)`). No source at all: the
/// prompt says nothing in the store matched, and asks for an answer that
/// says so.
pub fn build_ask_prompt_with(
    question: &str,
    packed: &Packed,
    extra: &[(String, String)],
) -> String {
    let mut out = String::new();
    if packed.sections.is_empty() && extra.is_empty() {
        out.push_str(
            "Answer a question. Nothing in the store (code, notes, HTTP history) matched it, \
             so there are no sources.\n\n",
        );
        out.push_str("Question: ");
        out.push_str(question.trim());
        out.push_str(
            "\n\nAnswer concisely from what you know, and say that nothing in the store \
             matched.\n",
        );
        return out;
    }
    out.push_str(
        "Answer a question about this codebase using only the numbered sources below.\n\n",
    );
    out.push_str("Question: ");
    out.push_str(question.trim());
    out.push_str("\n\nSources:\n");
    let sections = packed.sections.iter().map(|s| (title(s), s.body.as_str()));
    let extra = extra.iter().map(|(t, b)| (t.clone(), b.as_str()));
    for (i, (t, body)) in sections.chain(extra).enumerate() {
        out.push_str(&format!("\n[{}] {}\n", i + 1, t));
        for l in body.lines().take(SNIPPET_LINES) {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str(
        "\nAnswer concisely. Cite the sources you use as [n]. If the sources don't \
         answer the question, say so.\n",
    );
    out
}

/// Streamed from an Ask worker to the modal.
#[derive(Debug)]
pub enum AskMsg {
    /// Which agent is answering.
    Agent(String),
    /// The packed sections, in prompt order (`[n]` is index + 1).
    Sources(Vec<Section>),
    Token(String),
    Done,
    Error(String),
    /// A degraded state (no agent, no embedder) — shown instead of an
    /// answer.
    Degraded(String),
    /// Nothing indexed covers the root — shown instead of an answer;
    /// `i` indexes it.
    NoIndex(String),
}

/// A running Ask. Dropping it (the modal closed, or a new question was
/// asked) tells the worker to cancel the agent turn and drop the session.
pub struct AskJob {
    pub rx: Receiver<AskMsg>,
    cancel: Arc<AtomicBool>,
}

impl Drop for AskJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Everything an Ask needs from the shared services.
#[derive(Clone)]
pub struct AskDeps {
    pub index: Arc<Index>,
    /// The server's index queue (the modal's `i` runs through it).
    pub index_queue: Arc<crate::index_queue::IndexQueue>,
    /// The client the index embeds through (its model state).
    pub embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    pub registry: Arc<AgentRegistry>,
    pub config: Arc<Config>,
    pub rt: tokio::runtime::Handle,
    pub ctx: SessionCtx,
}

/// Retrieve (filtered by `filters`, packed to `budget`), prompt and
/// stream an answer for `question` (filter tokens already parsed out)
/// on a std thread.
pub fn spawn_ask(
    deps: AskDeps,
    root: std::path::PathBuf,
    question: String,
    filters: RagFilters,
    budget: usize,
) -> AskJob {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    super::spawn_named("kludge-search-ask", move || {
        let Some(agent) = deps.config.search_ask_agent().cloned() else {
            let _ = tx.send(AskMsg::Degraded(NO_AGENT.into()));
            return;
        };
        if tx.send(AskMsg::Agent(agent.name.clone())).is_err() {
            return;
        }
        let packed = match retrieve(&deps.index, &root, &question, &filters, budget) {
            Ok(p) => p,
            Err(Retrieval::NoIndex(msg)) => {
                let _ = tx.send(AskMsg::NoIndex(msg));
                return;
            }
            Err(Retrieval::Failed(msg)) => {
                let _ = tx.send(AskMsg::Degraded(msg));
                return;
            }
        };
        let prompt = build_ask_prompt(&question, &packed);
        if tx.send(AskMsg::Sources(packed.sections)).is_err() || flag.load(Ordering::Relaxed) {
            return;
        }
        stream_answer(
            &deps.registry,
            &agent,
            &deps.rt,
            &deps.ctx,
            prompt,
            &tx,
            &flag,
        );
    });
    AskJob { rx, cancel }
}

/// Why retrieval produced nothing to answer from.
enum Retrieval {
    NoIndex(String),
    Failed(String),
}

/// The question's neighbourhood under `root` ([`ASK_HITS`] hits, the RAG
/// mode's filtering), packed to `budget`.
fn retrieve(
    index: &Index,
    root: &Path,
    question: &str,
    filters: &RagFilters,
    budget: usize,
) -> Result<Packed, Retrieval> {
    let n = match run_query(index, root, question, filters, ASK_HITS) {
        RagOutcome::Found(n) => n,
        RagOutcome::NoIndex(msg) => return Err(Retrieval::NoIndex(msg)),
        RagOutcome::Error(msg) => return Err(Retrieval::Failed(msg)),
    };
    let packed = n.pack(budget);
    if packed.sections.is_empty() {
        return Err(Retrieval::Failed(format!(
            "no indexed sources under {} match",
            root.display()
        )));
    }
    Ok(packed)
}

/// Stream just the answer for a ready-made `prompt` (no retrieval) on a
/// std thread: `kludge ask` (which retrieves itself) and the test seam
/// for `stream_answer`, which the modal's Ask runs after retrieving.
pub fn spawn_answer(
    registry: Arc<AgentRegistry>,
    agent: AgentConfig,
    rt: tokio::runtime::Handle,
    ctx: SessionCtx,
    prompt: String,
) -> AskJob {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    super::spawn_named("kludge-search-ask", move || {
        if tx.send(AskMsg::Agent(agent.name.clone())).is_err() {
            return;
        }
        stream_answer(&registry, &agent, &rt, &ctx, prompt, &tx, &flag);
    });
    AskJob { rx, cancel }
}

fn stream_answer(
    registry: &AgentRegistry,
    agent: &AgentConfig,
    rt: &tokio::runtime::Handle,
    ctx: &SessionCtx,
    prompt: String,
    tx: &Sender<AskMsg>,
    cancel: &AtomicBool,
) {
    let session = match registry.spawn(agent, rt, ctx) {
        Ok(s) => s,
        Err(e) => {
            let _ = tx.send(AskMsg::Error(format!("{}: {e}", agent.name)));
            return;
        }
    };
    if session
        .user_tx
        .send(UserMsg::Prompt {
            text: prompt,
            ctx: None,
            attachments: vec![],
            system_prompt: None,
        })
        .is_err()
    {
        let _ = tx.send(AskMsg::Error(format!("{}: agent unreachable", agent.name)));
        return;
    }
    let deadline = Instant::now() + ASK_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = session.user_tx.send(UserMsg::Cancel);
            return; // dropping `session` kills a child agent, if any
        }
        match session.event_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(AgentEvent::Token(t)) => {
                if tx.send(AskMsg::Token(t)).is_err() {
                    let _ = session.user_tx.send(UserMsg::Cancel);
                    return;
                }
            }
            Ok(AgentEvent::Done { .. }) => {
                let _ = tx.send(AskMsg::Done);
                return;
            }
            Ok(AgentEvent::Error(e)) => {
                let _ = tx.send(AskMsg::Error(e));
                return;
            }
            Ok(AgentEvent::System(_)) => {}
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    let _ = tx.send(AskMsg::Error("agent timed out".into()));
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = tx.send(AskMsg::Done);
                return;
            }
        }
    }
}

/// Where an Ask stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskStatus {
    Idle,
    Working,
    Done,
    Failed(String),
}

/// Ask mode's per-modal state.
pub struct AskState {
    pub last_asked: Option<String>,
    pub agent: Option<String>,
    /// The packed sections the prompt numbered, `[n]` = index + 1.
    pub sources: Vec<Section>,
    pub answer: String,
    /// A degraded-state line (no index / no agent), shown in the results.
    pub message: Option<String>,
    /// `message` is the no-index line: `i` indexes the root.
    pub no_index: bool,
    pub status: AskStatus,
    pub job: Option<AskJob>,
    pub started: Option<Instant>,
    pub elapsed: Option<Duration>,
}

impl Default for AskState {
    fn default() -> Self {
        Self {
            last_asked: None,
            agent: None,
            sources: Vec::new(),
            answer: String::new(),
            message: None,
            no_index: false,
            status: AskStatus::Idle,
            job: None,
            started: None,
            elapsed: None,
        }
    }
}

impl AskState {
    /// Start answering `question`, dropping any answer in flight.
    pub fn begin(&mut self, question: &str, job: AskJob) {
        *self = Self {
            last_asked: Some(question.trim().to_string()),
            status: AskStatus::Working,
            job: Some(job),
            started: Some(Instant::now()),
            ..Self::default()
        };
    }

    /// True while an answer is being produced (the footer spins).
    pub fn spinning(&self) -> bool {
        self.status == AskStatus::Working
    }

    /// Fold one worker message into the state.
    pub fn apply(&mut self, msg: AskMsg) {
        match msg {
            AskMsg::Agent(a) => self.agent = Some(a),
            AskMsg::Sources(s) => self.sources = s,
            AskMsg::Token(t) => self.answer.push_str(&t),
            AskMsg::Done => self.finish(AskStatus::Done),
            AskMsg::Error(e) => self.finish(AskStatus::Failed(e)),
            AskMsg::Degraded(m) => {
                self.message = Some(m);
                self.finish(AskStatus::Done);
            }
            AskMsg::NoIndex(m) => {
                self.message = Some(m);
                self.no_index = true;
                self.finish(AskStatus::Done);
            }
        }
    }

    fn finish(&mut self, status: AskStatus) {
        self.status = status;
        self.elapsed = self.started.map(|s| s.elapsed());
        self.job = None;
    }

    /// Drain whatever the worker has sent. Returns whether anything
    /// changed (or is still in flight).
    pub fn poll(&mut self) -> bool {
        let mut msgs = Vec::new();
        let mut gone = false;
        if let Some(job) = self.job.as_ref() {
            loop {
                match job.rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        gone = true;
                        break;
                    }
                }
            }
        }
        let changed = !msgs.is_empty();
        for m in msgs {
            self.apply(m);
        }
        if gone && self.spinning() {
            self.finish(AskStatus::Done);
        }
        changed || self.spinning()
    }
}

/// True when F2 may send the Ask to chat: the answer is finished
/// (`Done` — not streaming, not failed), is a real answer rather than a
/// degraded-state line, and has text.
pub fn can_send_to_chat(st: &AskState) -> bool {
    st.status == AskStatus::Done
        && st.message.is_none()
        && st.last_asked.is_some()
        && !st.answer.trim().is_empty()
}

/// The context F2 queues for this session's next chat turn: the
/// question, the answer, and each source as `[n] <title>`; or (RAG
/// mode) the packed sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskContext {
    pub label: String,
    pub body: String,
}

/// Build the [`AskContext`] for a finished Ask, or `None` when
/// [`can_send_to_chat`] says no.
pub fn chat_context(st: &AskState) -> Option<AskContext> {
    if !can_send_to_chat(st) {
        return None;
    }
    let q = st.last_asked.as_deref().unwrap_or_default();
    let mut body = format!("Question: {q}\n\nAnswer:\n{}\n", st.answer.trim_end());
    if !st.sources.is_empty() {
        body.push_str("\nSources:\n");
        for (i, s) in st.sources.iter().enumerate() {
            body.push_str(&format!("[{}] {}\n", i + 1, title(s)));
        }
    }
    Some(AskContext {
        label: format!("search ask: {q}"),
        body,
    })
}

/// The Ask mode's keys: the footer's hints ([`footer_keys`]) and the
/// `?` modal's "Workspace search - Ask" section come from this table.
pub const ASK_HERE: &[kludge_tab_api::HereKey] = &[
    (
        "type",
        "question",
        "The question; filter tokens (in: t: g: !g:) narrow the sources and are not asked",
    ),
    (
        "Enter",
        "ask",
        "Ask it: the code graph's neighbourhood of the question, packed, to [search] ask_agent (else the default agent); again with the same question opens the selected source",
    ),
    (
        "F2",
        "to chat",
        "Once the answer is done: close and queue the question, the answer and its sources as context for your next chat turn",
    ),
    (
        "F6",
        "folder",
        "Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots",
    ),
    (
        "F7",
        "filter",
        "Filter form: types, include globs, exclude globs, path prefix (narrows the sources)",
    ),
    (
        "i",
        "index root",
        "When it says 'no index for <root>': index the root, then ask again",
    ),
    ("Up / Down", "select", "Move through the sources"),
    ("S-Up / S-Down", "scroll", "Scroll the preview"),
    (
        "Tab",
        "mode",
        "Cycle Files | Text | Vector | RAG | Ask, keeping the query",
    ),
    ("F1", "help", "This help, on the current mode's keys"),
    (
        "Esc",
        "close",
        "Close the modal (an answer still coming is cancelled)",
    ),
];

/// The footer's key hints, most useful first (the line is cut from the
/// right), from [`ASK_HERE`]; `F2 to chat` only while it would send
/// ([`can_send_to_chat`]: a finished answer).
pub fn footer_keys(can_send: bool) -> String {
    let pick: &[&str] = if can_send {
        &["Enter", "F2", "F1", "F6", "Tab", "Esc"]
    } else {
        &["Enter", "F6", "F1", "Tab", "Esc"]
    };
    super::footer_from(ASK_HERE, pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(i: usize, lines: usize) -> Section {
        Section {
            kind: kludge_kg::SectionKind::Chunk,
            header: format!("--- r/src/f{i}.rs:10-{}  function f{i} ---", 10 + lines - 1),
            body: (0..lines)
                .map(|l| format!("line {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
            tokens: 10,
            anchor: None,
        }
    }

    fn packed(sections: Vec<Section>) -> Packed {
        Packed {
            sections,
            ..Packed::default()
        }
    }

    /// Plan test 7, over the pack: every section is a numbered source
    /// `[n] <title>`, bodies cut at 60 lines.
    #[test]
    fn the_prompt_numbers_the_sections_and_includes_the_question() {
        let mut sections = vec![Section {
            kind: kludge_kg::SectionKind::Decision,
            header: "--- note: Decision: retries (decision, linked) ---".into(),
            body: "Retry GETs three times.".into(),
            tokens: 10,
            anchor: None,
        }];
        sections.extend((0..3).map(|i| chunk(i, 100)));
        let p = build_ask_prompt("where is the leader resolved?", &packed(sections));
        assert!(p.contains("where is the leader resolved?"));
        assert!(
            p.contains(
                "\n[1] note: Decision: retries (decision, linked)\nRetry GETs three times.\n"
            ),
            "{p}"
        );
        for n in 2..=4 {
            assert!(
                p.contains(&format!(
                    "\n[{n}] r/src/f{}.rs:10-109 function f{}\n",
                    n - 2,
                    n - 2
                )),
                "[{n}] missing:\n{p}"
            );
        }
        assert!(!p.contains("[5]"), "{p}");
        // 60 lines each: line 59 is in, line 60 is not.
        assert_eq!(p.matches("line 59\n").count(), 3);
        assert_eq!(p.matches("line 60\n").count(), 0);
        assert!(p.contains("Cite the sources you use as [n]"), "{p}");
    }

    /// Plan test 8.
    #[test]
    fn submit_only_for_a_new_non_empty_question() {
        assert!(!should_submit("", None));
        assert!(!should_submit("   ", None));
        assert!(should_submit("how", None));
        assert!(!should_submit("how", Some("how")));
        assert!(!should_submit("how ", Some("how")));
        assert!(should_submit("how now", Some("how")));
    }

    fn done(answer: &str, sources: Vec<Section>) -> AskState {
        AskState {
            last_asked: Some("where is it?".into()),
            answer: answer.into(),
            sources,
            status: AskStatus::Done,
            ..AskState::default()
        }
    }

    #[test]
    fn send_to_chat_only_once_a_real_answer_is_done() {
        assert!(can_send_to_chat(&done("in app.rs [1]", vec![chunk(0, 3)])));
        // Idle / streaming / failed: no.
        assert!(!can_send_to_chat(&AskState::default()));
        let mut st = done("partial", vec![]);
        st.status = AskStatus::Working;
        assert!(!can_send_to_chat(&st));
        st.status = AskStatus::Failed("boom".into());
        assert!(!can_send_to_chat(&st));
        // Done but degraded (no index / no agent), or empty: no.
        let mut st = done("", vec![]);
        assert!(!can_send_to_chat(&st));
        st.answer = "x".into();
        st.message = Some("no index".into());
        assert!(!can_send_to_chat(&st));
    }

    #[test]
    fn the_chat_context_carries_question_answer_and_source_refs() {
        let st = done(
            "It is in f0 [1] and f1 [2].",
            vec![chunk(0, 3), chunk(1, 5)],
        );
        let c = chat_context(&st).expect("sendable");
        assert_eq!(c.label, "search ask: where is it?");
        assert!(c.body.contains("Question: where is it?"), "{}", c.body);
        assert!(c.body.contains("It is in f0 [1] and f1 [2]."), "{}", c.body);
        assert!(
            c.body.contains("[1] r/src/f0.rs:10-12 function f0\n"),
            "{}",
            c.body
        );
        assert!(
            c.body.contains("[2] r/src/f1.rs:10-14 function f1\n"),
            "{}",
            c.body
        );
        let mut st = st;
        st.status = AskStatus::Working;
        assert!(chat_context(&st).is_none());
    }

    /// Plan test 9: an echo agent's tokens stream into the answer and
    /// `Done` stops the spinner.
    #[test]
    fn an_echo_answer_streams_in_and_done_stops_the_spinner() {
        let rt = crate::runtime::Runtime::spawn();
        let registry = Arc::new(AgentRegistry::with_builtins());
        let cfg = Config::default();
        let agent = cfg.search_ask_agent().cloned().expect("echo agent");
        assert_eq!(agent.kind, "echo");
        let job = spawn_answer(
            registry,
            agent,
            rt.handle().clone(),
            SessionCtx::from_process_env(),
            "hello there".into(),
        );
        let mut st = AskState::default();
        st.begin("hello there", job);
        assert!(st.spinning());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_partial = false;
        while st.spinning() && Instant::now() < deadline {
            st.poll();
            if st.spinning() && !st.answer.is_empty() {
                saw_partial = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(st.status, AskStatus::Done);
        assert!(!st.spinning());
        assert!(
            st.answer.contains("you said: hello there"),
            "{:?}",
            st.answer
        );
        assert!(saw_partial, "tokens should arrive before Done");
        assert_eq!(st.agent.as_deref(), Some("echo"));
        assert!(st.job.is_none(), "the session is dropped on Done");
        assert!(st.elapsed.is_some());
    }
}
