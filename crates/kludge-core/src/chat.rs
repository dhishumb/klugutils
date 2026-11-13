use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use tokio::runtime::Handle;

use serde::{Deserialize, Serialize};

use kludge_agents::coder::decomposer::{
    CoderPlan, CoderStep, PromptInputs, RetryPromptInputs, ReviewPromptInputs, StepPromptInputs,
    build_prompt, build_retry_prompt, build_review_prompt, build_step_prompt, extract_coder_plan,
};
use kludge_agents::coder::profile::{
    derive_profile, load_cached_profile, save_profile, ProjectProfile,
};
use kludge_agents::coder::{Coder, CoderRole, find_repo_root};
use kludge_agents::embeddings::EmbeddingsRouter;
use kludge_agents::index::Index;
use kludge_agents::plan::{Plan, PlanSource, extract_plan};
use kludge_agents::router::{MatchInput, route};
use kludge_agents::{AgentEvent, AgentManager, Usage};
use kludge_storage::KvStore;

use kludge_config::Config;
use crate::config_hub::ConfigHub;
use crate::rules::{Rules, Severity, UserRules};
use kludge_tab_api::{Attachment, ChatContext, SessionCtx};

mod kg;
#[cfg(test)]
pub(crate) use kg::sample_why_card;

/// System framing of a `!design` turn.
const DESIGN_FRAMING: &str = "You are asked a design question about the user's codebase. \
    Give the options with their trade-offs against this codebase; name the repo, symbol or \
    decision note each option leans on; end with a one-line recommendation.";

/// System framing of a `!why <symbol> --explain` turn.
const WHY_FRAMING: &str =
    "Explain why this code is the way it is, citing the decisions and commits.";

const TREE_TRANSCRIPTS: &str = "chat/transcripts";
const CTX_OUTPUT_LIMIT: usize = 32 * 1024;

/// Cycled in the "thinking…" indicator while waiting for the first
/// streaming token from the agent. Rotates every 600 ms (see
/// [`ChatPane::liveness_line`]). Cosmetic only — the point is to prove
/// the chat isn't frozen.
const THINKING_LINES: &[&str] = &[
    "warming up the silicon...",
    "brewing tokens...",
    "consulting the oracle...",
    "doing the math...",
    "listening for whispers from the model...",
    "rolling the dice on attention heads...",
    "the model is thinking (slowly)...",
    "neurons firing...",
    "rearranging the latent space...",
    "flipping through training data...",
    "assembling sentences...",
    "searching the embedding space...",
];

/// One session's view of the shared chat.
///
/// The conversation itself — transcript, agent sessions, in-flight
/// turns, background jobs — lives in [`ChatPane`] and is shared by
/// every client attached to this server. What sits here is the part
/// that must *not* be shared: the half-typed input line, where this
/// terminal has scrolled to, and the context queued up for the turn
/// this session is about to send.
///
/// Without the split, typing in one terminal would appear in all of
/// them and scrolling in one would yank the others along with it.
#[derive(Default)]
pub struct ChatView {
    /// The half-composed input line.
    input: String,

    /// The pane's `index_rev` this view last drew (`index_news`).
    seen_index_rev: u64,

    /// Routing/model overrides for the turn *this* session is about to
    /// send. They describe a message being composed, not the
    /// conversation, so they belong to whoever is typing.
    route_override: Option<String>,
    /// One-shot model override consumed by the next `submit_prompt`.
    /// Set by `!<agent> [model] ...` parsing; cleared after dispatch.
    /// Distinct from `route_override` which sticks until `!route auto`.
    next_model_override: Option<String>,
    broadcast_next: bool,
    strategy_override: Option<BroadcastStrategy>,
    pending_attachments: Vec<Attachment>,
    /// When true, queued attachments are cloned (not drained) on send so
    /// they ride along with every subsequent turn until cleared via `@x`.
    sticky_attachments: bool,

    /// Scroll position within the shared transcript.
    viewport_top: usize,
    auto_follow: bool,
    last_viewport_height: u16,
    last_max_offset: usize,

    /// `@`-picker UX. While open, the next keystroke is a picker action.
    at_picker_open: bool,

    /// In-flight `!grep` / `!sh` / `!file` jobs whose output attaches to
    /// *this* view's next turn. Per-view, not on the shared pane: with
    /// several terminals attached, a shared list would hand the result
    /// to whichever session's tick drained it first.
    ctx_jobs: Vec<CtxJob>,
    /// In-flight `!search` queries, per view for the same reason.
    search_jobs: Vec<SearchJob>,
    /// Turns whose routing or RAG needs an embedding: prepared on a
    /// worker, dispatched in order on a later tick. Per view — the
    /// message belongs to whoever typed it — and never under the chat
    /// lock, which every attached terminal renders through.
    pending_prompts: std::collections::VecDeque<PendingPrompt>,
    /// `!agent`'s decomposer retrieval, running on a worker. Per view
    /// because the run is kicked off with this terminal's repo + rules.
    agent_kickoff: Option<AgentKickoff>,
    /// `@p` waiting for a fresh sysmon sample: `(asked at, sample count
    /// then)`. The sampler is parked when no popup is open, so `@p` asks
    /// for one sample and attaches it on the tick it lands. Per view: it
    /// is this terminal's next turn.
    pending_ps: Option<(std::time::Instant, u64)>,

    /// Project rules for *this* terminal's repo. Per-view because
    /// `rules.toml` is found by walking up from the session's cwd —
    /// on the shared pane every session got whichever repo happened
    /// to start the daemon.
    rules: Rules,

    /// Directory / shell of the terminal this view belongs to.
    ///
    /// Lives here rather than on the shared pane because it answers
    /// "where am I": `!grep`, `!sh`, `!index`, `!ship`, `!lint` and
    /// relative `@file` paths must resolve against the terminal that
    /// typed them, not against whichever one happened to start the
    /// server.
    ctx: SessionCtx,

    /// `!reload` typed in *this* terminal: the session loop reloads the
    /// shared config off the chat lock (store I/O) and reports back here.
    reload_requested: bool,

    /// An action a command typed here asks of the session's tabs
    /// (`!ship --commit|--pr` -> `TabAction::ShipPipeline`); the session
    /// loop takes it off the lock.
    posted_action: Option<kludge_tab_api::TabAction>,

    /// `!design` / `!why` state of this terminal (`chat/kg.rs`): the
    /// neighbourhood building, the counts waiting for `y`, the turn sent,
    /// the save offer, the cards building. Per view: the question and the
    /// keyboard that answers the confirm are this terminal's.
    kg: kg::ViewKg,
}

impl ChatView {
    /// `user_rules` is the `rules` document's text (from the config hub).
    pub fn new(ctx: SessionCtx, user_rules: Option<&UserRules>) -> Self {
        // Parse warnings are surfaced by `!rules` on demand; the shared
        // pane already reports them once at startup for the server's
        // own directory.
        let (rules, _warnings) = Rules::load(&ctx, user_rules);
        Self {
            rules,
            ctx,
            // Start pinned to the newest entry, like a terminal.
            auto_follow: true,
            ..Default::default()
        }
    }

    /// Re-merge this view's rules after a config reload: the new user
    /// document plus this terminal's project file. Returns the warnings
    /// for the caller to report (only the session that asked does).
    pub fn reload_rules(&mut self, user_rules: Option<&UserRules>) -> Vec<String> {
        let (rules, warnings) = Rules::load(&self.ctx, user_rules);
        self.rules = rules;
        warnings
    }

    /// Whether this view asked for `!reload` since the last call.
    pub fn take_reload_request(&mut self) -> bool {
        std::mem::take(&mut self.reload_requested)
    }

    /// The tab action a command typed here posted, if any (taken once).
    pub fn take_tab_action(&mut self) -> Option<kludge_tab_api::TabAction> {
        self.posted_action.take()
    }

    /// Queue `a` as context for this session's next turn. Per view, so
    /// nothing reaches the shared transcript until the user sends.
    pub fn queue_attachment(&mut self, a: Attachment) {
        self.pending_attachments.push(a);
    }

    /// The half-composed input line. For tests.
    #[cfg(test)]
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Context queued for this session's next turn.
    #[cfg(test)]
    pub fn pending_attachments(&self) -> &[Attachment] {
        &self.pending_attachments
    }

    /// True while this view has background work whose result will
    /// change the screen — the app keeps redrawing until it lands.
    pub fn has_pending_work(&self) -> bool {
        !self.ctx_jobs.is_empty()
            || !self.search_jobs.is_empty()
            || !self.pending_prompts.is_empty()
            || self.agent_kickoff.is_some()
            || self.pending_ps.is_some()
            || self.kg.has_pending_work()
    }
}

pub struct ChatPane {
    goal: String,
    transcript: Vec<Entry>,

    agents: AgentManager,
    config: Arc<Config>,
    config_warning: Option<String>,
    /// The server's config documents. The pane follows
    /// `hub.generation()` on its tick (`sync_config`).
    hub: Arc<ConfigHub>,
    config_gen: u64,

    active_broadcast: Option<BroadcastTurn>,
    muted: BTreeSet<String>,
    next_turn_id: u64,

    embeddings: Option<EmbeddingsRouter>,
    /// The process-wide embedding client, shared with the coder index.
    /// Held so `refresh_embeddings` can build a router around the
    /// *existing* model rather than loading a second copy — with the
    /// bundled ONNX backend that would otherwise cost one full model
    /// per attached client.
    embed: Arc<kludge_agents::embeddings::EmbeddingClient>,

    apply: Option<ApplyState>,

    kv: Arc<dyn KvStore>,
    /// Background `index_repo` runs initiated by
    /// `TabAction::IndexProject` (the editor on first file-open in a
    /// new VCS root). Drained per tick like `ctx_jobs` but doesn't
    /// auto-attach results to the next chat turn — these are
    /// system-status events, not user-curated context.
    index_jobs: Vec<IndexJob>,
    /// `!index` runs (one or every root, `--reset` first), on the
    /// blocking pool: an index run embeds every changed file, so it
    /// must never hold the chat lock. Reported to the shared transcript.
    manual_index_jobs: Vec<std::sync::mpsc::Receiver<ManualIndexDone>>,
    /// Bumped when an index job ends and says so in the transcript. A job
    /// still running changes nothing on screen, so it is no reason to
    /// redraw: only its end is (`index_news`).
    index_rev: u64,
    /// Run after a `!index` (on its worker): `Services`' index hook.
    index_hook: Option<crate::index_upgrade::RunHook>,
    /// Project roots we've already kicked off (or finished) an
    /// index for in this session. Prevents repeated re-walks when
    /// the user opens many files in the same project.
    indexed_projects: HashSet<PathBuf>,
    /// Live file-system watchers, one per indexed project root.
    /// Keeping them in the struct keeps them alive for the
    /// session; dropping the watcher implicitly stops events.
    /// Boxed-trait so we can store either the macOS FSEvents or
    /// Linux inotify backend behind the same type.
    file_watchers: HashMap<PathBuf, Box<dyn notify::Watcher + Send>>,
    /// The coder run's per-step retrieval, on a worker. Pane-level like
    /// the run itself.
    step_retrieval: Option<StepRetrieval>,
    index: Arc<Index>,
    coder: Coder,
    coder_run: Option<CoderRun>,

    in_flight: std::collections::BTreeMap<String, InFlightTurn>,
    usage_by_agent: std::collections::BTreeMap<String, Usage>,
    session_usage: Usage,

    /// Process / system snapshot source for `@p`.
    sysmon: Arc<crate::sysmon::SysMonitor>,

    /// Tracked turns that finished, newest last (`(turn, answer)`;
    /// `None` = it failed or timed out): a view that sent one (`!design`)
    /// finds its answer here on its tick. Capped at `FINISHED_TURNS`.
    finished_turns: std::collections::VecDeque<(u64, Option<String>)>,
    /// Writes `!design`'s decision note (with the Notes tab built in).
    note_writer: Option<NoteWriter>,
    /// The vector store holding `notes/items` (`!why --explain`'s linked
    /// decision bodies), read on its worker.
    notes_vec: Option<Arc<dyn kludge_storage::VectorStore>>,
    /// The help corpus `retrieved` agents answer from (shared with
    /// `Services`, which feeds it the live tab help). Built on the first
    /// retrieved turn, on that turn's worker.
    help: Arc<crate::help_corpus::HelpSlot>,
    /// The key search `help = "search"` agents answer from (its vector
    /// table built on the first search, on a `kludge-help-keys` thread).
    keys: Arc<crate::help_keys::KeysSlot>,
}

/// How many finished tracked turns the pane remembers.
const FINISHED_TURNS: usize = 32;

/// Writes a decision note (`notes_cmd::decision_writer`, set by
/// `Services` with the Notes tab built in): `(title, body, links, tags,
/// [notes])` -> the note's id. Blocks on the embedder: workers only.
pub(crate) type NoteWriter = Arc<
    dyn Fn(&str, &str, &[String], &[String], &kludge_config::NotesConfig) -> Result<String, String>
        + Send
        + Sync,
>;

struct InFlightTurn {
    started: std::time::Instant,
    timeout_ms: u64,
    text: String,
    ctx: Option<ChatContext>,
    attachments: Vec<Attachment>,
    /// RAG context retrieved for this turn, reused by a timeout
    /// fallback instead of re-embedding under the chat lock.
    rag: Option<Attachment>,
    /// The key-reference excerpts (`retrieved` agents) and the local
    /// agents' smaller code RAG, kept for a fallback the same way.
    help: Option<Attachment>,
    local_rag: Option<Attachment>,
    /// The excerpts' sources line (`sources: ...`), shown after a
    /// retrieved agent's answer.
    help_sources: Option<String>,
    fallback_attempted: bool,
    /// Non-zero: a view waits for this turn's answer (`finished_turns`).
    turn: u64,
    /// Extra system framing (`!design`, `!why --explain`), kept for a
    /// timeout fallback.
    framing: Option<&'static str>,
}

/// A composed turn waiting on its worker-side preparation.
struct PendingPrompt {
    text: String,
    attach_ctx: Option<ChatContext>,
    attachments: Vec<Attachment>,
    model_override: Option<String>,
    strategy_override: Option<BroadcastStrategy>,
    rx: std::sync::mpsc::Receiver<PreparedTurn>,
}

/// What a worker works out for a turn: who gets it, and the RAG hits.
#[derive(Default)]
struct PreparedTurn {
    targets: Vec<String>,
    explanation: String,
    rag: Option<Attachment>,
    /// The key-reference excerpts for `help = "retrieved"` agents.
    help: Option<Attachment>,
    /// Their sources line (`help_corpus::sources_line`).
    help_sources: Option<String>,
    /// The key search's answer for `help = "search"` agents (no model).
    keys_answer: Option<String>,
    /// Code RAG at `[router.local] chat_rag_tokens`, for local agents.
    local_rag: Option<Attachment>,
    /// Lines for the transcript about this turn's RAG: why it was
    /// skipped (`rag: skipped - <reason>`) or ran on text matches only.
    rag_notes: Vec<String>,
}

/// Inputs for [`prepare_turn`], owned so it can run on a worker.
struct PrepareJob {
    config: Arc<Config>,
    index: Arc<Index>,
    /// The help corpus `retrieved` agents' excerpts come from.
    help: Arc<crate::help_corpus::HelpSlot>,
    /// The key search `search` agents answer from (`None`: tests that
    /// only build excerpts).
    keys: Option<Arc<crate::help_keys::KeysSlot>>,
    rt: Handle,
    /// `Some` when routing is by embeddings; `None` means `targets` is set.
    router: Option<EmbeddingsRouter>,
    targets: Option<(Vec<String>, String)>,
    text: String,
    tab_kind: Option<&'static str>,
    extensions: Vec<String>,
    broadcast: bool,
    rag: bool,
    /// The turn carries a selection / file / tab context: a question of
    /// only general programming words is about that, and gets no excerpt.
    with_context: bool,
}

/// `!agent` waiting on its decomposer retrieval.
struct AgentKickoff {
    utterance: String,
    repo_root: PathBuf,
    rx: std::sync::mpsc::Receiver<Result<Retrieved, String>>,
}

/// A coder step waiting on its retrieval.
struct StepRetrieval {
    run_id: String,
    step_index: usize,
    rx: std::sync::mpsc::Receiver<Result<Retrieved, String>>,
}

/// A coder retrieval: the hits (the `agent run | ...` rows) and the
/// neighbourhood packed to the prompt's budget.
struct Retrieved {
    hits: Vec<kludge_agents::index::Hit>,
    /// `Packed::text()`; empty when nothing fitted.
    context: String,
    /// `Packed::summary()`.
    summary: String,
}

struct CtxJob {
    label: String,
    rx: std::sync::mpsc::Receiver<CtxResult>,
}

struct CtxResult {
    body: String,
    failed: bool,
}

/// In-flight `!search`, per view. `Index::search` embeds the query
/// with a blocking wrapper, so it runs on `spawn_blocking` and reports
/// back here rather than holding the chat lock for the embed's
/// round-trip.
struct SearchJob {
    query: String,
    rx: std::sync::mpsc::Receiver<Result<kludge_kg::Searched, String>>,
}

struct IndexJob {
    root: PathBuf,
    rx: std::sync::mpsc::Receiver<IndexJobResult>,
}

enum IndexJobResult {
    Ok(kludge_agents::index::IndexStats),
    Err(String),
}

/// What one `!index` run did: the reset (when asked), one result per
/// root, the chunk total after, and - while an older build's index is
/// still being upgraded - how many roots are left.
struct ManualIndexDone {
    reset: Option<Result<(), String>>,
    runs: Vec<(PathBuf, Result<kludge_agents::index::IndexStats, String>)>,
    total_chunks: usize,
    /// [`index_note`] after the run.
    stale: Option<String>,
}

/// How [`stale_index_line`] starts.
pub(crate) const STALE_INDEX_PREFIX: &str = "index: upgrading in the background";

/// Shown on `!search` / `!index` / `kludge kg search` while the stored
/// index is an older build's (`Index::needs_rebuild`): the server's
/// upgrade pass is re-running it, `left` roots to go.
pub(crate) fn stale_index_line(left: usize) -> String {
    format!(
        "{STALE_INDEX_PREFIX} ({left} repo{} left) - results may be partial until it ends",
        if left == 1 { "" } else { "s" }
    )
}

/// The line over `!search` / `!index` / `kludge kg search` results while
/// the index is incomplete: a re-embed in progress (its record in the
/// store: `index: re-embedding (1/1 repos, 75/302 chunks) - results may
/// be partial until it ends`, the numbers `kludge server status` shows),
/// else an older build's index being upgraded ([`stale_index_line`]).
/// Store reads only (no file system), so it may run under the chat lock.
pub(crate) fn index_note(index: &Index) -> Option<String> {
    if let Some(p) = index.reembed_progress() {
        return Some(format!(
            "{} - results may be partial until it ends",
            p.line()
        ));
    }
    index
        .needs_rebuild()
        .then(|| stale_index_line(index.outdated_root_count()))
}

struct ApplyState {
    plan: Plan,
    #[allow(dead_code)]
    agent: String,
    /// The child environment `run` steps get (the session's that asked).
    child_env: Vec<(String, String)>,
    cursor: usize,
    yolo: bool,
    phase: ApplyPhase,
    summary: ApplySummary,
}

enum ApplyPhase {
    /// About to consider step `cursor`. Emit preview and (if not yolo)
    /// transition to AwaitConfirm.
    BeforeStep,
    /// Preview shown; waiting for y/n/a/q.
    AwaitConfirm,
    /// Async run/test in flight.
    Running { rx: std::sync::mpsc::Receiver<ApplyMsg> },
}

#[derive(Default)]
struct ApplySummary {
    executed: usize,
    skipped: usize,
    failed: usize,
}

struct CoderRun {
    /// Short identifier (16 hex chars) used as the KV key when
    /// the run's persisted to `coder/runs`. Stable for the
    /// lifetime of the run; survives kludge restart via the
    /// persisted record.
    run_id: String,
    /// Unix-seconds when `!agent <utt>` was invoked.
    started_at: i64,
    utterance: String,
    planner_agent: String,
    coder_agent: Option<String>,
    reviewer_agent: Option<String>,
    repo_root: PathBuf,
    /// Rules of the session that started the run, snapshotted so the
    /// run's prompts and post-run lint stay consistent even if the
    /// user `!rules reload`s midway.
    rules: Rules,
    /// The starting session's child environment (its active profile's
    /// `env` part), snapshotted like `rules`: the test command runs with
    /// it even if that session switches profile midway.
    child_env: Vec<(String, String)>,
    test_command: Vec<String>,
    test_label: String,
    plan: Option<CoderPlan>,
    step_index: usize,
    touched_files: BTreeSet<PathBuf>,
    skipped_steps: BTreeSet<usize>,
    retries_used: usize,
    phase: CoderRunPhase,
}

/// On-disk JSON shape for `coder/runs`. Captured at the moment a run
/// reaches a checkpoint (after plan-parse, between steps) and again
/// when it terminates (success or abort). In-flight records carry the
/// full structured plan + phase + step index so `!resume` can pick
/// the run back up after a kludge restart; terminal records keep only
/// the summary fields the `!runs` table needs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PersistedRun {
    run_id: String,
    utterance: String,
    status: String,
    started_at: i64,
    completed_at: i64,
    planner_agent: String,
    coder_agent: Option<String>,
    reviewer_agent: Option<String>,
    repo_root: String,
    plan_summary: String,
    steps: Vec<String>,
    touched_files: Vec<String>,
    skipped_steps: Vec<usize>,
    retries_used: usize,
    /// Resume payload — set only while a run is in-flight
    /// (`status == "in_flight"`). All `#[serde(default)]` so terminal
    /// records (which leave these unset) and pre-12/2 records
    /// (which never had them) still deserialize.
    #[serde(default)]
    plan_full: Option<CoderPlan>,
    #[serde(default)]
    current_phase: Option<String>,
    #[serde(default)]
    step_index: usize,
    #[serde(default)]
    test_command: Vec<String>,
    #[serde(default)]
    test_label: String,
    #[serde(default)]
    skipped_step_ids: Vec<usize>,
}

const RUNS_TREE: &str = "coder/runs";
/// Sentinel `status` value for resume-eligible records — anything
/// else (incl. legacy records without the field) is treated as
/// terminal.
const RUN_STATUS_IN_FLIGHT: &str = "in_flight";

enum CoderRunPhase {
    /// Waiting for the planner agent to finish streaming.
    Decomposing,
    /// Plan parsed and rendered; awaiting y/n/q.
    AwaitingConfirm,
    /// Coder agent is streaming for `step_index`. Done routed to
    /// `handle_coder_step_done`.
    GeneratingStep,
    /// ApplyState is in flight for `step_index`. Drained by
    /// `advance_coder_after_apply`.
    ApplyingStep,
    /// Test command running; results consumed by `drain_coder_test`.
    Testing { rx: std::sync::mpsc::Receiver<TestMsg> },
    /// Reviewer agent streaming; Done routed to
    /// `handle_reviewer_done`.
    Reviewing,
}

impl CoderRunPhase {
    /// Label used in persisted in-flight records. `!resume` reads
    /// this back; phases that can't be resumed (`Decomposing`,
    /// `ApplyingStep`, `Testing`, `Reviewing`) map to the nearest
    /// resume-safe phase — the user picks up at "(re-)generate this
    /// step" semantics, which is the cleanest restart point.
    fn resumable_label(&self) -> &'static str {
        match self {
            CoderRunPhase::Decomposing => "decomposing",
            CoderRunPhase::AwaitingConfirm => "awaiting_confirm",
            // Generating / Applying / Testing / Reviewing all snap
            // back to "re-issue the step" on resume — the in-process
            // channels can't be revived after a restart anyway.
            CoderRunPhase::GeneratingStep
            | CoderRunPhase::ApplyingStep
            | CoderRunPhase::Testing { .. }
            | CoderRunPhase::Reviewing => "generating_step",
        }
    }
}

enum TestMsg {
    Done {
        stdout: String,
        stderr: String,
        code: i32,
    },
    Error(String),
}

#[derive(Clone, Copy)]
enum CoderChoice {
    Yes,
    No,
}

enum ApplyMsg {
    RunDone {
        stdout: String,
        stderr: String,
        code: i32,
    },
    RunError(String),
}

#[derive(Clone, Copy)]
enum ApplyChoice {
    Yes,
    No,
    Yolo,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BroadcastStrategy {
    None,
    FirstGood,
    Vote,
}

impl BroadcastStrategy {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "first-good" | "firstgood" | "first_good" => Some(Self::FirstGood),
            "vote" => Some(Self::Vote),
            _ => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::FirstGood => "first-good",
            Self::Vote => "vote",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BroadcastRole {
    Pending,
    Winner,
    Loser,
}

struct BroadcastTurn {
    turn_id: u64,
    strategy: BroadcastStrategy,
    threshold: f32,
    expected: BTreeSet<String>,
    finished: BTreeSet<String>,
    winner: Option<String>,
}

enum Entry {
    User(String),
    Assistant {
        agent: String,
        body: String,
        streaming: bool,
        plan: Option<Plan>,
        turn_id: u64,
        broadcast_role: Option<BroadcastRole>,
        usage: Option<Usage>,
    },
    System(String),
    Error(String),
}

impl ChatPane {
    pub fn new(
        goal: &str,
        hub: Arc<ConfigHub>,
        rt: Handle,
        kv: Arc<dyn KvStore>,
        sysmon: Arc<crate::sysmon::SysMonitor>,
        index: Arc<Index>,
        embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
        // Bootstrap context only, not stored: used for the initial
        // `rules.toml` lookup and as the agent layer's default working
        // directory. Per-command paths resolve against the *composing*
        // session's `ChatView::ctx` instead, since this pane is shared
        // by every attached client.
        ctx: SessionCtx,
        // The server's one agent registry (built-ins + addon kinds),
        // built by `Services::new` and shared with the search modal's
        // Ask mode so both resolve the same kinds.
        registry: Arc<kludge_agents::AgentRegistry>,
    ) -> Self {
        let config = hub.config();
        let config_warning = hub.warnings().config;
        let config_gen = hub.generation();
        let mut agents = AgentManager::with_registry(
            config.clone(),
            rt.clone(),
            registry,
            ctx.clone(),
        );
        // `retrieved` agents' fixed system prompt: the same text for the
        // life of the process (prefix reuse reads it once per model load).
        // `[[chat.help_docs]]` tools named in it; none: 6.3's text.
        agents.set_help_compact(Arc::new(crate::help_corpus::compact_system_prompt_for(
            &config.chat.help_docs,
        )));
        // Nothing is built here: the corpus is chunked and embedded on the
        // first retrieved turn, the tools' docs read then too.
        let help = crate::help_corpus::HelpSlot::new(
            Some(kv.clone()),
            kludge_agents::embeddings::KgEmbedder::shared(embed.clone(), rt.clone()),
            embed.model_id(),
        );
        help.set_help_docs(&config.chat.help_docs);
        // The key search: nothing read or embedded until the first search.
        let keys = crate::help_keys::KeysSlot::new(
            kv.clone(),
            kludge_agents::embeddings::KgEmbedder::shared(embed.clone(), rt.clone()),
        );
        let coder = Coder::new(config.clone());
        // Bootstrap load only for its parse warnings. Behaviour uses the
        // per-view rules (see `ChatView::rules`).
        let (_, rule_warnings) = Rules::load(&ctx, hub.user_rules().as_ref());
        let mut transcript: Vec<Entry> = Vec::new();
        if let Some(w) = &config_warning {
            transcript.push(Entry::Error(format!("config: {w}")));
        }
        for w in &rule_warnings {
            transcript.push(Entry::Error(format!("rules: {w}")));
        }
        let default = agents
            .config()
            .default_agent()
            .unwrap_or_else(|| "(none configured)".into());
        transcript.push(Entry::System(format!(
            "{} chat ready | default agent: {default} | type !help for commands",
            crate::app::WORDMARK
        )));
        let mut chat = Self {
            goal: goal.to_string(),
            transcript,
            agents,
            config,
            config_warning,
            hub,
            config_gen,
            active_broadcast: None,
            muted: BTreeSet::new(),
            next_turn_id: 1,
            embeddings: None,
            apply: None,
            kv,
            index_jobs: Vec::new(),
            manual_index_jobs: Vec::new(),
            index_rev: 0,
            index_hook: None,
            indexed_projects: HashSet::new(),
            file_watchers: HashMap::new(),
            step_retrieval: None,
            index,
            coder,
            coder_run: None,
            in_flight: std::collections::BTreeMap::new(),
            usage_by_agent: std::collections::BTreeMap::new(),
            session_usage: Usage::default(),
            sysmon,
            embed,
            finished_turns: std::collections::VecDeque::new(),
            note_writer: None,
            notes_vec: None,
            help,
            keys,
        };
        chat.refresh_embeddings();
        chat.notify_in_flight_runs();
        chat
    }

    fn refresh_embeddings(&mut self) {
        self.embeddings = if self.config.router.mode.eq_ignore_ascii_case("embeddings") {
            // Reuses the shared client deliberately. One consequence:
            // changing `[router.embeddings]` and running `!reload`
            // won't swap the backend until the server restarts, since
            // the model is now process-wide rather than pane-local.
            Some(EmbeddingsRouter::from_client(
                self.embed.clone(),
                self.config.router.embeddings.top_k.max(1),
            ))
        } else {
            None
        };
    }

    pub fn height(&self) -> u16 {
        12
    }

    /// Install the auto-generated kludge help text. Forwarded to the
    /// agent layer so any `roles = [..., "help", ...]` agent gets the
    /// keymap as its system prompt.
    pub fn set_help_text(&mut self, text: Arc<String>) {
        self.agents.set_help_text(text);
    }

    /// The help corpus slot (`Services` keeps the same `Arc`).
    pub(crate) fn help_slot(&self) -> Arc<crate::help_corpus::HelpSlot> {
        self.help.clone()
    }

    /// The vector store the key search's table lives in (`Services`).
    pub(crate) fn set_keys_vec(&self, vec: Arc<dyn kludge_storage::VectorStore>) {
        self.keys.set_vec(vec);
    }

    /// Answer `search` turns from `slot` instead (tests).
    #[cfg(test)]
    pub(crate) fn set_keys_slot(&mut self, slot: Arc<crate::help_keys::KeysSlot>) {
        self.keys = slot;
    }

    /// Answer `retrieved` turns from `slot` instead (tests inject a slot
    /// over a counting or gated embedder).
    #[cfg(test)]
    pub(crate) fn set_help_slot(&mut self, slot: Arc<crate::help_corpus::HelpSlot>) {
        slot.set_help_docs(&self.config.chat.help_docs);
        self.help = slot;
    }

    /// Transcript length — lets tests prove a flow never wrote to the
    /// shared conversation.
    #[cfg(test)]
    pub fn transcript_len(&self) -> usize {
        self.transcript.len()
    }

    /// Does any transcript line contain `needle`? For tests.
    #[cfg(test)]
    pub fn transcript_contains(&self, needle: &str) -> bool {
        self.transcript.iter().any(|e| match e {
            Entry::User(t) | Entry::System(t) | Entry::Error(t) => t.contains(needle),
            Entry::Assistant { body, .. } => body.contains(needle),
            #[allow(unreachable_patterns)]
            _ => false,
        })
    }

    /// The transcript's lines containing `needle` (assistant bodies
    /// included). For tests.
    #[cfg(test)]
    pub fn transcript_lines(&self, needle: &str) -> Vec<String> {
        self.transcript
            .iter()
            .map(|e| match e {
                Entry::User(t) | Entry::System(t) | Entry::Error(t) => t.clone(),
                Entry::Assistant { agent, body, .. } => format!("{agent}> {body}"),
            })
            .filter(|t| t.contains(needle))
            .collect()
    }

    /// Send `text` as a prompt from `view`, as Enter in the input would.
    #[cfg(test)]
    pub fn submit_for_test(&mut self, text: &str, view: &mut ChatView) {
        self.submit_prompt(text.to_string(), None, view);
    }

    /// Agents with a turn in flight. For tests.
    #[cfg(test)]
    pub fn in_flight_agents(&self) -> Vec<String> {
        self.in_flight.keys().cloned().collect()
    }

    /// Append a one-line startup warning to the chat transcript. Used
    /// for things like keymap-parse failures that should be surfaced
    /// without blocking startup. Same visual style as config / rules
    /// warnings (red `Error` entry).
    /// Append a system line to the shared transcript (every attached
    /// session sees it) — for server-side events like a CLI config import.
    pub fn push_system(&mut self, msg: String) {
        self.transcript.push(Entry::System(msg));
    }

    pub fn push_startup_warning(&mut self, msg: String) {
        // Insert above the "<wordmark> chat ready ·" system line if it's
        // already there, so warnings cluster at the top of the
        // transcript. Otherwise just append.
        let ready_idx = self.transcript.iter().position(|e| {
            matches!(e, Entry::System(s) if s.contains(" chat ready"))
        });
        let entry = Entry::Error(msg);
        match ready_idx {
            Some(i) => self.transcript.insert(i, entry),
            None => self.transcript.push(entry),
        }
    }

    /// True while the chat is doing something that streams or animates:
    /// an in-flight turn (tokens arriving, elapsed timer ticking), an
    /// apply/coder run, or a background index job. The shell uses this
    /// to decide whether to keep redrawing — an idle chat returns false.
    pub fn has_activity(&self) -> bool {
        // A running index job is not here: it draws nothing until it ends
        // (`index_news`), and counting it kept every session repainting at
        // 10 Hz for the whole run.
        !self.in_flight.is_empty()
            || self.apply.is_some()
            || self.coder_run.is_some()
            || self.embed.is_loading()
    }

    /// True once per view after an index job ended (its transcript line
    /// is new to this view).
    pub fn index_news(&self, view: &mut ChatView) -> bool {
        let news = view.seen_index_rev != self.index_rev;
        view.seen_index_rev = self.index_rev;
        news
    }

    /// Index jobs (`IndexProject`, `!index`) still running.
    #[cfg(test)]
    pub fn index_jobs_running(&self) -> usize {
        self.index_jobs.len() + self.manual_index_jobs.len()
    }

    /// Advance the chat state machine by one tick: drain every
    /// background result channel into `self`.
    ///
    /// Kept separate from [`ChatPane::render`] on purpose. Under the
    /// daemon/client split the server renders once *per attached
    /// client*, but the state machine must advance exactly once per
    /// tick regardless of how many clients are painting (or whether
    /// any are attached at all). The app loop calls this once per
    /// iteration, before drawing.
    pub fn tick(&mut self, view: &mut ChatView) {
        self.sync_config();
        self.drain_agent_events();
        self.drain_apply();
        self.drain_ctx_jobs(view);
        self.drain_search_jobs(view);
        self.drain_pending_prompts(view);
        self.drain_agent_kickoff(view);
        self.drain_process_snapshot(view);
        self.drain_step_retrieval();
        self.drain_index_jobs();
        self.drain_manual_index_jobs();
        self.drain_timeouts();
        self.drain_coder_test();
        self.drain_kg(view);
    }

    /// Draw the pane: transcript, liveness line and the `> ` input row.
    /// `leader` is the session's `<leader>` key, named in the unfocused
    /// title as the way back to the input (`chat (Space i)`).
    pub fn render(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        leader: char,
        view: &mut ChatView,
    ) {
        let border_style = if focused {
            Style::default().fg(Color::LightMagenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let route_label = if let Some(n) = &view.route_override {
            format!("pin->{n}")
        } else if view.broadcast_next
            || self.config.chat.default_routing.eq_ignore_ascii_case("broadcast")
        {
            "broadcast".into()
        } else {
            match self.config.default_agent() {
                Some(n) => format!("auto->{n}"),
                None => "(no agents)".into(),
            }
        };
        let usage_label = if self.session_usage.total() == 0 {
            String::new()
        } else {
            format!(
                " | sum {} in / {} out",
                fmt_tokens(self.session_usage.input_tokens),
                fmt_tokens(self.session_usage.output_tokens)
            )
        };
        let title = if focused {
            Span::styled(
                format!(" chat (focused) | route: {route_label}{usage_label} "),
                Style::default().fg(Color::LightMagenta).bold(),
            )
        } else {
            Span::styled(
                format!(
                    " chat ({} i) | route: {route_label}{usage_label} ",
                    kludge_tab_api::leader_label(leader)
                ),
                Style::default().fg(Color::DarkGray),
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let thinking = self.liveness_line(view);
        let layout = if thinking.is_some() {
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(inner)
        } else {
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner)
        };

        let mut lines: Vec<Line<'static>> = Vec::new();
        if self.transcript.is_empty() {
            lines.push(Line::from(Span::styled(
                self.goal.clone(),
                Style::default().italic().fg(Color::Cyan).dim(),
            )));
        }
        for entry in &self.transcript {
            for l in entry_lines(entry) {
                lines.push(l);
            }
        }
        if !view.pending_attachments.is_empty() {
            let sticky = if view.sticky_attachments { " | sticky" } else { "" };
            lines.push(Line::from(Span::styled(
                format!(
                    "[{} attachment(s) queued{sticky} - @x or !detach to clear]",
                    view.pending_attachments.len()
                ),
                Style::default().fg(Color::LightYellow).italic(),
            )));
        }
        if view.at_picker_open {
            lines.push(Line::from(Span::styled(
                "@-picker | p=process | @=sticky toggle | x=clear | ?=help | Esc=cancel",
                Style::default().fg(Color::LightCyan).bold(),
            )));
        }
        let viewport_w = layout[0].width;
        let viewport_h = layout[0].height;
        let total_lines = total_wrapped_height(&lines, viewport_w);
        let para = Paragraph::new(lines).wrap(Wrap { trim: false });
        let max_offset = total_lines.saturating_sub(viewport_h as usize);
        if view.auto_follow {
            view.viewport_top = max_offset;
        } else if view.viewport_top > max_offset {
            view.viewport_top = max_offset;
        }
        view.last_viewport_height = viewport_h;
        view.last_max_offset = max_offset;
        frame.render_widget(
            para.scroll((view.viewport_top as u16, 0)),
            layout[0],
        );
        if !view.auto_follow && max_offset > view.viewport_top {
            // Tiny "more below" indicator overlaid at the bottom-right.
            let hint = format!(
                " {} more below | End to follow ",
                max_offset - view.viewport_top
            );
            let w = (hint.len() as u16).min(layout[0].width);
            let area = Rect {
                x: layout[0].x + layout[0].width.saturating_sub(w),
                y: layout[0].y + layout[0].height.saturating_sub(1),
                width: w,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    hint,
                    Style::default().fg(Color::Black).bg(Color::LightYellow),
                ))),
                area,
            );
        }

        let arrow_color = if focused {
            Color::LightMagenta
        } else {
            Color::DarkGray
        };
        let prompt_idx = if thinking.is_some() {
            frame.render_widget(
                Paragraph::new(thinking.unwrap()),
                layout[1],
            );
            2
        } else {
            1
        };
        let input: Span = view.input.clone().into();
        let input_w = input.width() as u16;
        let prompt = Line::from(vec![
            Span::styled("> ", Style::default().fg(arrow_color).bold()),
            input,
        ]);
        let prompt_area = layout[prompt_idx];
        frame.render_widget(Paragraph::new(prompt), prompt_area);
        if focused {
            // The terminal cursor after the typed text (the shell turns
            // it off while an overlay has the keys).
            let x = prompt_area.x.saturating_add(2).saturating_add(input_w);
            kludge_tab_api::place_cursor(frame, prompt_area, x, prompt_area.y);
        }
    }

    /// "Thinking..." line shown while an agent turn is in flight but no
    /// tokens have streamed back yet. Returns `None` once the first
    /// token arrives so the indicator doesn't compete with the actual
    /// response. Rotates every 600 ms through [`THINKING_LINES`] —
    /// anchored on the earliest in-flight start time so the rotation is
    /// stable per turn.
    fn liveness_line(&self, view: &ChatView) -> Option<Line<'static>> {
        // A model load outranks "thinking": it is why nothing is moving.
        if self.embed.is_loading() {
            return Some(Line::from(Span::styled(
                kludge_agents::embeddings::LOADING_STATUS.to_string(),
                Style::default().fg(Color::DarkGray).italic(),
            )));
        }
        if !view.pending_prompts.is_empty() || view.agent_kickoff.is_some() {
            return Some(Line::from(Span::styled(
                "retrieving context...".to_string(),
                Style::default().fg(Color::DarkGray).italic(),
            )));
        }
        if self.in_flight.is_empty() {
            return None;
        }
        // Has the most recent streaming reply produced any text yet?
        let last_streaming = self.transcript.iter().rev().find_map(|e| match e {
            Entry::Assistant {
                body, streaming, ..
            } if *streaming => Some(body.as_str()),
            _ => None,
        });
        let still_waiting = matches!(last_streaming, Some(t) if t.is_empty())
            || last_streaming.is_none();
        if !still_waiting {
            return None;
        }
        let anchor = self.in_flight.values().map(|t| t.started).min()?;
        let elapsed = anchor.elapsed().as_millis();
        let idx = (elapsed / 600) as usize % THINKING_LINES.len();
        Some(Line::from(Span::styled(
            THINKING_LINES[idx].to_string(),
            Style::default().fg(Color::DarkGray).italic(),
        )))
    }

    /// Handle a key event. The `ctx_provider` closure is invoked at most
    /// once per call when the chat needs the active tab's `ChatContext`
    /// (either to send to an agent or to dump for `!ctx`).
    pub fn handle_event(
        &mut self,
        event: &Event,
        ctx_provider: impl FnOnce() -> Option<ChatContext>,
        view: &mut ChatView,
    ) {
        // Bracketed-paste lands here as a single Paste event. Append
        // to the input bar — newlines preserved as `\n` so multi-line
        // prompts paste in cleanly. The user can still hit Enter to
        // send (single Enter = newline-terminator depending on chat
        // state, the existing key handler decides).
        if let Event::Paste(text) = event {
            view.input.push_str(&kludge_tab_api::paste_text(text));
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }
        // `!design`'s confirm / save offer, this view's: `y` answers,
        // anything else cancels (and is handled as usual after).
        if self.kg_confirm_key(key.code, view) {
            return;
        }
        if let Some(run) = self.coder_run.as_ref()
            && matches!(run.phase, CoderRunPhase::AwaitingConfirm)
            && view.input.is_empty()
        {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.coder_choice(CoderChoice::Yes);
                    return;
                }
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.coder_choice(CoderChoice::No);
                    return;
                }
                KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => {
                    self.coder_choice(CoderChoice::No);
                    return;
                }
                _ => {}
            }
        }
        if let Some(state) = self.apply.as_ref() {
            match (&state.phase, key.code) {
                (ApplyPhase::AwaitConfirm, KeyCode::Char('y'))
                | (ApplyPhase::AwaitConfirm, KeyCode::Char('Y'))
                | (ApplyPhase::AwaitConfirm, KeyCode::Enter) => {
                    self.apply_choice(ApplyChoice::Yes);
                    return;
                }
                (ApplyPhase::AwaitConfirm, KeyCode::Char('n'))
                | (ApplyPhase::AwaitConfirm, KeyCode::Char('N')) => {
                    self.apply_choice(ApplyChoice::No);
                    return;
                }
                (ApplyPhase::AwaitConfirm, KeyCode::Char('a'))
                | (ApplyPhase::AwaitConfirm, KeyCode::Char('A')) => {
                    self.apply_choice(ApplyChoice::Yolo);
                    return;
                }
                (_, KeyCode::Char('q')) | (_, KeyCode::Char('Q')) | (_, KeyCode::Esc) => {
                    self.apply_choice(ApplyChoice::Quit);
                    return;
                }
                _ => return,
            }
        }
        match key.code {
            KeyCode::Up => {
                self.scroll_by(-1, view);
                return;
            }
            KeyCode::Down => {
                self.scroll_by(1, view);
                return;
            }
            KeyCode::PageUp => {
                self.scroll_by(-(view.last_viewport_height.saturating_sub(1) as i32), view);
                return;
            }
            KeyCode::PageDown => {
                self.scroll_by(view.last_viewport_height.saturating_sub(1) as i32, view);
                return;
            }
            KeyCode::Home => {
                view.viewport_top = 0;
                view.auto_follow = false;
                return;
            }
            KeyCode::End => {
                view.auto_follow = true;
                return;
            }
            KeyCode::Esc if view.at_picker_open => {
                view.at_picker_open = false;
                return;
            }
            KeyCode::Char(c) if view.at_picker_open => {
                self.handle_picker_key(c, view);
                view.at_picker_open = false;
                return;
            }
            // `@` opens the picker only when input is empty so the user
            // can still type literal `@` mid-message. Empty-input is the
            // natural moment to "add context".
            KeyCode::Char('@') if view.input.is_empty() => {
                view.at_picker_open = true;
                return;
            }
            KeyCode::Char(c) => view.input.push(c),
            KeyCode::Backspace => {
                view.input.pop();
            }
            KeyCode::Enter => {
                view.auto_follow = true;
                let line = std::mem::take(&mut view.input);
                let trimmed = line.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                if let Some(rest) = trimmed.strip_prefix('!') {
                    let lazy_ctx = LazyCtx::new(ctx_provider);
                    self.run_command(rest, lazy_ctx, view);
                } else {
                    self.submit_prompt(trimmed, ctx_provider(), view);
                }
            }
            _ => {}
        }
    }

    fn drain_agent_events(&mut self) {
        for (agent, ev) in self.agents.drain_events() {
            match ev {
                AgentEvent::Token(t) => {
                    if self.muted.contains(&agent) {
                        continue;
                    }
                    self.append_token(&agent, &t);
                }
                AgentEvent::Done { usage } => {
                    self.finalize_assistant(&agent, usage);
                    self.muted.remove(&agent);
                    let t = self.in_flight.remove(&agent);
                    // A retrieved help answer names the sections it was
                    // given, so a wrong key shows as one.
                    if let Some(line) = t.as_ref().and_then(|t| t.help_sources.clone())
                        && wants_help_excerpts(&self.config, &agent)
                    {
                        self.transcript.push(Entry::System(line));
                    }
                    if let Some(t) = t
                        && t.turn != 0
                    {
                        let answer = self.last_finalized_body(&agent);
                        self.finish_turn(t.turn, answer);
                    }
                    self.handle_broadcast_finish(&agent);
                    self.try_finalize_coder(&agent);
                }
                AgentEvent::System(s) => self.transcript.push(Entry::System(s)),
                AgentEvent::Error(e) => {
                    self.finalize_assistant(&agent, None);
                    self.muted.remove(&agent);
                    let turn = self.in_flight.remove(&agent);
                    self.transcript.push(Entry::Error(format!("{agent}: {e}")));
                    self.handle_broadcast_finish(&agent);
                    let Some(t) = turn else { continue };
                    let tracked = t.turn;
                    // A local turn that failed (no model file, a failed
                    // load, a prompt over its window) goes to the fallback
                    // like a timed-out one, once; other kinds just end.
                    let local = self.config.agent(&agent).is_some_and(|a| a.kind == "local");
                    let fell_back = local && self.timeout_fallback(&agent, t);
                    if !fell_back && tracked != 0 {
                        self.finish_turn(tracked, None);
                    }
                }
            }
        }
    }

    fn append_token(&mut self, agent: &str, text: &str) {
        for entry in self.transcript.iter_mut().rev() {
            if let Entry::Assistant {
                agent: a,
                body,
                streaming,
                ..
            } = entry
            {
                if a != agent {
                    continue;
                }
                if *streaming {
                    body.push_str(text);
                    return;
                }
                break;
            }
        }
        let turn_id = self
            .active_broadcast
            .as_ref()
            .filter(|t| t.expected.contains(agent))
            .map(|t| t.turn_id)
            .unwrap_or(0);
        let role = if turn_id != 0 {
            Some(BroadcastRole::Pending)
        } else {
            None
        };
        self.transcript.push(Entry::Assistant {
            agent: agent.to_string(),
            body: text.to_string(),
            streaming: true,
            plan: None,
            turn_id,
            broadcast_role: role,
            usage: None,
        });
    }

    fn finalize_assistant(&mut self, agent: &str, agent_usage: Option<Usage>) {
        if let Some(u) = agent_usage {
            let entry = self.usage_by_agent.entry(agent.to_string()).or_default();
            entry.add(u);
            self.session_usage.add(u);
        }
        for e in self.transcript.iter_mut().rev() {
            if let Entry::Assistant {
                agent: a,
                streaming,
                body,
                plan,
                usage,
                ..
            } = e
            {
                if a != agent {
                    continue;
                }
                if !*streaming {
                    break;
                }
                if usage.is_none() {
                    *usage = agent_usage;
                }
                *streaming = false;
                if plan.is_none() {
                    *plan = extract_plan(body, agent);
                }
                break;
            }
        }
    }

    fn handle_broadcast_finish(&mut self, agent: &str) {
        let snapshot = {
            let Some(bcast) = self.active_broadcast.as_mut() else {
                return;
            };
            if !bcast.expected.contains(agent) {
                return;
            }
            bcast.finished.insert(agent.to_string());
            (
                bcast.strategy,
                bcast.threshold,
                bcast.turn_id,
                bcast.expected.clone(),
                bcast.finished.clone(),
                bcast.winner.is_some(),
            )
        };
        let (strategy, threshold, turn_id, expected, finished, has_winner) = snapshot;
        let all_done = finished == expected;

        match strategy {
            BroadcastStrategy::None => {
                if all_done {
                    self.transcript.push(Entry::System(format!(
                        "broadcast complete | {} responder(s) | strategy: none",
                        expected.len()
                    )));
                    self.active_broadcast = None;
                }
            }
            BroadcastStrategy::FirstGood => {
                if !has_winner {
                    if let Some(score) = self.candidate_confidence(agent, turn_id)
                        && score >= threshold
                    {
                        self.declare_winner(agent.to_string(), Some(score));
                        return;
                    }
                }
                if all_done && !has_winner {
                    let pick = self.score_and_pick(turn_id, &expected);
                    match pick {
                        Some((winner, score)) => {
                            self.transcript.push(Entry::System(format!(
                                "first-good: nobody met threshold {:.2}; voting fallback picked {winner} ({:.2})",
                                threshold, score
                            )));
                            self.declare_winner(winner, Some(score));
                        }
                        None => {
                            self.transcript.push(Entry::System(
                                "broadcast complete | no plans produced".into(),
                            ));
                            self.active_broadcast = None;
                        }
                    }
                } else if all_done {
                    self.active_broadcast = None;
                }
            }
            BroadcastStrategy::Vote => {
                if all_done {
                    let pick = self.score_and_pick(turn_id, &expected);
                    match pick {
                        Some((winner, score)) => {
                            self.transcript.push(Entry::System(format!(
                                "vote: picked {winner} ({:.2})",
                                score
                            )));
                            self.declare_winner(winner, Some(score));
                        }
                        None => {
                            self.transcript.push(Entry::System(
                                "broadcast complete | no scorable responses".into(),
                            ));
                            self.active_broadcast = None;
                        }
                    }
                }
            }
        }
    }

    fn candidate_confidence(&self, agent: &str, turn_id: u64) -> Option<f32> {
        for entry in self.transcript.iter().rev() {
            if let Entry::Assistant {
                agent: a,
                turn_id: t,
                streaming,
                plan,
                ..
            } = entry
            {
                if *t != turn_id || a != agent {
                    continue;
                }
                if *streaming {
                    return None;
                }
                return plan.as_ref().map(|p| p.confidence).or(Some(0.0));
            }
        }
        None
    }

    fn score_and_pick(
        &self,
        turn_id: u64,
        expected: &BTreeSet<String>,
    ) -> Option<(String, f32)> {
        let mut best: Option<(String, f32)> = None;
        for entry in &self.transcript {
            if let Entry::Assistant {
                agent,
                turn_id: t,
                streaming,
                body,
                plan,
                ..
            } = entry
            {
                if *t != turn_id || !expected.contains(agent) || *streaming {
                    continue;
                }
                let s = score_entry(body, plan.as_ref());
                if best.as_ref().map_or(true, |(_, bs)| s > *bs) {
                    best = Some((agent.clone(), s));
                }
            }
        }
        best
    }

    fn declare_winner(&mut self, winner: String, score: Option<f32>) {
        let Some(bcast) = self.active_broadcast.as_mut() else {
            return;
        };
        let turn_id = bcast.turn_id;
        let strategy_label = bcast.strategy.label();
        bcast.winner = Some(winner.clone());

        // Mute losers so any further tokens are dropped.
        let losers: Vec<String> = bcast
            .expected
            .iter()
            .filter(|n| n != &&winner)
            .cloned()
            .collect();
        for l in &losers {
            if !bcast.finished.contains(l) {
                self.muted.insert(l.clone());
            }
        }

        // Tag entries.
        for entry in self.transcript.iter_mut() {
            if let Entry::Assistant {
                agent,
                turn_id: t,
                broadcast_role,
                streaming,
                ..
            } = entry
            {
                if *t != turn_id {
                    continue;
                }
                if agent == &winner {
                    *broadcast_role = Some(BroadcastRole::Winner);
                } else {
                    *broadcast_role = Some(BroadcastRole::Loser);
                    *streaming = false;
                }
            }
        }

        let score_str = score
            .map(|s| format!(" (score {:.2})", s))
            .unwrap_or_default();
        self.transcript.push(Entry::System(format!(
            "{strategy_label} | winner: {winner}{score_str}"
        )));

        // Once a winner is declared we drop the broadcast turn even if
        // some agents are still in flight — their tokens are muted and
        // their entries already tagged Loser.
        self.active_broadcast = None;
    }

    fn submit_prompt(&mut self, text: String, ctx: Option<ChatContext>, view: &mut ChatView) {
        // An agent spawned for this turn should run where the user who
        // sent it is, not where the server happens to be. Agents
        // already running keep their original directory.
        self.agents.set_ctx(view.ctx.clone());

        // `!norag <question>` skips the per-help-role RAG
        // augmentation for this turn (useful for plain-knowledge
        // questions where the codebase chunks would just add
        // noise). Strip the prefix from what the user sees and
        // what gets sent to the agent.
        let (text, skip_rag) = if let Some(rest) = text.trim_start().strip_prefix("!norag") {
            let cleaned = rest.trim_start().to_string();
            (cleaned, true)
        } else {
            (text, false)
        };
        self.transcript.push(Entry::User(text.clone()));

        let attach_ctx = if self.config.chat.attach_active_tab {
            ctx
        } else {
            None
        };

        let extensions = collected_extensions(&attach_ctx, &view.pending_attachments);
        let tab_kind = attach_ctx.as_ref().map(|c| c.kind);

        // Everything describing the message being composed is captured
        // now, so a turn that waits on a worker is dispatched exactly as
        // it was sent even if the user keeps typing meanwhile.
        let broadcast = view.broadcast_next
            || self
                .config
                .chat
                .default_routing
                .eq_ignore_ascii_case("broadcast");
        view.broadcast_next = false;
        // Sticky mode keeps queued attachments across turns; otherwise we
        // drain them so each prompt only carries what was just queued.
        let attachments = if view.sticky_attachments {
            view.pending_attachments.clone()
        } else {
            std::mem::take(&mut view.pending_attachments)
        };
        // Consume the one-shot model override here so a stray send
        // after a per-message prompt doesn't accidentally re-use it.
        // For broadcasts, the override applies to every target — by
        // convention the user types `!<agent> [model] ...` against a
        // specific agent, so broadcasts via `!route auto` carry no
        // override.
        let model_override = view.next_model_override.take();
        let strategy_override = view.strategy_override;

        // Routing by embeddings and RAG both embed the prompt — a model
        // load or a network round-trip. This runs under the chat lock
        // every attached terminal renders through, so either one sends
        // the turn to a worker and it's dispatched on a later tick.
        let embed_route = view.route_override.is_none()
            && self.embeddings.is_some()
            && self.config.router.mode == "embeddings";
        let rules_targets = if embed_route {
            None
        } else {
            let input = MatchInput {
                prompt: &text,
                tab_kind,
                extensions: extensions.clone(),
            };
            Some(self.pick_targets(&input, view, broadcast))
        };
        let rag = !skip_rag && self.rag_possible(&text);
        let with_context = attach_ctx
            .as_ref()
            .is_some_and(|c| !c.attachments.is_empty())
            || !attachments.is_empty();
        // `retrieved` agents' excerpts search the help corpus (and may
        // embed the question): on the worker too.
        let needs_worker = match &rules_targets {
            None => true,
            Some((targets, _)) => {
                (rag && self.rag_wanted(targets))
                    || targets.iter().any(|t| wants_help_excerpts(&self.config, t))
                    || targets.iter().any(|t| wants_key_search(&self.config, t))
            }
        };
        // An earlier turn from this view still preparing: queue behind
        // it, so turns reach agents in the order they were sent.
        if !needs_worker && view.pending_prompts.is_empty() {
            let (targets, explanation) = rules_targets.unwrap_or_default();
            self.dispatch_prompt(
                PreparedTurn {
                    targets,
                    explanation,
                    ..Default::default()
                },
                text,
                attach_ctx,
                attachments,
                model_override,
                strategy_override,
            );
            return;
        }

        let (tx, rx) = std::sync::mpsc::channel();
        if needs_worker {
            if !self.embed.is_resident() {
                // Start the load now; the worker waits on it, nobody else.
                self.embed.begin_load();
            }
            let job = PrepareJob {
                config: self.config.clone(),
                index: self.index.clone(),
                help: self.help.clone(),
                keys: Some(self.keys.clone()),
                rt: self.agents.rt().clone(),
                router: if embed_route {
                    self.embeddings.clone()
                } else {
                    None
                },
                targets: rules_targets,
                text: text.clone(),
                tab_kind,
                extensions,
                broadcast,
                rag,
                with_context,
            };
            // A std thread, not a tokio worker: `route` and
            // `Index::search` both `block_on` internally.
            let spawned = std::thread::Builder::new()
                .name("kludge-chat-prepare".into())
                .spawn(move || {
                    let _ = tx.send(prepare_turn(job));
                });
            if let Err(e) = spawned {
                self.transcript
                    .push(Entry::Error(format!("could not prepare turn: {e}")));
                return;
            }
        } else {
            let (targets, explanation) = rules_targets.unwrap_or_default();
            let _ = tx.send(PreparedTurn {
                targets,
                explanation,
                ..Default::default()
            });
        }
        view.pending_prompts.push_back(PendingPrompt {
            text,
            attach_ctx,
            attachments,
            model_override,
            strategy_override,
            rx,
        });
    }

    /// Cheap checks for whether RAG could apply to `text` at all — no
    /// embedding, no search.
    fn rag_possible(&self, text: &str) -> bool {
        self.config.chat.rag_top_k > 0 && !text.trim().is_empty() && self.index.chunk_count() > 0
    }

    /// Does any of `targets` (or the timeout fallback) take RAG context?
    fn rag_wanted(&self, targets: &[String]) -> bool {
        let fb = &self.config.router.fallback;
        let wants = |t: &str| wants_rag(&self.config, t) || wants_local_rag(&self.config, t);
        targets.iter().any(|t| wants(t)) || (!fb.is_empty() && wants(fb))
    }

    /// Dispatch prepared turns whose worker has finished, oldest first.
    /// A turn still preparing holds back the ones behind it.
    fn drain_pending_prompts(&mut self, view: &mut ChatView) {
        while let Some(front) = view.pending_prompts.front() {
            let prepared = match front.rx.try_recv() {
                Ok(p) => Some(p),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            };
            let Some(p) = view.pending_prompts.pop_front() else {
                return;
            };
            match prepared {
                Some(prepared) => self.dispatch_prompt(
                    prepared,
                    p.text,
                    p.attach_ctx,
                    p.attachments,
                    p.model_override,
                    p.strategy_override,
                ),
                None => self
                    .transcript
                    .push(Entry::Error("turn preparation failed; not sent".into())),
            }
        }
    }

    /// Send a prepared turn to its agents. The second half of
    /// `submit_prompt`, run straight away or once a worker reports.
    fn dispatch_prompt(
        &mut self,
        prepared: PreparedTurn,
        text: String,
        attach_ctx: Option<ChatContext>,
        attachments: Vec<Attachment>,
        model_override: Option<String>,
        strategy_override: Option<BroadcastStrategy>,
    ) {
        let PreparedTurn {
            targets,
            explanation,
            rag,
            help,
            help_sources,
            keys_answer,
            local_rag,
            rag_notes,
        } = prepared;
        if targets.is_empty() {
            self.transcript.push(Entry::Error(
                "no agents configured - `kludge config edit` then !reload".into(),
            ));
            return;
        }
        self.transcript.push(Entry::System(format!(
            "router > {} ({})",
            targets.join(", "),
            explanation,
        )));
        // Why this turn goes out without code context (or with text
        // matches only): never silent.
        for n in rag_notes {
            self.transcript.push(Entry::System(n));
        }

        // For broadcasts, start a turn record and pre-create empty lanes
        // so tokens land in deterministic positions.
        let turn_id = if targets.len() > 1 {
            let id = self.next_turn_id;
            self.next_turn_id += 1;
            let strategy = strategy_override.unwrap_or_else(|| {
                BroadcastStrategy::parse(&self.config.chat.broadcast_strategy)
                    .unwrap_or(BroadcastStrategy::FirstGood)
            });
            let threshold = self.config.chat.broadcast_threshold;
            let expected: BTreeSet<String> = targets.iter().cloned().collect();
            self.transcript.push(Entry::System(format!(
                "broadcast > {} agent(s) | strategy: {} | threshold: {:.2}",
                targets.len(),
                strategy.label(),
                threshold
            )));
            for name in &targets {
                self.transcript.push(Entry::Assistant {
                    agent: name.clone(),
                    body: String::new(),
                    streaming: true,
                    plan: None,
                    turn_id: id,
                    broadcast_role: Some(BroadcastRole::Pending),
                    usage: None,
                });
            }
            self.active_broadcast = Some(BroadcastTurn {
                turn_id: id,
                strategy,
                threshold,
                expected,
                finished: BTreeSet::new(),
                winner: None,
            });
            id
        } else {
            0
        };
        let _ = turn_id;

        let mut errors: Vec<String> = Vec::new();
        for name in &targets {
            // A `search` agent's help question: the key search answered it
            // on the worker - no model call.
            if let Some(answer) = keys_answer
                .as_ref()
                .filter(|_| wants_key_search(&self.config, name))
            {
                self.append_token(name, answer);
                self.finalize_assistant(name, None);
                self.handle_broadcast_finish(name);
                continue;
            }
            let timeout_ms = self
                .config
                .agent(name)
                .map(|a| a.timeout_ms)
                .unwrap_or(0);
            // Per-agent RAG augmentation: clone the base attachments,
            // then append vector-search hits for agents tagged with
            // the "help" role (the local kludge-assistant tier).
            // Coding agents (claude / aider) skip this; their context
            // budget shouldn't be burned on speculative chunks.
            let per_agent_atts =
                self.agent_attachments(name, &attachments, &rag, &help, &local_rag);
            let turn = InFlightTurn {
                started: std::time::Instant::now(),
                timeout_ms,
                text: text.clone(),
                ctx: attach_ctx.clone(),
                attachments: attachments.clone(),
                rag: rag.clone(),
                help: help.clone(),
                local_rag: local_rag.clone(),
                help_sources: help_sources.clone(),
                fallback_attempted: false,
                turn: 0,
                framing: None,
            };
            // A local agent's message over `[router.local]
            // max_prompt_tokens` goes to the fallback, with the reason.
            if let Some(reason) = self.local_oversize(name, &attach_ctx, &per_agent_atts, &text)
                && self.fallback_target(name).is_some()
            {
                self.send_to_fallback(name, turn, Some(reason));
                continue;
            }
            if let Err(e) = self.agents.prompt_with_model(
                name,
                model_override.as_deref(),
                text.clone(),
                attach_ctx.clone(),
                per_agent_atts.clone(),
            ) {
                errors.push(format!("{name}: {e}"));
                continue;
            }
            self.in_flight.insert(name.clone(), turn);
        }
        for e in errors {
            self.transcript.push(Entry::Error(e));
        }
    }

    /// What agent `name` gets with a turn: the base attachments, then the
    /// code RAG it takes (`help`-role agents; a local one only at `[router.
    /// local] chat_rag_tokens`), then a `retrieved` agent's excerpts.
    fn agent_attachments(
        &self,
        name: &str,
        base: &[Attachment],
        rag: &Option<Attachment>,
        help: &Option<Attachment>,
        local_rag: &Option<Attachment>,
    ) -> Vec<Attachment> {
        let mut out = base.to_vec();
        if let Some(r) = rag
            && wants_rag(&self.config, name)
        {
            out.push(r.clone());
        }
        if let Some(r) = local_rag
            && wants_local_rag(&self.config, name)
        {
            out.push(r.clone());
        }
        if let Some(h) = help
            && wants_help_excerpts(&self.config, name)
        {
            out.push(h.clone());
        }
        out
    }

    /// For a local agent: why this turn's message is too big for it
    /// (estimated tokens over `[router.local] max_prompt_tokens`), as the
    /// transcript line names it; `None` when it fits or the agent is not
    /// local.
    fn local_oversize(
        &self,
        name: &str,
        ctx: &Option<ChatContext>,
        atts: &[Attachment],
        text: &str,
    ) -> Option<String> {
        let a = self.config.agent(name)?;
        if a.kind != "local" {
            return None;
        }
        let limit = self.config.router.local.max_prompt_tokens;
        let tokens = kludge_kg::est_tokens(&kludge_agents::local::user_message(ctx, atts, text));
        if limit == 0 || tokens <= limit {
            return None;
        }
        let via = self.fallback_target(name).unwrap_or_default();
        Some(format!(
            "{name}: {}-token context > {} - via {via} (send just the function: select it (v / V) \
             and <leader> t a)",
            thousands(tokens),
            thousands(limit)
        ))
    }

    /// `[router] fallback` when a turn of `agent` may go there: configured,
    /// another agent, known.
    fn fallback_target(&self, agent: &str) -> Option<String> {
        let fallback = &self.config.router.fallback;
        (!fallback.is_empty() && fallback != agent && self.config.agent(fallback).is_some())
            .then(|| fallback.clone())
    }

    fn drain_timeouts(&mut self) {
        if self.in_flight.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let expired: Vec<String> = self
            .in_flight
            .iter()
            .filter(|(_, t)| {
                t.timeout_ms > 0
                    && now.duration_since(t.started).as_millis()
                        >= t.timeout_ms as u128
            })
            .map(|(n, _)| n.clone())
            .collect();
        for name in expired {
            self.handle_timeout(&name);
        }
    }

    fn handle_timeout(&mut self, agent: &str) {
        let Some(turn) = self.in_flight.remove(agent) else {
            return;
        };
        self.agents.cancel(agent);
        self.muted.insert(agent.to_string());
        self.transcript.push(Entry::Error(format!(
            "{agent}: timed out after {} ms",
            turn.timeout_ms
        )));
        // Mark whatever it had so far as final.
        self.finalize_assistant(agent, None);
        self.handle_broadcast_finish(agent);

        let tracked = turn.turn;
        if !self.timeout_fallback(agent, turn) && tracked != 0 {
            self.finish_turn(tracked, None);
        }
    }

    /// Record a tracked turn's end (`answer` `None`: it failed) for the
    /// view waiting on it.
    fn finish_turn(&mut self, turn: u64, answer: Option<String>) {
        self.finished_turns.push_back((turn, answer));
        while self.finished_turns.len() > FINISHED_TURNS {
            self.finished_turns.pop_front();
        }
    }

    /// Re-send a timed-out (or, for a local agent, failed) turn to
    /// `[router] fallback`; whether it went.
    fn timeout_fallback(&mut self, agent: &str, turn: InFlightTurn) -> bool {
        self.send_to_fallback(agent, turn, None)
    }

    /// Send `turn` (of `agent`) to `[router] fallback`, once: `line` says
    /// why in the transcript (default `-> falling back to <fallback>`).
    fn send_to_fallback(&mut self, agent: &str, turn: InFlightTurn, line: Option<String>) -> bool {
        if turn.fallback_attempted {
            return false;
        }
        let Some(fallback) = self.fallback_target(agent) else {
            return false;
        };
        self.transcript.push(Entry::System(
            line.unwrap_or_else(|| format!("  -> falling back to {fallback}")),
        ));
        let timeout_ms = self
            .config
            .agent(&fallback)
            .map(|a| a.timeout_ms)
            .unwrap_or(0);
        // Reuse the turn's retrieval: re-embedding here would do it
        // under the chat lock.
        let fb_atts = self.agent_attachments(
            &fallback,
            &turn.attachments,
            &turn.rag,
            &turn.help,
            &turn.local_rag,
        );
        if let Err(e) = self.agents.prompt_framed(
            &fallback,
            None,
            turn.text.clone(),
            turn.ctx.clone(),
            fb_atts,
            turn.framing,
        ) {
            self.transcript
                .push(Entry::Error(format!("fallback: {e}")));
            return false;
        }
        self.in_flight.insert(
            fallback,
            InFlightTurn {
                started: std::time::Instant::now(),
                timeout_ms,
                text: turn.text,
                ctx: turn.ctx,
                attachments: turn.attachments,
                rag: turn.rag,
                help: turn.help,
                local_rag: turn.local_rag,
                help_sources: turn.help_sources,
                fallback_attempted: true,
                turn: turn.turn,
                framing: turn.framing,
            },
        );
        true
    }

    /// Rules routing (or the pinned override) for a turn. Never embeds:
    /// embeddings-mode routing runs in [`prepare_turn`] on a worker.
    fn pick_targets(
        &mut self,
        input: &MatchInput<'_>,
        view: &ChatView,
        broadcast: bool,
    ) -> (Vec<String>, String) {
        if let Some(name) = &view.route_override {
            return (vec![name.clone()], format!("override -> {name}"));
        }
        let rt = self.agents.rt().clone();
        let decision = route(&self.config, input, None, &rt);
        shape_targets(&self.config, decision, broadcast)
    }

    pub fn pick_agent(&self, view: &ChatView) -> Option<String> {
        if let Some(name) = &view.route_override {
            return Some(name.clone());
        }
        self.config.default_agent()
    }

    /// Programmatic entry into the chat command dispatch. Other tabs
    /// (today: the Editor's `<leader> t s` chord) emit
    /// `TabAction::RunChatCommand(String)`; the app shell routes that
    /// here. We strip a leading `!` defensively so callers can pass
    /// either form. No active-tab ChatContext is attached — the
    /// caller bakes whatever it needs (paths, etc.) into the command
    /// string itself.
    pub(crate) fn run_command_external(&mut self, raw: &str, view: &mut ChatView) {
        let trimmed = raw.trim_start().trim_start_matches('!').trim();
        if trimmed.is_empty() {
            return;
        }
        self.run_command(trimmed, LazyCtx::new(|| None), view);
    }

    /// Pre-fill the chat input with `text` (without sending). Used by
    /// the cross-app command palette to drop `!<cmd> ` into the input
    /// so the user can complete arguments before pressing Enter.
    pub(crate) fn prefill_input(&mut self, text: &str, view: &mut ChatView) {
        view.input.clear();
        view.input.push_str(text);
    }


    /// Catalog of every chat slash-command surfaced in the command
    /// palette. Mirrors the match arms in [`Self::run_command`]; keep
    /// in sync when adding a new command.
    pub(crate) fn commands() -> &'static [(&'static str, &'static str)] {
        &[
            ("help", "list chat commands"),
            ("agents", "show configured agents + which is active"),
            ("route", "switch the active agent (or `route default`)"),
            ("broadcast", "send next prompt to every configured agent"),
            ("attach", "queue a file / range / text as next-turn context"),
            ("detach", "clear queued attachments"),
            ("ctx", "dump the next-turn context preview"),
            ("reload", "re-read the config documents live"),
            ("reset", "reset the conversation buffer"),
            ("apply", "apply the last fenced code block"),
            ("strategy", "show / set the apply-block strategy"),
            ("file", "attach a file (or range) as context"),
            ("grep", "attach a chat-side grep hit as context"),
            ("sh", "run a shell command and attach its output"),
            ("save", "save the current transcript by name"),
            ("load", "load a saved transcript"),
            ("transcripts", "list saved transcripts"),
            ("cancel", "cancel any in-flight LLM / coder run"),
            ("clear", "clear visible transcript (history kept)"),
            (
                "index",
                "build / refresh the code index (--all: every root)",
            ),
            ("search", "hybrid-search the code index (symbols first)"),
            (
                "design",
                "ask a design question over the code graph (counts shown, y sends)",
            ),
            (
                "why",
                "why a symbol is so: decisions, notes, uses, commits (--explain asks the agent)",
            ),
            ("tree", "show the project tree the coder sees"),
            ("rules", "show / reload [[lints]] rules"),
            ("lint", "run the lint rules over a path"),
            ("agent", "kick off the coder !agent loop"),
            ("skip", "tag a phase / step to skip in the active run"),
            ("unskip", "un-skip a previously skipped phase / step"),
            ("usage", "show per-agent token + cost usage"),
            ("runs", "list past coder runs"),
            ("run", "show details for one coder run"),
            ("resume", "resume an in-flight coder run"),
            ("plan-deps", "dump step-DAG analysis for the active plan"),
            (
                "ship",
                "run the test+format+pre-commit pass over a path (--commit / --pr: the Git tab pipeline)",
            ),
        ]
    }

    fn run_command<F: FnOnce() -> Option<ChatContext>>(
        &mut self,
        raw: &str,
        mut ctx: LazyCtx<F>,
        view: &mut ChatView,
    ) {
        let mut parts = raw.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        self.kg_command_cancels(view);
        match cmd {
            "help" => self.cmd_help(),
            "agents" => self.cmd_agents(),
            "route" => self.cmd_route(&rest, view),
            "broadcast" => self.cmd_broadcast(view),
            "attach" => self.cmd_attach(&rest, view),
            "detach" => self.cmd_detach(view),
            "ctx" => self.dump_context(ctx.take()),
            "reload" => self.cmd_reload(view),
            "reset" => self.cmd_reset(&rest, view),
            "apply" => self.cmd_apply(&rest, view),
            "strategy" => self.cmd_strategy(&rest, view),
            "file" => self.cmd_file(&rest, view),
            "grep" => self.cmd_grep(&rest, view),
            "sh" => self.cmd_sh(&rest, view),
            "save" => self.cmd_save(&rest),
            "load" => self.cmd_load(&rest),
            "transcripts" => self.cmd_transcripts(),
            "cancel" => self.cmd_cancel(),
            "clear" => self.cmd_clear(),
            "index" => self.cmd_index(&rest, view),
            "search" => self.cmd_search(&rest, view),
            "tree" => self.cmd_tree(&rest),
            "rules" => self.cmd_rules(&rest, view),
            "lint" => self.cmd_lint(&rest, view),
            "agent" => self.cmd_agent(&rest, view),
            "skip" => self.cmd_skip(&rest),
            "unskip" => self.cmd_unskip(&rest),
            "usage" | "cost" => self.cmd_usage(),
            "runs" => self.cmd_runs(),
            "run" => self.cmd_run(&rest),
            "resume" => self.cmd_resume(&rest, view),
            "plan-deps" | "plandeps" => self.cmd_plan_deps(),
            "ship" => self.cmd_ship(&rest, view),
            "design" => self.cmd_design(&rest, view),
            "why" => self.cmd_why(&rest, view),
            other => {
                // Per-message override: `!<agent> [model] <prompt>` or
                // `!<agent> @<explicit-model-id> <prompt>`. Falls through
                // to "unknown command" when the first token isn't a
                // configured agent name. Reserved subcommands above win
                // over agents whose name collides with them, so naming an
                // agent `route` or `agent` is a footgun the user owns.
                if let Some(prompt_ctx) =
                    self.try_per_message_override(other, &rest, &mut ctx, view)
                {
                    self.submit_prompt(prompt_ctx.0, prompt_ctx.1, view);
                } else {
                    self.transcript
                        .push(Entry::Error(format!("unknown command: !{other}")));
                }
            }
        }
    }

    /// Match a `!<agent> [...]` invocation. Returns the (prompt, ctx)
    /// pair to feed to `submit_prompt` once a one-shot route + model
    /// override have been latched onto `self`. Returns `None` when
    /// `head` doesn't name a configured agent so the caller can fall
    /// through to the "unknown command" path.
    fn try_per_message_override<F: FnOnce() -> Option<ChatContext>>(
        &mut self,
        head: &str,
        rest: &[&str],
        ctx: &mut LazyCtx<F>,
        view: &mut ChatView,
    ) -> Option<(String, Option<ChatContext>)> {
        let agent_cfg = self.config.agent(head)?.clone();

        // Pull out the optional model token. Three forms:
        //   `!claude opus  "..."`   alias resolution → must hit a models[] alias/id
        //   `!claude @opus "..."`   explicit literal model id — bypasses alias
        //   `!claude       "..."`   no model — uses the agent's effective_default_model
        let mut prompt_words = rest.to_vec();
        let model_override: Option<String> = match prompt_words.first().copied() {
            Some(tok) if tok.starts_with('@') => {
                let id = tok.trim_start_matches('@').to_string();
                prompt_words.remove(0);
                Some(id)
            }
            Some(tok) if agent_cfg.resolve_model(tok).is_some() => {
                let resolved = agent_cfg.resolve_model(tok).unwrap().id.clone();
                prompt_words.remove(0);
                Some(resolved)
            }
            _ => None,
        };

        // Policy gate: refuse multiplier > max_multiplier (when configured).
        // Implicit confirm-flow isn't wired here — chat refuses outright and
        // points the user at the explicit model id they'd need to type to
        // override the cap. (Hint-bar / confirm UI lands in a later pass.)
        if let Some(model_id) = &model_override {
            if let Some(entry) = agent_cfg.resolve_model(model_id) {
                let cap = agent_cfg.policy.max_multiplier;
                if cap > 0.0 && entry.multiplier > cap {
                    self.transcript.push(Entry::Error(format!(
                        "policy: {}/{} multiplier {:.1}x > cap {:.1}x (raise [agents.{}.policy] max_multiplier to override)",
                        agent_cfg.name, entry.id, entry.multiplier, cap, agent_cfg.name
                    )));
                    return None;
                }
            }
        }

        let prompt = prompt_words.join(" ").trim().to_string();
        if prompt.is_empty() {
            self.transcript.push(Entry::Error(format!(
                "usage: !{} [model|@model-id] <prompt>",
                agent_cfg.name
            )));
            return None;
        }

        // Latch the one-shot route + model overrides; `submit_prompt`'s
        // dispatch path picks them up and clears them after the send.
        view.route_override = Some(agent_cfg.name.clone());
        view.next_model_override = model_override;
        Some((prompt, ctx.take()))
    }

    fn cmd_file(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !file <path>[:start[-end]]".into()));
            return;
        }
        let raw = rest.join(" ");
        let (path, range) = parse_path_with_range(&raw);
        let path = if path.is_absolute() {
            path
        } else {
            view.ctx.cwd().join(&path)
        };
        // A secret file (`.env`, a key, `*password*`) never goes to an
        // agent as content.
        if kludge_storage::is_secret_path(&path.to_string_lossy()) {
            self.transcript.push(Entry::Error(format!(
                "!file {}: {}",
                path.display(),
                kludge_storage::SECRET_FILE_WITHHELD
            )));
            return;
        }
        // Read off the render thread. This handler runs under the
        // process-wide chat lock, so a synchronous read of a large file
        // (or a slow disk) would stall every attached terminal, not
        // just this one. Same shape as `!grep`: a job on the view,
        // drained each tick into `pending_attachments`.
        let label_range = match range {
            Some((start, end)) => format!(":{start}-{end}"),
            None => String::new(),
        };
        let label = format!("{}{label_range}", path.display());
        let (tx, rx) = std::sync::mpsc::channel::<CtxResult>();
        let rt = self.agents.rt().clone();
        rt.spawn_blocking(move || {
            let body = match std::fs::read_to_string(&path) {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx.send(CtxResult {
                        body: format!("read failed: {e}"),
                        failed: true,
                    });
                    return;
                }
            };
            let slice = match range {
                Some((start, end)) => {
                    let lines: Vec<&str> = body.lines().collect();
                    let total = lines.len();
                    let s = start.saturating_sub(1).min(total);
                    let e = end.min(total).max(s);
                    lines[s..e].join("\n")
                }
                None => body,
            };
            let _ = tx.send(CtxResult {
                body: slice,
                failed: false,
            });
        });
        self.transcript
            .push(Entry::System(format!("reading: {label} ...")));
        view.ctx_jobs.push(CtxJob { label, rx });
    }

    fn cmd_grep(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !grep <pattern>".into()));
            return;
        }
        let pat = rest.join(" ");
        let cwd = view.ctx.cwd_buf();
        let label = format!("grep {pat}");
        let (tx, rx) = std::sync::mpsc::channel::<CtxResult>();
        let pat_owned = pat.clone();
        let cwd_owned = cwd.clone();
        let rt = self.agents.rt().clone();
        rt.spawn(async move {
            // Prefer ripgrep when present.
            let mut cmd = if which_or_none("rg").is_some() {
                let mut c = tokio::process::Command::new("rg");
                c.arg("--no-heading").arg("-n").arg("-S").arg(&pat_owned);
                c
            } else {
                let mut c = tokio::process::Command::new("grep");
                c.arg("-rn").arg(&pat_owned).arg(".");
                c
            };
            cmd.current_dir(&cwd_owned);
            cmd.stdin(std::process::Stdio::null());
            match cmd.output().await {
                Ok(out) => {
                    let mut body = String::from_utf8_lossy(&out.stdout).into_owned();
                    if body.is_empty() {
                        body = String::from_utf8_lossy(&out.stderr).into_owned();
                    }
                    let truncated = clip(&body, CTX_OUTPUT_LIMIT);
                    let _ = tx.send(CtxResult {
                        body: truncated,
                        failed: !out.status.success() && body.is_empty(),
                    });
                }
                Err(e) => {
                    let _ = tx.send(CtxResult {
                        body: format!("spawn failed: {e}"),
                        failed: true,
                    });
                }
            }
        });
        self.transcript
            .push(Entry::System(format!("running: {label} ...")));
        view.ctx_jobs.push(CtxJob { label, rx });
    }

    fn cmd_sh(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !sh <command>".into()));
            return;
        }
        let command = rest.join(" ");
        let label = format!("$ {command}");
        let cwd = view.ctx.cwd_buf();
        let (tx, rx) = std::sync::mpsc::channel::<CtxResult>();
        let cmd_owned = command.clone();
        // What this session spawns gets its profile's `env` part.
        let mut sh = session_sh(&command, Some(&cwd), &view.ctx.child_env());
        let rt = self.agents.rt().clone();
        rt.spawn(async move {
            let result = sh.stdin(std::process::Stdio::null()).output().await;
            match result {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
                    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
                    let code = out.status.code().unwrap_or(-1);
                    let mut body = String::new();
                    body.push_str(&format!("$ {cmd_owned}\n[exit {code}]\n"));
                    if !stdout.trim().is_empty() {
                        body.push_str("--- stdout ---\n");
                        body.push_str(&stdout);
                        if !stdout.ends_with('\n') {
                            body.push('\n');
                        }
                    }
                    if !stderr.trim().is_empty() {
                        body.push_str("--- stderr ---\n");
                        body.push_str(&stderr);
                        if !stderr.ends_with('\n') {
                            body.push('\n');
                        }
                    }
                    let truncated = clip(&body, CTX_OUTPUT_LIMIT);
                    let _ = tx.send(CtxResult {
                        body: truncated,
                        failed: code != 0,
                    });
                }
                Err(e) => {
                    let _ = tx.send(CtxResult {
                        body: format!("spawn failed: {e}"),
                        failed: true,
                    });
                }
            }
        });
        self.transcript
            .push(Entry::System(format!("running: {label} ...")));
        view.ctx_jobs.push(CtxJob { label, rx });
    }

    /// Kick off `Index::index_repo(root)` on a blocking task so the
    /// embedding round-trips don't stall the event loop. Idempotent
    /// per session — repeat calls for the same root are no-ops once
    /// indexing has been started. The Index itself does mtime-based
    /// skipping internally, so even calling this on every project
    /// switch wouldn't re-embed unchanged files; the session dedupe
    /// just spares us spawning the task at all.
    pub fn start_background_index(&mut self, root: PathBuf) {
        if self.indexed_projects.contains(&root) {
            return;
        }
        self.indexed_projects.insert(root.clone());
        let (tx, rx) = std::sync::mpsc::channel::<IndexJobResult>();
        let index = self.index.clone();
        let root_for_task = root.clone();
        // `Index::index_repo` is a sync wrapper that `block_on`s
        // each embed call. Calling `block_on` from inside a tokio
        // task panics ("Cannot start a runtime from within a
        // runtime"), so we route through `spawn_blocking` — its
        // dedicated thread pool can drive `block_on` freely.
        self.agents.rt().spawn_blocking(move || {
            // Efficiency cores, never ahead of a frame; the pool thread
            // gets its class back after.
            let _qos = kludge_tab_api::qos::background_scope();
            let result = match index.index_repo(&root_for_task) {
                Ok(stats) => IndexJobResult::Ok(stats),
                Err(e) => IndexJobResult::Err(e),
            };
            let _ = tx.send(result);
        });
        self.transcript.push(Entry::System(format!(
            "indexing project: {} ...",
            root.display()
        )));
        self.index_jobs.push(IndexJob { root: root.clone(), rx });
        // Start a recursive file-system watcher on the project
        // root. Events flow through a debouncer (250ms quiet
        // window) into `spawn_blocking(index_repo)`. `index_repo`
        // is mtime-aware so even broad notifications only
        // re-embed actually-changed files.
        self.start_file_watcher(root);
    }

    fn start_file_watcher(&mut self, root: PathBuf) {
        if self.file_watchers.contains_key(&root) {
            return;
        }
        use notify::{EventKind, RecursiveMode, Watcher};
        // Each event says whether it touched a manifest (`pyproject.toml`,
        // `Cargo.toml`, ...): those also refresh the repo's hub note.
        let (raw_tx, mut raw_rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let watcher_result = notify::recommended_watcher(move |res: Result<notify::Event, _>| {
            // Only re-index on data-changing events. Discard
            // metadata-only / access-time touches so editor
            // "open file" doesn't ping a re-embed.
            if let Ok(ev) = res {
                let interesting = matches!(
                    ev.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                );
                if interesting {
                    let _ = raw_tx.send(touches_manifest(&ev.paths));
                }
            }
        });
        let mut watcher = match watcher_result {
            Ok(w) => w,
            Err(e) => {
                self.transcript.push(Entry::Error(format!(
                    "file-watcher: init failed for {}: {e}",
                    root.display()
                )));
                return;
            }
        };
        if let Err(e) = watcher.watch(&root, RecursiveMode::Recursive) {
            self.transcript.push(Entry::Error(format!(
                "file-watcher: watch {}: {e}",
                root.display()
            )));
            return;
        }
        // Move ownership of the watcher into our map so it lives
        // for the session.
        self.file_watchers
            .insert(root.clone(), Box::new(watcher) as Box<dyn notify::Watcher + Send>);

        // Debouncer task: wait for the first event, then drain
        // additional events until 250 ms of quiet; then spawn a
        // single re-index. Loops forever (or until the channel
        // closes when the watcher is dropped).
        let index = self.index.clone();
        let rt = self.agents.rt().clone();
        let root_for_task = root.clone();
        let hook = self.index_hook.clone();
        self.agents.rt().spawn(async move {
            const QUIET_WINDOW: std::time::Duration = std::time::Duration::from_millis(250);
            loop {
                // Block until SOME event arrives.
                let Some(first) = raw_rx.recv().await else {
                    break; // watcher dropped
                };
                let mut manifest = first;
                // Drain follow-ups within the quiet window.
                loop {
                    match tokio::time::timeout(QUIET_WINDOW, raw_rx.recv()).await {
                        Ok(Some(m)) => manifest |= m,
                        // Either timeout (quiet) or channel closed → fire.
                        _ => break,
                    }
                }
                let index = index.clone();
                let root_for_inner = root_for_task.clone();
                let hook = hook.clone();
                rt.spawn_blocking(move || {
                    let _qos = kludge_tab_api::qos::background_scope();
                    // Best-effort re-index. We don't surface the
                    // result in the transcript — that'd flood it
                    // on every save. Errors land in stderr (the
                    // trace log) via Index's existing wiring.
                    watch_reindex(&index, &root_for_inner, manifest, hook.as_ref());
                });
            }
        });
    }

    fn drain_index_jobs(&mut self) {
        if self.index_jobs.is_empty() {
            return;
        }
        let mut completed: Vec<(PathBuf, IndexJobResult)> = Vec::new();
        self.index_jobs.retain(|job| match job.rx.try_recv() {
            Ok(res) => {
                completed.push((job.root.clone(), res));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                completed.push((
                    job.root.clone(),
                    IndexJobResult::Err("indexer thread vanished".into()),
                ));
                false
            }
        });
        for (root, res) in completed {
            self.index_rev += 1;
            match res {
                IndexJobResult::Ok(stats) => {
                    self.transcript.push(Entry::System(format!(
                        "indexed {}: {} files / {} chunks (+{}, -{}) in {} ms{}",
                        root.display(),
                        stats.files_indexed,
                        stats.dir_map_files,
                        stats.chunks_added,
                        stats.chunks_removed,
                        stats.elapsed_ms,
                        stats.kept_out_note(),
                    )));
                    // Phase 3 — drop any cached ProjectProfile for
                    // this repo so the next `!ship` re-derives.
                    // Cheap: heuristic profiles rebuild in <1ms;
                    // bumping the cache on every successful index
                    // is simpler than tracking which profile-
                    // relevant files were touched. The cache stays
                    // a write-on-demand store, populated by `!ship`.
                    kludge_agents::coder::profile::invalidate(
                        self.kv.as_ref(),
                        &root,
                    );
                }
                IndexJobResult::Err(e) => {
                    // Don't pin the failure to indexed_projects so the
                    // user can retry by reopening a file in the same
                    // project (or `!index` manually).
                    self.indexed_projects.remove(&root);
                    self.transcript.push(Entry::Error(format!(
                        "index failed for {}: {}",
                        root.display(),
                        e
                    )));
                }
            }
        }
    }

    fn drain_ctx_jobs(&mut self, view: &mut ChatView) {
        if view.ctx_jobs.is_empty() {
            return;
        }
        let mut completed: Vec<(String, CtxResult)> = Vec::new();
        view.ctx_jobs.retain(|job| match job.rx.try_recv() {
            Ok(res) => {
                completed.push((job.label.clone(), res));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                completed.push((
                    job.label.clone(),
                    CtxResult {
                        body: "(channel closed without result)".into(),
                        failed: true,
                    },
                ));
                false
            }
        });
        for (label, res) in completed {
            let bytes = res.body.len();
            let line = format!(
                "{}: {} bytes{}",
                label,
                bytes,
                if res.failed { " | failed" } else { " | ok" }
            );
            if res.failed {
                self.transcript.push(Entry::Error(line));
            } else {
                self.transcript.push(Entry::System(line));
            }
            view.pending_attachments.push(Attachment::Text {
                label,
                body: res.body,
            });
        }
    }

    fn cmd_save(&mut self, rest: &[&str]) {
        let Some(&name) = rest.first() else {
            self.transcript
                .push(Entry::Error("usage: !save <name>".into()));
            return;
        };
        let saved = SavedTranscript {
            name: name.to_string(),
            saved_at: now_secs(),
            entries: self
                .transcript
                .iter()
                .filter_map(saved_entry_from)
                .collect(),
        };
        let bytes = match serde_json::to_vec(&saved) {
            Ok(b) => b,
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("encode failed: {e}")));
                return;
            }
        };
        match self.kv.put(TREE_TRANSCRIPTS, name.as_bytes(), &bytes) {
            Ok(_) => {
                let _ = self.kv.flush();
                self.transcript.push(Entry::System(format!(
                    "saved transcript: {name} ({} entries)",
                    saved.entries.len()
                )));
            }
            Err(e) => self
                .transcript
                .push(Entry::Error(format!("save failed: {e}"))),
        }
    }

    fn cmd_load(&mut self, rest: &[&str]) {
        let Some(&name) = rest.first() else {
            self.transcript
                .push(Entry::Error("usage: !load <name>".into()));
            return;
        };
        let bytes = match self.kv.get(TREE_TRANSCRIPTS, name.as_bytes()) {
            Ok(Some(b)) => b,
            Ok(None) => {
                self.transcript
                    .push(Entry::Error(format!("no such transcript: {name}")));
                return;
            }
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("read failed: {e}")));
                return;
            }
        };
        let saved: SavedTranscript = match serde_json::from_slice(&bytes) {
            Ok(s) => s,
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("decode failed: {e}")));
                return;
            }
        };
        self.transcript.push(Entry::System(format!(
            "── loaded transcript: {} ({} entries, saved at {}) ──",
            saved.name, saved.entries.len(), saved.saved_at
        )));
        for e in saved.entries {
            self.transcript.push(entry_from_saved(e));
        }
    }

    fn scroll_by(&mut self, delta: i32, view: &mut ChatView) {
        if delta == 0 {
            return;
        }
        if view.auto_follow {
            view.viewport_top = view.last_max_offset;
            view.auto_follow = false;
        }
        let next = view.viewport_top as i64 + delta as i64;
        let next = next.max(0) as usize;
        let next = next.min(view.last_max_offset);
        view.viewport_top = next;
        if next >= view.last_max_offset {
            view.auto_follow = true;
        }
    }

    /// `!index [path|--all] [--reset]`: on the blocking pool (the run
    /// embeds every changed file), reported from `tick`.
    fn cmd_index(&mut self, rest: &[&str], view: &ChatView) {
        let reset = rest.contains(&"--reset");
        let all = rest.contains(&"--all");
        let roots: Vec<PathBuf> = if all {
            self.index.all_roots()
        } else {
            vec![
                rest.iter()
                    .find(|s| !s.starts_with("--"))
                    .map(|s| view.ctx.cwd_buf().join(s))
                    .unwrap_or_else(|| view.ctx.cwd_buf()),
            ]
        };
        if roots.is_empty() {
            self.transcript.push(Entry::System(
                "nothing to index: no root indexed yet and no [coder.index] roots".into(),
            ));
            return;
        }
        let names: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
        self.transcript.push(Entry::System(format!(
            "indexing {}{} ...",
            names.join(", "),
            if reset { " (index reset first)" } else { "" }
        )));
        let (tx, rx) = std::sync::mpsc::channel();
        let index = self.index.clone();
        let hook = self.index_hook.clone();
        self.agents.rt().spawn_blocking(move || {
            let _qos = kludge_tab_api::qos::background_scope();
            let done = run_manual_index(&index, &roots, reset);
            if let Some(h) = hook {
                h(&index);
            }
            let _ = tx.send(done);
        });
        self.manual_index_jobs.push(rx);
    }

    /// What runs after every `!index` (the server's index hook).
    pub(crate) fn set_index_hook(&mut self, hook: crate::index_upgrade::RunHook) {
        self.index_hook = Some(hook);
    }

    fn drain_manual_index_jobs(&mut self) {
        if self.manual_index_jobs.is_empty() {
            return;
        }
        let mut done = Vec::new();
        self.manual_index_jobs.retain(|rx| match rx.try_recv() {
            Ok(d) => {
                done.push(Ok(d));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                done.push(Err("index task dropped".to_string()));
                false
            }
        });
        for d in done {
            self.index_rev += 1;
            match d {
                Ok(d) => {
                    for e in manual_index_lines(&d) {
                        self.transcript.push(e);
                    }
                }
                Err(e) => self
                    .transcript
                    .push(Entry::Error(format!("index failed: {e}"))),
            }
        }
    }

    fn cmd_tree(&mut self, _rest: &[&str]) {
        let cap = self.config.coder.index.max_dir_map_chat_lines;
        let body = truncate_tree(&self.index.directory_map_text(), cap);
        self.transcript.push(Entry::System(body));
    }

    /// The planner's `[repo layout]`: `repo_root`'s hub (package, entry
    /// points, the top-level entries) - never the raw directory tree.
    /// Capped at `[coder.index] max_dir_map_lines` (0 = no cap); empty
    /// when the repo has no hub yet (not indexed).
    fn dir_map_for_prompt(&self, repo_root: &Path) -> String {
        hub_layout_text(
            self.index.hub(repo_root).as_ref(),
            self.config.coder.index.max_dir_map_lines,
        )
    }

    fn cmd_search(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !search <query>".into()));
            return;
        }
        let q = rest.join(" ");
        // Store reads only (no file system): fine under the lock.
        if let Some(line) = index_note(&self.index) {
            self.transcript.push(Entry::System(line));
        }
        let top_k = self.config.coder.top_k;
        // `Index::search` embeds the query through a blocking wrapper
        // (`embed_blocking`), which is a network or ONNX round-trip.
        // This handler runs under the chat lock shared by every
        // attached terminal, so it must not wait here. Blocking work
        // can't run on a tokio worker either — the wrapper `block_on`s
        // — hence `spawn_blocking`, same as `!index`.
        let (tx, rx) = std::sync::mpsc::channel();
        let index = self.index.clone();
        let q_owned = q.clone();
        self.agents.rt().spawn_blocking(move || {
            // A failed embed still gives the full-text matches.
            let _ = tx.send(index.search_where_or_text(&q_owned, top_k, top_k * 4, &|_| true));
        });
        let loading = if self.embed.is_resident() {
            String::new()
        } else {
            format!(" ({})", kludge_agents::embeddings::LOADING_STATUS)
        };
        self.transcript
            .push(Entry::System(format!("searching: `{q}` ...{loading}")));
        view.search_jobs.push(SearchJob { query: q, rx });
    }

    fn drain_search_jobs(&mut self, view: &mut ChatView) {
        if view.search_jobs.is_empty() {
            return;
        }
        let mut done: Vec<(String, Result<kludge_kg::Searched, String>)> = Vec::new();
        view.search_jobs.retain(|job| match job.rx.try_recv() {
            Ok(res) => {
                done.push((job.query.clone(), res));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                done.push((job.query.clone(), Err("search task dropped".into())));
                false
            }
        });
        for (q, res) in done {
            if let Ok(kludge_kg::Searched {
                vectors_unavailable: Some(e),
                ..
            }) = &res
            {
                self.transcript
                    .push(Entry::System(kludge_kg::vectors_unavailable_line(e)));
            }
            match res.map(|s| s.hits) {
                Ok(hits) if hits.is_empty() => {
                    self.transcript
                        .push(Entry::System("no hits - run !index first?".into()));
                }
                Ok(hits) => {
                    self.transcript
                        .push(Entry::System(format!("{} hit(s) for `{q}`:", hits.len())));
                    for h in &hits {
                        self.transcript.push(Entry::System(search_row(h)));
                    }
                }
                Err(e) => self
                    .transcript
                    .push(Entry::Error(format!("search failed: {e}"))),
            }
        }
    }

    /// `!ship <path…|--flag>` — specialised test+format pass on one
    /// or more files. Accepts either explicit paths, or a git-range
    /// flag that expands to the set of changed files:
    ///
    /// - `--modified`        — working-tree changes (`git diff --name-only`)
    /// - `--staged`          — index changes (`git diff --staged --name-only`)
    /// - `--since <ref>`     — files changed on the branch since `<ref>`
    /// - `--last <N>`        — files touched in the last N commits
    ///
    /// All resolved paths must live under a single repo root. The
    /// list is deduped, filtered to existing files, and capped (see
    /// `SHIP_BATCH_CAP`) to keep the planner prompt bounded —
    /// matters for cheap-model environments where the token budget
    /// is tight.
    ///
    /// Composes one structured utterance covering the whole batch
    /// and hands it to the existing `cmd_agent` pipeline; the
    /// planner decomposes per-file naturally via multi-hop
    /// retrieval over each path.
    fn cmd_ship(&mut self, rest: &[&str], view: &mut ChatView) {
        let parsed = match parse_ship_args(rest) {
            Ok(p) => p,
            Err(msg) => {
                self.transcript.push(Entry::Error(msg));
                return;
            }
        };
        let cwd = view.ctx.cwd_buf();
        if let Some(through) = parsed.through {
            // The Git tab's pipeline takes it from here: no git under the
            // chat lock (the tab resolves `--modified` on its worker).
            let files: Vec<PathBuf> = match parsed.source {
                ShipSource::Paths(list) => list
                    .into_iter()
                    .map(|p| if p.is_absolute() { p } else { cwd.join(p) })
                    .collect(),
                ShipSource::Git(_) => Vec::new(),
            };
            let what = if files.is_empty() {
                "modified files".to_string()
            } else {
                format!("{} file(s)", files.len())
            };
            let to = match through {
                kludge_tab_api::ShipThrough::Commit => "commit",
                kludge_tab_api::ShipThrough::Pr => "PR",
            };
            self.transcript.push(Entry::System(format!(
                "ship | pipeline over {what} through the {to} - see the Git tab"
            )));
            view.posted_action = Some(kludge_tab_api::TabAction::ShipPipeline {
                files,
                through,
                run: true,
            });
            return;
        }
        // Resolve paths — either the explicit list, or git output.
        let resolved: Vec<PathBuf> = match parsed.source {
            ShipSource::Paths(list) => list,
            ShipSource::Git(spec) => match resolve_git_files(&cwd, &spec) {
                Ok(v) => v,
                Err(e) => {
                    self.transcript
                        .push(Entry::Error(format!("ship: {e}")));
                    return;
                }
            },
        };
        if resolved.is_empty() {
            self.transcript.push(Entry::Error(
                "ship: no files to process (git range empty or all skipped)".into(),
            ));
            return;
        }
        // All files must share a repo root — we resolve one
        // ProjectProfile per ship. Pick the first file's root and
        // reject any outliers with a clear error so the user knows.
        let repo_root = find_repo_root(&resolved[0]);
        for p in &resolved[1..] {
            let other = find_repo_root(p);
            if other != repo_root {
                self.transcript.push(Entry::Error(format!(
                    "ship: files span multiple repos ({} vs {}); run !ship per repo",
                    repo_root.display(),
                    other.display(),
                )));
                return;
            }
        }
        // Hard cap on batch size — beyond this the planner prompt
        // gets unwieldy and the token cost climbs. Configurable
        // is overkill for v1; the static cap surfaces an
        // actionable error.
        const SHIP_BATCH_CAP: usize = 20;
        let capped = if resolved.len() > SHIP_BATCH_CAP {
            self.transcript.push(Entry::System(format!(
                "ship: capped batch at {} of {} files - narrow the range or run !ship per file",
                SHIP_BATCH_CAP,
                resolved.len(),
            )));
            resolved.iter().take(SHIP_BATCH_CAP).cloned().collect()
        } else {
            resolved
        };
        // Cache lookup → derive on miss (heuristic-only in v1 of
        // Phase 2; LLM derivation is the deferred seam).
        let cached = load_cached_profile(self.kv.as_ref(), &repo_root);
        let profile: ProjectProfile = match cached {
            Some(p) => p,
            None => {
                let fallback_test = self.coder.resolve_test_command(&repo_root).command;
                let fresh = derive_profile(
                    &repo_root,
                    &self.config.coder.ship,
                    &fallback_test,
                );
                save_profile(self.kv.as_ref(), &fresh);
                fresh
            }
        };
        // Surface the resolution before tokens are spent.
        self.transcript.push(Entry::System(format!(
            "ship | {} file(s) | profile: {}",
            capped.len(),
            profile.summary_line(),
        )));
        for p in &capped {
            self.transcript
                .push(Entry::System(format!("  - {}", p.display())));
        }

        // Compose the utterance. Same shape as the single-file
        // version, just a path list instead of one path.
        let mut lines: Vec<String> = Vec::new();
        if capped.len() == 1 {
            lines.push(format!(
                "Test + format pass for {}.",
                capped[0].display()
            ));
        } else {
            lines.push(format!(
                "Test + format pass for {} files:",
                capped.len()
            ));
            for p in &capped {
                lines.push(format!("  - {}", p.display()));
            }
        }
        lines.push("Steps to plan and execute:".to_string());
        lines.push(
            "  1. For each target file: read it, identify added or \
             modified public items (functions, methods, types) \
             needing test coverage."
                .to_string(),
        );
        lines.push(
            "  2. Use repo retrieval to find sibling test files; \
             match their style (assertion idiom, test-module \
             location, naming convention)."
                .to_string(),
        );
        lines.push(
            "  3. Add or update unit tests for the identified items \
             via the standard diff/apply flow."
                .to_string(),
        );
        if !profile.test.is_empty() {
            lines.push(format!(
                "  4. Verify by running: {}",
                profile.test.argv.join(" "),
            ));
        }
        if let Some(fmt) = profile
            .format
            .as_ref()
            .filter(|f| !f.is_empty() && f.origin != "config:disabled")
        {
            lines.push(format!("  5. Format: {}", fmt.argv.join(" ")));
        }
        if let Some(pc) = profile
            .pre_commit
            .as_ref()
            .filter(|p| !p.is_empty() && p.origin != "config:disabled")
        {
            lines.push(format!("  6. Pre-commit: {}", pc.argv.join(" ")));
        }
        lines.push(
            "  7. Summarise per file what was added, what passed, \
             what still needs attention."
                .to_string(),
        );
        let utterance = lines.join("\n");
        self.cmd_agent(&[utterance.as_str()], view);
    }

    fn cmd_agent(&mut self, rest: &[&str], view: &mut ChatView) {
        let dry = rest.iter().any(|s| *s == "--dry");
        let utterance: String = rest
            .iter()
            .filter(|s| !s.starts_with("--"))
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string();
        if utterance.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !agent [--dry] <utterance>".into()));
            return;
        }
        if self.coder_run.is_some() || view.agent_kickoff.is_some() {
            self.transcript.push(Entry::Error(
                "coder run already in progress | `!cancel` to abort".into(),
            ));
            return;
        }

        let cwd = view.ctx.cwd_buf();
        let repo_root = find_repo_root(&cwd);
        let test = self.coder.resolve_test_command(&repo_root);
        let planner = self.coder.resolve_role(CoderRole::Planner);
        let coder_role = self.coder.resolve_role(CoderRole::Coder);
        let reviewer = self.coder.resolve_role(CoderRole::Reviewer);

        let snapshot = |chat: &mut ChatPane| {
            chat.transcript.push(Entry::System(format!(
                "  utterance | {utterance}"
            )));
            chat.transcript.push(Entry::System(format!(
                "  repo_root | {}",
                repo_root.display()
            )));
            for r in [&planner, &coder_role, &reviewer] {
                let suffix = if r.fallback { " (fallback)" } else { "" };
                let agent = r
                    .agent
                    .clone()
                    .unwrap_or_else(|| "(none configured)".into());
                chat.transcript.push(Entry::System(format!(
                    "  role | {:<8} -> {agent}{suffix}",
                    r.role.label()
                )));
            }
            let test_label = if test.command.is_empty() {
                "(none - set [coder.test].command or add a project marker)".to_string()
            } else {
                format!("{} | {}", test.command.join(" "), test.source)
            };
            chat.transcript
                .push(Entry::System(format!("  test | {test_label}")));
            chat.transcript.push(Entry::System(format!(
                "  index | {} chunk(s); rules | {} entry(s), {} lint(s)",
                chat.index.chunk_count(),
                view.rules.rule_count(),
                view.rules.lints.len()
            )));
        };

        if dry {
            self.transcript.push(Entry::System(
                "agent run | --dry | snapshot only (no agent calls)".into(),
            ));
            snapshot(self);
            return;
        }

        // Real run: validate prerequisites then dispatch the planner.
        let Some(planner_agent) = planner.agent.clone() else {
            self.transcript.push(Entry::Error(
                "no planner agent | set [coder.roles].planner or [chat].default_routing".into(),
            ));
            return;
        };
        if self.index.chunk_count() == 0 {
            self.transcript.push(Entry::Error(
                "no index yet | run !index before !agent".into(),
            ));
            return;
        }
        if self.config.agent(&planner_agent).is_none() {
            self.transcript
                .push(Entry::Error(format!("planner agent missing: {planner_agent}")));
            return;
        }

        // Retrieve top-K context for the decomposer. Multi-hop when
        // enabled (default) — pulls in the call sites of any symbols
        // named in the first-hop snippets, which matters most at the
        // planning step. The embed runs on a worker (it may wait out a
        // model load); `finish_agent_kickoff` picks up from here.
        let top_k = self.config.coder.top_k.max(1);
        let rx = spawn_retrieval(
            self.index.clone(),
            utterance.clone(),
            top_k,
            self.config.coder.plan_budget_tokens,
        );
        if matches!(
            self.embed.model_state(),
            kludge_agents::embeddings::ModelState::Unloaded
                | kludge_agents::embeddings::ModelState::Loading
        ) {
            self.embed.begin_load();
        }
        self.transcript
            .push(Entry::System("agent run | retrieving context...".into()));
        view.agent_kickoff = Some(AgentKickoff {
            utterance,
            repo_root,
            rx,
        });
    }

    /// Land `!agent`'s decomposer retrieval and dispatch the planner.
    fn drain_agent_kickoff(&mut self, view: &mut ChatView) {
        let Some(k) = view.agent_kickoff.as_ref() else {
            return;
        };
        let retrieval = match k.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("retrieval task dropped".to_string())
            }
        };
        let Some(k) = view.agent_kickoff.take() else {
            return;
        };
        self.finish_agent_kickoff(k.utterance, k.repo_root, retrieval, view);
    }

    fn finish_agent_kickoff(
        &mut self,
        utterance: String,
        repo_root: PathBuf,
        retrieval: Result<Retrieved, String>,
        view: &ChatView,
    ) {
        if self.coder_run.is_some() {
            // Another terminal started a run while this one retrieved.
            self.transcript.push(Entry::Error(
                "coder run already in progress | `!cancel` to abort".into(),
            ));
            return;
        }
        let test = self.coder.resolve_test_command(&repo_root);
        let planner = self.coder.resolve_role(CoderRole::Planner);
        let coder_role = self.coder.resolve_role(CoderRole::Coder);
        let reviewer = self.coder.resolve_role(CoderRole::Reviewer);
        let Some(planner_agent) = planner.agent.clone() else {
            self.transcript.push(Entry::Error(
                "no planner agent | set [coder.roles].planner or [chat].default_routing".into(),
            ));
            return;
        };
        let coder_label = coder_role.agent.clone().unwrap_or_else(|| "(unset)".into());
        let reviewer_label = reviewer.agent.clone().unwrap_or_else(|| "(unset)".into());
        let snapshot = |chat: &mut ChatPane| {
            chat.transcript
                .push(Entry::System(format!("  utterance | {utterance}")));
            chat.transcript.push(Entry::System(format!(
                "  repo_root | {}",
                repo_root.display()
            )));
            for r in [&planner, &coder_role, &reviewer] {
                let suffix = if r.fallback { " (fallback)" } else { "" };
                let agent = r
                    .agent
                    .clone()
                    .unwrap_or_else(|| "(none configured)".into());
                chat.transcript.push(Entry::System(format!(
                    "  role | {:<8} -> {agent}{suffix}",
                    r.role.label()
                )));
            }
            let test_label = if test.command.is_empty() {
                "(none - set [coder.test].command or add a project marker)".to_string()
            } else {
                format!("{} | {}", test.command.join(" "), test.source)
            };
            chat.transcript
                .push(Entry::System(format!("  test | {test_label}")));
            chat.transcript.push(Entry::System(format!(
                "  index | {} chunk(s); rules | {} entry(s), {} lint(s)",
                chat.index.chunk_count(),
                view.rules.rule_count(),
                view.rules.lints.len()
            )));
        };
        let Retrieved {
            hits,
            context,
            summary,
        } = match retrieval {
            Ok(r) => r,
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("retrieval failed: {e}")));
                return;
            }
        };

        self.transcript.push(Entry::System(
            "agent run | decomposing".into(),
        ));
        snapshot(self);
        if hits.is_empty() {
            self.transcript.push(Entry::System(
                "  retrieval | no matches (planner gets utterance only)".into(),
            ));
        } else {
            self.transcript
                .push(Entry::System(format!("  retrieval | {} hit(s):", hits.len())));
            for h in &hits {
                self.transcript.push(Entry::System(format!(
                    "    {:.2}  {}",
                    h.score,
                    h.row_label()
                )));
            }
            self.transcript
                .push(Entry::System(format!("  context | {summary}")));
        }

        let test_label_for_run = if test.command.is_empty() {
            "(none)".to_string()
        } else {
            format!("{} ({})", test.command.join(" "), test.source)
        };

        let dir_map = self.dir_map_for_prompt(&repo_root);
        let prompt_text = build_prompt(&PromptInputs {
            utterance: &utterance,
            rules_block: &view.rules.system_prompt(),
            repo_root: &repo_root.display().to_string(),
            test_command: &test.command,
            test_source: test.source,
            planner: &planner_agent,
            coder: &coder_label,
            reviewer: &reviewer_label,
            hits: &hits,
            context: &context,
            dir_map: &dir_map,
            max_steps: self.config.coder.iteration.max_steps_total.max(1),
            max_lines_per_hit: 60,
        });

        // Dispatch directly to the planner — bypass the routing layer
        // so this isn't subject to the user's chat default.
        if let Err(e) = self.agents.prompt(
            &planner_agent,
            prompt_text,
            None,
            Vec::new(),
        ) {
            self.transcript
                .push(Entry::Error(format!("planner unreachable: {e}")));
            return;
        }
        let _ = reviewer_label;
        let now = now_secs();
        let run_id = new_run_id(&utterance, now);
        self.coder_run = Some(CoderRun {
            rules: view.rules.clone(),
            child_env: view.ctx.child_env(),
            run_id,
            started_at: now,
            utterance,
            planner_agent,
            coder_agent: coder_role.agent.clone(),
            reviewer_agent: reviewer.agent.clone(),
            repo_root,
            test_command: test.command.clone(),
            test_label: test_label_for_run,
            plan: None,
            step_index: 0,
            touched_files: BTreeSet::new(),
            skipped_steps: BTreeSet::new(),
            retries_used: 0,
            phase: CoderRunPhase::Decomposing,
        });
    }

    /// Hook called from `drain_agent_events` when an agent finalizes.
    /// Routes Done events that belong to the coder run.
    fn try_finalize_coder(&mut self, agent: &str) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        match &run.phase {
            CoderRunPhase::Decomposing if run.planner_agent == agent => {
                self.handle_planner_done(agent);
            }
            CoderRunPhase::GeneratingStep
                if run.coder_agent.as_deref() == Some(agent) =>
            {
                self.handle_coder_step_done(agent);
            }
            CoderRunPhase::Reviewing
                if run.reviewer_agent.as_deref() == Some(agent) =>
            {
                self.handle_reviewer_done();
            }
            _ => {}
        }
    }

    fn handle_planner_done(&mut self, agent: &str) {
        let body = self.last_finalized_body(agent);
        let Some(body) = body else {
            return;
        };
        match extract_coder_plan(&body, agent) {
            Some(plan) => {
                self.render_coder_plan(&plan);
                self.transcript.push(Entry::System(
                    "  confirm | y=accept | n/q=abort".into(),
                ));
                if let Some(run) = self.coder_run.as_mut() {
                    run.plan = Some(plan);
                    run.phase = CoderRunPhase::AwaitingConfirm;
                }
                // Resume checkpoint #1: plan parsed. Even before the
                // user confirms we want this on disk — if kludge
                // crashes mid-y/n the user can come back and resume
                // (which restarts at step 0 of the saved plan).
                self.persist_in_flight();
            }
            None => {
                self.transcript.push(Entry::Error(
                    "could not parse <coder-plan> JSON | check the planner's response".into(),
                ));
                self.coder_run = None;
            }
        }
    }

    fn handle_coder_step_done(&mut self, agent: &str) {
        let body = self.last_finalized_body(agent);
        let Some(body) = body else {
            return;
        };
        let plan = extract_plan(&body, agent);
        let Some(plan) = plan else {
            self.transcript.push(Entry::Error(
                "coder agent returned no <plan> | skipping step".into(),
            ));
            self.advance_coder_run_step();
            return;
        };
        if plan.steps.is_empty() {
            self.transcript.push(Entry::System(
                "step plan empty | skipping".into(),
            ));
            self.advance_coder_run_step();
            return;
        }
        // Track files this step touches for the post-run lint pass.
        if let Some(run) = self.coder_run.as_mut() {
            for s in &plan.steps {
                if let Some(t) = s.target.as_ref() {
                    run.touched_files.insert(t.clone());
                }
            }
            run.phase = CoderRunPhase::ApplyingStep;
        }
        let agent_owned = agent.to_string();
        self.transcript.push(Entry::System(format!(
            "step plan | {} action(s) | launching apply",
            plan.steps.len(),
        )));
        self.start_apply_with_plan(plan, agent_owned, false);
    }

    fn last_finalized_body(&self, agent: &str) -> Option<String> {
        self.transcript.iter().rev().find_map(|e| match e {
            Entry::Assistant {
                agent: a,
                body,
                streaming: false,
                ..
            } if a == agent => Some(body.clone()),
            _ => None,
        })
    }

    fn start_apply_with_plan(&mut self, plan: Plan, agent: String, yolo: bool) {
        if plan.steps.is_empty() {
            self.transcript
                .push(Entry::Error("apply plan has no steps".into()));
            self.advance_coder_run_step();
            return;
        }
        self.transcript.push(Entry::System(format!(
            "apply > {} step(s) from {agent}{}",
            plan.steps.len(),
            if yolo { " | yolo" } else { "" }
        )));
        let child_env = self
            .coder_run
            .as_ref()
            .map(|r| r.child_env.clone())
            .unwrap_or_default();
        self.apply = Some(ApplyState {
            plan,
            agent,
            child_env,
            cursor: 0,
            yolo,
            phase: ApplyPhase::BeforeStep,
            summary: ApplySummary::default(),
        });
        self.advance_apply();
    }

    /// Called from `finish_apply` whenever an ApplyState completes
    /// (naturally or via abort). If a CoderRun is mid-flight, advance
    /// to the next step or finalise.
    fn advance_coder_after_apply(&mut self, aborted: bool) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        if !matches!(run.phase, CoderRunPhase::ApplyingStep) {
            return;
        }
        if aborted {
            self.transcript.push(Entry::Error(
                "coder run | aborted during apply".into(),
            ));
            if let Some(run) = self.coder_run.as_ref() {
                self.persist_run(run, "aborted-apply");
            }
            self.coder_run = None;
            return;
        }
        // After apply: optionally run the test command, then the
        // reviewer, then advance.
        if !run.test_command.is_empty() {
            self.start_coder_test();
        } else {
            self.after_test_pass();
        }
    }

    fn start_coder_test(&mut self) {
        let Some(run) = self.coder_run.as_mut() else {
            return;
        };
        let cmd = run.test_command.clone();
        let cwd = run.repo_root.clone();
        let mut test = session_command(&cmd, &cwd, &run.child_env);
        let (tx, rx) = std::sync::mpsc::channel::<TestMsg>();
        self.transcript
            .push(Entry::System(format!("test | running: $ {}", cmd.join(" "))));
        let rt = self.agents.rt().clone();
        rt.spawn(async move {
            let result = test.stdin(std::process::Stdio::null()).output().await;
            match result {
                Ok(out) => {
                    let _ = tx.send(TestMsg::Done {
                        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                        code: out.status.code().unwrap_or(-1),
                    });
                }
                Err(e) => {
                    let _ = tx.send(TestMsg::Error(e.to_string()));
                }
            }
        });
        run.phase = CoderRunPhase::Testing { rx };
    }

    fn drain_coder_test(&mut self) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        let CoderRunPhase::Testing { rx } = &run.phase else {
            return;
        };
        let msg = match rx.try_recv() {
            Ok(m) => m,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                TestMsg::Error("test runner channel closed".into())
            }
        };
        self.handle_test_result(msg);
    }

    fn handle_test_result(&mut self, msg: TestMsg) {
        match msg {
            TestMsg::Done {
                stdout,
                stderr,
                code,
            } => {
                let pass = code == 0;
                let label = if pass { "ok exit 0" } else { &format!("FAIL exit {code}") };
                self.transcript
                    .push(Entry::System(format!("test | {label}")));
                if pass {
                    self.after_test_pass();
                    return;
                }
                // Failure — stream the captured output so the user can read it.
                if !stdout.trim().is_empty() {
                    self.transcript
                        .push(Entry::System("test stdout:".into()));
                    for l in stdout.lines() {
                        self.transcript.push(Entry::System(format!("  {l}")));
                    }
                }
                if !stderr.trim().is_empty() {
                    self.transcript
                        .push(Entry::System("test stderr:".into()));
                    for l in stderr.lines() {
                        self.transcript.push(Entry::Error(format!("  {l}")));
                    }
                }
                self.maybe_retry_step(stdout, stderr, code);
            }
            TestMsg::Error(e) => {
                self.transcript
                    .push(Entry::Error(format!("test spawn failed: {e}")));
                // Treat as a soft failure that doesn't trigger retry.
                self.after_test_pass();
            }
        }
    }

    fn maybe_retry_step(&mut self, stdout: String, stderr: String, code: i32) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        let max_retries = self.config.coder.iteration.max_retries_per_step;
        let fail_open = self.config.coder.iteration.fail_open;
        let used = run.retries_used;
        if used >= max_retries {
            if fail_open {
                self.transcript.push(Entry::System(format!(
                    "retries | exhausted ({used}/{max_retries}) | fail_open=true | advancing"
                )));
                self.advance_coder_run_step();
            } else {
                self.transcript.push(Entry::Error(format!(
                    "retries | exhausted ({used}/{max_retries}) | fail_open=false | aborting run"
                )));
                self.coder_run = None;
            }
            return;
        }
        // Build the retry prompt and re-dispatch the coder agent.
        let Some(plan) = run.plan.clone() else {
            self.coder_run = None;
            return;
        };
        let Some(step) = plan.steps.get(run.step_index).cloned() else {
            self.coder_run = None;
            return;
        };
        let Some(coder_agent) = run.coder_agent.clone() else {
            self.coder_run = None;
            return;
        };
        let prompt_text = build_retry_prompt(&RetryPromptInputs {
            step: &step,
            step_index: run.step_index,
            total_steps: plan.steps.len(),
            utterance: &run.utterance,
            rules_block: &run.rules.system_prompt(),
            repo_root: &run.repo_root.display().to_string(),
            test_command: &run.test_command,
            exit_code: code,
            stdout: &stdout,
            stderr: &stderr,
            retries_used: used,
            max_retries,
        });
        self.transcript.push(Entry::System(format!(
            "retry | {}/{} | re-dispatching {coder_agent}",
            used + 1,
            max_retries
        )));
        if let Err(e) = self.agents.prompt(
            &coder_agent,
            prompt_text,
            None,
            Vec::new(),
        ) {
            self.transcript
                .push(Entry::Error(format!("coder unreachable: {e}")));
            self.coder_run = None;
            return;
        }
        if let Some(run) = self.coder_run.as_mut() {
            run.retries_used = used + 1;
            run.phase = CoderRunPhase::GeneratingStep;
        }
    }

    fn after_test_pass(&mut self) {
        let reviewer = self
            .coder_run
            .as_ref()
            .and_then(|r| r.reviewer_agent.clone());
        match reviewer {
            Some(name) => self.start_reviewer(name),
            None => self.advance_coder_run_step(),
        }
    }

    fn start_reviewer(&mut self, reviewer_agent: String) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        let Some(plan) = run.plan.clone() else {
            return;
        };
        let Some(step) = plan.steps.get(run.step_index).cloned() else {
            return;
        };
        if self.config.agent(&reviewer_agent).is_none() {
            self.transcript.push(Entry::System(format!(
                "reviewer | {reviewer_agent} not configured | skipping"
            )));
            self.advance_coder_run_step();
            return;
        }

        let mut touched: Vec<(String, String)> = Vec::new();
        for path in run.touched_files.iter() {
            let rel = path.display().to_string();
            let abs = if path.is_absolute() {
                path.clone()
            } else {
                run.repo_root.join(path)
            };
            if let Ok(c) = std::fs::read_to_string(&abs) {
                touched.push((rel, c));
            }
        }

        let prompt_text = build_review_prompt(&ReviewPromptInputs {
            step: &step,
            step_index: run.step_index,
            total_steps: plan.steps.len(),
            utterance: &run.utterance,
            rules_block: &run.rules.system_prompt(),
            repo_root: &run.repo_root.display().to_string(),
            touched_files: &touched,
            max_lines_per_file: 200,
        });

        self.transcript
            .push(Entry::System(format!("reviewer | {reviewer_agent}")));
        if let Err(e) = self.agents.prompt(
            &reviewer_agent,
            prompt_text,
            None,
            Vec::new(),
        ) {
            self.transcript
                .push(Entry::Error(format!("reviewer unreachable: {e}")));
            self.advance_coder_run_step();
            return;
        }
        if let Some(run) = self.coder_run.as_mut() {
            run.phase = CoderRunPhase::Reviewing;
        }
    }

    fn handle_reviewer_done(&mut self) {
        // Reviewer notes already streamed into the transcript; advance.
        self.transcript
            .push(Entry::System("reviewer | advisory only | advancing".into()));
        self.advance_coder_run_step();
    }

    fn advance_coder_run_step(&mut self) {
        if let Some(run) = self.coder_run.as_mut() {
            run.step_index += 1;
            run.retries_used = 0;
        }
        // start_coder_step walks past any user-skipped steps and
        // finalises the run when the cursor falls off the end.
        self.start_coder_step();
    }

    fn start_coder_step(&mut self) {
        // Walk past any pre-skipped steps before dispatching.
        loop {
            let Some(run) = self.coder_run.as_ref() else {
                return;
            };
            let Some(plan) = run.plan.as_ref() else {
                return;
            };
            let total = plan.steps.len();
            if run.step_index >= total {
                self.finalize_coder_run();
                return;
            }
            if !run.skipped_steps.contains(&(run.step_index + 1)) {
                break;
            }
            let idx = run.step_index;
            self.transcript.push(Entry::System(format!(
                "step {}/{} | skipped (user)",
                idx + 1,
                total
            )));
            if let Some(r) = self.coder_run.as_mut() {
                r.step_index += 1;
            }
        }
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        let Some(plan) = run.plan.as_ref() else {
            return;
        };
        let Some(step) = plan.steps.get(run.step_index).cloned() else {
            return;
        };
        if run.coder_agent.is_none() {
            self.transcript.push(Entry::Error(
                "no coder agent | set [coder.roles].coder".into(),
            ));
            self.coder_run = None;
            return;
        }

        let header = format!(
            "step {}/{} | [{}] {}",
            run.step_index + 1,
            plan.steps.len(),
            step.intent.label(),
            step.description
        );
        self.transcript.push(Entry::System(header));

        // The step's retrieval embeds — a model load or a network
        // round-trip — so it runs on a worker and `drain_step_retrieval`
        // dispatches the coder once the hits land.
        let step_top_k = self.config.coder.step_top_k.max(1);
        let query = build_step_query(&step);
        let rx = spawn_retrieval(
            self.index.clone(),
            query,
            step_top_k,
            self.config.coder.step_budget_tokens,
        );
        self.step_retrieval = Some(StepRetrieval {
            run_id: run.run_id.clone(),
            step_index: run.step_index,
            rx,
        });
    }

    /// Land a coder step's retrieval and dispatch the step. Dropped when
    /// the run was cancelled or moved on meanwhile.
    fn drain_step_retrieval(&mut self) {
        let Some(job) = self.step_retrieval.as_ref() else {
            return;
        };
        let retrieval = match job.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("retrieval task dropped".to_string())
            }
        };
        let Some(job) = self.step_retrieval.take() else {
            return;
        };
        let current = self
            .coder_run
            .as_ref()
            .is_some_and(|r| r.run_id == job.run_id && r.step_index == job.step_index);
        if current {
            self.dispatch_coder_step(retrieval);
        }
    }

    fn dispatch_coder_step(&mut self, retrieval: Result<Retrieved, String>) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        let Some(plan) = run.plan.as_ref() else {
            return;
        };
        let Some(step) = plan.steps.get(run.step_index).cloned() else {
            return;
        };
        let Some(coder_agent) = run.coder_agent.clone() else {
            return;
        };
        let utterance = run.utterance.clone();
        let repo_root = run.repo_root.clone();
        let total_steps = plan.steps.len();
        let step_index = run.step_index;
        let Retrieved { hits, context, .. } = match retrieval {
            Ok(r) => r,
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("step retrieval failed: {e}")));
                Retrieved {
                    hits: Vec::new(),
                    context: String::new(),
                    summary: String::new(),
                }
            }
        };
        let prompt_text = build_step_prompt(&StepPromptInputs {
            step: &step,
            step_index,
            total_steps,
            utterance: &utterance,
            rules_block: &self
                .coder_run
                .as_ref()
                .map(|r| r.rules.system_prompt())
                .unwrap_or_default(),
            repo_root: &repo_root.display().to_string(),
            hits: &hits,
            context: &context,
            max_lines_per_hit: 60,
        });

        if let Err(e) = self.agents.prompt(
            &coder_agent,
            prompt_text,
            None,
            Vec::new(),
        ) {
            self.transcript
                .push(Entry::Error(format!("coder unreachable: {e}")));
            self.coder_run = None;
            return;
        }
        if let Some(run) = self.coder_run.as_mut() {
            run.phase = CoderRunPhase::GeneratingStep;
        }
        // Resume checkpoint #2: just dispatched the coder agent for
        // this step. If kludge dies during generation / apply /
        // testing, `!resume <id>` jumps back here and re-issues the
        // prompt for `step_index`.
        self.persist_in_flight();
    }

    fn finalize_coder_run(&mut self) {
        let run = match self.coder_run.take() {
            Some(r) => r,
            None => return,
        };
        self.persist_run(&run, "completed");
        let total = run.plan.as_ref().map(|p| p.steps.len()).unwrap_or(0);
        self.transcript.push(Entry::System(format!(
            "coder run | complete | {total} step(s) | {} file(s) touched",
            run.touched_files.len(),
        )));

        // Native-lint pass over every file the run touched.
        if !run.touched_files.is_empty() && !run.rules.lints.is_empty() {
            let mut total_findings = 0usize;
            for path in &run.touched_files {
                let abs = if path.is_absolute() {
                    path.clone()
                } else {
                    run.repo_root.join(path)
                };
                let Ok(content) = std::fs::read_to_string(&abs) else {
                    continue;
                };
                let rel = path.display().to_string();
                let findings = run.rules.lint_file(&rel, &content);
                if findings.is_empty() {
                    continue;
                }
                self.transcript.push(Entry::System(format!(
                    "lint | {} | {} finding(s)",
                    rel,
                    findings.len()
                )));
                for f in findings {
                    let line = format!(
                        "  {} [{}] :{} - {}",
                        f.severity.label(),
                        f.rule,
                        f.line,
                        f.message
                    );
                    match f.severity {
                        Severity::Block => self.transcript.push(Entry::Error(line)),
                        _ => self.transcript.push(Entry::System(line)),
                    }
                    total_findings += 1;
                }
            }
            if total_findings == 0 {
                self.transcript
                    .push(Entry::System("native lint | no findings".into()));
            }
        }
        self.transcript.push(Entry::System(format!(
            "  test cmd was: {}",
            run.test_label
        )));
    }

    fn cmd_skip(&mut self, rest: &[&str]) {
        let Some(run) = self.coder_run.as_ref() else {
            self.transcript.push(Entry::Error(
                "no coder run | use `!agent <utterance>` first".into(),
            ));
            return;
        };
        if !matches!(run.phase, CoderRunPhase::AwaitingConfirm) {
            self.transcript.push(Entry::Error(
                "!skip only works while a plan is awaiting confirm".into(),
            ));
            return;
        }
        if rest.is_empty() {
            let listing = self
                .coder_run
                .as_ref()
                .map(|r| {
                    if r.skipped_steps.is_empty() {
                        "no steps skipped".to_string()
                    } else {
                        let v: Vec<String> = r
                            .skipped_steps
                            .iter()
                            .map(|n| n.to_string())
                            .collect();
                        format!("skipped: {}", v.join(", "))
                    }
                })
                .unwrap_or_default();
            self.transcript.push(Entry::System(listing));
            return;
        }
        let total = run
            .plan
            .as_ref()
            .map(|p| p.steps.len())
            .unwrap_or(0);
        let mut added: Vec<usize> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for r in rest {
            match r.parse::<usize>() {
                Ok(n) if n >= 1 && n <= total => added.push(n),
                _ => errors.push((*r).to_string()),
            }
        }
        if let Some(run) = self.coder_run.as_mut() {
            for n in &added {
                run.skipped_steps.insert(*n);
            }
        }
        if !added.is_empty() {
            let v: Vec<String> = added.iter().map(|n| n.to_string()).collect();
            self.transcript
                .push(Entry::System(format!("skipped: {}", v.join(", "))));
        }
        if !errors.is_empty() {
            self.transcript.push(Entry::Error(format!(
                "ignored (out of range or non-numeric): {}",
                errors.join(", ")
            )));
        }
        // Re-render the plan summary so the user can see what's left.
        if let Some(plan) = self.coder_run.as_ref().and_then(|r| r.plan.clone()) {
            self.render_coder_plan(&plan);
        }
    }

    fn cmd_unskip(&mut self, rest: &[&str]) {
        let Some(run) = self.coder_run.as_ref() else {
            self.transcript.push(Entry::Error(
                "no coder run".into(),
            ));
            return;
        };
        if !matches!(run.phase, CoderRunPhase::AwaitingConfirm) {
            self.transcript.push(Entry::Error(
                "!unskip only works while a plan is awaiting confirm".into(),
            ));
            return;
        }
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !unskip <step#> [step#...] | !unskip all".into()));
            return;
        }
        if rest.first() == Some(&"all") {
            if let Some(run) = self.coder_run.as_mut() {
                run.skipped_steps.clear();
            }
            self.transcript
                .push(Entry::System("skipped: (cleared)".into()));
            return;
        }
        let mut removed: Vec<usize> = Vec::new();
        for r in rest {
            if let Ok(n) = r.parse::<usize>() {
                if let Some(run) = self.coder_run.as_mut()
                    && run.skipped_steps.remove(&n)
                {
                    removed.push(n);
                }
            }
        }
        if !removed.is_empty() {
            let v: Vec<String> = removed.iter().map(|n| n.to_string()).collect();
            self.transcript
                .push(Entry::System(format!("unskipped: {}", v.join(", "))));
        }
    }

    fn render_coder_plan(&mut self, plan: &CoderPlan) {
        let skipped: BTreeSet<usize> = self
            .coder_run
            .as_ref()
            .map(|r| r.skipped_steps.clone())
            .unwrap_or_default();
        let summary = if plan.summary.is_empty() {
            "(no summary)"
        } else {
            plan.summary.as_str()
        };
        let runnable = plan.steps.len() - skipped.len();
        let dag = kludge_agents::coder::step_dag::analyze(plan);
        let parallel_note = if dag.parallel_group_count() > 0 {
            format!(
                " | {} group(s), max {} parallel",
                dag.groups.len(),
                dag.max_group_size()
            )
        } else {
            String::new()
        };
        self.transcript.push(Entry::System(format!(
            "plan > {} | {} step(s) | {} runnable | conf {:.2}{}",
            summary,
            plan.steps.len(),
            runnable,
            plan.confidence,
            parallel_note,
        )));
        for (i, step) in plan.steps.iter().enumerate() {
            let n = i + 1;
            let targets = if step.target_files.is_empty() {
                "-".to_string()
            } else {
                step.target_files
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let prefix = if skipped.contains(&n) {
                "  - [skipped]"
            } else {
                "  "
            };
            // Only surface a group tag when there's actual
            // parallelism — single-step groups would just be noise.
            let group_tag = match dag.group_of(i) {
                Some(g) if dag.parallel_group_count() > 0 => format!(" [g{}]", g + 1),
                _ => String::new(),
            };
            self.transcript.push(Entry::System(format!(
                "{prefix}{:>2}.{group_tag} [{}] {} - {}",
                n,
                step.intent.label(),
                targets,
                step.description
            )));
            for h in &step.hints {
                self.transcript
                    .push(Entry::System(format!("       hint: {h}")));
            }
        }
        if !skipped.is_empty() {
            self.transcript.push(Entry::System(
                "  ! skip / !unskip <n> [n...] | !unskip all".into(),
            ));
        }
    }

    fn coder_choice(&mut self, choice: CoderChoice) {
        let Some(run) = self.coder_run.as_ref() else {
            return;
        };
        if !matches!(run.phase, CoderRunPhase::AwaitingConfirm) {
            return;
        }
        match choice {
            CoderChoice::No => {
                self.transcript
                    .push(Entry::System("coder run | aborted".into()));
                if let Some(run) = self.coder_run.as_ref() {
                    self.persist_run(run, "aborted-confirm");
                }
                self.coder_run = None;
            }
            CoderChoice::Yes => {
                let count = run
                    .plan
                    .as_ref()
                    .map(|p| p.steps.len())
                    .unwrap_or(0);
                if count == 0 {
                    self.transcript.push(Entry::System(
                        "coder run | plan empty | nothing to do".into(),
                    ));
                    self.coder_run = None;
                    return;
                }
                if run.coder_agent.is_none() {
                    self.transcript.push(Entry::Error(
                        "no coder agent | set [coder.roles].coder | aborting".into(),
                    ));
                    self.coder_run = None;
                    return;
                }
                self.transcript.push(Entry::System(format!(
                    "coder run | accepted | executing {count} step(s)"
                )));
                if let Some(run) = self.coder_run.as_mut() {
                    run.step_index = 0;
                }
                self.start_coder_step();
            }
        }
    }

    fn cmd_rules(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.first() == Some(&"reload") {
            let warnings = view.reload_rules(self.hub.user_rules().as_ref());
            for w in &warnings {
                self.transcript.push(Entry::Error(format!("rules: {w}")));
            }
        }
        if view.rules.sources.is_empty() {
            self.transcript.push(Entry::System(
                "no rules loaded | `kludge config edit rules` or <repo>/.kludge/rules.toml".into(),
            ));
            return;
        }
        for p in &view.rules.sources {
            self.transcript.push(Entry::System(format!("source: {p}")));
        }
        self.transcript.push(Entry::System(format!(
            "{} text rule(s) across {} section(s); {} lint(s)",
            view.rules.rule_count(),
            view.rules.sections.len(),
            view.rules.lints.len(),
        )));
        for (section, items) in &view.rules.sections {
            self.transcript
                .push(Entry::System(format!("  [{}] | {} entry(ies)", section, items.len())));
        }
        for lint in &view.rules.lints {
            self.transcript.push(Entry::System(format!(
                "  lint {} ({})",
                lint.name,
                lint.severity.label(),
            )));
        }
    }

    fn cmd_lint(&mut self, rest: &[&str], view: &ChatView) {
        if view.rules.lints.is_empty() {
            self.transcript.push(Entry::System(
                "no lints loaded | add [[lints]] to rules.toml".into(),
            ));
            return;
        }
        let cwd = view.ctx.cwd_buf();
        let raw = if rest.is_empty() {
            String::new()
        } else {
            rest.join(" ")
        };
        let target_path: PathBuf = if raw.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !lint <path>".into()));
            return;
        } else {
            let p = PathBuf::from(&raw);
            if p.is_absolute() { p } else { cwd.join(&p) }
        };
        let content = match std::fs::read_to_string(&target_path) {
            Ok(c) => c,
            Err(e) => {
                self.transcript
                    .push(Entry::Error(format!("read failed: {e}")));
                return;
            }
        };
        let rel = target_path
            .strip_prefix(&cwd)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| target_path.display().to_string());
        let findings = view.rules.lint_file(&rel, &content);
        if findings.is_empty() {
            self.transcript
                .push(Entry::System(format!("no findings | {}", rel)));
            return;
        }
        self.transcript.push(Entry::System(format!(
            "{} finding(s) | {}",
            findings.len(),
            rel
        )));
        for f in findings {
            let line = format!(
                "  {} [{}] {}:{} - {}",
                f.severity.label(),
                f.rule,
                f.path,
                f.line,
                f.message
            );
            match f.severity {
                Severity::Block => self.transcript.push(Entry::Error(line)),
                _ => self.transcript.push(Entry::System(line)),
            }
        }
    }

    fn cmd_clear(&mut self) {
        self.transcript.clear();
        self.transcript
            .push(Entry::System("transcript cleared".into()));
    }

    fn cmd_cancel(&mut self) {
        let live: Vec<String> = self.agents.live_session_names();
        if live.is_empty() {
            self.transcript
                .push(Entry::System("no live sessions to cancel".into()));
            return;
        }
        for name in &live {
            self.agents.cancel(name);
            self.muted.insert(name.clone());
        }
        self.transcript
            .push(Entry::System(format!("cancel sent -> {}", live.join(", "))));
    }

    fn cmd_transcripts(&mut self) {
        let names: Vec<String> = self
            .kv
            .iter_keys(TREE_TRANSCRIPTS, 0, usize::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(|k| String::from_utf8_lossy(&k).into_owned())
            .collect();
        if names.is_empty() {
            self.transcript
                .push(Entry::System("no saved transcripts".into()));
            return;
        }
        self.transcript.push(Entry::System(format!(
            "{} saved transcript(s):",
            names.len()
        )));
        for n in names {
            self.transcript.push(Entry::System(format!("  - {n}")));
        }
    }

    fn cmd_strategy(&mut self, rest: &[&str], view: &mut ChatView) {
        let Some(&target) = rest.first() else {
            let cur = match view.strategy_override {
                Some(s) => format!("override: {}", s.label()),
                None => format!("config: {}", self.config.chat.broadcast_strategy),
            };
            self.transcript
                .push(Entry::System(format!("broadcast strategy ({cur})")));
            return;
        };
        if target == "auto" {
            view.strategy_override = None;
            self.transcript.push(Entry::System(
                "broadcast strategy: auto (use config)".into(),
            ));
            return;
        }
        match BroadcastStrategy::parse(target) {
            Some(s) => {
                view.strategy_override = Some(s);
                self.transcript.push(Entry::System(format!(
                    "broadcast strategy override: {}",
                    s.label()
                )));
            }
            None => self.transcript.push(Entry::Error(format!(
                "unknown strategy: {target} - expected first-good | vote | none | auto"
            ))),
        }
    }

    fn cmd_apply(&mut self, rest: &[&str], view: &ChatView) {
        if self.apply.is_some() {
            self.transcript
                .push(Entry::Error("apply already in progress".into()));
            return;
        }
        let yolo = rest.iter().any(|s| *s == "--yolo" || *s == "-y");
        let Some((agent, plan)) = self
            .transcript
            .iter()
            .rev()
            .find_map(|e| match e {
                Entry::Assistant {
                    agent,
                    plan: Some(p),
                    streaming: false,
                    broadcast_role,
                    ..
                } if !matches!(broadcast_role, Some(BroadcastRole::Loser)) => {
                    Some((agent.clone(), p.clone()))
                }
                _ => None,
            })
        else {
            self.transcript
                .push(Entry::Error("no plan to apply yet".into()));
            return;
        };

        if plan.steps.is_empty() {
            self.transcript
                .push(Entry::Error("plan has no steps".into()));
            return;
        }

        self.transcript.push(Entry::System(format!(
            "apply > {} step(s) from {agent}{}",
            plan.steps.len(),
            if yolo { " | yolo" } else { "" }
        )));

        self.apply = Some(ApplyState {
            plan,
            agent,
            child_env: view.ctx.child_env(),
            cursor: 0,
            yolo,
            phase: ApplyPhase::BeforeStep,
            summary: ApplySummary::default(),
        });
        self.advance_apply();
    }

    /// Drive the apply state machine forward as far as it will go without
    /// blocking on user input or async results.
    fn advance_apply(&mut self) {
        loop {
            let Some(state) = self.apply.as_mut() else {
                return;
            };
            match &state.phase {
                ApplyPhase::BeforeStep => {
                    if state.cursor >= state.plan.steps.len() {
                        self.finish_apply(false);
                        return;
                    }
                    let preview_lines =
                        step_preview_lines(state.cursor, &state.plan.steps[state.cursor]);
                    for l in preview_lines {
                        self.transcript.push(Entry::System(l));
                    }
                    if state.yolo {
                        self.execute_current_step();
                    } else {
                        state.phase = ApplyPhase::AwaitConfirm;
                        self.transcript.push(Entry::System(
                            "  -> confirm: y=run | n=skip | a=yolo | q=abort".into(),
                        ));
                        return;
                    }
                }
                ApplyPhase::AwaitConfirm => return,
                ApplyPhase::Running { .. } => return,
            }
        }
    }

    fn apply_choice(&mut self, choice: ApplyChoice) {
        let Some(state) = self.apply.as_mut() else {
            return;
        };
        match (&state.phase, choice) {
            (ApplyPhase::AwaitConfirm, ApplyChoice::Yes) => {
                self.execute_current_step();
                self.advance_apply();
            }
            (ApplyPhase::AwaitConfirm, ApplyChoice::Yolo) => {
                state.yolo = true;
                self.execute_current_step();
                self.advance_apply();
            }
            (ApplyPhase::AwaitConfirm, ApplyChoice::No) => {
                state.summary.skipped += 1;
                self.transcript
                    .push(Entry::System("  - skipped".into()));
                state.cursor += 1;
                state.phase = ApplyPhase::BeforeStep;
                self.advance_apply();
            }
            (_, ApplyChoice::Quit) => {
                self.finish_apply(true);
            }
            _ => {}
        }
    }

    fn execute_current_step(&mut self) {
        let Some(state) = self.apply.as_mut() else {
            return;
        };
        let cursor = state.cursor;
        let Some(step) = state.plan.steps.get(cursor).cloned() else {
            state.phase = ApplyPhase::BeforeStep;
            return;
        };

        use kludge_agents::plan::StepKind;
        match step.kind {
            StepKind::Run | StepKind::Test => {
                let Some(cmd) = step.command.as_ref() else {
                    self.transcript.push(Entry::Error(
                        "  - run step has no `command` field".into(),
                    ));
                    state.summary.failed += 1;
                    state.cursor += 1;
                    state.phase = ApplyPhase::BeforeStep;
                    return;
                };
                let cmd = cmd.clone();
                let mut sh = session_sh(&cmd, None, &state.child_env);
                let (tx, rx) = std::sync::mpsc::channel::<ApplyMsg>();
                self.transcript
                    .push(Entry::System(format!("  - running: $ {cmd}")));
                let rt = self.agents.rt().clone();
                rt.spawn(async move {
                    match sh.output().await {
                        Ok(out) => {
                            let _ = tx.send(ApplyMsg::RunDone {
                                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                                code: out.status.code().unwrap_or(-1),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(ApplyMsg::RunError(e.to_string()));
                        }
                    }
                });
                state.phase = ApplyPhase::Running { rx };
            }
            StepKind::Edit => {
                let Some(target) = step.target.as_ref() else {
                    self.transcript.push(Entry::Error(
                        "  - edit step has no `target` field".into(),
                    ));
                    state.summary.failed += 1;
                    state.cursor += 1;
                    state.phase = ApplyPhase::BeforeStep;
                    return;
                };
                let Some(content) = step.content.as_ref() else {
                    self.transcript.push(Entry::Error(
                        "  - edit step has no `content` field".into(),
                    ));
                    state.summary.failed += 1;
                    state.cursor += 1;
                    state.phase = ApplyPhase::BeforeStep;
                    return;
                };
                let path = target.clone();
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&path, content) {
                    Ok(()) => {
                        state.summary.executed += 1;
                        self.transcript.push(Entry::System(format!(
                            "  - wrote {} bytes -> {}",
                            content.len(),
                            path.display()
                        )));
                    }
                    Err(e) => {
                        state.summary.failed += 1;
                        self.transcript
                            .push(Entry::Error(format!("  - write failed: {e}")));
                    }
                }
                state.cursor += 1;
                state.phase = ApplyPhase::BeforeStep;
            }
            StepKind::Read => {
                let target = step
                    .target
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(no target)".into());
                self.transcript
                    .push(Entry::System(format!("  - noted read: {target}")));
                state.summary.executed += 1;
                state.cursor += 1;
                state.phase = ApplyPhase::BeforeStep;
            }
            StepKind::Question => {
                self.transcript.push(Entry::System(format!(
                    "  - question: {}",
                    step.description
                )));
                state.summary.executed += 1;
                state.cursor += 1;
                state.phase = ApplyPhase::BeforeStep;
            }
            StepKind::Other => {
                self.transcript.push(Entry::System(
                    "  - skipped (kind=other; nothing to execute)".into(),
                ));
                state.summary.skipped += 1;
                state.cursor += 1;
                state.phase = ApplyPhase::BeforeStep;
            }
        }
    }

    fn drain_apply(&mut self) {
        let Some(state) = self.apply.as_mut() else {
            return;
        };
        let ApplyPhase::Running { rx } = &state.phase else {
            return;
        };
        let msg = match rx.try_recv() {
            Ok(msg) => msg,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                ApplyMsg::RunError("agent runtime disconnected".into())
            }
        };
        match msg {
            ApplyMsg::RunDone {
                stdout,
                stderr,
                code,
            } => {
                let success = code == 0;
                if success {
                    state.summary.executed += 1;
                } else {
                    state.summary.failed += 1;
                }
                self.transcript.push(Entry::System(format!(
                    "  - exit {code}{}",
                    if success { " ok" } else { " FAIL" }
                )));
                if !stdout.trim().is_empty() {
                    for l in stdout.lines() {
                        self.transcript.push(Entry::System(format!("    {l}")));
                    }
                }
                if !stderr.trim().is_empty() {
                    for l in stderr.lines() {
                        self.transcript.push(Entry::Error(format!("    {l}")));
                    }
                }
            }
            ApplyMsg::RunError(e) => {
                state.summary.failed += 1;
                self.transcript
                    .push(Entry::Error(format!("  - spawn failed: {e}")));
            }
        }
        state.cursor += 1;
        state.phase = ApplyPhase::BeforeStep;
        self.advance_apply();
    }

    fn finish_apply(&mut self, aborted: bool) {
        if let Some(state) = self.apply.take() {
            let s = state.summary;
            let verb = if aborted {
                "apply aborted"
            } else {
                "apply complete"
            };
            self.transcript.push(Entry::System(format!(
                "{verb} > {} ok | {} skipped | {} failed",
                s.executed, s.skipped, s.failed
            )));
        }
        self.advance_coder_after_apply(aborted);
    }

    fn cmd_help(&mut self) {
        let lines = [
            "!help                show this list",
            "!agents              list configured agents and session state",
            "!route <name|auto>   pin (or unpin) routing",
            "!broadcast           toggle one-shot fan-out for the next prompt",
            "!attach <path>       queue a file attachment for the next turn",
            "!detach              clear queued attachments",
            "@                    open the @-picker (chat input must be empty)",
            "  @p                 ┗━ attach a system / process snapshot",
            "  @x                 ┗━ clear queued attachments",
            "  @@                 ┗━ toggle sticky mode (attachments survive across turns)",
            "  @?                 ┗━ show picker help",
            "!ctx                 dump the active tab's ChatContext",
            "!reload              re-read the config documents",
            "!reset [all]         tear down current (or every) session",
            "!apply [--yolo]      execute the most recent plan (y/n per step unless --yolo)",
            "!strategy <name>     first-good | vote | none | auto (broadcast merge)",
            "!file <path[:s[-e]]> read a file (or line range) into next-turn context",
            "!grep <pattern>      run rg/grep across cwd; output queued as attachment",
            "!sh <cmd>            run `sh -c <cmd>`; output queued as attachment",
            "!save <name>         save current transcript to chat/transcripts in the store",
            "!load <name>         append a saved transcript into the current pane",
            "!transcripts         list saved transcripts",
            "!cancel              send session/cancel to every live agent session",
            "!clear               clear the chat transcript (sessions stay live)",
            "!index [path|--all] [--reset]  index a root (--all: every indexed + [coder.index] roots)",
            "!search <query>      hybrid search the index (vectors, full text, symbol names)",
            "!design <question>   the code graph around it, cut cheapest-first to [chat] design_budget_tokens;",
            "                     the counts first, y sends (design context), then y saves a decision note",
            "!why <sym|path> [--explain]  decisions, notes, uses, commits (repo:path#qualname picks one)",
            "!tree                show the directory map captured by the last !index",
            "!rules [reload]      list (or reload) merged rules + lint count",
            "!lint <path>         run native lints over a single file",
            "!agent [--dry] <utt> coder loop: plan -> per-step generate -> !apply-style confirm + run",
            "!skip [n...] / !unskip [n... | all]   mark / unmark steps from the pending plan",
            "!usage / !cost       per-agent token totals (session)",
            "!runs                list persisted coder runs (newest first)",
            "!run <id>            dump one persisted run in full",
            "!resume [id]         resume an in-flight coder run (default: newest)",
            "!plan-deps           dump the current plan's step-dependency groups",
            "!ship <path...>|--modified|--staged|--since <ref>|--last <N> [--commit|--pr]",
            "                     test+format pass; explicit paths or git-range batch (cap 20)",
            "!norag <prompt>      one-shot: skip RAG augmentation for this turn",
            "scroll: Up/Down line | PgUp/PgDn page | Home top | End follow",
        ];
        for l in lines {
            self.transcript.push(Entry::System(l.into()));
        }
    }

    /// Persist a coder run to `coder/runs` (keyed by `run_id`)
    /// with the given user-visible `status`. Pure save — does NOT
    /// touch `self.coder_run`. Best-effort: serialization or
    /// storage errors are silent.
    fn persist_run(&self, run: &CoderRun, status: &str) {
        let plan_summary = run
            .plan
            .as_ref()
            .map(|p| p.summary.clone())
            .unwrap_or_default();
        let steps: Vec<String> = run
            .plan
            .as_ref()
            .map(|p| {
                p.steps
                    .iter()
                    .map(|s| s.description.clone())
                    .collect()
            })
            .unwrap_or_default();
        let touched_files: Vec<String> = run
            .touched_files
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let skipped: Vec<usize> = run.skipped_steps.iter().copied().collect();
        let in_flight = status == RUN_STATUS_IN_FLIGHT;
        let record = PersistedRun {
            run_id: run.run_id.clone(),
            utterance: run.utterance.clone(),
            status: status.to_string(),
            started_at: run.started_at,
            completed_at: now_secs(),
            planner_agent: run.planner_agent.clone(),
            coder_agent: run.coder_agent.clone(),
            reviewer_agent: run.reviewer_agent.clone(),
            repo_root: run.repo_root.display().to_string(),
            plan_summary,
            steps,
            touched_files,
            skipped_steps: skipped.clone(),
            retries_used: run.retries_used,
            // Resume payload — kept only on in-flight checkpoints.
            // Terminal records strip them to keep the row small.
            plan_full: in_flight.then(|| run.plan.clone()).flatten(),
            current_phase: in_flight.then(|| run.phase.resumable_label().to_string()),
            step_index: if in_flight { run.step_index } else { 0 },
            test_command: if in_flight { run.test_command.clone() } else { Vec::new() },
            test_label: if in_flight { run.test_label.clone() } else { String::new() },
            skipped_step_ids: if in_flight { skipped } else { Vec::new() },
        };
        if let Ok(bytes) = serde_json::to_vec(&record) {
            let _ = self.kv.put(RUNS_TREE, run.run_id.as_bytes(), &bytes);
        }
    }

    /// Snapshot the current `coder_run` to disk as an in-flight
    /// record. Called at every resume-safe checkpoint: after the plan
    /// is parsed, and just before each step's coder-agent dispatch.
    /// No-op when no run is active or the run lacks a plan.
    fn persist_in_flight(&self) {
        let Some(run) = self.coder_run.as_ref() else { return };
        if run.plan.is_none() {
            return;
        }
        self.persist_run(run, RUN_STATUS_IN_FLIGHT);
    }

    /// `!runs` — list persisted coder runs, newest first.
    fn cmd_runs(&mut self) {
        let entries = self.kv.iter(RUNS_TREE, 0, 512).unwrap_or_default();
        if entries.is_empty() {
            self.transcript
                .push(Entry::System("no coder runs recorded yet".into()));
            return;
        }
        let mut runs: Vec<PersistedRun> = entries
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice::<PersistedRun>(&v).ok())
            .collect();
        runs.sort_by(|a, b| b.completed_at.cmp(&a.completed_at));
        for r in runs.iter().take(20) {
            let utt: String = r.utterance.chars().take(60).collect();
            self.transcript.push(Entry::System(format!(
                "  {}  {:>9}  {:<8}  {}",
                r.run_id,
                shorten_status(&r.status),
                fmt_ts(r.completed_at),
                utt,
            )));
        }
        if runs.len() > 20 {
            self.transcript.push(Entry::System(format!(
                "  ... {} more",
                runs.len() - 20
            )));
        }
    }

    /// `!run <id>` — dump one persisted run in full.
    fn cmd_run(&mut self, rest: &[&str]) {
        let Some(id) = rest.first() else {
            self.transcript
                .push(Entry::Error("usage: !run <id> (see !runs)".into()));
            return;
        };
        let bytes = match self.kv.get(RUNS_TREE, id.as_bytes()) {
            Ok(Some(b)) => b,
            _ => {
                // Try prefix lookup so the user can paste the first few hex chars.
                let entries = self.kv.iter(RUNS_TREE, 0, 512).unwrap_or_default();
                let hit = entries
                    .into_iter()
                    .find(|(k, _)| {
                        std::str::from_utf8(k)
                            .map(|s| s.starts_with(id))
                            .unwrap_or(false)
                    });
                match hit {
                    Some((_, v)) => v,
                    None => {
                        self.transcript.push(Entry::Error(format!(
                            "no run matching `{id}`"
                        )));
                        return;
                    }
                }
            }
        };
        let Ok(r) = serde_json::from_slice::<PersistedRun>(&bytes) else {
            self.transcript
                .push(Entry::Error(format!("run `{id}`: corrupt payload")));
            return;
        };
        self.transcript.push(Entry::System(format!(
            "run {}  | status: {}  | {} -> {}",
            r.run_id,
            r.status,
            fmt_ts(r.started_at),
            fmt_ts(r.completed_at),
        )));
        self.transcript
            .push(Entry::System(format!("  utterance: {}", r.utterance)));
        self.transcript
            .push(Entry::System(format!("  repo:      {}", r.repo_root)));
        self.transcript.push(Entry::System(format!(
            "  agents:    planner={} | coder={} | reviewer={}",
            r.planner_agent,
            r.coder_agent.as_deref().unwrap_or("-"),
            r.reviewer_agent.as_deref().unwrap_or("-"),
        )));
        if !r.plan_summary.is_empty() {
            self.transcript
                .push(Entry::System(format!("  plan:      {}", r.plan_summary)));
        }
        for (i, step) in r.steps.iter().enumerate() {
            let marker = if r.skipped_steps.contains(&i) {
                "skipped"
            } else {
                "       "
            };
            self.transcript
                .push(Entry::System(format!("    [{i:>2} {marker}] {step}")));
        }
        if !r.touched_files.is_empty() {
            self.transcript.push(Entry::System(format!(
                "  files:     {}",
                r.touched_files.join(", ")
            )));
        }
        if r.retries_used > 0 {
            self.transcript
                .push(Entry::System(format!("  retries:   {}", r.retries_used)));
        }
    }

    /// `!resume [id]` — pick up a coder run that was checkpointed
    /// before kludge exited. With no id, picks the newest in-flight
    /// record; with an id (full or prefix), looks that one up. Bails
    /// out if the record is terminal (`completed` / `aborted` / …)
    /// or has no plan to resume from. Re-dispatches the coder agent
    /// for the saved `step_index`; downstream steps then proceed
    /// as if no restart happened.
    fn cmd_resume(&mut self, rest: &[&str], view: &ChatView) {
        if self.coder_run.is_some() {
            self.transcript.push(Entry::Error(
                "a coder run is already in progress | abort it first (n/q at confirm)".into(),
            ));
            return;
        }
        let record = match rest.first() {
            Some(id) => self.load_persisted_run(id),
            None => self.find_latest_in_flight_run(),
        };
        let Some(record) = record else {
            let msg = match rest.first() {
                Some(id) => format!("no run matching `{id}`"),
                None => "no in-flight coder runs to resume (see !runs)".into(),
            };
            self.transcript.push(Entry::Error(msg));
            return;
        };
        if record.status != RUN_STATUS_IN_FLIGHT {
            self.transcript.push(Entry::Error(format!(
                "run {} is terminal (status: {}) | nothing to resume",
                record.run_id, record.status
            )));
            return;
        }
        let Some(plan) = record.plan_full.clone() else {
            self.transcript.push(Entry::Error(format!(
                "run {} has no saved plan (pre-12/2 record) | cannot resume",
                record.run_id
            )));
            return;
        };
        let total = plan.steps.len();
        let resume_step = record.step_index.min(total.saturating_sub(1));
        self.transcript.push(Entry::System(format!(
            "resuming run {} | step {}/{} | phase: {}",
            record.run_id,
            resume_step + 1,
            total,
            record.current_phase.as_deref().unwrap_or("generating_step"),
        )));
        self.coder_run = Some(CoderRun {
            rules: view.rules.clone(),
            child_env: view.ctx.child_env(),
            run_id: record.run_id.clone(),
            started_at: record.started_at,
            utterance: record.utterance.clone(),
            planner_agent: record.planner_agent.clone(),
            coder_agent: record.coder_agent.clone(),
            reviewer_agent: record.reviewer_agent.clone(),
            repo_root: PathBuf::from(&record.repo_root),
            test_command: record.test_command.clone(),
            test_label: if record.test_label.is_empty() {
                "(none)".into()
            } else {
                record.test_label.clone()
            },
            plan: Some(plan),
            step_index: resume_step,
            touched_files: record
                .touched_files
                .iter()
                .map(PathBuf::from)
                .collect(),
            skipped_steps: record.skipped_step_ids.iter().copied().collect(),
            retries_used: record.retries_used,
            phase: CoderRunPhase::GeneratingStep,
        });
        // Dispatch the coder agent at the saved `step_index` without
        // advancing it. `start_coder_step` walks past pre-skipped
        // steps and re-issues the prompt; the persist-after-dispatch
        // line inside it writes a fresh in-flight checkpoint.
        self.start_coder_step();
    }

    /// `!plan-deps` — dump the dependency-group breakdown for the
    /// current run's plan. Useful for inspecting where future
    /// concurrent execution could overlap steps. No-op when no
    /// run / plan is active.
    fn cmd_plan_deps(&mut self) {
        let plan = match self.coder_run.as_ref().and_then(|r| r.plan.clone()) {
            Some(p) => p,
            None => {
                self.transcript.push(Entry::Error(
                    "no active plan | run !agent <utterance> first".into(),
                ));
                return;
            }
        };
        let dag = kludge_agents::coder::step_dag::analyze(&plan);
        if dag.groups.is_empty() {
            self.transcript
                .push(Entry::System("plan-deps | (empty plan)".into()));
            return;
        }
        self.transcript.push(Entry::System(format!(
            "plan-deps | {} group(s) | max parallel: {}",
            dag.groups.len(),
            dag.max_group_size(),
        )));
        for (gi, g) in dag.groups.iter().enumerate() {
            let label = if g.members.len() > 1 {
                format!("group {} (parallel-eligible)", gi + 1)
            } else {
                format!("group {}", gi + 1)
            };
            self.transcript.push(Entry::System(format!("  {label}:")));
            for &member in &g.members {
                let step = match plan.steps.get(member) {
                    Some(s) => s,
                    None => continue,
                };
                let targets = if step.target_files.is_empty() {
                    "-".to_string()
                } else {
                    step.target_files
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                self.transcript.push(Entry::System(format!(
                    "    step {:>2} [{}] {} - {}",
                    member + 1,
                    step.intent.label(),
                    targets,
                    step.description,
                )));
            }
        }
        if dag.parallel_group_count() == 0 {
            self.transcript.push(Entry::System(
                "  no parallelism available | every step depends on its predecessor".into(),
            ));
        } else {
            self.transcript.push(Entry::System(
                "  note: dispatch still runs serially today | groups are the planned parallelism unit"
                    .into(),
            ));
        }
    }

    fn load_persisted_run(&self, id: &str) -> Option<PersistedRun> {
        let exact = self
            .kv
            .get(RUNS_TREE, id.as_bytes())
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<PersistedRun>(&b).ok());
        if exact.is_some() {
            return exact;
        }
        // Prefix lookup so the user can paste the first few hex chars.
        let entries = self.kv.iter(RUNS_TREE, 0, 512).ok()?;
        entries.into_iter().find_map(|(k, v)| {
            let key = std::str::from_utf8(&k).ok()?;
            key.starts_with(id)
                .then(|| serde_json::from_slice::<PersistedRun>(&v).ok())
                .flatten()
        })
    }

    fn find_latest_in_flight_run(&self) -> Option<PersistedRun> {
        let entries = self.kv.iter(RUNS_TREE, 0, 512).ok()?;
        let mut in_flight: Vec<PersistedRun> = entries
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice::<PersistedRun>(&v).ok())
            .filter(|r| r.status == RUN_STATUS_IN_FLIGHT)
            .collect();
        in_flight.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        in_flight.into_iter().next()
    }

    /// Surface in-flight runs at chat-pane startup so the user knows
    /// they can `!resume <id>` to pick up where they left off. No-op
    /// when there are none. Called once from `Chat::new`.
    fn notify_in_flight_runs(&mut self) {
        let entries = match self.kv.iter(RUNS_TREE, 0, 512) {
            Ok(e) => e,
            Err(_) => return,
        };
        let in_flight: Vec<PersistedRun> = entries
            .into_iter()
            .filter_map(|(_, v)| serde_json::from_slice::<PersistedRun>(&v).ok())
            .filter(|r| r.status == RUN_STATUS_IN_FLIGHT)
            .collect();
        if in_flight.is_empty() {
            return;
        }
        let s = if in_flight.len() == 1 { "" } else { "s" };
        self.transcript.push(Entry::System(format!(
            "found {} in-flight coder run{s} | !resume [id] to continue | !runs to list",
            in_flight.len()
        )));
        for r in in_flight.iter().take(3) {
            let utt: String = r.utterance.chars().take(50).collect();
            self.transcript.push(Entry::System(format!(
                "  {}  step {}/{}  {}",
                r.run_id,
                r.step_index + 1,
                r.steps.len().max(1),
                utt,
            )));
        }
    }

    /// `!usage` / `!cost` — dump a per-agent token-usage table
    /// plus the session total. Counts come from `usage_by_agent`,
    /// which `finalize_assistant` updates on every Done event.
    fn cmd_usage(&mut self) {
        if self.usage_by_agent.is_empty() {
            self.transcript.push(Entry::System(
                "no usage yet - send a prompt first".into(),
            ));
            return;
        }
        self.transcript.push(Entry::System(
            "  agent           in       out      total".into(),
        ));
        for (name, u) in &self.usage_by_agent {
            self.transcript.push(Entry::System(format!(
                "  {:<14}  {:>6}  {:>6}  {:>8}",
                name,
                fmt_tokens(u.input_tokens),
                fmt_tokens(u.output_tokens),
                fmt_tokens(u.total()),
            )));
        }
        self.transcript.push(Entry::System(format!(
            "  {:<14}  {:>6}  {:>6}  {:>8}",
            "TOTAL",
            fmt_tokens(self.session_usage.input_tokens),
            fmt_tokens(self.session_usage.output_tokens),
            fmt_tokens(self.session_usage.total()),
        )));
    }

    fn cmd_agents(&mut self) {
        let listing = self.agents.list();
        if listing.is_empty() {
            self.transcript.push(Entry::System(
                "no agents configured - `kludge config edit`".into(),
            ));
            return;
        }
        for (name, kind, alive) in listing {
            let state = if alive { "live" } else { "idle" };
            self.transcript.push(Entry::System(format!(
                "  {state:<4}  {kind:<8}  {name}"
            )));
        }
    }

    fn cmd_broadcast(&mut self, view: &mut ChatView) {
        view.broadcast_next = !view.broadcast_next;
        if view.broadcast_next {
            self.transcript.push(Entry::System(
                "broadcast: armed - next prompt fans out to every matching agent".into(),
            ));
        } else {
            self.transcript
                .push(Entry::System("broadcast: disarmed".into()));
        }
    }

    fn cmd_route(&mut self, rest: &[&str], view: &mut ChatView) {
        let Some(&target) = rest.first() else {
            self.transcript.push(Entry::Error(
                "usage: !route <agent name>  |  !route auto".into(),
            ));
            return;
        };
        if target == "auto" {
            view.route_override = None;
            self.transcript.push(Entry::System("route: auto".into()));
            return;
        }
        if self.config.agent(target).is_none() {
            self.transcript
                .push(Entry::Error(format!("unknown agent: {target}")));
            return;
        }
        view.route_override = Some(target.to_string());
        self.transcript
            .push(Entry::System(format!("route pinned: {target}")));
    }

    fn cmd_attach(&mut self, rest: &[&str], view: &mut ChatView) {
        if rest.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !attach <path>".into()));
            return;
        }
        let raw = rest.join(" ");
        let path = PathBuf::from(&raw);
        let path = if path.is_absolute() {
            path
        } else {
            view.ctx.cwd().join(path)
        };
        if !path.exists() {
            self.transcript
                .push(Entry::Error(format!("not found: {}", path.display())));
            return;
        }
        let display = path.display().to_string();
        view.pending_attachments
            .push(Attachment::File { path, range: None });
        self.transcript
            .push(Entry::System(format!("attached: {display}")));
    }

    fn cmd_detach(&mut self, view: &mut ChatView) {
        if view.pending_attachments.is_empty() {
            self.transcript
                .push(Entry::System("no queued attachments".into()));
            return;
        }
        let n = view.pending_attachments.len();
        view.pending_attachments.clear();
        self.transcript
            .push(Entry::System(format!("cleared {n} attachment(s)")));
    }

    /// One keystroke after `@` opened the picker. Each branch stays
    /// silent unless something happened (queues an attachment, toggles a
    /// mode, or shows help in the transcript).
    fn handle_picker_key(&mut self, c: char, view: &mut ChatView) {
        match c {
            '@' => {
                view.sticky_attachments = !view.sticky_attachments;
                let on = view.sticky_attachments;
                self.transcript.push(Entry::System(
                    if on {
                        "sticky attachments: ON (cleared with @x)".into()
                    } else {
                        "sticky attachments: off".into()
                    },
                ));
            }
            'p' => {
                // No blocking sample under the chat lock: ask the parked
                // sampler for one and attach it when it lands (tick).
                view.pending_ps = Some((std::time::Instant::now(), self.sysmon.refreshes()));
                self.sysmon.refresh_now();
            }
            'x' => self.cmd_detach(view),
            '?' => {
                self.transcript.push(Entry::System(
                    "@-picker - p: process snapshot | @: toggle sticky | x: clear queued | ?: this help | Esc: cancel".into(),
                ));
            }
            other => {
                self.transcript
                    .push(Entry::Error(format!("@-picker: unknown action `{other}`")));
            }
        }
    }

    /// Attach the `@p` snapshot once a sample newer than the request has
    /// landed — or, after 5 s, whatever the sampler last had.
    fn drain_process_snapshot(&mut self, view: &mut ChatView) {
        let Some((asked, seen)) = view.pending_ps else {
            return;
        };
        let fresh = self.sysmon.refreshes() > seen;
        if !fresh && asked.elapsed() < std::time::Duration::from_secs(5) {
            return;
        }
        view.pending_ps = None;
        let snap = self.sysmon.snapshot();
        if snap.sampled_at.is_none() {
            self.transcript.push(Entry::Error(
                "@p: no process sample yet | try again in a moment".into(),
            ));
            return;
        }
        let body = render_process_snapshot(&snap);
        let label = format!(
            "process snapshot | {} procs | CPU {:.1}% | Mem {:.1}%",
            snap.processes.len().min(10),
            snap.cpu_total,
            snap.mem_pct
        );
        view.pending_attachments.push(Attachment::Text {
            label: label.clone(),
            body,
        });
        self.transcript
            .push(Entry::System(format!("attached: {label}")));
    }

    fn dump_context(&mut self, ctx: Option<ChatContext>) {
        match ctx {
            None => self
                .transcript
                .push(Entry::System("active tab provided no chat context".into())),
            Some(c) => {
                self.transcript.push(Entry::System(format!(
                    "context | {} | {}",
                    c.kind, c.summary
                )));
                for a in &c.attachments {
                    self.transcript.push(Entry::System(attachment_line(a)));
                }
            }
        }
    }

    /// `!reload`: the store read happens off the chat lock, in this
    /// session's loop (`App::poll_async`), which then calls
    /// [`ChatPane::report_reload`].
    fn cmd_reload(&mut self, view: &mut ChatView) {
        view.reload_requested = true;
    }

    /// Follow the hub: when its generation moved (any session's
    /// `!reload`, a CLI `config import`, a Settings-tab save), swap the
    /// config into the agents / coder / router. In-memory only — the hub
    /// already did the store read. Returns whether anything changed.
    pub fn sync_config(&mut self) -> bool {
        let generation = self.hub.generation();
        if generation == self.config_gen {
            return false;
        }
        self.config_gen = generation;
        let cfg = self.hub.config();
        self.config = cfg.clone();
        self.config_warning = self.hub.warnings().config;
        // No I/O: a settings swap for the next local turn.
        crate::slm_cmd::configure_local(&cfg);
        // `[[chat.help_docs]]`: a list swap (the next retrieved turn reads
        // the files on its worker) and the prompt naming them.
        self.help.set_help_docs(&cfg.chat.help_docs);
        self.agents
            .set_help_compact(Arc::new(crate::help_corpus::compact_system_prompt_for(
                &cfg.chat.help_docs,
            )));
        self.agents.replace_config(cfg.clone());
        self.coder.replace_config(cfg);
        self.refresh_embeddings();
        true
    }

    /// Report a reload to the transcript, once, from the session that
    /// caused it: `warnings` from the hub, `rule_warnings` from this
    /// view's re-merged rules.
    pub fn report_reload(
        &mut self,
        warnings: &crate::config_hub::Warnings,
        rule_warnings: &[String],
        view: &ChatView,
    ) {
        self.sync_config();
        for w in warnings.lines() {
            self.transcript.push(Entry::Error(w));
        }
        for w in rule_warnings {
            self.transcript.push(Entry::Error(format!("rules: {w}")));
        }
        let default = self.config.default_agent().unwrap_or_else(|| "(none)".into());
        self.transcript.push(Entry::System(format!(
            "config reloaded | default agent: {default} | router: {} | {} rule(s) | {} lint(s)",
            self.config.router.mode,
            view.rules.rule_count(),
            view.rules.lints.len(),
        )));
    }

    fn cmd_reset(&mut self, rest: &[&str], view: &ChatView) {
        if rest.first() == Some(&"all") {
            let n = self.agents.reset_all();
            self.transcript
                .push(Entry::System(format!("dropped {n} session(s)")));
            return;
        }
        let Some(target) = self.pick_agent(view) else {
            self.transcript
                .push(Entry::Error("no agent picked".into()));
            return;
        };
        if self.agents.reset(&target) {
            self.transcript
                .push(Entry::System(format!("dropped session: {target}")));
        } else {
            self.transcript
                .push(Entry::System(format!("no live session for {target}")));
        }
    }
}

/// Brand all assistant responses as `kludgebot(<agent>)` in the
/// transcript. The point is to make it visually obvious — at a glance —
/// that the chat surface is kludge itself, with the underlying agent
/// (ollama / claude / aider / …) as an implementation detail the router
/// picked. Used for every assistant prefix below.
fn bot_label(agent: &str) -> String {
    format!("kludgebot({agent})")
}

fn entry_lines(entry: &Entry) -> Vec<Line<'static>> {
    match entry {
        Entry::User(text) => wrap_block("user", Color::LightBlue, text, false),
        Entry::Assistant {
            agent,
            body,
            streaming,
            plan,
            broadcast_role,
            usage,
            ..
        } => {
            let mut lines: Vec<Line<'static>> = Vec::new();
            if let Some(role) = broadcast_role {
                lines.push(broadcast_badge_line(agent, *role));
            }
            let agent_color = match broadcast_role {
                Some(BroadcastRole::Winner) => Color::LightGreen,
                Some(BroadcastRole::Loser) => Color::DarkGray,
                _ => Color::LightGreen,
            };
            let label = bot_label(agent);
            if matches!(broadcast_role, Some(BroadcastRole::Loser)) {
                let preview = body
                    .split('\n')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>();
                let suffix = if body.is_empty() {
                    "(suppressed - winner picked before any tokens arrived)".to_string()
                } else {
                    format!(
                        "(collapsed | {} chars hidden) {}",
                        body.len().saturating_sub(preview.len()),
                        preview
                    )
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{label}: "),
                        Style::default().fg(agent_color).bold(),
                    ),
                    Span::styled(suffix, Style::default().fg(Color::DarkGray).italic()),
                ]));
            } else {
                lines.extend(wrap_block(&label, agent_color, body, *streaming));
                if let Some(p) = plan
                    && !*streaming
                {
                    lines.extend(plan_card_lines(p));
                }
                if let Some(u) = usage
                    && !*streaming
                    && u.total() > 0
                {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "  tokens: {} in | {} out | {} total",
                            fmt_tokens(u.input_tokens),
                            fmt_tokens(u.output_tokens),
                            fmt_tokens(u.total())
                        ),
                        Style::default().fg(Color::DarkGray).italic(),
                    )));
                }
            }
            lines
        }
        Entry::System(text) => vec![Line::from(Span::styled(
            text.clone(),
            Style::default().fg(Color::DarkGray).italic(),
        ))],
        Entry::Error(text) => vec![Line::from(Span::styled(
            text.clone(),
            Style::default().fg(Color::LightRed),
        ))],
    }
}

fn broadcast_badge_line(agent: &str, role: BroadcastRole) -> Line<'static> {
    let label = bot_label(agent);
    match role {
        BroadcastRole::Pending => Line::from(Span::styled(
            format!("[broadcast | {label} | pending]"),
            Style::default().fg(Color::LightYellow).italic(),
        )),
        BroadcastRole::Winner => Line::from(Span::styled(
            format!("[winner | {label}]"),
            Style::default().fg(Color::Black).bg(Color::LightGreen).bold(),
        )),
        BroadcastRole::Loser => Line::from(Span::styled(
            format!("[loser | {label} | superseded]"),
            Style::default().fg(Color::DarkGray).italic(),
        )),
    }
}

fn score_entry(body: &str, plan: Option<&Plan>) -> f32 {
    let body_len_norm = (body.len() as f32 / 4000.0).min(1.0);
    if let Some(p) = plan {
        let conf = p.confidence.clamp(0.0, 1.0);
        let steps = (p.steps.len() as f32 / 8.0).min(1.0);
        let touches = (p.touches.len() as f32 / 5.0).min(1.0);
        return 0.5 * conf + 0.2 * steps + 0.1 * touches + 0.2 * body_len_norm;
    }
    0.2 * body_len_norm
}

fn plan_card_lines(plan: &Plan) -> Vec<Line<'static>> {
    let source_tag = match plan.source {
        PlanSource::Json => "json",
        PlanSource::Heuristic => "heuristic",
    };
    let mut header_spans = vec![
        Span::styled(
            "  plan > ",
            Style::default().fg(Color::LightCyan).bold(),
        ),
        Span::styled(
            if plan.summary.is_empty() {
                "(no summary)".to_string()
            } else {
                plan.summary.clone()
            },
            Style::default().fg(Color::LightCyan),
        ),
    ];
    let meta = format!(
        "  - {} step(s) | conf {:.2} | {source_tag}",
        plan.steps.len(),
        plan.confidence
    );
    header_spans.push(Span::styled(
        meta,
        Style::default().fg(Color::DarkGray),
    ));
    let mut out: Vec<Line<'static>> = vec![Line::from(header_spans)];

    for (i, step) in plan.steps.iter().enumerate() {
        let target = step
            .target
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-".into());
        let mut spans = vec![
            Span::styled(
                format!("    {:>2}. ", i + 1),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                format!("[{}] ", step.kind.label()),
                Style::default().fg(Color::LightYellow).bold(),
            ),
            Span::styled(target, Style::default().fg(Color::LightBlue)),
        ];
        if !step.description.is_empty() {
            spans.push(Span::styled(
                format!(" - {}", step.description),
                Style::default().fg(Color::Gray),
            ));
        }
        out.push(Line::from(spans));
    }

    if !plan.touches.is_empty() {
        let joined = plan
            .touches
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        out.push(Line::from(vec![
            Span::styled(
                "    touches: ",
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(joined, Style::default().fg(Color::LightCyan)),
        ]));
    }
    if !plan.risks.is_empty() {
        for r in &plan.risks {
            out.push(Line::from(vec![
                Span::styled(
                    "    risk: ",
                    Style::default().fg(Color::LightRed).bold(),
                ),
                Span::styled(r.clone(), Style::default().fg(Color::LightRed)),
            ]));
        }
    }
    out.push(Line::from(Span::styled(
        "    !apply to dry-run".to_string(),
        Style::default().fg(Color::DarkGray).italic(),
    )));
    out
}

fn wrap_block(prefix: &str, color: Color, body: &str, streaming: bool) -> Vec<Line<'static>> {
    let prefix_owned = prefix.to_string();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut iter = body.split('\n');
    if let Some(first) = iter.next() {
        let mut spans = vec![
            Span::styled(prefix_owned.clone(), Style::default().fg(color).bold()),
            Span::raw(": "),
            Span::raw(first.to_string()),
        ];
        if streaming && iter.clone().next().is_none() {
            spans.push(Span::styled("▏", Style::default().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    for rest in iter {
        let mut spans = vec![
            Span::styled(
                "  ".to_string() + &" ".repeat(prefix_owned.len()),
                Style::default(),
            ),
            Span::raw(rest.to_string()),
        ];
        if streaming {
            spans.push(Span::styled("▏", Style::default().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    lines
}

#[derive(Serialize, Deserialize)]
struct SavedTranscript {
    name: String,
    saved_at: i64,
    entries: Vec<SavedEntry>,
}

#[derive(Serialize, Deserialize)]
enum SavedEntry {
    User(String),
    Assistant {
        agent: String,
        body: String,
        #[serde(default)]
        plan: Option<Plan>,
    },
    System(String),
    Error(String),
}

fn saved_entry_from(e: &Entry) -> Option<SavedEntry> {
    match e {
        Entry::User(s) => Some(SavedEntry::User(s.clone())),
        Entry::Assistant {
            agent,
            body,
            streaming: false,
            plan,
            ..
        } => Some(SavedEntry::Assistant {
            agent: agent.clone(),
            body: body.clone(),
            plan: plan.clone(),
        }),
        // Skip in-flight assistant turns; they would deserialize wrong.
        Entry::Assistant { streaming: true, .. } => None,
        Entry::System(s) => Some(SavedEntry::System(s.clone())),
        Entry::Error(s) => Some(SavedEntry::Error(s.clone())),
    }
}

fn entry_from_saved(s: SavedEntry) -> Entry {
    match s {
        SavedEntry::User(text) => Entry::User(text),
        SavedEntry::Assistant { agent, body, plan } => Entry::Assistant {
            agent,
            body,
            streaming: false,
            plan,
            turn_id: 0,
            usage: None,
            broadcast_role: None,
        },
        SavedEntry::System(text) => Entry::System(text),
        SavedEntry::Error(text) => Entry::Error(text),
    }
}

fn total_wrapped_height(lines: &[Line<'_>], width: u16) -> usize {
    if width == 0 {
        return lines.len();
    }
    let w = width as usize;
    lines
        .iter()
        .map(|l| {
            let chars: usize = l
                .spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum();
            if chars == 0 {
                1
            } else {
                (chars + w - 1) / w
            }
        })
        .sum()
}

/// Arg parsing for `!ship`. The user passes either a list of
/// explicit paths or exactly one git-range flag (`--modified` /
/// `--staged` / `--since <ref>` / `--last <N>`); mixing is an
/// error so the resolved batch is unambiguous.
#[derive(Debug, PartialEq, Eq)]
struct ShipArgs {
    source: ShipSource,
    /// `--commit` / `--pr`: hand the files to the Git tab's ship
    /// pipeline (through the commit stop / the PR) instead of the
    /// agent's test+format pass.
    through: Option<kludge_tab_api::ShipThrough>,
}

#[derive(Debug, PartialEq, Eq)]
enum ShipSource {
    Paths(Vec<PathBuf>),
    Git(GitSpec),
}

#[derive(Debug, PartialEq, Eq)]
enum GitSpec {
    Modified,
    Staged,
    Since(String),
    Last(usize),
}

fn parse_ship_args(rest: &[&str]) -> Result<ShipArgs, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut git: Option<GitSpec> = None;
    let mut through: Option<kludge_tab_api::ShipThrough> = None;
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i];
        match arg {
            "--commit" | "--pr" => {
                let t = if arg == "--pr" {
                    kludge_tab_api::ShipThrough::Pr
                } else {
                    kludge_tab_api::ShipThrough::Commit
                };
                if through.is_some_and(|x| x != t) {
                    return Err("ship: pass one of --commit / --pr".into());
                }
                through = Some(t);
                i += 1;
            }
            "--modified" => {
                set_git(&mut git, GitSpec::Modified)?;
                i += 1;
            }
            "--staged" => {
                set_git(&mut git, GitSpec::Staged)?;
                i += 1;
            }
            "--since" => {
                let r = rest
                    .get(i + 1)
                    .copied()
                    .ok_or_else(|| "ship: --since needs a git ref".to_string())?;
                set_git(&mut git, GitSpec::Since(r.to_string()))?;
                i += 2;
            }
            "--last" => {
                let n = rest
                    .get(i + 1)
                    .copied()
                    .ok_or_else(|| "ship: --last needs a commit count".to_string())?
                    .parse::<usize>()
                    .map_err(|_| "ship: --last value must be a positive integer".to_string())?;
                if n == 0 {
                    return Err("ship: --last must be > 0".into());
                }
                set_git(&mut git, GitSpec::Last(n))?;
                i += 2;
            }
            other if other.starts_with("--") => {
                return Err(format!("ship: unknown flag {other}"));
            }
            other => {
                paths.push(PathBuf::from(other));
                i += 1;
            }
        }
    }
    if through.is_some() {
        // The pipeline stages explicit paths or every modified file;
        // the other ranges name commits already made.
        let source = match (git, paths.is_empty()) {
            (None, false) => ShipSource::Paths(paths),
            (None, true) | (Some(GitSpec::Modified), true) => ShipSource::Git(GitSpec::Modified),
            (Some(GitSpec::Modified), false) => {
                return Err(
                    "ship: pass either explicit paths OR a git-range flag, not both".into(),
                );
            }
            (Some(_), _) => {
                return Err("ship: --commit / --pr take paths or --modified".into());
            }
        };
        return Ok(ShipArgs { source, through });
    }
    let source = match (git, paths.is_empty()) {
        (Some(_), false) => {
            return Err(
                "ship: pass either explicit paths OR a git-range flag, not both".into(),
            );
        }
        (Some(spec), true) => ShipSource::Git(spec),
        (None, false) => ShipSource::Paths(paths),
        (None, true) => {
            return Err(
                "ship: usage - !ship <path...> | --modified | --staged | --since <ref> | --last <N> [--commit | --pr]".into(),
            );
        }
    };
    Ok(ShipArgs {
        source,
        through: None,
    })
}

fn set_git(slot: &mut Option<GitSpec>, spec: GitSpec) -> Result<(), String> {
    if slot.is_some() {
        return Err("ship: pass at most one git-range flag".into());
    }
    *slot = Some(spec);
    Ok(())
}

/// Run the appropriate `git` invocation for `spec` and return the
/// absolute paths it produced (deduped, existing files only). Runs
/// from `cwd` — `git` resolves the surrounding repo itself.
fn resolve_git_files(cwd: &Path, spec: &GitSpec) -> Result<Vec<PathBuf>, String> {
    use std::process::Command;
    let args: Vec<String> = match spec {
        GitSpec::Modified => vec!["diff".into(), "--name-only".into()],
        GitSpec::Staged => vec!["diff".into(), "--staged".into(), "--name-only".into()],
        GitSpec::Since(r) => vec![
            "diff".into(),
            "--name-only".into(),
            format!("{r}..HEAD"),
        ],
        GitSpec::Last(n) => vec![
            "log".into(),
            "--name-only".into(),
            "--pretty=format:".into(),
            format!("-n{n}"),
        ],
    };
    let out = Command::new("git")
        .args(&args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("spawn git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // `git --name-only` emits one repo-relative path per line.
    // `git log --name-only --pretty=format:` adds a blank line
    // between commits. Trim, dedup, filter to existing files.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let repo_root_out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("spawn git rev-parse: {e}"))?;
    let repo_root = if repo_root_out.status.success() {
        PathBuf::from(String::from_utf8_lossy(&repo_root_out.stdout).trim().to_string())
    } else {
        cwd.to_path_buf()
    };
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out_paths: Vec<PathBuf> = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let abs = repo_root.join(line);
        if !abs.is_file() {
            // Deleted between the git ref and the working tree —
            // skip silently; the user can re-target if they wanted
            // a deleted file.
            continue;
        }
        if seen.insert(abs.clone()) {
            out_paths.push(abs);
        }
    }
    Ok(out_paths)
}

fn build_step_query(step: &CoderStep) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(step.intent.label().to_string());
    if !step.description.is_empty() {
        parts.push(step.description.clone());
    }
    for f in &step.target_files {
        parts.push(f.display().to_string());
    }
    parts.join(" ")
}

fn fmt_tokens(n: u32) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f32 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f32 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Plaintext snapshot of the process list used by the `@p` picker action.
/// Top 10 by CPU, plus a header summarizing total CPU/Mem and load avg.
fn render_process_snapshot(snap: &crate::sysmon::Snapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "CPU total: {:.1}%\nMem: {:.1}% used\nLoad avg: {:.2} / {:.2} / {:.2}\n\nTop processes (CPU%):\n",
        snap.cpu_total, snap.mem_pct, snap.load_1, snap.load_5, snap.load_15,
    ));
    for p in snap.processes.iter().take(10) {
        out.push_str(&format!(
            "  {:>6}  {:>5.1}%  {:>10}  {}\n",
            p.pid,
            p.cpu,
            fmt_kib(p.mem_bytes),
            clip(&p.name, 40)
        ));
    }
    out
}

fn fmt_kib(b: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let f = b as f64;
    if f >= GB {
        format!("{:.1} GB", f / GB)
    } else if f >= MB {
        format!("{:.0} MB", f / MB)
    } else {
        format!("{:.0} KB", f / KB)
    }
}

fn parse_path_with_range(input: &str) -> (PathBuf, Option<(usize, usize)>) {
    if let Some(idx) = input.rfind(':') {
        let (path_part, range_part) = (&input[..idx], &input[idx + 1..]);
        if let Some(r) = parse_range(range_part) {
            return (PathBuf::from(path_part), Some(r));
        }
    }
    (PathBuf::from(input), None)
}

fn parse_range(s: &str) -> Option<(usize, usize)> {
    if let Some((a, b)) = s.split_once('-') {
        let s = a.trim().parse::<usize>().ok()?;
        let e = b.trim().parse::<usize>().ok()?;
        if s == 0 || e < s {
            return None;
        }
        Some((s, e))
    } else {
        let n = s.trim().parse::<usize>().ok()?;
        if n == 0 {
            return None;
        }
        Some((n, n))
    }
}

/// Cap a directory-tree string to `max_lines`. `max_lines == 0` means
/// "no cap, send everything" — useful for big repos where you want
/// the planner to see the whole layout. Otherwise adds a one-line
/// tail with the dropped count so the consumer sees it was truncated.
fn truncate_tree(text: &str, max_lines: usize) -> String {
    if max_lines == 0 {
        return text.to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text.to_string();
    }
    let head = lines[..max_lines].join("\n");
    format!(
        "{head}\n... ({} more entries - full map persisted in the index)",
        lines.len() - max_lines
    )
}

fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut out = s[..max].to_string();
    out.push_str(&format!(
        "\n... (truncated at {} bytes; original {} bytes)",
        max,
        s.len()
    ));
    out
}

/// `sh -c <command>` (in `cwd`, when given) with a session's child env
/// applied (`kludge_tab_api::apply_env`): what `!sh` and `!apply` run.
fn session_sh(
    command: &str,
    cwd: Option<&std::path::Path>,
    env: &[(String, String)],
) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("sh");
    kludge_tab_api::apply_env(c.as_std_mut(), env);
    c.arg("-c").arg(command);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    c
}

/// `argv` in `cwd` with a session's child env applied: the coder loop's
/// test command. An empty `argv` runs `sh`.
fn session_command(
    argv: &[String],
    cwd: &std::path::Path,
    env: &[(String, String)],
) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(argv.first().map(String::as_str).unwrap_or("sh"));
    kludge_tab_api::apply_env(c.as_std_mut(), env);
    c.args(argv.iter().skip(1)).current_dir(cwd);
    c
}

fn which_or_none(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn step_preview_lines(idx: usize, step: &kludge_agents::plan::PlanStep) -> Vec<String> {
    use kludge_agents::plan::StepKind;
    let target = step
        .target
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "-".into());
    let mut out = vec![format!(
        " [{}] [{}] {} - {}",
        idx + 1,
        step.kind.label(),
        target,
        step.description
    )];
    match step.kind {
        StepKind::Edit => {
            let new_content = step.content.as_deref().unwrap_or("");
            let old_content = step
                .target
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            for l in unified_diff_lines(&old_content, new_content, 3) {
                out.push(format!("    {l}"));
            }
        }
        StepKind::Run | StepKind::Test => {
            if let Some(cmd) = step.command.as_ref() {
                out.push(format!("    $ {cmd}"));
            } else {
                out.push("    (no command)".into());
            }
        }
        _ => {}
    }
    out
}

fn unified_diff_lines(old: &str, new: &str, ctx: usize) -> Vec<String> {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let mut out: Vec<String> = Vec::new();
    for group in diff.grouped_ops(ctx).iter() {
        for op in group {
            for change in diff.iter_changes(op) {
                let prefix = match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                };
                let body = change.value();
                out.push(format!("{prefix}{}", body.trim_end_matches('\n')));
            }
        }
    }
    if out.is_empty() && (!old.is_empty() || !new.is_empty()) {
        out.push("(no diff - file unchanged)".into());
    }
    out
}

fn collected_extensions(
    ctx: &Option<ChatContext>,
    pending: &[Attachment],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |a: &Attachment| {
        if let Attachment::File { path, .. } = a
            && let Some(ext) = path.extension().and_then(|e| e.to_str())
        {
            let lower = ext.to_ascii_lowercase();
            if !out.contains(&lower) {
                out.push(lower);
            }
        }
    };
    if let Some(c) = ctx {
        for a in &c.attachments {
            push(a);
        }
    }
    for a in pending {
        push(a);
    }
    out
}

struct LazyCtx<F: FnOnce() -> Option<ChatContext>> {
    inner: Option<F>,
}

impl<F: FnOnce() -> Option<ChatContext>> LazyCtx<F> {
    fn new(f: F) -> Self {
        Self { inner: Some(f) }
    }
    fn take(&mut self) -> Option<ChatContext> {
        self.inner.take().and_then(|f| f())
    }
}

fn attachment_line(a: &Attachment) -> String {
    match a {
        Attachment::File { path, range } => match range {
            Some((s, e)) => format!("  attach: file {} (lines {s}..{e})", path.display()),
            None => format!("  attach: file {}", path.display()),
        },
        Attachment::Text { label, body } => {
            format!("  attach: text | {label} | {} bytes", body.len())
        }
        Attachment::Json { label, .. } => format!("  attach: json | {label}"),
    }
}

/// Stable run id used as the KV key in `coder/runs`. Derived
/// from `utterance + timestamp` so reruns of the same utterance
/// at different times don't collide. 16 hex chars is plenty.
fn new_run_id(utterance: &str, ts: i64) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(utterance.as_bytes());
    h.update(ts.to_be_bytes());
    let bytes = h.finalize();
    bytes.iter().take(8).map(|b| format!("{:02x}", b)).collect()
}

/// Short fixed-width form of a run status string for the
/// `!runs` table view. Long descriptions get truncated to fit.
fn shorten_status(s: &str) -> String {
    let trimmed: String = s.chars().take(9).collect();
    format!("{trimmed:<9}")
}

/// Format a Unix-seconds timestamp as `YYYY-MM-DD HH:MM` UTC.
/// We use a tiny inline formatter rather than dragging in
/// `chrono` — kludge's history view doesn't need timezones.
fn fmt_ts(ts: i64) -> String {
    if ts <= 0 {
        return "-".into();
    }
    // Days since epoch + seconds in the current day.
    let total_secs = ts as u64;
    let days = total_secs / 86_400;
    let secs_in_day = total_secs % 86_400;
    let hh = secs_in_day / 3600;
    let mm = (secs_in_day % 3600) / 60;
    // Days → calendar date via the standard civil-from-days
    // algorithm (no leap-year tables, no time-zone math).
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

/// "Civil from days" — converts days-since-Unix-epoch (1970-01-01)
/// to a `(year, month, day)` triple in the proleptic Gregorian
/// calendar. Adapted from Howard Hinnant's date algorithms.
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468; // shift to 0000-03-01 epoch
    let era = if z >= 0 { z / 146_097 } else { (z - 146_096) / 146_097 };
    let doe = (z - era * 146_097) as u32;
    let yoe =
        (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64 + era * 400) as i32;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp.saturating_sub(9) };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// Run a coder retrieval on a worker thread - the neighbourhood of
/// `query` (`top_k` hits) packed to `budget` estimated tokens - and
/// report on the returned channel. `Index::neighbourhood` `block_on`s the
/// embed, so this is a std thread rather than a tokio task.
fn spawn_retrieval(
    index: Arc<Index>,
    query: String,
    top_k: usize,
    budget: usize,
) -> std::sync::mpsc::Receiver<Result<Retrieved, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("kludge-chat-retrieve".into())
        .spawn(move || {
            let opts = kludge_kg::NeighbourhoodOpts {
                top_k,
                ..Default::default()
            };
            let res = index.neighbourhood(&query, &opts).map(|n| {
                let n = n.for_a_model();
                let packed = n.pack(budget);
                let mut summary = packed.summary();
                // Text matches only: the `context |` line says so.
                if let Some(e) = &n.vectors_unavailable {
                    summary = format!("{summary} | {}", kludge_kg::vectors_unavailable_line(e));
                }
                Retrieved {
                    hits: n.hits,
                    context: packed.text(),
                    summary,
                }
            });
            let _ = tx.send(res);
        });
    // On a failed spawn `tx` is dropped with the closure, and the
    // receiver reports Disconnected - surfaced as a retrieval failure.
    let _ = spawned;
    rx
}

/// A repo hub as the planner's layout lines: `repo: name`, `package:`,
/// `entry points:`, then the top-level entries, at most `cap` lines (0 =
/// no cap). Empty without a hub.
fn hub_layout_text(hub: Option<&kludge_kg::RepoHub>, cap: usize) -> String {
    let Some(h) = hub else {
        return String::new();
    };
    let mut lines = vec![format!("repo: {}", h.name)];
    if let Some(p) = &h.package {
        lines.push(format!("package: {p}"));
    }
    if !h.entry_points.is_empty() {
        let e: Vec<String> = h
            .entry_points
            .iter()
            .map(|(p, what)| format!("{p}  {what}"))
            .collect();
        lines.push(format!("entry points: {}", e.join("; ")));
    }
    lines.extend(h.layout.iter().cloned());
    if cap > 0 && lines.len() > cap {
        let more = lines.len() - cap.saturating_sub(1);
        lines.truncate(cap.saturating_sub(1));
        lines.push(format!("... {more} more"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Agents tagged with the `help` role get RAG context — the local
/// assistant tier. Coding agents skip it: their context budget
/// shouldn't be burned on speculative chunks they didn't ask for. A
/// `local` agent gets its own, smaller pack instead ([`wants_local_rag`]).
fn wants_rag(config: &Config, agent: &str) -> bool {
    config
        .agent(agent)
        .map(|a| a.kind != "local" && a.roles.iter().any(|r| r == "help"))
        .unwrap_or(false)
}

/// A `help`-role `local` agent takes code RAG only when `[router.local]
/// chat_rag_tokens` asks for it (packed to that budget).
fn wants_local_rag(config: &Config, agent: &str) -> bool {
    config.router.local.chat_rag_tokens > 0
        && config
            .agent(agent)
            .is_some_and(|a| a.kind == "local" && a.roles.iter().any(|r| r == "help"))
}

/// A `help`-role agent with `help = "retrieved"` gets the key-reference
/// excerpts each turn (in place of the whole reference).
pub(crate) fn wants_help_excerpts(config: &Config, agent: &str) -> bool {
    config.agent(agent).is_some_and(|a| {
        a.roles.iter().any(|r| r == "help")
            && a.help_mode() == kludge_config::HelpMode::Retrieved
    })
}

/// A `help`-role agent with `help = "search"` (the default for `kind =
/// "local"`) answers a help question with the key search, no model.
pub(crate) fn wants_key_search(config: &Config, agent: &str) -> bool {
    config.agent(agent).is_some_and(|a| {
        a.roles.iter().any(|r| r == "help") && a.help_mode() == kludge_config::HelpMode::Search
    })
}

/// `4100` -> `4,100`.
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Apply the broadcast setting to a routing decision.
fn shape_targets(
    config: &Config,
    mut decision: kludge_agents::router::RoutingDecision,
    broadcast: bool,
) -> (Vec<String>, String) {
    if !broadcast {
        decision.primaries.truncate(1);
        return (decision.primaries, decision.explanation);
    }
    if decision.primaries.is_empty() {
        // Broadcast with no rule match: fan out to every configured agent.
        let all: Vec<String> = config.agents.iter().map(|a| a.name.clone()).collect();
        return (all, "broadcast (all agents)".into());
    }
    (
        decision.primaries,
        format!("broadcast | {}", decision.explanation),
    )
}

/// The embedding half of a turn — embeddings-mode routing and RAG
/// retrieval. Runs on a worker thread, never under the chat lock; waits
/// out a model load if one is in progress.
fn prepare_turn(mut job: PrepareJob) -> PreparedTurn {
    let (targets, explanation) = match job.targets.take() {
        Some(t) => t,
        None => {
            let input = MatchInput {
                prompt: &job.text,
                tab_kind: job.tab_kind,
                extensions: std::mem::take(&mut job.extensions),
            };
            let decision = route(&job.config, &input, job.router.as_mut(), &job.rt);
            shape_targets(&job.config, decision, job.broadcast)
        }
    };
    let fb = &job.config.router.fallback;
    let any = |f: &dyn Fn(&Config, &str) -> bool| {
        targets.iter().any(|t| f(&job.config, t)) || (!fb.is_empty() && f(&job.config, fb))
    };
    let mut rag_notes: Vec<String> = Vec::new();
    let mut note = |n: Option<String>| {
        if let Some(n) = n
            && !rag_notes.contains(&n)
        {
            rag_notes.push(n);
        }
    };
    let rag = if job.rag && any(&wants_rag) {
        let (a, n) =
            rag_attachment(&job.index, &job.config, &job.text, job.config.chat.rag_budget_tokens);
        note(n);
        a
    } else {
        None
    };
    let local_rag = if job.rag && any(&wants_local_rag) {
        let (a, n) = rag_attachment(
            &job.index,
            &job.config,
            &job.text,
            job.config.router.local.chat_rag_tokens,
        );
        note(n);
        a
    } else {
        None
    };
    // The excerpts, for the targets that retrieve (never for the
    // fallback alone: a turn that falls back takes what was sent).
    let (help, help_sources) = if targets.iter().any(|t| wants_help_excerpts(&job.config, t)) {
        // The router embedded this text already with the same model:
        // reuse its vector.
        let qv = job
            .router
            .as_ref()
            .filter(|r| r.client().model_id() == job.help.model_id())
            .and_then(|r| r.prompt_vector(&job.text));
        match job.help.excerpts(
            &job.text,
            qv,
            job.with_context,
            job.config.router.local.chat_budget_tokens,
        ) {
            Some((packed, ix)) => (
                Some(packed.attachment),
                crate::help_corpus::sources_line(&ix.chunks, &packed.chunks),
            ),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    // A `search` agent's help question: the key search's best entries
    // (embedding the question when the table is current). A turn that
    // carries a selection / file and only general programming words is
    // about that, not kludge: it goes to the model.
    let keys_answer = match &job.keys {
        Some(keys) if targets.iter().any(|t| wants_key_search(&job.config, t)) => {
            let ix = crate::help_keys::KeyIndex::shipped();
            if job.with_context && !ix.is_about_kludge(&job.text) {
                None
            } else {
                let (ix, found) = keys.search(&job.text);
                if let Some(why) = &found.text_only {
                    note(Some(format!(
                        "help: {}",
                        crate::help_keys::text_only_line(why)
                    )));
                }
                Some(crate::help_keys::chat_answer(&ix, &found))
            }
        }
        _ => None,
    };
    PreparedTurn {
        targets,
        explanation,
        rag,
        help,
        help_sources,
        keys_answer,
        local_rag,
        rag_notes,
    }
}

/// The excerpt attachment [`prepare_turn`] builds for `text` sent to
/// `targets` (rules-routed, no code RAG): what `slm dataset --set chat`
/// must reproduce byte for byte. For tests.
#[cfg(test)]
pub(crate) fn prepared_excerpts_for_test(
    config: Arc<Config>,
    index: Arc<Index>,
    help: Arc<crate::help_corpus::HelpSlot>,
    rt: Handle,
    targets: Vec<String>,
    text: &str,
) -> Option<Attachment> {
    prepare_turn(PrepareJob {
        config,
        index,
        help,
        keys: None,
        rt,
        router: None,
        targets: Some((targets, "test".into())),
        text: text.to_string(),
        tab_kind: None,
        extensions: Vec::new(),
        broadcast: false,
        rag: false,
        with_context: false,
    })
    .help
}

/// RAG context for `text`: the code graph around it
/// (`Index::neighbourhood`, `[chat] rag_top_k` hits, recency-blended on
/// top of the fused rank), packed cheapest-first to `[chat]
/// rag_budget_tokens` (decision notes, definitions, repo layouts, then
/// chunks), as one attachment, and the transcript line about it: `rag:
/// skipped - <reason>` when nothing matched, the search failed or not
/// even the first section fits the budget; the text-only line when the
/// embed failed and full text answered. RAG switched off (`rag_top_k =
/// 0`) says nothing. Blocks on the embed - workers only.
fn rag_attachment(
    index: &Index,
    config: &Config,
    text: &str,
    budget: usize,
) -> (Option<Attachment>, Option<String>) {
    let top_k = config.chat.rag_top_k;
    if top_k == 0 || text.trim().is_empty() {
        return (None, None);
    }
    let skipped = |why: String| (None, Some(format!("rag: skipped - {why}")));
    let opts = kludge_kg::NeighbourhoodOpts {
        top_k,
        ..Default::default()
    };
    // Secret files out, every text masked (`kludge ask`'s rule).
    let n = match index.neighbourhood(text, &opts).map(|n| n.for_a_model()) {
        Ok(n) if !n.hits.is_empty() => n,
        Ok(_) => return skipped("no indexed code matched".into()),
        Err(e) => return skipped(e),
    };
    let degraded = n
        .vectors_unavailable
        .as_deref()
        .map(|e| format!("rag: {}", kludge_kg::vectors_unavailable_line(e)));
    let weight = config.chat.rag_recency_weight.clamp(0.0, 1.0);
    let half_life = config.chat.rag_recency_half_life_days;
    let ranked = rank_for_rag(n.hits.clone(), weight, &|h| {
        if half_life > 0.0 {
            file_recency_score(&h.abs_path(), half_life)
        } else {
            0.0
        }
    });
    match rag_body(text, &n.with_hits(ranked), budget) {
        Some(a) => (Some(a), degraded),
        None => skipped(format!("nothing fits in {budget} tokens")),
    }
}

/// `hits` (in the index's hybrid order) re-ranked with the recency
/// boost: `(1 - weight) * fused' + weight * recency(h)`, where `fused'`
/// is the fused score over the list's best (so 1.0 for the top hit).
/// The fused score, not the cosine: a hit only the full-text side found
/// has cosine 0, and an exact-name hit must stay first. Stable, so with
/// no weight the hybrid order is kept as it came.
fn rank_for_rag(
    hits: Vec<kludge_agents::index::Hit>,
    weight: f32,
    recency: &dyn Fn(&kludge_agents::index::Hit) -> f32,
) -> Vec<kludge_agents::index::Hit> {
    let best = hits.iter().map(|h| h.fused).fold(0.0f32, f32::max);
    let mut scored: Vec<(f32, kludge_agents::index::Hit)> = hits
        .into_iter()
        .map(|h| {
            let base = if best > 0.0 { h.fused / best } else { h.score };
            let blended = if weight > 0.0 {
                (1.0 - weight) * base + weight * recency(&h)
            } else {
                base
            };
            (blended, h)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.into_iter().map(|(_, h)| h).collect()
}

/// The intro of the RAG attachment.
const RAG_INTRO: &str = "Relevant context from the code graph (decision notes, the definitions, \
    the repo layouts, then source chunks under `--- repo/path:start-end  kind qualname ---` \
    headers; best first). Use these to ground answers about the codebase in actual code.\n\n";

/// The RAG attachment over `n` (its hits in the caller's order): the
/// pack until the next section would take the body past `budget`
/// estimated tokens, the intro counted (0 = no cap).
fn rag_body(text: &str, n: &kludge_kg::Neighbourhood, budget: usize) -> Option<Attachment> {
    let intro = kludge_kg::est_tokens(RAG_INTRO);
    if budget > 0 && budget <= intro {
        return None;
    }
    let packed = n.pack(if budget == 0 { 0 } else { budget - intro });
    if packed.sections.is_empty() {
        return None;
    }
    let count = |k: &[kludge_kg::SectionKind]| {
        packed.sections.iter().filter(|s| k.contains(&s.kind)).count()
    };
    let chunks = count(&[kludge_kg::SectionKind::Chunk]);
    let notes = count(&[kludge_kg::SectionKind::Decision, kludge_kg::SectionKind::Note]);
    let mut body = String::from(RAG_INTRO);
    body.push_str(&packed.text());
    let preview: String = text.chars().take(60).collect();
    let label = if packed.left_out > 0 {
        format!(
            "RAG ({chunks} of {} hits, {notes} notes, {budget}-token budget, for: {preview})",
            n.hits.len()
        )
    } else {
        format!("RAG ({chunks} hits, {notes} notes for: {preview})")
    };
    Some(Attachment::Text { label, body })
}

/// One `!search` result row: `score  repo/path:start-end  kind qualname`,
/// the snippet's first line in place of the symbol when the chunk has
/// none.
pub(crate) fn search_row(h: &kludge_agents::index::Hit) -> String {
    let tail = h.symbol_label().unwrap_or_else(|| {
        h.snippet
            .split('\n')
            .next()
            .unwrap_or("")
            .trim()
            .chars()
            .take(120)
            .collect()
    });
    format!(
        "  {:.3}  {}/{}  {tail}",
        h.fused,
        h.repo_name(),
        h.location()
    )
}

/// The `!index` run itself (blocking: a worker): the reset when asked,
/// then each root in order.
fn run_manual_index(index: &Index, roots: &[PathBuf], reset: bool) -> ManualIndexDone {
    let reset = reset.then(|| index.clear());
    let runs = if matches!(reset, Some(Err(_))) {
        Vec::new()
    } else {
        index.index_all(roots, &|_, _| {})
    };
    ManualIndexDone {
        reset,
        runs,
        total_chunks: index.chunk_count(),
        stale: index_note(index),
    }
}

/// The transcript lines for a finished `!index` run.
fn manual_index_lines(d: &ManualIndexDone) -> Vec<Entry> {
    let mut out = Vec::new();
    match &d.reset {
        Some(Ok(())) => out.push(Entry::System("index reset".into())),
        Some(Err(e)) => {
            out.push(Entry::Error(format!("index reset failed: {e}")));
            return out;
        }
        None => {}
    }
    for (root, res) in &d.runs {
        out.push(match res {
            Ok(st) => Entry::System(format!(
                "indexed {}: {} file(s) ({} skipped, {} walked); {} chunk(s) added, {} removed; {} symbol(s), {} edge(s) | dir map: {} entries | {} ms{}",
                root.display(),
                st.files_indexed,
                st.files_skipped,
                st.files_walked,
                st.chunks_added,
                st.chunks_removed,
                st.symbols,
                st.edges,
                st.dir_map_files,
                st.elapsed_ms,
                st.kept_out_note(),
            )),
            Err(e) => Entry::Error(format!("index failed for {}: {e}", root.display())),
        });
    }
    out.push(Entry::System(format!(
        "{} chunk(s) in the index",
        d.total_chunks
    )));
    if let Some(line) = &d.stale {
        out.push(Entry::System(line.clone()));
    }
    out
}

/// Recency score in `[0.0, 1.0]` for a file given its current
/// mtime and a half-life in days. `0.0` when the file's missing
/// or unreadable; `1.0` when it was just modified; `0.5` after
/// `half_life_days`; `0.25` after `2 × half_life_days`; etc.
fn file_recency_score(abs_path: &std::path::Path, half_life_days: f32) -> f32 {
    if half_life_days <= 0.0 {
        return 0.0;
    }
    let Ok(meta) = std::fs::metadata(abs_path) else {
        return 0.0;
    };
    let Ok(modified) = meta.modified() else {
        return 0.0;
    };
    let Ok(elapsed) = modified.elapsed() else {
        return 1.0; // file timestamp in the future — treat as just-modified
    };
    let days = (elapsed.as_secs_f64() / 86_400.0) as f32;
    // exp(-ln(2) × days / half_life) = 0.5^(days / half_life)
    let exponent = days / half_life_days;
    0.5f32.powf(exponent).clamp(0.0, 1.0)
}

/// Whether a watcher event touched a manifest the hub reads
/// (`kludge_kg::manifests::is_manifest`: `pyproject.toml`, `Cargo.toml`,
/// `package.json`, `go.mod`, `requirements*.txt`).
fn touches_manifest(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(kludge_kg::manifests::is_manifest)
    })
}

/// The save watcher's re-index of `root` (blocking: a worker), then the
/// index hook (the repo hub notes) when the batch touched a manifest - a
/// plain source save does not call it.
fn watch_reindex(
    index: &Index,
    root: &Path,
    manifest: bool,
    hook: Option<&crate::index_upgrade::RunHook>,
) {
    let ran = index.index_repo(root).is_ok();
    if ran
        && manifest
        && let Some(hook) = hook
    {
        hook(index);
    }
}

#[cfg(test)]
mod ship_args_tests {
    use super::*;

    #[test]
    fn explicit_paths() {
        let parsed = parse_ship_args(&["src/a.rs", "src/b.rs"]).unwrap();
        match parsed.source {
            ShipSource::Paths(p) => {
                assert_eq!(p.len(), 2);
                assert_eq!(p[0], PathBuf::from("src/a.rs"));
            }
            _ => panic!("expected Paths"),
        }
    }

    #[test]
    fn modified_flag() {
        let parsed = parse_ship_args(&["--modified"]).unwrap();
        assert!(matches!(parsed.source, ShipSource::Git(GitSpec::Modified)));
    }

    #[test]
    fn staged_flag() {
        let parsed = parse_ship_args(&["--staged"]).unwrap();
        assert!(matches!(parsed.source, ShipSource::Git(GitSpec::Staged)));
    }

    #[test]
    fn since_takes_a_ref() {
        let parsed = parse_ship_args(&["--since", "main"]).unwrap();
        match parsed.source {
            ShipSource::Git(GitSpec::Since(r)) => assert_eq!(r, "main"),
            _ => panic!("expected Since(main)"),
        }
    }

    #[test]
    fn since_missing_value_errors() {
        let err = parse_ship_args(&["--since"]).unwrap_err();
        assert!(err.contains("needs a git ref"));
    }

    #[test]
    fn last_takes_a_count() {
        let parsed = parse_ship_args(&["--last", "5"]).unwrap();
        match parsed.source {
            ShipSource::Git(GitSpec::Last(n)) => assert_eq!(n, 5),
            _ => panic!("expected Last(5)"),
        }
    }

    #[test]
    fn last_rejects_zero() {
        let err = parse_ship_args(&["--last", "0"]).unwrap_err();
        assert!(err.contains("> 0"), "got: {err}");
    }

    #[test]
    fn last_rejects_non_numeric() {
        let err = parse_ship_args(&["--last", "many"]).unwrap_err();
        assert!(err.contains("positive integer"), "got: {err}");
    }

    #[test]
    fn cannot_mix_paths_and_git_flag() {
        let err =
            parse_ship_args(&["src/a.rs", "--since", "main"]).unwrap_err();
        assert!(err.contains("either explicit paths OR"));
    }

    #[test]
    fn cannot_combine_two_git_flags() {
        let err = parse_ship_args(&["--modified", "--staged"]).unwrap_err();
        assert!(err.contains("at most one git-range flag"));
    }

    #[test]
    fn empty_args_errors_with_usage() {
        let err = parse_ship_args(&[]).unwrap_err();
        assert!(err.contains("usage"));
    }

    #[test]
    fn unknown_flag_errors() {
        let err = parse_ship_args(&["--bogus"]).unwrap_err();
        assert!(err.contains("unknown flag"));
    }

    #[test]
    fn commit_and_pr_hand_off_to_the_pipeline() {
        use kludge_tab_api::ShipThrough;
        let p = parse_ship_args(&["--commit"]).unwrap();
        assert_eq!(p.through, Some(ShipThrough::Commit));
        assert!(matches!(p.source, ShipSource::Git(GitSpec::Modified)));
        let p = parse_ship_args(&["--pr", "src/a.rs"]).unwrap();
        assert_eq!(p.through, Some(ShipThrough::Pr));
        assert!(matches!(p.source, ShipSource::Paths(ref v) if v.len() == 1));
        let p = parse_ship_args(&["--modified", "--pr"]).unwrap();
        assert!(matches!(p.source, ShipSource::Git(GitSpec::Modified)));
        assert!(
            parse_ship_args(&["--commit", "--pr"])
                .unwrap_err()
                .contains("one of")
        );
        assert!(
            parse_ship_args(&["--pr", "--since", "main"])
                .unwrap_err()
                .contains("paths or --modified")
        );
        // Without them, nothing changes.
        assert_eq!(parse_ship_args(&["--modified"]).unwrap().through, None);
    }
}

#[cfg(test)]
mod child_env_tests {
    use super::*;

    fn run(mut c: tokio::process::Command) -> String {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let out = rt.block_on(async move { c.output().await }).unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The coder loop's test command and `!sh` / `!apply` run with the
    /// session's child env: a value is set, an empty value unsets.
    #[test]
    fn coder_test_and_sh_commands_get_the_child_env() {
        let env = vec![
            ("KLUDGE_CODER_T".to_string(), "from-profile".to_string()),
            ("HOME".to_string(), String::new()),
        ];
        let dir = std::env::temp_dir();
        let argv = vec![
            "sh".to_string(),
            "-c".to_string(),
            "echo ${KLUDGE_CODER_T-none} ${HOME-unset}".to_string(),
        ];
        assert_eq!(
            run(session_command(&argv, &dir, &env)),
            "from-profile unset",
            "the coder loop's test command"
        );
        assert_eq!(
            run(session_sh("echo $KLUDGE_CODER_T", Some(&dir), &env)),
            "from-profile",
            "!sh / !apply"
        );
        assert_eq!(
            run(session_sh("echo ${KLUDGE_CODER_T-none}", None, &[])),
            "none"
        );
    }
}

#[cfg(test)]
mod kg_chat_tests {
    use super::*;
    use kludge_agents::index::Hit;
    use kludge_kg::est_tokens;
    use std::time::{Duration, Instant};

    fn hit(path: &str, symbol: Option<(&str, &str)>, snippet: &str, score: f32, fused: f32) -> Hit {
        Hit {
            repo_root: "/src/api".into(),
            path: path.into(),
            start_line: 1,
            end_line: 3,
            score,
            snippet: snippet.into(),
            symbol: symbol.map(|(_, q)| q.to_string()),
            kind: symbol.map(|(k, _)| k.to_string()),
            fused,
            ..Default::default()
        }
    }

    fn body_of(a: &Attachment) -> (&str, &str) {
        match a {
            Attachment::Text { label, body } => (label, body),
            _ => panic!("not text"),
        }
    }

    /// The attachment stops before the chunk that would pass the budget
    /// (headers counted), names the symbol in the header, and `0` is no
    /// cap.
    #[test]
    fn rag_attachment_stops_at_the_budget_and_names_the_symbol() {
        let chunk = "x".repeat(700); // 200 tokens
        let ranked = vec![
            hit(
                "users.py",
                Some(("method", "UserRepo.find")),
                &chunk,
                0.8,
                1.0,
            ),
            hit("notes.md", None, &chunk, 0.7, 0.5),
            hit("main.py", Some(("function", "main")), &chunk, 0.6, 0.4),
        ];
        let n = kludge_kg::Neighbourhood {
            query: "find a user".into(),
            hits: ranked,
            ..Default::default()
        };
        // Room for the intro and two chunks (their headers counted), not
        // three.
        let budget = est_tokens(RAG_INTRO) + 450;
        let (label, body) = {
            let a = rag_body("find a user", &n, budget).unwrap();
            let (l, b) = body_of(&a);
            (l.to_string(), b.to_string())
        };
        assert!(
            body.contains("--- api/users.py:1-3  method UserRepo.find ---\n"),
            "{body}"
        );
        assert!(body.contains("--- api/notes.md:1-3 ---\n"), "{body}");
        assert!(!body.contains("main.py"), "the third would pass the budget");
        assert!(est_tokens(&body) <= budget);
        assert_eq!(
            label,
            format!("RAG (2 of 3 hits, 0 notes, {budget}-token budget, for: find a user)")
        );
        let a = rag_body("q", &n, 0).unwrap();
        assert!(
            body_of(&a)
                .1
                .contains("--- api/main.py:1-3  function main ---")
        );
        assert_eq!(body_of(&a).0, "RAG (3 hits, 0 notes for: q)");
        // Not even the first fits: no attachment.
        assert!(rag_body("q", &n, est_tokens(RAG_INTRO) + 100).is_none());
        assert!(rag_body("q", &n, 10).is_none());
        // The estimate is kludge-kg's (chars / 3.5, rounded up).
        assert_eq!(est_tokens("abcdefg"), 2);
    }

    /// The RAG order is the hybrid one: a full-text-only hit (cosine 0)
    /// with the best fused score stays first, recency only re-ranks on
    /// top of fused.
    #[test]
    fn rag_ranks_by_fused_then_recency() {
        let hits = vec![
            hit("named.py", Some(("function", "load_user")), "", 0.0, 1.03),
            hit("near.py", None, "", 0.9, 0.032),
            hit("far.py", None, "", 0.8, 0.016),
        ];
        let order = |v: Vec<Hit>| v.into_iter().map(|h| h.path).collect::<Vec<_>>();
        assert_eq!(
            order(rank_for_rag(hits.clone(), 0.0, &|_| 0.0)),
            vec!["named.py", "near.py", "far.py"]
        );
        // A fresh far.py overtakes near.py, never the named hit.
        let fresh = |h: &Hit| if h.path == "far.py" { 1.0 } else { 0.0 };
        assert_eq!(
            order(rank_for_rag(hits, 0.25, &fresh)),
            vec!["named.py", "far.py", "near.py"]
        );
    }

    #[test]
    fn a_search_row_shows_the_repo_the_range_and_the_symbol() {
        let h = hit(
            "users.py",
            Some(("method", "UserRepo.find")),
            "def find():",
            0.53,
            1.0,
        );
        assert_eq!(
            search_row(&h),
            "  1.000  api/users.py:1-3  method UserRepo.find"
        );
        let h = hit("notes.md", None, "  # Users\nmore", 0.4, 0.5);
        assert_eq!(search_row(&h), "  0.500  api/notes.md:1-3  # Users");
    }

    fn services(cfg: Config) -> Arc<crate::app::Services> {
        crate::app::test_support::test_services_with_embed(
            cfg,
            Arc::new(kludge_agents::embeddings::EmbeddingClient::with_fake_model(
                Duration::ZERO,
                Duration::ZERO,
            )),
        )
    }

    fn repo(tag: &str) -> PathBuf {
        let r = crate::search::test_dir(tag);
        std::fs::write(r.join("a.py"), "def load_user(uid):\n    return uid\n").unwrap();
        kludge_agents::index::canonical_root(&r)
    }

    /// Tick the shared pane until `needle` is in its transcript.
    fn wait_for(s: &crate::app::Services, view: &mut ChatView, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let mut chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
            chat.tick(view);
            if chat.transcript_contains(needle) {
                return;
            }
            drop(chat);
            assert!(Instant::now() < deadline, "never saw `{needle}`");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `!file` on a secret file (`.env`) is refused with the withheld
    /// line; nothing is read or queued.
    #[test]
    fn file_refuses_a_secret_file() {
        let a = repo("chat-file-secret");
        std::fs::write(a.join(".env"), "API_KEY=sk-fake-1\n").unwrap();
        let s = services(Config::default());
        let mut view = ChatView::new(SessionCtx::new(a.clone(), "sh".into()), None);
        let mut chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
        chat.run_command_external("file .env", &mut view);
        assert!(chat.transcript_contains(kludge_storage::SECRET_FILE_WITHHELD));
        assert!(!chat.transcript_contains("sk-fake-1"));
        assert!(view.ctx_jobs.is_empty(), "nothing is read");
    }

    /// `!index --all` covers the indexed root and `[coder.index] roots`
    /// on a worker; `!search` rows name the symbol; a 4.x index gets the
    /// rebuild line.
    #[test]
    fn index_all_search_rows_and_the_stale_line() {
        let a = repo("chat-kg-a");
        let b = repo("chat-kg-b");
        let mut cfg = Config::default();
        cfg.coder.index.roots = vec![b.display().to_string()];
        let s = services(cfg);
        s.index.index_repo(&a).unwrap();
        let mut view = ChatView::new(SessionCtx::new(a.clone(), "sh".into()), None);
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external("index --all", &mut view);
        wait_for(&s, &mut view, "chunk(s) in the index");
        {
            let chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
            assert!(chat.transcript_contains(&format!("indexed {}: 0 file(s)", a.display())));
            assert!(chat.transcript_contains(&format!("indexed {}: 1 file(s)", b.display())));
            assert!(!chat.transcript_contains(STALE_INDEX_PREFIX));
        }
        let name = a.file_name().unwrap().to_str().unwrap().to_string();
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external("search load_user", &mut view);
        wait_for(
            &s,
            &mut view,
            &format!("  {name}/a.py:1-2  function load_user"),
        );

        // A 4.x index: the rebuild line on `!search`.
        s.kv.delete("kg/meta", b"index_version").unwrap();
        assert!(s.index.needs_rebuild());
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_command_external("search load_user", &mut view);
        assert!(
            s.chat
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .transcript_contains(&stale_index_line(2))
        );
    }

    /// A note in `notes/items` (the Notes tab's payload, a 16-dim vector
    /// like the fake model's) linking `repo:path#symbol` through
    /// `notes/code_links`, the way the Notes tab writes both.
    pub(crate) fn link_note(
        s: &crate::app::Services,
        (repo, path, symbol): (&str, &str, &str),
        (id, title, body): (&str, &str, &str),
        tags: &[&str],
    ) {
        use kludge_kg::code_links as cl;
        let refs = cl::encode_refs(&[cl::LinkRef {
            id: id.into(),
            title: title.into(),
            line: 1,
        }]);
        s.kv.put_many(
            cl::TABLE,
            &[
                (cl::key(repo, path, symbol), refs),
                (cl::GEN_KEY.to_vec(), b"1".to_vec()),
            ],
        )
        .unwrap();
        put_note(s, id, title, body, tags);
    }

    /// A note row in `notes/items` (no link).
    pub(crate) fn put_note(s: &crate::app::Services, id: &str, title: &str, body: &str, tags: &[&str]) {
        s.vec
            .ensure_vector_table(kludge_storage::NOTES_TABLE, 16)
            .unwrap();
        s.vec
            .upsert(
                kludge_storage::NOTES_TABLE,
                &[kludge_storage::VectorRow {
                    id: id.into(),
                    embedding: vec![0.25; 16],
                    payload: serde_json::json!({
                        "title": title,
                        "body_md": body,
                        "tags": tags,
                        "pinned": false,
                        "attachments": [],
                        "category": "decisions",
                        "created_at": 1,
                        "updated_at": 1,
                    }),
                }],
            )
            .unwrap();
    }

    /// An embedder that is down.
    struct Down;
    impl kludge_kg::Embedder for Down {
        fn embed(&self, _: &str) -> Result<Vec<f32>, String> {
            Err("embedder down".into())
        }
        fn embed_if_resident(&self, t: &str) -> Result<Vec<f32>, String> {
            self.embed(t)
        }
        fn is_resident(&self) -> bool {
            false
        }
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
    }

    /// A help turn whose RAG fails says so in the transcript (`rag:
    /// skipped - <reason>`) and still goes out; one the full text can
    /// answer goes with text matches and says that.
    #[test]
    fn a_failed_rag_says_so_in_the_transcript() {
        let mut cfg = Config::default();
        cfg.agents[0].roles.push("help".into());
        let s = services(cfg.clone());
        let a = repo("chat-rag-down");
        s.index.index_repo(&a).unwrap();
        let down = Arc::new(Index::new(
            s.kv.clone(),
            s.vec.clone(),
            Arc::new(Down),
            cfg.coder.index.clone(),
        ));
        let mut view = ChatView::new(SessionCtx::new(a.clone(), "sh".into()), None);
        {
            let mut chat = s.chat.lock().unwrap_or_else(|e| e.into_inner());
            chat.index = down;
            chat.submit_for_test("zebra quokka", &mut view);
        }
        wait_for(&s, &mut view, "rag: skipped - embedder down");
        s.chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .submit_for_test("where is load_user", &mut view);
        wait_for(
            &s,
            &mut view,
            "rag: vectors unavailable: embedder down; text matches only",
        );
        let _ = std::fs::remove_dir_all(a);
    }

    /// `rag_attachment` over a real index: a decision note linking the
    /// named definition leads, then its signature, then its chunk first
    /// among the chunks (under its symbol header).
    #[test]
    fn rag_attachment_over_the_index_leads_with_the_linked_decision_then_the_symbol() {
        let a = repo("chat-kg-rag");
        std::fs::write(
            a.join("b.py"),
            "def render(page):\n    return page\n\n\ndef other():\n    return 2\n",
        )
        .unwrap();
        let s = services(Config::default());
        s.index.index_repo(&a).unwrap();
        let name = a.file_name().unwrap().to_str().unwrap().to_string();
        link_note(
            &s,
            (&name, "a.py", "load_user"),
            (
                "n1",
                "Decision: user ids are ints",
                "## Context\nids\n\n## Decision\nInts, never strings.\n",
            ),
            &["decision"],
        );
        let att =
            rag_attachment(&s.index, &Config::default(), "where is load_user defined", 2000).0.unwrap();
        let (label, body) = body_of(&att);
        let headers: Vec<&str> = body.lines().filter(|l| l.starts_with("--- ")).collect();
        assert!(
            headers[0].starts_with("--- note: Decision: user ids are ints"),
            "{headers:?}"
        );
        let defs = body.split("--- definitions ---").nth(1).expect("definitions");
        assert!(defs.lines().nth(1).unwrap().contains("load_user"), "{defs}");
        let first_chunk = headers.iter().find(|h| h.contains(".py:")).unwrap();
        assert!(
            first_chunk.ends_with("/a.py:1-2  function load_user ---"),
            "{first_chunk}"
        );
        assert!(label.contains(" notes"), "{label}");
        assert!(!label.contains(" 0 notes"), "{label}");
    }

    /// `!agent`'s planner gets the target repo's hub as its layout (never
    /// the raw tree) and the neighbourhood packed to `[coder]
    /// plan_budget_tokens`; a step's pack holds its own budget.
    #[test]
    fn the_plan_prompt_holds_the_hub_layout_and_the_budgets_hold() {
        let a = repo("chat-kg-plan");
        std::fs::create_dir_all(a.join("pkg/sub")).unwrap();
        std::fs::write(a.join("pkg/sub/deep.py"), "def deep_one():\n    return 1\n").unwrap();
        std::fs::write(
            a.join("pyproject.toml"),
            "[project]\nname = \"planfix\"\ndependencies = [\"requests>=2\"]\n",
        )
        .unwrap();
        for i in 0..6 {
            let body = format!("def load_user_{i}(uid):\n{}", "    x = uid\n".repeat(40));
            std::fs::write(a.join(format!("m{i}.py")), body).unwrap();
        }
        let cfg = Config::default();
        let s = services(cfg.clone());
        s.index.index_repo(&a).unwrap();
        let dir_map = s
            .chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dir_map_for_prompt(&a);
        let name = a.file_name().unwrap().to_str().unwrap().to_string();
        assert!(dir_map.starts_with(&format!("repo: {name}\n")), "{dir_map}");
        assert!(dir_map.contains("package: planfix"), "{dir_map}");
        assert!(dir_map.contains("pkg/  (1 file)"), "{dir_map}");
        assert!(!dir_map.contains("deep.py"), "no raw tree: {dir_map}");
        let capped = hub_layout_text(s.index.hub(&a).as_ref(), 2);
        assert_eq!(capped.lines().count(), 2, "{capped}");
        assert!(capped.lines().last().unwrap().starts_with("... "));

        let get = |budget: usize| {
            spawn_retrieval(s.index.clone(), "load_user".into(), cfg.coder.top_k, budget)
                .recv()
                .unwrap()
                .unwrap()
        };
        let plan = get(cfg.coder.plan_budget_tokens);
        assert!(!plan.hits.is_empty());
        assert!(est_tokens(&plan.context) <= cfg.coder.plan_budget_tokens);
        let prompt = build_prompt(&PromptInputs {
            utterance: "rename load_user",
            rules_block: "",
            repo_root: &a.display().to_string(),
            test_command: &[],
            test_source: "",
            planner: "p",
            coder: "c",
            reviewer: "r",
            hits: &plan.hits,
            context: &plan.context,
            dir_map: &dir_map,
            max_steps: 4,
            max_lines_per_hit: 60,
        });
        assert!(prompt.contains(&dir_map), "the hub layout is the layout");
        assert!(!prompt.contains("├── ") && !prompt.contains("└── "), "no raw tree");
        assert!(prompt.contains(&plan.context), "the pack replaces the per-hit loop");
        assert!(prompt.contains("--- definitions ---"));
        // A step's budget: smaller, and the cut is announced.
        let step = get(cfg.coder.step_budget_tokens);
        assert!(est_tokens(&step.context) <= cfg.coder.step_budget_tokens);
        let tight = get(80);
        assert!(est_tokens(&tight.context) <= 80);
        assert!(tight.summary.contains("left out"), "{}", tight.summary);
        let step_prompt = build_step_prompt(&StepPromptInputs {
            step: &CoderStep::default(),
            step_index: 0,
            total_steps: 1,
            utterance: "u",
            rules_block: "",
            repo_root: "/r",
            hits: &tight.hits,
            context: &tight.context,
            max_lines_per_hit: 60,
        });
        assert!(step_prompt.contains(&tight.context));
    }

    /// The save watcher's re-index calls the index hook (the repo hub
    /// notes) when the batch touched a manifest, not for a source save.
    #[test]
    fn the_save_watcher_calls_the_hook_for_a_manifest_only() {
        assert!(touches_manifest(&[PathBuf::from("/r/pyproject.toml")]));
        assert!(touches_manifest(&[
            PathBuf::from("/r/a.py"),
            PathBuf::from("/r/web/package.json")
        ]));
        assert!(!touches_manifest(&[PathBuf::from("/r/app/main.py")]));
        let a = repo("chat-kg-watch");
        let s = services(Config::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = calls.clone();
        let hook: crate::index_upgrade::RunHook = Arc::new(move |_: &Index| {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        std::fs::write(a.join("pyproject.toml"), "[project]\nname = \"w\"\n").unwrap();
        watch_reindex(
            &s.index,
            &a,
            touches_manifest(&[a.join("pyproject.toml")]),
            Some(&hook),
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        std::fs::write(a.join("a.py"), "def load_user(uid):\n    return uid + 1\n").unwrap();
        watch_reindex(&s.index, &a, touches_manifest(&[a.join("a.py")]), Some(&hook));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(s.index.hub(&a).unwrap().package.as_deref(), Some("w"));
    }
}

/// An index job running is no reason to redraw (it shows nothing until it
/// ends); its end is, once per view.
#[cfg(test)]
mod index_news_tests {
    use super::*;

    #[test]
    fn a_running_index_job_is_not_activity_and_its_end_is_news_once_per_view() {
        let s = crate::app::test_support::test_services();
        let mut a = ChatView::default();
        let mut b = ChatView::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut pane = s.chat.lock().unwrap_or_else(|e| e.into_inner());
        pane.index_jobs.push(IndexJob {
            root: PathBuf::from("/r"),
            rx,
        });
        pane.tick(&mut a);
        assert!(!pane.has_activity(), "a running job keeps no session drawing");
        assert!(!pane.index_news(&mut a));
        tx.send(IndexJobResult::Ok(Default::default())).unwrap();
        pane.tick(&mut a);
        assert_eq!(pane.index_jobs_running(), 0);
        assert!(pane.index_news(&mut a), "the end is news");
        assert!(!pane.index_news(&mut a), "once");
        assert!(pane.index_news(&mut b), "to every view");
    }
}
