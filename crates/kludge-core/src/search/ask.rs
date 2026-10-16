//! Ask mode of the workspace search modal: retrieve from the coder
//! index, build a numbered-sources prompt, and stream a one-shot agent
//! answer into the modal.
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

use kludge_agents::{AgentEvent, AgentRegistry, UserMsg, index::Hit, index::Index};
use kludge_config::{AgentConfig, Config};
use kludge_tab_api::SessionCtx;

use kludge_agents::index::{canonical_root, is_under};

use super::semantic::{
    SemFilters, embedding_error, filter_to_root, hit_filter, no_index_message, unavailable,
};

/// Most sources put in front of the agent.
pub const ASK_HITS: usize = 8;
/// Most lines per source snippet.
pub const SNIPPET_LINES: usize = 60;
/// Hits fetched before the root filter (×4, as for Semantic).
const ASK_FETCH: usize = ASK_HITS * 4;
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

/// The prompt for one Ask: the question, then at most [`ASK_HITS`]
/// numbered `[n] path:start-end` snippets of at most [`SNIPPET_LINES`]
/// lines each, then the instruction to answer concisely and cite `[n]`.
pub fn build_ask_prompt(question: &str, hits: &[Hit]) -> String {
    let mut out = String::new();
    out.push_str(
        "Answer a question about this codebase using only the numbered sources below.\n\n",
    );
    out.push_str("Question: ");
    out.push_str(question.trim());
    out.push_str("\n\nSources:\n");
    for (i, h) in hits.iter().take(ASK_HITS).enumerate() {
        let lines: Vec<&str> = h.snippet.lines().take(SNIPPET_LINES).collect();
        let end = h
            .start_line
            .saturating_add(lines.len().saturating_sub(1) as u32)
            .min(h.end_line.max(h.start_line));
        out.push_str(&format!(
            "\n[{}] {}:{}-{}\n",
            i + 1,
            h.path,
            h.start_line,
            end
        ));
        for l in lines {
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
    /// The retrieved sources, in prompt order.
    Sources(Vec<Hit>),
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
    /// The client the index embeds through (its model state).
    pub embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    pub registry: Arc<AgentRegistry>,
    pub config: Arc<Config>,
    pub rt: tokio::runtime::Handle,
    pub ctx: SessionCtx,
}

/// Retrieve (filtered by `filters`), prompt and stream an answer for
/// `question` (filter tokens already parsed out) on a std thread.
pub fn spawn_ask(
    deps: AskDeps,
    root: std::path::PathBuf,
    question: String,
    filters: SemFilters,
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
        let hits = match retrieve(&deps, &root, &question, &filters) {
            Ok(h) => h,
            Err(Retrieval::NoIndex(msg)) => {
                let _ = tx.send(AskMsg::NoIndex(msg));
                return;
            }
            Err(Retrieval::Failed(msg)) => {
                let _ = tx.send(AskMsg::Degraded(msg));
                return;
            }
        };
        let prompt = build_ask_prompt(&question, &hits);
        if tx.send(AskMsg::Sources(hits)).is_err() || flag.load(Ordering::Relaxed) {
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

fn retrieve(
    deps: &AskDeps,
    root: &Path,
    question: &str,
    filters: &SemFilters,
) -> Result<Vec<Hit>, Retrieval> {
    if let Some(msg) = unavailable(&deps.index) {
        return Err(Retrieval::Failed(msg));
    }
    let canon = canonical_root(root);
    if deps.index.covering_root(&canon).is_none() {
        return Err(Retrieval::NoIndex(no_index_message(root)));
    }
    let accept = hit_filter(&canon, filters);
    let res = if deps.config.coder.multihop_retrieval {
        deps.index
            .search_multihop(question, ASK_FETCH)
            .map(|hits| filter_to_root(hits, &canon, ASK_HITS, &*accept))
    } else {
        deps.index
            .search_where(question, ASK_HITS, ASK_FETCH, &|h| {
                is_under(&h.abs_path(), &canon) && accept(h)
            })
    };
    let kept = res.map_err(|e| Retrieval::Failed(embedding_error(&e)))?;
    if kept.is_empty() {
        return Err(Retrieval::Failed(format!(
            "no indexed sources under {} match",
            root.display()
        )));
    }
    Ok(kept)
}

/// Stream just the answer for a ready-made `prompt` (no retrieval) on a
/// std thread — the test seam for `stream_answer`, which Ask runs after
/// retrieving.
#[cfg(test)]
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
    pub sources: Vec<Hit>,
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
/// question, the answer, and each cited source as `[n] path:start-end`.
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
        for (i, h) in st.sources.iter().enumerate() {
            body.push_str(&format!("[{}] {}:{}-{}\n", i + 1, h.path, h.start_line, h.end_line));
        }
    }
    Some(AskContext {
        label: format!("search ask: {q}"),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(i: usize, lines: usize) -> Hit {
        Hit {
            repo_root: "/r".into(),
            path: format!("src/f{i}.rs"),
            start_line: 10,
            end_line: 10 + lines as u32 - 1,
            score: 0.5,
            snippet: (0..lines)
                .map(|l| format!("line {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
            ..Default::default()
        }
    }

    /// Plan test 7.
    #[test]
    fn the_prompt_numbers_caps_and_includes_the_question() {
        let hits: Vec<Hit> = (0..12).map(|i| hit(i, 100)).collect();
        let p = build_ask_prompt("where is the leader resolved?", &hits);
        assert!(p.contains("where is the leader resolved?"));
        for n in 1..=8 {
            assert!(
                p.contains(&format!("\n[{n}] src/f{}.rs:10-69\n", n - 1)),
                "[{n}] missing:\n{p}"
            );
        }
        assert!(!p.contains("[9]"), "more than 8 hits:\n{p}");
        // 60 lines each: line 59 is in, line 60 is not.
        assert_eq!(p.matches("line 59\n").count(), 8);
        assert_eq!(p.matches("line 60\n").count(), 0);
        assert!(p.contains("Cite the sources you use as [n]"), "{p}");
        // A short snippet keeps its own range.
        let p = build_ask_prompt("q", &[hit(0, 3)]);
        assert!(p.contains("[1] src/f0.rs:10-12\n"), "{p}");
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

    fn done(answer: &str, sources: Vec<Hit>) -> AskState {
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
        assert!(can_send_to_chat(&done("in app.rs [1]", vec![hit(0, 3)])));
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
        let st = done("It is in f0 [1] and f1 [2].", vec![hit(0, 3), hit(1, 5)]);
        let c = chat_context(&st).expect("sendable");
        assert_eq!(c.label, "search ask: where is it?");
        assert!(c.body.contains("Question: where is it?"), "{}", c.body);
        assert!(c.body.contains("It is in f0 [1] and f1 [2]."), "{}", c.body);
        assert!(c.body.contains("[1] src/f0.rs:10-12\n"), "{}", c.body);
        assert!(c.body.contains("[2] src/f1.rs:10-14\n"), "{}", c.body);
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
