//! The `local` agent kind: a small chat model run in-process
//! (`vendor/aalpaca-lite`, feature `bundled-llm`).
//!
//! The `embeddings/lazy.rs` shape, for a generator instead of an
//! embedder:
//!
//! - **Nothing at start.** [`LocalLlm`] holds no model and no thread
//!   until the first turn. That turn starts the `kludge-llm` worker
//!   thread, which loads the model and runs it.
//! - **One model, one thread, turns in order.** Every turn - from any
//!   session, the chat or a Git draft - goes onto one queue; the worker
//!   runs them one after another and streams each turn's text back over
//!   its own channel. Generation never runs on the caller's thread, and
//!   never under the chat lock.
//! - **Idle unload.** After each turn and every [`IDLE_POLL`] while idle,
//!   the worker asks [`LocalLlm::unload_if_idle`] with the injected
//!   clock's now; past `[router.local] idle_unload_minutes` the model is
//!   dropped and the worker thread ends, so an idle server holds neither.
//! - **No model file** is one notice (`local: no model (kludge
//!   fetch-models --llm)`) and an empty turn, so the Git tab's role walk
//!   moves to the next holder.
//!
//! Which GGUF and how to load it is the process-wide [`LocalSettings`]
//! (`[router.local]`), set by whoever holds the config: `Services` at
//! start and on reload, the CLI's `slm` commands. A `kind = "local"`
//! agent's own `model` overrides the model (a directory name under
//! `<models>/llm/`, or a path to a `.gguf`), so two local agents can name
//! two models; the worker reloads when the next turn names another.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use kludge_config::{AgentConfig, LocalLlmConfig, SecondLookMode};
use kludge_tab_api::SessionCtx;
use tokio::runtime::Handle;

use super::{AgentEvent, AgentFactory, Session, Usage, UserMsg, render_context_block};

/// How often an idle worker checks whether its model has expired.
pub const IDLE_POLL: Duration = Duration::from_secs(30);

/// The notice a turn gets when no model file is there.
pub const NO_MODEL: &str = "local: no model (kludge fetch-models --llm)";

/// The notice a turn gets when the repeat guard cut it short (the text
/// before the loop stands: not a failure).
pub const REPEAT_STOPPED: &str = "local: stopped a repeat";

/// The shortest run of pieces the repeat guard counts as a loop.
pub const REPEAT_MIN: usize = 8;
/// The longest.
pub const REPEAT_MAX: usize = 48;

/// The fixed refusal a local help turn is trained to give when its
/// excerpts leave the answer out (`kludge slm dataset --set chat`'s
/// target, and what the second look listens for).
pub const NOT_COVERED: &str = "The excerpts I have don't cover that. Press `?` to search \
kludge's key help, or see the guides (docs/guides/).";

/// [`NOT_COVERED`] up to and including "cover that": a reply starting
/// with it is the refusal.
pub const REFUSAL_PREFIX: &str = "The excerpts I have don't cover that";

/// The label the chat's help excerpt attachment starts with (`kludge
/// reference (N excerpts, ~T tokens)`, kludge-core's `help_corpus`).
pub const HELP_EXCERPTS_LABEL: &str = "kludge reference";

/// What the second look's excerpt attachment starts with, in place of the
/// first turn's intro (`second_look_mode = "ask"`).
pub const SECOND_LOOK_INTRO: &str = "These excerpts are the best matches for the question. Answer \
from them; if they do not answer it, say the excerpts don't cover it.\n\n";

/// The second look's intro for `second_look_mode = "insist"` / `"force"`:
/// no way out to the refusal.
pub const SECOND_LOOK_INSIST_INTRO: &str = "These excerpts hold the answer to the question. \
Answer from them: the key or command first, then a sentence.\n\n";

/// Who wrote a message of a local turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgRole {
    System,
    User,
}

/// Generation choices for one turn.
#[derive(Clone, Debug, PartialEq)]
pub struct GenParams {
    pub max_tokens: usize,
    /// `0.0` = greedy.
    pub temperature: f32,
    pub seed: u64,
    /// Text whose first token (as the model's tokenizer encodes it at the
    /// start of an assistant turn) the reply may not begin with; the
    /// worker resolves it into [`Self::ban_first`] with the loaded model.
    pub ban_first_of: Option<String>,
    /// Token ids the first sampled token may not be (masked at decode step
    /// 0 only).
    pub ban_first: Vec<u32>,
}

/// What a finished turn took.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GenReport {
    pub prompt_tokens: usize,
    pub reused_tokens: usize,
    pub generated_tokens: usize,
    pub prefill: Duration,
    pub first_token: Option<Duration>,
    pub total: Duration,
}

/// A loaded model, as the worker drives it.
pub trait Generator: Send {
    /// Generate a reply to `messages`, handing each piece of text to
    /// `on_token` (which returns `false` to stop).
    fn generate(
        &mut self,
        messages: &[(MsgRole, String)],
        params: &GenParams,
        on_token: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<GenReport, String>;
    /// Bytes the model holds.
    fn resident_bytes(&self) -> u64;
    /// Its compute path, for status lines (`metal` / `cpu`).
    fn path_label(&self) -> &'static str;
    /// The token ids a reply starting with `text` begins with (the first
    /// one, as the tokenizer encodes it at the start of an assistant
    /// turn); empty when the model cannot say.
    fn first_token_ids(&self, _text: &str) -> Vec<u32> {
        Vec::new()
    }
}

/// Which model and how to load it: the turn's key; another key means a
/// reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelKey {
    pub path: PathBuf,
    pub ctx: usize,
    pub threads: usize,
    /// `auto` / `cpu` / `metal`.
    pub compute: String,
}

/// Builds a [`Generator`]; runs on the worker thread, may take seconds.
pub type Loader = Arc<dyn Fn(&ModelKey) -> Result<Box<dyn Generator>, String> + Send + Sync>;
/// The clock idle unload reads (tests inject one).
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// What a local turn streams back.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnEvent {
    Token(String),
    /// The turn could not run (no model, a failed load or generation).
    Notice(String),
    Done(Option<GenReport>),
}

/// One turn on the queue.
pub struct Turn {
    pub key: ModelKey,
    pub messages: Vec<(MsgRole, String)>,
    pub params: GenParams,
    pub cancel: Arc<AtomicBool>,
    pub tx: tokio::sync::mpsc::UnboundedSender<TurnEvent>,
}

/// Where the model is in its lifecycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LlmState {
    NotLoaded,
    Loading,
    Resident {
        model: String,
        bytes: u64,
        path: &'static str,
    },
    Failed(String),
}

enum Slot {
    Unloaded,
    Loading,
    /// `model` is `None` while the worker runs a turn on it.
    Resident {
        key: ModelKey,
        model: Option<Box<dyn Generator>>,
        bytes: u64,
        path: &'static str,
    },
    Failed {
        key: ModelKey,
        why: String,
    },
}

/// The process's one local model: see the module docs.
pub struct LocalLlm {
    loader: Loader,
    clock: Clock,
    idle: Mutex<Duration>,
    /// The queue's sender while a worker runs.
    queue: Mutex<Option<mpsc::Sender<Turn>>>,
    slot: Mutex<Slot>,
    last_used: Mutex<Instant>,
    loads: AtomicU32,
    workers: AtomicU32,
}

impl LocalLlm {
    /// A model slot that loads through `loader`, reads time from `clock`
    /// and drops the model after `idle` without a turn (`ZERO` = keep).
    pub fn new(loader: Loader, clock: Clock, idle: Duration) -> Arc<Self> {
        let now = clock();
        Arc::new(Self {
            loader,
            clock,
            idle: Mutex::new(idle),
            queue: Mutex::new(None),
            slot: Mutex::new(Slot::Unloaded),
            last_used: Mutex::new(now),
            loads: AtomicU32::new(0),
            workers: AtomicU32::new(0),
        })
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the idle interval (a config reload).
    pub fn set_idle(&self, idle: Duration) {
        *self.idle.lock().unwrap_or_else(|e| e.into_inner()) = idle;
    }

    /// Where the model is.
    pub fn state(&self) -> LlmState {
        match &*self.slot() {
            Slot::Unloaded => LlmState::NotLoaded,
            Slot::Loading => LlmState::Loading,
            Slot::Resident {
                key, bytes, path, ..
            } => LlmState::Resident {
                model: model_label(&key.path),
                bytes: *bytes,
                path,
            },
            Slot::Failed { why, .. } => LlmState::Failed(why.clone()),
        }
    }

    /// Completed loads so far (tests assert on it).
    pub fn load_count(&self) -> u32 {
        self.loads.load(Ordering::Relaxed)
    }

    /// Worker threads started so far (tests assert on it).
    pub fn worker_count(&self) -> u32 {
        self.workers.load(Ordering::Relaxed)
    }

    /// Queue `turn`; starts the worker when none runs. Never blocks on
    /// a load or a generation.
    pub fn submit(self: &Arc<Self>, turn: Turn) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let turn = match q.as_ref() {
            Some(tx) => match tx.send(turn) {
                Ok(()) => return,
                Err(mpsc::SendError(t)) => t,
            },
            None => turn,
        };
        let (tx, rx) = mpsc::channel::<Turn>();
        let _ = tx.send(turn);
        *q = Some(tx);
        drop(q);
        let me = self.clone();
        self.workers.fetch_add(1, Ordering::Relaxed);
        let spawned = std::thread::Builder::new()
            .name("kludge-llm".into())
            .spawn(move || {
                // A draft is background work: never ahead of a frame.
                kludge_tab_api::qos::background_work();
                me.work(rx)
            });
        if let Err(e) = spawned {
            log(&format!("llm: worker thread: {e}"));
            *self.queue.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    fn work(self: Arc<Self>, rx: mpsc::Receiver<Turn>) {
        loop {
            match rx.recv_timeout(IDLE_POLL) {
                Ok(turn) => self.run_turn(turn),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            let now = (self.clock)();
            if self.unload_if_idle(now) || self.nothing_loaded() {
                // Hand the queue back under its lock: a turn sent before
                // the lock is ours runs here; after it, `submit` starts a
                // new worker.
                let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                match rx.try_recv() {
                    Ok(turn) => {
                        drop(q);
                        self.run_turn(turn);
                        continue;
                    }
                    Err(_) => {
                        *q = None;
                        return;
                    }
                }
            }
        }
    }

    fn nothing_loaded(&self) -> bool {
        matches!(&*self.slot(), Slot::Unloaded | Slot::Failed { .. })
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = (self.clock)();
    }

    fn run_turn(&self, turn: Turn) {
        if !turn.key.path.is_file() {
            let _ = turn.tx.send(TurnEvent::Notice(NO_MODEL.into()));
            let _ = turn.tx.send(TurnEvent::Done(None));
            return;
        }
        if let Err(why) = self.ensure_loaded(&turn.key) {
            let _ = turn
                .tx
                .send(TurnEvent::Notice(format!("local: loading {} failed: {why}", model_label(&turn.key.path))));
            let _ = turn.tx.send(TurnEvent::Done(None));
            return;
        }
        // The model leaves the slot while it runs (the slot still reads
        // resident), so a status read never waits on a generation and
        // `unload_if_idle` cannot drop it mid-turn; it goes back after.
        let taken = match &mut *self.slot() {
            Slot::Resident { model, .. } => model.take(),
            _ => None,
        };
        let Some(mut model) = taken else {
            let _ = turn.tx.send(TurnEvent::Notice("local: model not resident".into()));
            let _ = turn.tx.send(TurnEvent::Done(None));
            return;
        };
        self.touch();
        // The repeat guard holds back pieces that repeat what came just
        // before, so a loop cut at its third copy leaves one copy shown.
        let mut guard = RepeatGuard::default();
        let out = {
            let tx = turn.tx.clone();
            let cancel = turn.cancel.clone();
            let guard = &mut guard;
            let mut on_token = move |t: &str| -> bool {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                let (release, stop) = guard.push(t);
                if !release.is_empty() && tx.send(TurnEvent::Token(release)).is_err() {
                    return false;
                }
                !stop
            };
            let mut params = turn.params.clone();
            if let Some(text) = &params.ban_first_of {
                params.ban_first = model.first_token_ids(text);
            }
            model.generate(&turn.messages, &params, &mut on_token)
        };
        if guard.stopped() {
            let _ = turn.tx.send(TurnEvent::Notice(REPEAT_STOPPED.into()));
        } else {
            let rest = guard.finish();
            if !rest.is_empty() {
                let _ = turn.tx.send(TurnEvent::Token(rest));
            }
        }
        if let Slot::Resident {
            model: slot_model,
            bytes,
            ..
        } = &mut *self.slot()
        {
            *bytes = model.resident_bytes().max(*bytes);
            *slot_model = Some(model);
        }
        self.touch();
        match out {
            Ok(report) => {
                let _ = turn.tx.send(TurnEvent::Done(Some(report)));
            }
            Err(e) => {
                let _ = turn.tx.send(TurnEvent::Notice(format!("local: {e}")));
                let _ = turn.tx.send(TurnEvent::Done(None));
            }
        }
    }

    fn ensure_loaded(&self, key: &ModelKey) -> Result<(), String> {
        {
            let slot = self.slot();
            match &*slot {
                Slot::Resident { key: k, .. } if k == key => return Ok(()),
                Slot::Failed { key: k, why } if k == key => return Err(why.clone()),
                _ => {}
            }
        }
        // Drop the old model before the new one maps: two at once would
        // double the memory for the length of a load.
        *self.slot() = Slot::Loading;
        let started = Instant::now();
        match (self.loader)(key) {
            Ok(model) => {
                let bytes = model.resident_bytes();
                let path = model.path_label();
                self.loads.fetch_add(1, Ordering::Relaxed);
                log(&format!(
                    "llm: loaded {} on {path} ({} ms, {} MB)",
                    model_label(&key.path),
                    started.elapsed().as_millis(),
                    bytes >> 20
                ));
                *self.slot() = Slot::Resident {
                    key: key.clone(),
                    model: Some(model),
                    bytes,
                    path,
                };
                Ok(())
            }
            Err(why) => {
                log(&format!("llm: loading {} failed: {why}", model_label(&key.path)));
                *self.slot() = Slot::Failed {
                    key: key.clone(),
                    why: why.clone(),
                };
                Err(why)
            }
        }
    }

    /// Drop the model when it has sat unused past the idle interval as of
    /// `now`. Returns true when it unloaded. A turn in progress holds the
    /// model outside the slot and is never interrupted.
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        let idle = *self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.is_zero() {
            return false;
        }
        let last = *self.last_used.lock().unwrap_or_else(|e| e.into_inner());
        let idle_for = now.saturating_duration_since(last);
        if idle_for <= idle {
            return false;
        }
        let mut slot = self.slot();
        let label = match &*slot {
            Slot::Resident {
                key,
                model: Some(_),
                ..
            } => model_label(&key.path),
            _ => return false,
        };
        *slot = Slot::Unloaded;
        drop(slot);
        log(&format!("llm: unloaded {label} (idle {} s)", idle_for.as_secs()));
        true
    }
}

/// Watches a turn's streamed pieces for a loop - greedy decoding with no
/// repetition penalty can repeat a phrase until the token cap. When the
/// last `p` pieces (`REPEAT_MIN..=REPEAT_MAX`) repeat back to back for the
/// third time, the turn stops at the end of the first copy. Pieces that
/// match the piece `p` back are held until the match breaks (then they
/// pass on), so the shown text never holds the second or third copy.
#[derive(Debug)]
pub struct RepeatGuard {
    pieces: Vec<String>,
    /// Per period `p`: how many trailing pieces equal the piece `p` back.
    runs: Vec<usize>,
    /// Pieces passed on so far.
    emitted: usize,
    stopped: bool,
}

impl Default for RepeatGuard {
    fn default() -> Self {
        Self {
            pieces: Vec::new(),
            runs: vec![0; REPEAT_MAX + 1],
            emitted: 0,
            stopped: false,
        }
    }
}

impl RepeatGuard {
    /// Take one piece: the text now safe to pass on (maybe empty), and
    /// whether the turn must stop (a third back-to-back copy).
    pub fn push(&mut self, piece: &str) -> (String, bool) {
        if self.stopped {
            return (String::new(), true);
        }
        let n = self.pieces.len();
        self.pieces.push(piece.to_string());
        let mut hold = 0;
        for p in REPEAT_MIN..=REPEAT_MAX {
            if n >= p && self.pieces[n] == self.pieces[n - p] {
                self.runs[p] += 1;
            } else {
                self.runs[p] = 0;
            }
            if self.runs[p] >= 2 * p {
                // Three copies of the last `p` pieces: keep the first.
                self.stopped = true;
                let cut = self.pieces.len() - 2 * p;
                return (self.release(cut), true);
            }
            hold = hold.max(self.runs[p]);
        }
        let upto = self.pieces.len().saturating_sub(hold);
        (self.release(upto), false)
    }

    /// Everything still held (the turn ended without a loop).
    pub fn finish(&mut self) -> String {
        if self.stopped {
            return String::new();
        }
        let n = self.pieces.len();
        self.release(n)
    }

    /// Whether a loop stopped the turn.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn release(&mut self, upto: usize) -> String {
        if upto <= self.emitted {
            return String::new();
        }
        let s = self.pieces[self.emitted..upto].concat();
        self.emitted = upto;
        s
    }
}

/// A model's name for status lines: its directory (`<model>/model.gguf`)
/// or file stem.
pub fn model_label(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    if stem.as_deref() == Some("model") {
        if let Some(dir) = path.parent().and_then(|p| p.file_name()) {
            return dir.to_string_lossy().into_owned();
        }
    }
    stem.unwrap_or_else(|| path.display().to_string())
}

/// `[router.local]` resolved against the models directory: what every
/// local turn of this process loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalSettings {
    pub config: LocalLlmConfig,
    /// The bundled embedder's `resolved_model_dir` (`~/.kludge/models`).
    pub models_dir: PathBuf,
}

impl LocalSettings {
    /// The key a turn of agent `cfg` loads: the agent's own `model` (a
    /// `.gguf` path, or a directory name under `<models>/llm/`) when set,
    /// else `[router.local]`'s. The default model's name resolves through
    /// `kludge_config::resolve_named_model` (an installed earlier default
    /// while it is missing). `None`: no model is named anywhere.
    pub fn key_for(&self, cfg: &AgentConfig) -> Option<ModelKey> {
        let own = cfg.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let path = match own {
            Some(m) if m.ends_with(".gguf") || m.contains('/') => {
                Some(PathBuf::from(shellexpand_home(m)))
            }
            Some(m) => Some(kludge_config::resolve_named_model(&self.models_dir, m).path),
            None => self.config.resolve_model(&self.models_dir).map(|r| r.path),
        }?;
        Some(ModelKey {
            path,
            ctx: self.config.ctx,
            threads: self.config.threads,
            compute: self.config.compute.clone(),
        })
    }

    /// The default model `[router.local]` names but has not installed,
    /// while an earlier default stands in for it.
    pub fn stand_in_for(&self) -> Option<&'static str> {
        self.config
            .resolve_model(&self.models_dir)
            .and_then(|r| r.stands_in_for)
    }
}

fn shellexpand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => p.to_string(),
    }
}

struct Global {
    llm: Arc<LocalLlm>,
    settings: Mutex<Option<LocalSettings>>,
}

static GLOBAL: OnceLock<Global> = OnceLock::new();

fn global() -> &'static Global {
    GLOBAL.get_or_init(|| Global {
        llm: LocalLlm::new(
            real_loader(),
            Arc::new(Instant::now),
            LocalLlmConfig::default().idle_unload(),
        ),
        settings: Mutex::new(None),
    })
}

/// Set the process's `[router.local]` (start, reload, a CLI command).
/// Cheap: builds nothing, loads nothing.
pub fn configure(settings: LocalSettings) {
    let g = global();
    g.llm.set_idle(settings.config.idle_unload());
    *g.settings.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
}

/// The process's settings, when [`configure`] ran.
pub fn settings() -> Option<LocalSettings> {
    GLOBAL
        .get()
        .and_then(|g| g.settings.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// The process's model slot, if anything has asked for it.
pub fn global_llm() -> Option<Arc<LocalLlm>> {
    GLOBAL.get().map(|g| g.llm.clone())
}

/// `kludge server status`'s line: `llm: <model> resident (metal), 2.4 GB`,
/// `llm: not loaded`, `llm: loading`, `llm: failed: <why>`, or `llm: not in
/// this build`; [`status_line_for`] adds the stand-in note.
pub fn status_line() -> String {
    if !cfg!(feature = "bundled-llm") {
        return "llm: not in this build".into();
    }
    let state = global_llm().map_or(LlmState::NotLoaded, |l| l.state());
    status_line_for(&state, settings().as_ref())
}

/// [`state_line`], then - while an earlier default stands in for the
/// missing default model - ` (llama3.2-3b-v3 not installed: kludge
/// fetch-models --llm)`.
pub fn status_line_for(state: &LlmState, settings: Option<&LocalSettings>) -> String {
    let line = state_line(state);
    match settings.and_then(LocalSettings::stand_in_for) {
        Some(missing) => format!("{line} ({missing} not installed: kludge fetch-models --llm)"),
        None => line,
    }
}

/// [`status_line`] for a given state.
pub fn state_line(state: &LlmState) -> String {
    match state {
        LlmState::NotLoaded => "llm: not loaded".into(),
        LlmState::Loading => "llm: loading".into(),
        LlmState::Resident { model, bytes, path } => format!(
            "llm: {model} resident ({path}), {:.1} GB",
            *bytes as f64 / (1u64 << 30) as f64
        ),
        LlmState::Failed(why) => format!("llm: failed: {why}"),
    }
}

#[cfg(feature = "bundled-llm")]
fn real_loader() -> Loader {
    Arc::new(|key: &ModelKey| {
        let compute = match key.compute.as_str() {
            "cpu" => aalpaca_lite::model::ComputeChoice::Cpu,
            "metal" => aalpaca_lite::model::ComputeChoice::Metal,
            _ => aalpaca_lite::model::ComputeChoice::Auto,
        };
        let opts = aalpaca_lite::LoadOpts {
            ctx: key.ctx,
            threads: key.threads,
            compute,
            ..Default::default()
        };
        aalpaca_lite::Model::load(&key.path, &opts)
            .map(|m| Box::new(m) as Box<dyn Generator>)
            .map_err(|e| e.to_string())
    })
}

#[cfg(not(feature = "bundled-llm"))]
fn real_loader() -> Loader {
    Arc::new(|_: &ModelKey| Err("this kludge was built without bundled-llm".to_string()))
}

#[cfg(feature = "bundled-llm")]
impl Generator for aalpaca_lite::Model {
    fn generate(
        &mut self,
        messages: &[(MsgRole, String)],
        params: &GenParams,
        on_token: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<GenReport, String> {
        use aalpaca_lite::ChatMessage;
        let msgs: Vec<ChatMessage> = messages
            .iter()
            .map(|(r, c)| match r {
                MsgRole::System => ChatMessage::system(c.clone()),
                MsgRole::User => ChatMessage::user(c.clone()),
            })
            .collect();
        let opts = aalpaca_lite::GenOpts {
            max_tokens: params.max_tokens,
            temperature: params.temperature,
            seed: params.seed,
            think: false,
            stop: Vec::new(),
            ban_first: params.ban_first.clone(),
        };
        // The exact check, with the model's own tokenizer: the prompt and
        // the longest reply must fit the window. Over it, the turn is
        // refused whole (one notice), never truncated.
        let ids = self.encode_prompt(&msgs, opts.think);
        check_fits(ids.len(), params.max_tokens, self.window())?;
        self.generate_ids(&ids, &opts, None, on_token)
            .map_err(|e| e.to_string())?;
        let s = self.last_stats();
        Ok(GenReport {
            prompt_tokens: s.prompt_tokens,
            reused_tokens: s.reused_tokens,
            generated_tokens: s.generated_tokens,
            prefill: s.prefill,
            first_token: s.first_token,
            total: s.total,
        })
    }

    fn resident_bytes(&self) -> u64 {
        aalpaca_lite::Model::resident_bytes(self)
    }

    fn first_token_ids(&self, text: &str) -> Vec<u32> {
        // The assistant turn's opening as the template renders it, then the
        // same with `text` after it: the token that follows the opening.
        let msgs = [aalpaca_lite::ChatMessage::user("x".to_string())];
        let opening = self.render(&msgs, false);
        let tk = self.tokenizer();
        let head = tk.encode(&opening);
        let full = tk.encode(&format!("{opening}{text}"));
        match full.get(head.len()) {
            Some(&id) if full.starts_with(&head) => vec![id],
            _ => tk.encode(text).into_iter().take(1).collect(),
        }
    }

    fn path_label(&self) -> &'static str {
        self.compute_path().as_str()
    }
}

/// The user message a local turn sends: the context block (the tab's
/// context, then the attachments), a blank line, the question. The chat's
/// size check and `kludge slm dataset --set chat` build it with this too.
pub fn user_message(
    ctx: &Option<kludge_tab_api::ChatContext>,
    attachments: &[kludge_tab_api::Attachment],
    text: &str,
) -> String {
    let mut user = render_context_block(ctx, attachments);
    if !user.is_empty() {
        user.push('\n');
    }
    user.push_str(text);
    user
}

/// Whether `reply` is the fixed refusal ([`REFUSAL_PREFIX`], leading
/// whitespace ignored).
pub fn is_refusal(reply: &str) -> bool {
    reply.trim_start().starts_with(REFUSAL_PREFIX)
}

/// Whether an attachment label is the chat's help excerpts
/// ([`HELP_EXCERPTS_LABEL`], alone or followed by ` (...)`).
pub fn is_help_excerpts(label: &str) -> bool {
    label
        .strip_prefix(HELP_EXCERPTS_LABEL)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
}

/// Whether `line` is an excerpt header: `--- <section> (<source>) ---`.
fn is_excerpt_header(line: &str) -> bool {
    line.len() > 8 && line.starts_with("--- ") && line.ends_with(") ---") && line.contains(" (")
}

/// The excerpts of a help attachment body, in order (best first, as
/// packed): each `--- <section> (<source>) ---` header with its body, the
/// trailing blank lines trimmed; the intro before the first header is
/// dropped.
pub fn excerpt_sections(text: &str) -> Vec<&str> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if is_excerpt_header(line.trim_end_matches(['\n', '\r'])) {
            starts.push(at);
        }
        at += line.len();
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let end = starts.get(k + 1).copied().unwrap_or(text.len());
            text[s..end].trim_end()
        })
        .collect()
}

/// The excerpts of the best `n` sections: a section's parts (consecutive
/// excerpts under one header, as the packer keeps them) count once.
fn best_sections<'a>(excerpts: &[&'a str], n: usize) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut last: Option<&str> = None;
    let mut sections = 0;
    for e in excerpts {
        let header = e.lines().next().unwrap_or("");
        if last != Some(header) {
            if sections == n {
                break;
            }
            sections += 1;
            last = Some(header);
        }
        out.push(*e);
    }
    out
}

/// The backticked spans of `text` (`` `zM` `` -> `zM`).
pub fn backticks(text: &str) -> Vec<String> {
    text.split('`')
        .enumerate()
        .filter(|(i, s)| i % 2 == 1 && !s.trim().is_empty())
        .map(|(_, s)| s.to_string())
        .collect()
}

/// Text as the key check compares it: runs of whitespace as one space (a
/// table pads `auto_indent    = true`, a span wraps a line) and a table's
/// escaped `\|` as `|`.
pub fn loose(text: &str) -> String {
    text.replace("\\|", "|")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `text` holds `key` as a whole key: not inside a word (`s` is
/// not in "stage", but is in `` `s/u` ``).
pub fn has_key(text: &str, key: &str) -> bool {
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

/// Whether every backticked span of `answer` (through [`loose`]) is a
/// whole key ([`has_key`]) of one of `texts` (each already through
/// [`loose`]); `None` when the answer names no key. `kludge slm recall`'s
/// `keys`, the chat dataset's miss test and the second look's guard.
pub fn keys_grounded(answer: &str, texts: &[&str]) -> Option<bool> {
    let keys = backticks(answer);
    (!keys.is_empty()).then(|| {
        keys.iter().all(|k| {
            let k = loose(k);
            texts.iter().any(|t| has_key(t, &k))
        })
    })
}

/// Whether a prompt of `prompt` tokens leaves room for a `max_tokens`
/// reply in a `window`-token K/V window; the refusal names the numbers.
pub fn check_fits(prompt: usize, max_tokens: usize, window: usize) -> Result<(), String> {
    let room = window.saturating_sub(max_tokens);
    if prompt > room {
        return Err(format!(
            "prompt is {prompt} tokens, over the {room} that fit (ctx {window} - max_tokens {max_tokens})"
        ));
    }
    Ok(())
}

/// The `local` kind's factory (registered under `bundled-llm`).
pub struct LocalFactory;

impl AgentFactory for LocalFactory {
    fn kind(&self) -> &str {
        "local"
    }

    fn spawn(&self, cfg: &AgentConfig, rt: &Handle, _ctx: &SessionCtx) -> Result<Session, String> {
        let settings = settings().unwrap_or_else(|| LocalSettings {
            config: LocalLlmConfig::default(),
            models_dir: PathBuf::new(),
        });
        Ok(spawn_on(global().llm.clone(), settings, cfg, rt))
    }
}

/// A session whose turns run on `llm` with `settings` (the factory's,
/// and tests' with a fake loader).
///
/// A help turn (one carrying the chat's excerpt attachment,
/// [`is_help_excerpts`]) of an agent with `second_look > 0` holds its
/// streamed text back while it could still be the fixed refusal
/// ([`REFUSAL_PREFIX`]) and releases it the moment it diverges. A reply
/// that is the refusal is asked again once over only the best
/// `second_look` sections of the excerpts ([`SECOND_LOOK_INTRO`], or
/// [`SECOND_LOOK_INSIST_INTRO`] by `second_look_mode`; `force` also bans
/// the refusal's first token); that
/// answer is shown unless it refuses again or (`second_look_guard`) names
/// a backticked key neither those sections nor the system prompt hold -
/// then the refusal stands. Every other turn streams as it is generated.
pub fn spawn_on(llm: Arc<LocalLlm>, settings: LocalSettings, cfg: &AgentConfig, rt: &Handle) -> Session {
    let (event_tx, event_rx) = std::sync::mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();
    let agent = cfg.clone();
    let params = GenParams {
        max_tokens: settings.config.max_tokens.max(1),
        temperature: 0.0,
        seed: 0,
        ban_first_of: None,
        ban_first: Vec::new(),
    };
    let look = SecondLook {
        sections: cfg.second_look,
        // `force` always guards: it pushes hardest toward an answer.
        guard: cfg.second_look_guard || cfg.second_look_mode == SecondLookMode::Force,
        mode: cfg.second_look_mode,
    };
    let name = cfg.name.clone();
    rt.spawn(async move {
        let cancel = Arc::new(AtomicBool::new(false));
        while let Some(msg) = user_rx.recv().await {
            match msg {
                UserMsg::Cancel => cancel.store(true, Ordering::Relaxed),
                UserMsg::Reset => {
                    let _ = event_tx.send(AgentEvent::System(format!("{name}: reset")));
                }
                UserMsg::Prompt {
                    text,
                    ctx,
                    attachments,
                    system_prompt,
                } => {
                    cancel.store(false, Ordering::Relaxed);
                    // Resolved per turn: a model installed meanwhile (the
                    // default replacing its stand-in) is the next turn's.
                    let Some(key) = settings.key_for(&agent) else {
                        let _ = event_tx.send(AgentEvent::Error(NO_MODEL.into()));
                        let _ = event_tx.send(AgentEvent::Done { usage: None });
                        continue;
                    };
                    let system = system_prompt.filter(|s| !s.trim().is_empty());
                    let user = user_message(&ctx, &attachments, &text);
                    let mut generation = Generation {
                        llm: &llm,
                        key,
                        params: &params,
                        cancel: &cancel,
                    };
                    let excerpts = if look.sections > 0 {
                        attachments.iter().position(|a| {
                            matches!(a, kludge_tab_api::Attachment::Text { label, .. } if is_help_excerpts(label))
                        })
                    } else {
                        None
                    };
                    let alive = match excerpts {
                        None => stream_turn(&mut generation, turn_messages(&system, user), &event_tx).await,
                        Some(at) => {
                            let turn = HelpTurn {
                                text: &text,
                                ctx: &ctx,
                                attachments: &attachments,
                                at,
                                system: &system,
                                look,
                            };
                            help_turn(&mut generation, turn, user, &event_tx).await
                        }
                    };
                    if !alive {
                        return;
                    }
                }
            }
        }
    });
    Session {
        agent_name: cfg.name.clone(),
        user_tx,
        event_rx,
    }
}

/// An agent's second-look settings (`[[agents]] second_look`,
/// `second_look_guard`, `second_look_mode`).
#[derive(Clone, Copy, Debug)]
struct SecondLook {
    sections: usize,
    guard: bool,
    mode: SecondLookMode,
}

impl SecondLook {
    /// The intro the narrowed excerpts go under.
    fn intro(&self) -> &'static str {
        match self.mode {
            SecondLookMode::Ask => SECOND_LOOK_INTRO,
            SecondLookMode::Insist | SecondLookMode::Force => SECOND_LOOK_INSIST_INTRO,
        }
    }

    /// The second generation's params: `force` bans the refusal's first
    /// token.
    fn params(&self, base: &GenParams) -> GenParams {
        let mut p = base.clone();
        if self.mode == SecondLookMode::Force {
            p.ban_first_of = Some(REFUSAL_PREFIX.to_string());
        }
        p
    }
}

/// What every generation of one session turn shares.
struct Generation<'a> {
    llm: &'a Arc<LocalLlm>,
    key: ModelKey,
    params: &'a GenParams,
    cancel: &'a Arc<AtomicBool>,
}

impl Generation<'_> {
    /// Queue one generation of `messages`; its events come back on the
    /// receiver.
    fn submit(&mut self, messages: Vec<(MsgRole, String)>) -> tokio::sync::mpsc::UnboundedReceiver<TurnEvent> {
        let params = self.params.clone();
        self.submit_with(messages, params)
    }

    /// [`Self::submit`] with params of its own (the second look's).
    fn submit_with(
        &mut self,
        messages: Vec<(MsgRole, String)>,
        params: GenParams,
    ) -> tokio::sync::mpsc::UnboundedReceiver<TurnEvent> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.llm.submit(Turn {
            key: self.key.clone(),
            messages,
            params,
            cancel: self.cancel.clone(),
            tx,
        });
        rx
    }
}

/// A help turn's parts, for the second look.
struct HelpTurn<'a> {
    text: &'a str,
    ctx: &'a Option<kludge_tab_api::ChatContext>,
    attachments: &'a [kludge_tab_api::Attachment],
    /// The excerpt attachment's index in `attachments`.
    at: usize,
    system: &'a Option<String>,
    look: SecondLook,
}

fn turn_messages(system: &Option<String>, user: String) -> Vec<(MsgRole, String)> {
    let mut messages = Vec::new();
    if let Some(sp) = system {
        messages.push((MsgRole::System, sp.clone()));
    }
    messages.push((MsgRole::User, user));
    messages
}

/// A worker notice as the session forwards it: a cut loop is a note, not
/// a failure (the text before it stands).
fn notice_event(n: String) -> AgentEvent {
    if n == REPEAT_STOPPED {
        AgentEvent::System(n)
    } else {
        AgentEvent::Error(n)
    }
}

/// The usage of a turn's generations, summed (`None` when none reported).
fn usage_of(reports: &[&Option<GenReport>]) -> Option<Usage> {
    let got: Vec<&GenReport> = reports.iter().filter_map(|r| r.as_ref()).collect();
    (!got.is_empty()).then(|| Usage {
        input_tokens: got.iter().map(|r| r.prompt_tokens as u32).sum(),
        output_tokens: got.iter().map(|r| r.generated_tokens as u32).sum(),
    })
}

/// One generation streamed as it comes (every turn without help excerpts,
/// and every turn with `second_look = 0`). False when the session's
/// receiver is gone.
async fn stream_turn(
    generation: &mut Generation<'_>,
    messages: Vec<(MsgRole, String)>,
    event_tx: &std::sync::mpsc::Sender<AgentEvent>,
) -> bool {
    let mut rx = generation.submit(messages);
    while let Some(ev) = rx.recv().await {
        let done = matches!(ev, TurnEvent::Done(_));
        let out = match ev {
            TurnEvent::Token(t) => AgentEvent::Token(t),
            TurnEvent::Notice(n) => notice_event(n),
            TurnEvent::Done(r) => AgentEvent::Done {
                usage: usage_of(&[&r]),
            },
        };
        if event_tx.send(out).is_err() {
            return false;
        }
        if done {
            break;
        }
    }
    true
}

/// Holds a reply's pieces back while the text so far could still be the
/// fixed refusal; the first piece that rules it out releases them.
#[derive(Debug, Default)]
struct RefusalHold {
    held: String,
    diverged: bool,
}

impl RefusalHold {
    /// Take a piece: the text now safe to show (maybe empty).
    fn push(&mut self, piece: &str) -> String {
        if self.diverged {
            return piece.to_string();
        }
        self.held.push_str(piece);
        let so_far = self.held.trim_start();
        if REFUSAL_PREFIX.starts_with(so_far) || so_far.starts_with(REFUSAL_PREFIX) {
            return String::new();
        }
        self.diverged = true;
        std::mem::take(&mut self.held)
    }

    /// Whether the reply held so far is the refusal.
    fn is_refusal(&self) -> bool {
        !self.diverged && is_refusal(&self.held)
    }

    /// Everything still held.
    fn release(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

/// Why a second look's answer was not shown (the refusal stood).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    NoAnswer,
    RefusedAgain,
    Ungrounded,
}

/// A help turn: the first generation through a [`RefusalHold`]; a
/// refusal gets the second look. False when the session's receiver is
/// gone.
async fn help_turn(
    generation: &mut Generation<'_>,
    turn: HelpTurn<'_>,
    user: String,
    event_tx: &std::sync::mpsc::Sender<AgentEvent>,
) -> bool {
    let send = |ev: AgentEvent| event_tx.send(ev).is_ok();
    let mut rx = generation.submit(turn_messages(turn.system, user));
    let mut hold = RefusalHold::default();
    let mut first: Option<GenReport> = None;
    // A notice (an error, a cut loop) means no clean refusal to look past.
    let mut clean = true;
    while let Some(ev) = rx.recv().await {
        match ev {
            TurnEvent::Token(t) => {
                let out = hold.push(&t);
                if !out.is_empty() && !send(AgentEvent::Token(out)) {
                    return false;
                }
            }
            TurnEvent::Notice(n) => {
                clean = false;
                let out = hold.release();
                if !out.is_empty() && !send(AgentEvent::Token(out)) {
                    return false;
                }
                if !send(notice_event(n)) {
                    return false;
                }
            }
            TurnEvent::Done(r) => {
                first = r;
                break;
            }
        }
    }
    let refused = clean && hold.is_refusal() && !generation.cancel.load(Ordering::Relaxed);
    let refusal = hold.release();
    let narrowed = match turn.attachments.get(turn.at) {
        Some(kludge_tab_api::Attachment::Text { body, .. }) if refused => {
            best_sections(&excerpt_sections(body), turn.look.sections)
        }
        _ => Vec::new(),
    };
    if narrowed.is_empty() {
        if !refusal.is_empty() && !send(AgentEvent::Token(refusal)) {
            return false;
        }
        return send(AgentEvent::Done {
            usage: usage_of(&[&first]),
        });
    }

    // The second look: the same system prompt, context and question, the
    // excerpts cut to the best sections under their own intro.
    let narrowed = narrowed
        .iter()
        .map(|s| format!("{s}\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut attachments = turn.attachments.to_vec();
    if let kludge_tab_api::Attachment::Text { body, .. } = &mut attachments[turn.at] {
        *body = format!("{}{narrowed}", turn.look.intro());
    }
    let user = user_message(turn.ctx, &attachments, turn.text);
    let params = turn.look.params(generation.params);
    let mut rx = generation.submit_with(turn_messages(turn.system, user), params);
    let mut pieces: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut failed = false;
    let mut second: Option<GenReport> = None;
    while let Some(ev) = rx.recv().await {
        match ev {
            TurnEvent::Token(t) => pieces.push(t),
            TurnEvent::Notice(n) if n == REPEAT_STOPPED => notes.push(n),
            TurnEvent::Notice(_) => failed = true,
            TurnEvent::Done(r) => {
                second = r;
                break;
            }
        }
    }
    let answer = pieces.concat();
    let system = loose(turn.system.as_deref().unwrap_or(""));
    let kept = if failed || generation.cancel.load(Ordering::Relaxed) {
        Some(Kept::NoAnswer)
    } else if is_refusal(&answer) {
        Some(Kept::RefusedAgain)
    } else if turn.look.guard && keys_grounded(&answer, &[&loose(&narrowed), &system]) == Some(false) {
        Some(Kept::Ungrounded)
    } else {
        None
    };
    match kept {
        None => {
            log("llm: second look answered");
            for p in pieces {
                if !send(AgentEvent::Token(p)) {
                    return false;
                }
            }
            for n in notes {
                if !send(AgentEvent::System(n)) {
                    return false;
                }
            }
        }
        Some(why) => {
            log(&format!("llm: second look kept the refusal ({why:?})"));
            if !send(AgentEvent::Token(refusal)) {
                return false;
            }
        }
    }
    send(AgentEvent::Done {
        usage: usage_of(&[&first, &second]),
    })
}

fn log(msg: &str) {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() && !cfg!(test) {
        eprintln!("{msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Condvar;

    /// A generator that echoes the last message's first word, recording
    /// the thread each turn ran on and the order of the turns.
    struct Fake {
        log: Arc<Mutex<Vec<(std::thread::ThreadId, String)>>>,
        gate: Option<Gate>,
    }

    #[derive(Clone, Default)]
    struct Gate(Arc<(Mutex<bool>, Condvar)>);

    impl Gate {
        fn open(&self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }
        fn wait(&self) {
            let g = self.0.0.lock().unwrap();
            let _ = self.0.1.wait_timeout_while(g, Duration::from_secs(60), |o| !*o);
        }
    }

    impl Generator for Fake {
        fn generate(
            &mut self,
            messages: &[(MsgRole, String)],
            _: &GenParams,
            on_token: &mut (dyn FnMut(&str) -> bool + Send),
        ) -> Result<GenReport, String> {
            if let Some(g) = &self.gate {
                g.wait();
            }
            let word = messages.last().map(|m| m.1.clone()).unwrap_or_default();
            self.log
                .lock()
                .unwrap()
                .push((std::thread::current().id(), word.clone()));
            on_token(&format!("re: {word}"));
            Ok(GenReport {
                prompt_tokens: 3,
                generated_tokens: 2,
                ..Default::default()
            })
        }
        fn resident_bytes(&self) -> u64 {
            1 << 30
        }
        fn path_label(&self) -> &'static str {
            "cpu"
        }
    }

    struct Rig {
        llm: Arc<LocalLlm>,
        log: Arc<Mutex<Vec<(std::thread::ThreadId, String)>>>,
        now: Arc<Mutex<Instant>>,
        dir: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn rig(tag: &str, gate: Option<Gate>) -> Rig {
        let dir = std::env::temp_dir().join(format!("kludge-local-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.gguf"), b"not read by the fake").unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let l2 = log.clone();
        let loader: Loader = Arc::new(move |_k: &ModelKey| {
            Ok(Box::new(Fake {
                log: l2.clone(),
                gate: gate.clone(),
            }) as Box<dyn Generator>)
        });
        let now = Arc::new(Mutex::new(Instant::now()));
        let n2 = now.clone();
        let clock: Clock = Arc::new(move || *n2.lock().unwrap());
        Rig {
            llm: LocalLlm::new(loader, clock, Duration::from_secs(15 * 60)),
            log,
            now,
            dir,
        }
    }

    fn key(dir: &Path) -> ModelKey {
        ModelKey {
            path: dir.join("model.gguf"),
            ctx: 256,
            threads: 1,
            compute: "cpu".into(),
        }
    }

    fn turn(dir: &Path, text: &str) -> (Turn, tokio::sync::mpsc::UnboundedReceiver<TurnEvent>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Turn {
                key: key(dir),
                messages: vec![(MsgRole::User, text.to_string())],
                params: GenParams {
                    max_tokens: 8,
                    temperature: 0.0,
                    seed: 0,
                    ban_first_of: None,
                    ban_first: Vec::new(),
                },
                cancel: Arc::new(AtomicBool::new(false)),
                tx,
            },
            rx,
        )
    }

    /// Every event of one turn (60 s hang-catcher, never the assertion).
    fn drain(mut rx: tokio::sync::mpsc::UnboundedReceiver<TurnEvent>) -> Vec<TurnEvent> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut out = Vec::new();
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(ev) => {
                    let done = matches!(ev, TurnEvent::Done(_));
                    out.push(ev);
                    if done {
                        return out;
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => std::thread::yield_now(),
                Err(_) => return out,
            }
        }
        out
    }

    #[test]
    fn loads_on_first_turn_not_at_start() {
        let r = rig("first", None);
        assert_eq!(r.llm.state(), LlmState::NotLoaded);
        assert_eq!(r.llm.load_count(), 0);
        assert_eq!(r.llm.worker_count(), 0, "no thread before a turn");
        let (t, rx) = turn(&r.dir, "hello");
        r.llm.submit(t);
        let evs = drain(rx);
        assert_eq!(evs[0], TurnEvent::Token("re: hello".into()));
        assert!(matches!(evs.last(), Some(TurnEvent::Done(Some(_)))));
        assert_eq!(r.llm.load_count(), 1);
        assert!(matches!(r.llm.state(), LlmState::Resident { .. }));
        // A second turn reuses the loaded model.
        let (t, rx) = turn(&r.dir, "again");
        r.llm.submit(t);
        drain(rx);
        assert_eq!(r.llm.load_count(), 1);
    }

    #[test]
    fn idle_unload_is_driven_by_an_injected_clock() {
        let r = rig("idle", None);
        let (t, rx) = turn(&r.dir, "x");
        r.llm.submit(t);
        drain(rx);
        let t0 = *r.now.lock().unwrap();
        assert!(!r.llm.unload_if_idle(t0 + Duration::from_secs(14 * 60)));
        assert!(matches!(r.llm.state(), LlmState::Resident { .. }));
        assert!(r.llm.unload_if_idle(t0 + Duration::from_secs(16 * 60)));
        assert_eq!(r.llm.state(), LlmState::NotLoaded);
        // The next turn loads again.
        *r.now.lock().unwrap() = t0 + Duration::from_secs(17 * 60);
        let (t, rx) = turn(&r.dir, "y");
        r.llm.submit(t);
        drain(rx);
        assert_eq!(r.llm.load_count(), 2);
        // Zero keeps it resident for good.
        r.llm.set_idle(Duration::ZERO);
        assert!(!r.llm.unload_if_idle(t0 + Duration::from_secs(86_400)));
    }

    #[test]
    fn two_queued_turns_run_in_order() {
        let gate = Gate::default();
        let r = rig("order", Some(gate.clone()));
        let (a, ra) = turn(&r.dir, "first");
        let (b, rb) = turn(&r.dir, "second");
        r.llm.submit(a);
        r.llm.submit(b);
        // Both are queued behind the gate; nothing has run yet.
        assert!(r.log.lock().unwrap().is_empty());
        gate.open();
        let ea = drain(ra);
        let eb = drain(rb);
        assert_eq!(ea[0], TurnEvent::Token("re: first".into()));
        assert_eq!(eb[0], TurnEvent::Token("re: second".into()));
        let order: Vec<String> = r.log.lock().unwrap().iter().map(|(_, w)| w.clone()).collect();
        assert_eq!(order, ["first", "second"]);
        assert_eq!(r.llm.worker_count(), 1, "one worker served both");
    }

    #[test]
    fn a_missing_model_file_is_one_notice_and_no_panic() {
        let r = rig("missing", None);
        let (mut t, rx) = turn(&r.dir, "x");
        t.key.path = r.dir.join("absent/model.gguf");
        r.llm.submit(t);
        let evs = drain(rx);
        assert_eq!(evs, [TurnEvent::Notice(NO_MODEL.into()), TurnEvent::Done(None)]);
        assert_eq!(r.llm.load_count(), 0);
        // Through a session: the agent names no model at all.
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let settings = LocalSettings {
            config: LocalLlmConfig {
                model: String::new(),
                ..LocalLlmConfig::default()
            },
            models_dir: r.dir.clone(),
        };
        let cfg = AgentConfig {
            name: "local".into(),
            kind: "local".into(),
            ..Default::default()
        };
        let s = spawn_on(r.llm.clone(), settings, &cfg, rt.handle());
        s.user_tx
            .send(UserMsg::Prompt {
                text: "hi".into(),
                ctx: None,
                attachments: vec![],
                system_prompt: None,
            })
            .unwrap();
        let mut got = Vec::new();
        while let Ok(ev) = s.event_rx.recv_timeout(Duration::from_secs(60)) {
            let done = matches!(ev, AgentEvent::Done { .. });
            got.push(ev);
            if done {
                break;
            }
        }
        assert!(matches!(&got[..], [AgentEvent::Error(e), AgentEvent::Done { usage: None }] if e == NO_MODEL));
    }

    #[test]
    fn generation_never_runs_on_the_caller_thread() {
        let r = rig("thread", None);
        let (t, rx) = turn(&r.dir, "x");
        r.llm.submit(t);
        drain(rx);
        let (ran_on, _) = r.log.lock().unwrap()[0].clone();
        assert_ne!(ran_on, std::thread::current().id());
    }

    #[test]
    fn an_agents_own_model_overrides_the_config() {
        let settings = LocalSettings {
            config: LocalLlmConfig {
                model: "qwen3-4b".into(),
                ..Default::default()
            },
            models_dir: PathBuf::from("/m"),
        };
        let mut cfg = AgentConfig::default();
        assert_eq!(
            settings.key_for(&cfg).unwrap().path,
            Path::new("/m/llm/qwen3-4b/model.gguf")
        );
        cfg.model = Some("llama-3.2-3b".into());
        assert_eq!(
            settings.key_for(&cfg).unwrap().path,
            Path::new("/m/llm/llama-3.2-3b/model.gguf")
        );
        cfg.model = Some("/x/blob.gguf".into());
        assert_eq!(settings.key_for(&cfg).unwrap().path, Path::new("/x/blob.gguf"));
        let none = LocalSettings {
            config: LocalLlmConfig {
                model: String::new(),
                ..LocalLlmConfig::default()
            },
            models_dir: PathBuf::from("/m"),
        };
        assert!(none.key_for(&AgentConfig::default()).is_none());
        assert_eq!(model_label(Path::new("/m/llm/qwen3-4b/model.gguf")), "qwen3-4b");
        assert_eq!(model_label(Path::new("/x/blob.gguf")), "blob");
    }

    /// `[router.local] model` names the published model by default now;
    /// the settings (what start and every reload hand over) still load
    /// nothing and start no thread - a turn reaches the slot only from a
    /// `kind = "local"` session (`spawn_on`). With the file absent, that
    /// turn is the one `NO_MODEL` notice.
    #[test]
    fn the_default_model_loads_nothing_without_a_local_turn() {
        let r = rig("default-model", None);
        let settings = LocalSettings {
            config: LocalLlmConfig::default(),
            models_dir: r.dir.clone(),
        };
        r.llm.set_idle(settings.config.idle_unload());
        let key = settings.key_for(&AgentConfig::default()).unwrap();
        assert_eq!(key.path, r.dir.join("llm/llama3.2-3b-v3/model.gguf"));
        assert_eq!(r.llm.load_count(), 0);
        assert_eq!(r.llm.worker_count(), 0, "no thread without a local turn");
        assert_eq!(r.llm.state(), LlmState::NotLoaded);
        // A local turn on the default key, the file absent: one notice,
        // still nothing loaded.
        let (mut t, rx) = turn(&r.dir, "x");
        t.key = key;
        r.llm.submit(t);
        assert_eq!(
            drain(rx),
            [TurnEvent::Notice(NO_MODEL.into()), TurnEvent::Done(None)]
        );
        assert_eq!(r.llm.load_count(), 0);
    }

    /// Emits `phrase` (pieces) after `intro`, over and over, until told to
    /// stop (or a hang-catching cap).
    struct Looper {
        intro: Vec<&'static str>,
        phrase: Vec<&'static str>,
    }

    impl Generator for Looper {
        fn generate(
            &mut self,
            _: &[(MsgRole, String)],
            _: &GenParams,
            on_token: &mut (dyn FnMut(&str) -> bool + Send),
        ) -> Result<GenReport, String> {
            let mut n = 0;
            for p in self.intro.iter().chain(self.phrase.iter().cycle()) {
                n += 1;
                if !on_token(p) || n > 100_000 {
                    break;
                }
            }
            Ok(GenReport {
                generated_tokens: n,
                ..Default::default()
            })
        }
        fn resident_bytes(&self) -> u64 {
            1
        }
        fn path_label(&self) -> &'static str {
            "cpu"
        }
    }

    #[test]
    fn a_repeat_stops_the_turn() {
        let phrase: Vec<&'static str> = vec![
            "status", " status", " --status", "-format", "=raw", " --all", " --verbose", " -q", " and",
            " more",
        ];
        let dir = std::env::temp_dir().join(format!("kludge-local-{}-loop", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.gguf"), b"not read").unwrap();
        let ph = phrase.clone();
        let loader: Loader = Arc::new(move |_k: &ModelKey| {
            Ok(Box::new(Looper {
                intro: vec!["Run", " this", ":\n"],
                phrase: ph.clone(),
            }) as Box<dyn Generator>)
        });
        let llm = LocalLlm::new(loader, Arc::new(Instant::now), Duration::ZERO);
        let (t, rx) = turn(&dir, "x");
        llm.submit(t);
        let evs = drain(rx);
        let text: String = evs
            .iter()
            .filter_map(|e| match e {
                TurnEvent::Token(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, format!("Run this:\n{}", phrase.concat()), "one copy");
        let notices: Vec<&TurnEvent> = evs.iter().filter(|e| matches!(e, TurnEvent::Notice(_))).collect();
        assert_eq!(notices, [&TurnEvent::Notice(REPEAT_STOPPED.into())]);
        assert!(matches!(evs.last(), Some(TurnEvent::Done(Some(r))) if r.generated_tokens == 3 + 3 * phrase.len()));
        let _ = std::fs::remove_dir_all(&dir);

        // A list whose lines share a prefix is never cut, and nothing is
        // lost to the hold-back.
        let mut g = RepeatGuard::default();
        let mut shown = String::new();
        let mut want = String::new();
        for i in 0..40 {
            let n = format!(" {i}");
            for p in ["-", " fix", " the", " broken", " test", " in", " module", n.as_str(), "\n"] {
                want.push_str(p);
                let (out, stop) = g.push(p);
                assert!(!stop, "line {i}");
                shown.push_str(&out);
            }
        }
        shown.push_str(&g.finish());
        assert_eq!(shown, want);
        // A phrase seen twice is held, not cut: the turn ending there
        // shows both copies.
        let mut g = RepeatGuard::default();
        let mut shown = String::new();
        for p in phrase.iter().chain(phrase.iter()) {
            let (out, stop) = g.push(p);
            assert!(!stop);
            shown.push_str(&out);
        }
        assert_eq!(shown, phrase.concat(), "the second copy is held");
        shown.push_str(&g.finish());
        assert_eq!(shown, phrase.concat().repeat(2));
    }

    #[test]
    fn the_overflow_check_names_its_numbers() {
        assert!(check_fits(248, 8, 256).is_ok());
        let e = check_fits(249, 8, 256).unwrap_err();
        assert_eq!(e, "prompt is 249 tokens, over the 248 that fit (ctx 256 - max_tokens 8)");
        assert!(check_fits(1, 512, 256).is_err(), "a reply longer than the window fits nothing");
    }

    /// The real model path on the tiny fixture GGUF (`ctx` 256): a prompt
    /// past `ctx - max_tokens` is one notice and `Done(None)` - nothing
    /// generated, nothing cut off - and a short one still answers.
    #[cfg(feature = "bundled-llm")]
    #[test]
    fn the_local_overflow_is_a_notice_not_a_truncation() {
        let dir = std::env::temp_dir().join(format!("kludge-local-{}-overflow", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gguf = dir.join("model.gguf");
        aalpaca_lite::fixture::write_tiny_llama(&gguf, 7, Some(aalpaca_lite::fixture::LLAMA3_TEMPLATE)).unwrap();
        let llm = LocalLlm::new(real_loader(), Arc::new(Instant::now), Duration::ZERO);
        let mk = |text: String| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            (
                Turn {
                    key: ModelKey {
                        path: gguf.clone(),
                        ctx: 256,
                        threads: 1,
                        compute: "cpu".into(),
                    },
                    messages: vec![(MsgRole::System, "sys".into()), (MsgRole::User, text)],
                    params: GenParams {
                        max_tokens: 8,
                        temperature: 0.0,
                        seed: 0,
                        ban_first_of: None,
                        ban_first: Vec::new(),
                    },
                    cancel: Arc::new(AtomicBool::new(false)),
                    tx,
                },
                rx,
            )
        };
        let (t, rx) = mk("word ".repeat(300));
        llm.submit(t);
        let evs = drain(rx);
        assert_eq!(evs.len(), 2, "{evs:?}");
        match &evs[0] {
            TurnEvent::Notice(n) => {
                assert!(n.starts_with("local: prompt is "), "{n}");
                assert!(n.contains("over the 248 that fit (ctx 256 - max_tokens 8)"), "{n}");
            }
            e => panic!("not a notice: {e:?}"),
        }
        assert_eq!(evs[1], TurnEvent::Done(None));
        let (t, rx) = mk("hi".into());
        llm.submit(t);
        let evs = drain(rx);
        assert!(matches!(evs.last(), Some(TurnEvent::Done(Some(_)))), "{evs:?}");
        assert!(!evs.iter().any(|e| matches!(e, TurnEvent::Notice(_))), "{evs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_status_line_names_the_state() {
        assert_eq!(state_line(&LlmState::NotLoaded), "llm: not loaded");
        assert_eq!(
            state_line(&LlmState::Resident {
                model: "qwen3-4b".into(),
                bytes: 5 << 29,
                path: "metal"
            }),
            "llm: qwen3-4b resident (metal), 2.5 GB"
        );
    }

    /// Only v2 installed: the default's turns load v2, the status line
    /// says v3 is missing, and installing v3 moves the next key to it. An
    /// agent naming another model is never redirected.
    #[test]
    fn the_previous_default_stands_in_until_the_default_is_installed() {
        let r = rig("stand-in", None);
        let install = |m: &str| {
            let d = r.dir.join("llm").join(m);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("model.gguf"), b"gguf").unwrap();
            d.join("model.gguf")
        };
        let settings = LocalSettings {
            config: LocalLlmConfig::default(),
            models_dir: r.dir.clone(),
        };
        let resident = LlmState::Resident {
            model: "llama3.2-3b-v2".into(),
            bytes: 1 << 31,
            path: "metal",
        };
        // Nothing installed: the default's path, no note.
        assert_eq!(
            settings.key_for(&AgentConfig::default()).unwrap().path,
            r.dir.join("llm/llama3.2-3b-v3/model.gguf")
        );
        assert_eq!(settings.stand_in_for(), None);
        assert_eq!(
            status_line_for(&LlmState::NotLoaded, Some(&settings)),
            "llm: not loaded"
        );
        let v2 = install("llama3.2-3b-v2");
        assert_eq!(settings.key_for(&AgentConfig::default()).unwrap().path, v2);
        let named = AgentConfig {
            model: Some(kludge_config::LOCAL_MODEL.into()),
            ..AgentConfig::default()
        };
        assert_eq!(settings.key_for(&named).unwrap().path, v2);
        let other = AgentConfig {
            model: Some("qwen3-4b".into()),
            ..AgentConfig::default()
        };
        assert_eq!(
            settings.key_for(&other).unwrap().path,
            r.dir.join("llm/qwen3-4b/model.gguf")
        );
        assert_eq!(settings.stand_in_for(), Some("llama3.2-3b-v3"));
        assert_eq!(
            status_line_for(&resident, Some(&settings)),
            "llm: llama3.2-3b-v2 resident (metal), 2.0 GB \
             (llama3.2-3b-v3 not installed: kludge fetch-models --llm)"
        );
        assert_eq!(
            status_line_for(&LlmState::NotLoaded, Some(&settings)),
            "llm: not loaded (llama3.2-3b-v3 not installed: kludge fetch-models --llm)"
        );
        assert_eq!(
            status_line_for(&resident, None),
            "llm: llama3.2-3b-v2 resident (metal), 2.0 GB"
        );
        let v3 = install("llama3.2-3b-v3");
        assert_eq!(settings.key_for(&AgentConfig::default()).unwrap().path, v3);
        assert_eq!(settings.stand_in_for(), None);
    }

    // ---------------------------------------------- the second look

    /// Replies with its script's next line, four characters a piece, and
    /// records every prompt it was given.
    struct Scripted {
        replies: Arc<Mutex<std::collections::VecDeque<String>>>,
        prompts: Arc<Mutex<Vec<Vec<(MsgRole, String)>>>>,
        /// Each call's `ban_first`, in order.
        bans: Arc<Mutex<Vec<Vec<u32>>>>,
    }

    /// The id [`Scripted`] says the refusal starts with.
    const FAKE_REFUSAL_TOKEN: u32 = 791;

    impl Generator for Scripted {
        fn generate(
            &mut self,
            messages: &[(MsgRole, String)],
            params: &GenParams,
            on_token: &mut (dyn FnMut(&str) -> bool + Send),
        ) -> Result<GenReport, String> {
            self.prompts.lock().unwrap().push(messages.to_vec());
            self.bans.lock().unwrap().push(params.ban_first.clone());
            let reply = self.replies.lock().unwrap().pop_front().unwrap_or_default();
            for p in pieces(&reply) {
                if !on_token(&p) {
                    break;
                }
            }
            Ok(GenReport {
                prompt_tokens: 10,
                generated_tokens: 5,
                ..Default::default()
            })
        }
        fn resident_bytes(&self) -> u64 {
            1
        }
        fn path_label(&self) -> &'static str {
            "cpu"
        }
        fn first_token_ids(&self, text: &str) -> Vec<u32> {
            if text == REFUSAL_PREFIX {
                vec![FAKE_REFUSAL_TOKEN]
            } else {
                Vec::new()
            }
        }
    }

    /// `text` four characters a piece, as [`Scripted`] streams it.
    fn pieces(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        chars.chunks(4).map(|c| c.iter().collect()).collect()
    }

    struct LookRig {
        llm: Arc<LocalLlm>,
        prompts: Arc<Mutex<Vec<Vec<(MsgRole, String)>>>>,
        bans: Arc<Mutex<Vec<Vec<u32>>>>,
        dir: PathBuf,
    }

    impl Drop for LookRig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn look_rig(tag: &str, replies: &[&str]) -> LookRig {
        let dir = std::env::temp_dir().join(format!("kludge-local-{}-look-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.gguf"), b"not read by the fake").unwrap();
        let replies = Arc::new(Mutex::new(replies.iter().map(|r| r.to_string()).collect()));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let bans = Arc::new(Mutex::new(Vec::new()));
        let (r2, p2, b2) = (replies.clone(), prompts.clone(), bans.clone());
        let loader: Loader = Arc::new(move |_k: &ModelKey| {
            Ok(Box::new(Scripted {
                replies: r2.clone(),
                prompts: p2.clone(),
                bans: b2.clone(),
            }) as Box<dyn Generator>)
        });
        LookRig {
            llm: LocalLlm::new(loader, Arc::new(Instant::now), Duration::ZERO),
            prompts,
            bans,
            dir,
        }
    }

    const SECTION_A1: &str = "--- Git tab > Preview pane (ref) ---\n- `zM` - fold every hunk";
    const SECTION_A2: &str = "--- Git tab > Preview pane (ref) ---\n- `zR` - open every hunk";
    const SECTION_B: &str = "--- Folding (docs/guides/git.md) ---\nFolds close with `za`.";
    const SECTION_C: &str = "--- Editor tab > LSP (ref) ---\n- `gd` - go to the definition";
    const QUESTION: &str = "how do I fold all hunks";
    const SYSTEM: &str = "You answer kludge questions. `?` opens the key help.";

    /// The chat's excerpt attachment over sections A (two parts), B and C,
    /// best first, as `help_corpus` packs it.
    fn excerpt_attachment() -> kludge_tab_api::Attachment {
        let body = format!(
            "Excerpts from kludge's key reference and user guides, best first.\n\n{}",
            [SECTION_A1, SECTION_A2, SECTION_B, SECTION_C]
                .iter()
                .map(|s| format!("{s}\n"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        kludge_tab_api::Attachment::Text {
            label: format!("{HELP_EXCERPTS_LABEL} (4 excerpts, ~60 tokens)"),
            body,
        }
    }

    /// One turn of a local session over `r` (the agent tuned by `tune`):
    /// its events, as `T:<text>` / `S:<note>` / `E:<error>` / `D:<in>/<out>`.
    fn ask(
        r: &LookRig,
        tune: impl FnOnce(&mut AgentConfig),
        attachments: Vec<kludge_tab_api::Attachment>,
    ) -> Vec<String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let settings = LocalSettings {
            config: LocalLlmConfig::default(),
            models_dir: r.dir.clone(),
        };
        let mut cfg = AgentConfig {
            name: "local".into(),
            kind: "local".into(),
            model: Some(r.dir.join("model.gguf").display().to_string()),
            ..Default::default()
        };
        tune(&mut cfg);
        let s = spawn_on(r.llm.clone(), settings, &cfg, rt.handle());
        s.user_tx
            .send(UserMsg::Prompt {
                text: QUESTION.into(),
                ctx: None,
                attachments,
                system_prompt: Some(SYSTEM.into()),
            })
            .unwrap();
        let mut got = Vec::new();
        while let Ok(ev) = s.event_rx.recv_timeout(Duration::from_secs(60)) {
            let (line, done) = match ev {
                AgentEvent::Token(t) => (format!("T:{t}"), false),
                AgentEvent::System(n) => (format!("S:{n}"), false),
                AgentEvent::Error(e) => (format!("E:{e}"), false),
                AgentEvent::Done { usage } => (
                    match usage {
                        Some(u) => format!("D:{}/{}", u.input_tokens, u.output_tokens),
                        None => "D:-".into(),
                    },
                    true,
                ),
            };
            got.push(line);
            if done {
                break;
            }
        }
        got
    }

    /// Ask mode over the best two sections (what the ask-mode tests pin,
    /// whatever the defaults are).
    fn ask_two(c: &mut AgentConfig) {
        c.second_look_mode = SecondLookMode::Ask;
        c.second_look = 2;
    }

    /// The shown text of a turn's events.
    fn shown(events: &[String]) -> String {
        events.iter().filter_map(|e| e.strip_prefix("T:")).collect()
    }

    /// The user message of generation `n`.
    fn user_of(r: &LookRig, n: usize) -> String {
        let prompts = r.prompts.lock().unwrap();
        let (role, text) = prompts[n].last().unwrap().clone();
        assert_eq!(role, MsgRole::User);
        text
    }

    #[test]
    fn a_refusal_is_held_and_asked_again_with_fewer_excerpts() {
        let answer = "In the Preview pane, press `zM` to fold every hunk.";
        let r = look_rig("again", &[NOT_COVERED, answer]);
        let events = ask(&r, ask_two, vec![excerpt_attachment()]);
        // Only the answer is shown - never a refusal then a replacement -
        // and one Done with both generations' usage.
        assert_eq!(shown(&events), answer, "{events:?}");
        assert_eq!(events.last().unwrap(), "D:20/10");
        assert_eq!(events.iter().filter(|e| e.starts_with("D:")).count(), 1);
        assert_eq!(r.prompts.lock().unwrap().len(), 2);
        // The first prompt had every excerpt; the second only the best two
        // sections (A's two parts count once), under the second-look
        // intro, with the same system prompt and question.
        let first = user_of(&r, 0);
        assert!(first.contains(SECTION_C));
        let second = user_of(&r, 1);
        assert!(second.contains(SECOND_LOOK_INTRO), "{second}");
        for s in [SECTION_A1, SECTION_A2, SECTION_B] {
            assert!(second.contains(s), "{s} missing:\n{second}");
        }
        assert!(!second.contains(SECTION_C), "{second}");
        assert!(!second.contains("Excerpts from kludge's"), "the first intro kept");
        assert!(second.ends_with(QUESTION));
        assert!(second.contains(&format!("[text | {HELP_EXCERPTS_LABEL} (4 excerpts")));
        assert_eq!(r.prompts.lock().unwrap()[1][0], (MsgRole::System, SYSTEM.to_string()));
        // `second_look = 1`: section A's parts alone.
        let r = look_rig("again-one", &[NOT_COVERED, answer]);
        let one = |c: &mut AgentConfig| {
            ask_two(c);
            c.second_look = 1;
        };
        let events = ask(&r, one, vec![excerpt_attachment()]);
        assert_eq!(shown(&events), answer);
        let second = user_of(&r, 1);
        assert!(second.contains(SECTION_A1) && second.contains(SECTION_A2));
        assert!(!second.contains(SECTION_B), "{second}");
    }

    #[test]
    fn an_answer_streams_without_a_second_look() {
        // Shares the refusal's first words, then leaves it: the held
        // prefix goes out the moment it diverges, the rest as it comes.
        let answer = "The excerpts say: press `zM` in the Preview pane.";
        let r = look_rig("stream", &[answer]);
        let events = ask(&r, |_| {}, vec![excerpt_attachment()]);
        assert_eq!(shown(&events), answer);
        assert_eq!(events.last().unwrap(), "D:10/5");
        assert_eq!(r.prompts.lock().unwrap().len(), 1, "one generation");
        let tokens = events.iter().filter(|e| e.starts_with("T:")).count();
        assert!(tokens > 5, "streamed, not buffered: {events:?}");
        // One that never looks like the refusal streams piece by piece.
        let answer = "Press `zM` in the Preview pane.";
        let r = look_rig("stream-plain", &[answer]);
        let events = ask(&r, |_| {}, vec![excerpt_attachment()]);
        let want: Vec<String> = pieces(answer).iter().map(|p| format!("T:{p}")).collect();
        assert_eq!(events[..events.len() - 1], want[..]);
    }

    #[test]
    fn a_second_refusal_stands() {
        let r = look_rig("twice", &[NOT_COVERED, NOT_COVERED]);
        let events = ask(&r, |_| {}, vec![excerpt_attachment()]);
        assert_eq!(shown(&events), NOT_COVERED);
        assert_eq!(events.last().unwrap(), "D:20/10");
        assert_eq!(r.prompts.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_refusal_without_excerpts_never_looks_again() {
        // No help attachment (a Git draft, a turn with only a file): one
        // generation, the refusal streamed as it comes.
        let r = look_rig("no-excerpts", &[NOT_COVERED, "never asked"]);
        let file = kludge_tab_api::Attachment::Text {
            label: "selection | a.py:1-3".into(),
            body: "def f(): pass".into(),
        };
        let events = ask(&r, |_| {}, vec![file]);
        let mut want: Vec<String> = pieces(NOT_COVERED).iter().map(|p| format!("T:{p}")).collect();
        want.push("D:10/5".into());
        assert_eq!(events, want);
        assert_eq!(r.prompts.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_guard_keeps_the_refusal_for_an_ungrounded_key() {
        // `gx` is in no excerpt and not in the system prompt.
        let invented = "Press `gx` to open it.";
        let r = look_rig("guard", &[NOT_COVERED, invented]);
        assert_eq!(shown(&ask(&r, ask_two, vec![excerpt_attachment()])), NOT_COVERED);
        // `gd` was in the first excerpts, not in the best two sections.
        let dropped = "Press `gd` to go to it.";
        let r = look_rig("guard-dropped", &[NOT_COVERED, dropped]);
        assert_eq!(shown(&ask(&r, ask_two, vec![excerpt_attachment()])), NOT_COVERED);
        // Guard off (ask mode): the second look's answer stands as it is.
        let r = look_rig("guard-off", &[NOT_COVERED, invented]);
        let unguarded = |c: &mut AgentConfig| {
            ask_two(c);
            c.second_look_guard = false;
        };
        let off = ask(&r, unguarded, vec![excerpt_attachment()]);
        assert_eq!(shown(&off), invented);
        // A prose answer with no backticks is kept.
        let prose = "kludge has no Jupyter support; the Files tab opens files.";
        let r = look_rig("guard-prose", &[NOT_COVERED, prose]);
        assert_eq!(shown(&ask(&r, ask_two, vec![excerpt_attachment()])), prose);
        // A key the system prompt holds is grounded too.
        let system_key = "Press `?` to search the key help.";
        let r = look_rig("guard-system", &[NOT_COVERED, system_key]);
        assert_eq!(shown(&ask(&r, ask_two, vec![excerpt_attachment()])), system_key);
    }

    #[test]
    fn second_look_zero_streams_as_before() {
        // `second_look = 0` is the turn as it was: every piece of the
        // refusal as generated, one Done, one generation.
        let r = look_rig("zero", &[NOT_COVERED, "never asked"]);
        let events = ask(&r, |c| c.second_look = 0, vec![excerpt_attachment()]);
        let mut want: Vec<String> = pieces(NOT_COVERED).iter().map(|p| format!("T:{p}")).collect();
        want.push("D:10/5".into());
        assert_eq!(events, want);
        assert_eq!(r.prompts.lock().unwrap().len(), 1);
        // And an answer the same.
        let answer = "Press `zM` in the Preview pane.";
        let r = look_rig("zero-answer", &[answer]);
        let events = ask(&r, |c| c.second_look = 0, vec![excerpt_attachment()]);
        let mut want: Vec<String> = pieces(answer).iter().map(|p| format!("T:{p}")).collect();
        want.push("D:10/5".into());
        assert_eq!(events, want);
    }

    #[test]
    fn the_refusal_prefix_and_the_key_matcher() {
        assert!(NOT_COVERED.starts_with(REFUSAL_PREFIX));
        assert!(REFUSAL_PREFIX.ends_with("cover that"));
        assert!(is_refusal(&format!("  {NOT_COVERED}")));
        assert!(!is_refusal("The excerpts say otherwise."));
        // Sections split at their headers, the intro dropped, a section's
        // parts counted once.
        let kludge_tab_api::Attachment::Text { body, .. } = excerpt_attachment() else {
            panic!()
        };
        let all = excerpt_sections(&body);
        assert_eq!(all, [SECTION_A1, SECTION_A2, SECTION_B, SECTION_C]);
        assert_eq!(best_sections(&all, 1), [SECTION_A1, SECTION_A2]);
        assert_eq!(best_sections(&all, 3), all);
        assert!(excerpt_sections("no headers here\n--- not one ---\n").is_empty());
        // Whole keys only; a span is loosened before it is looked for.
        assert_eq!(keys_grounded("no keys", &["anything"]), None);
        assert_eq!(keys_grounded("`s` stages", &["stage the hunk"]), Some(false));
        assert_eq!(keys_grounded("`s` stages", &["`s/u` - stage"]), Some(true));
        assert_eq!(keys_grounded("`a  b`", &[&loose("x a\n b y")]), Some(true));
        assert_eq!(keys_grounded("`zM` and `zR`", &["zM", "zR here"]), Some(true));
    }

    #[test]
    fn insist_asks_without_a_way_out() {
        // The intro holds no "don't cover" wording; ask's does.
        assert!(SECOND_LOOK_INTRO.contains("don't cover"));
        for w in ["don't cover", "do not cover", "not answer", "cover it"] {
            assert!(!SECOND_LOOK_INSIST_INTRO.contains(w), "{w}");
        }
        let answer = "Press `zM` in the Preview pane.";
        let r = look_rig("insist", &[NOT_COVERED, answer]);
        let insist = |c: &mut AgentConfig| c.second_look_mode = SecondLookMode::Insist;
        let events = ask(&r, insist, vec![excerpt_attachment()]);
        assert_eq!(shown(&events), answer);
        let second = user_of(&r, 1);
        assert!(second.contains(SECOND_LOOK_INSIST_INTRO), "{second}");
        assert!(!second.contains(SECOND_LOOK_INTRO), "{second}");
        // No token is banned outside force.
        assert_eq!(*r.bans.lock().unwrap(), [Vec::<u32>::new(), Vec::new()]);
        // The guard and a second refusal work as in ask.
        let r = look_rig("insist-guard", &[NOT_COVERED, "Press `gx`."]);
        assert_eq!(shown(&ask(&r, insist, vec![excerpt_attachment()])), NOT_COVERED);
        let r = look_rig("insist-twice", &[NOT_COVERED, NOT_COVERED]);
        assert_eq!(shown(&ask(&r, insist, vec![excerpt_attachment()])), NOT_COVERED);
    }

    #[test]
    fn force_bans_the_refusals_first_token_on_the_second_generation_only() {
        let answer = "Press `zM` in the Preview pane.";
        let r = look_rig("force", &[NOT_COVERED, answer]);
        let force = |c: &mut AgentConfig| {
            c.second_look_mode = SecondLookMode::Force;
            c.second_look = 2;
        };
        let events = ask(&r, force, vec![excerpt_attachment()]);
        assert_eq!(shown(&events), answer);
        // The fake saw no ban on the first call, the refusal's first token
        // on the second.
        assert_eq!(*r.bans.lock().unwrap(), [vec![], vec![FAKE_REFUSAL_TOKEN]]);
        // Insist's intro, the best sections.
        let second = user_of(&r, 1);
        assert!(second.contains(SECOND_LOOK_INSIST_INTRO), "{second}");
        assert!(second.contains(SECTION_B) && !second.contains(SECTION_C));
        // An answer on the first try is one generation, nothing banned.
        let r = look_rig("force-answer", &[answer]);
        assert_eq!(shown(&ask(&r, force, vec![excerpt_attachment()])), answer);
        assert_eq!(*r.bans.lock().unwrap(), [Vec::<u32>::new()]);
        // Force guards even with the guard turned off.
        let r = look_rig("force-guard", &[NOT_COVERED, "Press `gx` to open it."]);
        let unguarded = |c: &mut AgentConfig| {
            c.second_look_mode = SecondLookMode::Force;
            c.second_look_guard = false;
        };
        assert_eq!(shown(&ask(&r, unguarded, vec![excerpt_attachment()])), NOT_COVERED);
    }

    #[test]
    fn the_defaults_force_three_sections_guarded() {
        // The measured defaults (help design 7): force, the best three
        // sections, the guard on.
        let d = AgentConfig::default();
        assert_eq!(d.second_look_mode, SecondLookMode::Force);
        assert_eq!(d.second_look, 3);
        assert!(d.second_look_guard);
        let answer = "Press `gd` to go to the definition.";
        let r = look_rig("defaults", &[NOT_COVERED, answer]);
        let events = ask(&r, |_| {}, vec![excerpt_attachment()]);
        // `gd` is in the third section: three sections reach it.
        assert_eq!(shown(&events), answer);
        assert_eq!(*r.bans.lock().unwrap(), [vec![], vec![FAKE_REFUSAL_TOKEN]]);
        let second = user_of(&r, 1);
        assert!(second.contains(SECOND_LOOK_INSIST_INTRO), "{second}");
        for s in [SECTION_A1, SECTION_A2, SECTION_B, SECTION_C] {
            assert!(second.contains(s), "{s} missing:\n{second}");
        }
        // Guarded by default: a key no section holds keeps the refusal.
        let r = look_rig("defaults-guard", &[NOT_COVERED, "Press `gx`."]);
        assert_eq!(shown(&ask(&r, |_| {}, vec![excerpt_attachment()])), NOT_COVERED);
    }

    /// The real model reads the refusal's first token as its tokenizer
    /// encodes it after the assistant turn's opening (the tiny fixture
    /// GGUF, a Llama 3 template): one id, whose bytes begin the refusal.
    #[cfg(feature = "bundled-llm")]
    #[test]
    fn the_model_names_the_refusals_first_token() {
        let dir = std::env::temp_dir().join(format!("kludge-local-{}-first-token", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gguf = dir.join("model.gguf");
        aalpaca_lite::fixture::write_tiny_llama(&gguf, 7, Some(aalpaca_lite::fixture::LLAMA3_TEMPLATE)).unwrap();
        let opts = aalpaca_lite::LoadOpts {
            ctx: 256,
            threads: 1,
            compute: aalpaca_lite::model::ComputeChoice::Cpu,
            ..Default::default()
        };
        let model = aalpaca_lite::Model::load(&gguf, &opts).unwrap();
        let ids = Generator::first_token_ids(&model, REFUSAL_PREFIX);
        assert_eq!(ids.len(), 1, "{ids:?}");
        let bytes = model.tokenizer().token_bytes(ids[0]);
        assert!(!bytes.is_empty() && REFUSAL_PREFIX.as_bytes().starts_with(bytes), "{bytes:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_mode_shapes_the_second_prompt() {
        for (mode, intro) in [
            (SecondLookMode::Ask, SECOND_LOOK_INTRO),
            (SecondLookMode::Insist, SECOND_LOOK_INSIST_INTRO),
            (SecondLookMode::Force, SECOND_LOOK_INSIST_INTRO),
        ] {
            let r = look_rig(&format!("shape-{mode:?}"), &[NOT_COVERED, "Press `zM`."]);
            let tune = |c: &mut AgentConfig| {
                c.second_look_mode = mode;
                c.second_look = 2;
            };
            ask(&r, tune, vec![excerpt_attachment()]);
            let prompts = r.prompts.lock().unwrap();
            assert_eq!(prompts.len(), 2, "{mode:?}");
            // Same system prompt both times.
            assert_eq!(prompts[0][0], prompts[1][0], "{mode:?}");
            let second = &prompts[1][1].1;
            let want = format!(
                "[text | {HELP_EXCERPTS_LABEL} (4 excerpts, ~60 tokens)]\n{intro}{}\n\n{QUESTION}",
                [SECTION_A1, SECTION_A2, SECTION_B]
                    .iter()
                    .map(|s| format!("{s}\n"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            assert_eq!(second, &want, "{mode:?}");
        }
    }
}
