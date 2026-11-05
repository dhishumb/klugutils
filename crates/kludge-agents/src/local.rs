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

use kludge_config::{AgentConfig, LocalLlmConfig};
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
            .spawn(move || me.work(rx));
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
            model.generate(&turn.messages, &turn.params, &mut on_token)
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
pub fn spawn_on(llm: Arc<LocalLlm>, settings: LocalSettings, cfg: &AgentConfig, rt: &Handle) -> Session {
    let (event_tx, event_rx) = std::sync::mpsc::channel::<AgentEvent>();
    let (user_tx, mut user_rx) = tokio::sync::mpsc::unbounded_channel::<UserMsg>();
    let agent = cfg.clone();
    let params = GenParams {
        max_tokens: settings.config.max_tokens.max(1),
        temperature: 0.0,
        seed: 0,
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
                    let user = user_message(&ctx, &attachments, &text);
                    let mut messages = Vec::new();
                    if let Some(sp) = system_prompt.filter(|s| !s.trim().is_empty()) {
                        messages.push((MsgRole::System, sp));
                    }
                    messages.push((MsgRole::User, user));
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                    llm.submit(Turn {
                        key,
                        messages,
                        params: params.clone(),
                        cancel: cancel.clone(),
                        tx,
                    });
                    while let Some(ev) = rx.recv().await {
                        let done = matches!(ev, TurnEvent::Done(_));
                        let out = match ev {
                            TurnEvent::Token(t) => AgentEvent::Token(t),
                            // A cut loop is a note, not a failure: the
                            // text before it stands.
                            TurnEvent::Notice(n) if n == REPEAT_STOPPED => AgentEvent::System(n),
                            TurnEvent::Notice(n) => AgentEvent::Error(n),
                            TurnEvent::Done(r) => AgentEvent::Done {
                                usage: r.map(|r| Usage {
                                    input_tokens: r.prompt_tokens as u32,
                                    output_tokens: r.generated_tokens as u32,
                                }),
                            },
                        };
                        if event_tx.send(out).is_err() {
                            return;
                        }
                        if done {
                            break;
                        }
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
}
