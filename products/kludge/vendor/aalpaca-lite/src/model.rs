//! The sync front over the engine: one model, one conversation slot.
//!
//! KLUDGE-NEW (replaces upstream's `llama/backend.rs`, the one engine file
//! tied to policy). A [`Model`] owns the mapped GGUF, the tokenizer, the
//! chat template and one forward path:
//!
//! - **Metal** (`MetalForward`, one K/V slot) when the build has the
//!   `metal` feature, the machine has a device and the architecture has a
//!   GPU loader; otherwise
//! - **CPU** (the portable forward pass: `forward_multi_ext` for prompt
//!   chunks, `forward` per generated token).
//!
//! Prefix reuse: the K/V rows of the last prompt and reply stay in the
//! cache, and the next prompt prefills only from the first token where
//! it differs (a drafts' shared system prompt is read once). Rows below
//! that point depend only on the tokens below it, so this is exact.
//!
//! Every call runs on the caller's thread inside the model's own rayon
//! pool, so the CPU kernels never start the global pool and their threads
//! end with the model.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aalpaca_gguf::GgufFile;
use aalpaca_sample::{OutputConstraint, Sampler, SamplerParams, Schema};
use aalpaca_tokenize::{ControlStrings, Tokenizer, text_mark};

use crate::EngineError;
use crate::llama::{BatchScratch, KvCache, LlamaConfig, LlamaState, LlamaWeights};
use crate::memory::MemoryAccount;
use crate::opts::GpuTuning;
pub use crate::template::{ChatMessage, ChatTemplate, Role};

/// Prompt tokens per CPU prefill pass (upstream's scheduler uses 32).
const CPU_PREFILL_CHUNK: usize = 32;

/// Which forward path a model runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputePath {
    Cpu,
    Metal,
}

impl ComputePath {
    pub fn as_str(self) -> &'static str {
        match self {
            ComputePath::Cpu => "cpu",
            ComputePath::Metal => "metal",
        }
    }
}

/// Which path [`Model::load`] should try.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComputeChoice {
    /// Metal when it starts, else the CPU.
    #[default]
    Auto,
    /// The portable CPU path only.
    Cpu,
    /// Metal or fail.
    Metal,
}

/// Load-time choices.
#[derive(Debug, Clone)]
pub struct LoadOpts {
    /// The K/V window: prompt plus reply, in tokens (capped at the
    /// model's own context).
    pub ctx: usize,
    /// CPU threads for the model's pool; `0` = one per core.
    pub threads: usize,
    pub compute: ComputeChoice,
    /// The Metal kernel calibration: `Off` (the built-in defaults) unless
    /// a caller opts in; with `Auto` the measurement is cached in
    /// `tuning_dir`.
    pub metal_tuning: GpuTuning,
    pub tuning_dir: Option<PathBuf>,
}

impl Default for LoadOpts {
    fn default() -> Self {
        Self {
            ctx: 8192,
            threads: 0,
            compute: ComputeChoice::Auto,
            metal_tuning: GpuTuning::Off,
            tuning_dir: None,
        }
    }
}

/// Per-call generation choices.
#[derive(Debug, Clone)]
pub struct GenOpts {
    pub max_tokens: usize,
    /// `0.0` (or below) is greedy: deterministic argmax.
    pub temperature: f32,
    /// Extra strings that end the reply (the template's own turn markers
    /// always do).
    pub stop: Vec<String>,
    /// Let a model with a think switch (Qwen 3 hybrid) reason first.
    pub think: bool,
    pub seed: u64,
    /// KLUDGE-PATCH: token ids the first sampled token may not be (their
    /// logits set to -inf at decode step 0 only; later steps are as
    /// usual). kludge's local help turn bans the first token of its fixed
    /// refusal on a second look. Empty: no effect.
    pub ban_first: Vec<u32>,
}

impl Default for GenOpts {
    fn default() -> Self {
        Self {
            max_tokens: 512,
            temperature: 0.0,
            stop: Vec::new(),
            think: false,
            seed: 0,
            ban_first: Vec::new(),
        }
    }
}

/// What one [`Model::generate`] took.
#[derive(Debug, Clone, Default)]
pub struct GenStats {
    /// Tokens in the rendered prompt.
    pub prompt_tokens: usize,
    /// Of those, the ones whose K/V the previous call left (not read again).
    pub reused_tokens: usize,
    pub generated_tokens: usize,
    /// Reading the prompt (to the first logits).
    pub prefill: Duration,
    /// Call start to the first emitted text.
    pub first_token: Option<Duration>,
    /// Generating, after the prefill.
    pub decode: Duration,
    pub total: Duration,
    /// `stop` (an end token or a stop string), `length` (`max_tokens`) or
    /// `context` (the window ran out).
    pub stop_reason: &'static str,
}

impl GenStats {
    /// Prompt tokens read per second (the reused ones not counted).
    pub fn prefill_tps(&self) -> f64 {
        let n = self.prompt_tokens.saturating_sub(self.reused_tokens) as f64;
        n / self.prefill.as_secs_f64().max(1e-9)
    }

    /// Generated tokens per second.
    pub fn decode_tps(&self) -> f64 {
        self.generated_tokens as f64 / self.decode.as_secs_f64().max(1e-9)
    }
}

enum Engine {
    Cpu {
        weights: Arc<LlamaWeights>,
        kv: KvCache,
        state: LlamaState,
        scratch: BatchScratch,
    },
    #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
    Metal(Box<crate::llama::metal::MetalForward>),
}

/// One loaded model. See the module docs.
pub struct Model {
    path: PathBuf,
    gguf: Arc<GgufFile>,
    cfg: LlamaConfig,
    tokenizer: Arc<Tokenizer>,
    controls: ControlStrings,
    template: ChatTemplate,
    engine: Engine,
    pool: Arc<rayon::ThreadPool>,
    window: usize,
    /// Tokens whose K/V rows are in the cache at positions `0..len`.
    cached: Vec<u32>,
    /// Prefix reuse is exact only without sliding-window layers (whose
    /// rings drop old rows).
    reuse: bool,
    account: MemoryAccount,
    last: GenStats,
}

impl Model {
    /// Map `path` (a GGUF) and build the model on the path `opts` asks for.
    pub fn load(path: &Path, opts: &LoadOpts) -> Result<Self, EngineError> {
        let gguf = Arc::new(GgufFile::open(path)?);
        let cfg = LlamaConfig::from_gguf(&gguf)?;
        let tokenizer = Arc::new(Tokenizer::from_gguf(&gguf)?);
        let controls = tokenizer.control_strings();
        let template = ChatTemplate::detect(tokenizer.chat_template(), &cfg.architecture);
        let window = opts.ctx.max(16).min(cfg.context_length.max(16));
        let threads = match opts.threads {
            0 => std::thread::available_parallelism().map_or(4, |n| n.get()),
            n => n,
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("kludge-llm-{i}"))
            .build()
            .map_err(|e| EngineError::MalformedConfig(format!("thread pool: {e}")))?;
        let account = MemoryAccount::new();
        let engine = pool.install(|| start_engine(&gguf, &cfg, window, opts, &account))?;
        let reuse = cfg.arch_flags.sliding_window.is_none();
        Ok(Self {
            path: path.to_path_buf(),
            gguf,
            cfg,
            tokenizer,
            controls,
            template,
            engine,
            pool: Arc::new(pool),
            window,
            cached: Vec::new(),
            reuse,
            account,
            last: GenStats::default(),
        })
    }

    /// The GGUF this model was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The compute path in use.
    pub fn compute_path(&self) -> ComputePath {
        match self.engine {
            Engine::Cpu { .. } => ComputePath::Cpu,
            #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
            Engine::Metal(_) => ComputePath::Metal,
        }
    }

    pub fn config(&self) -> &LlamaConfig {
        &self.cfg
    }

    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }

    pub fn template(&self) -> &ChatTemplate {
        &self.template
    }

    /// The K/V window in tokens.
    pub fn window(&self) -> usize {
        self.window
    }

    /// Bytes this model holds: device memory charged to it on Metal; on
    /// the CPU the mapped file (an upper bound on its resident pages) and
    /// the K/V cache.
    pub fn resident_bytes(&self) -> u64 {
        let device = self.account.bytes();
        if self.compute_path() == ComputePath::Metal {
            return device;
        }
        let file = AsRef::<[u8]>::as_ref(&*self.gguf).len() as u64;
        let per_pos: usize = (0..self.cfg.n_layers)
            .map(|i| self.cfg.layer_kv_dim(i))
            .sum();
        device + file + (self.window * per_pos * 2 * 4) as u64
    }

    /// Forget the K/V of the last call: the next prompt is read whole.
    pub fn reset(&mut self) {
        self.cached.clear();
    }

    /// Stats of the last [`Self::generate`] / [`Self::generate_json`].
    pub fn last_stats(&self) -> &GenStats {
        &self.last
    }

    /// The prompt `messages` render to, message text protected so a
    /// control string in it stays text.
    pub fn render(&self, messages: &[ChatMessage], think: bool) -> String {
        let protected: Vec<ChatMessage> = messages
            .iter()
            .map(|m| ChatMessage {
                role: m.role,
                content: text_mark::protect(&m.content, &self.controls).into_owned(),
            })
            .collect();
        let text = self
            .template
            .render(&protected, think);
        text_mark::clear_stray_marks(&text, &self.controls).into_owned()
    }

    /// The prompt's token ids.
    pub fn encode_prompt(&self, messages: &[ChatMessage], think: bool) -> Vec<u32> {
        self.tokenizer.encode(&self.render(messages, think))
    }

    /// Generate a reply to `messages`, calling `on_token` with each piece
    /// of text as it is decided (return `false` to stop early). Returns
    /// the whole reply.
    pub fn generate(
        &mut self,
        messages: &[ChatMessage],
        opts: &GenOpts,
        on_token: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<String, EngineError> {
        let ids = self.encode_prompt(messages, opts.think);
        self.generate_ids(&ids, opts, None, on_token)
    }

    /// [`Self::generate`] under a JSON constraint: the reply is one JSON
    /// value (`schema`: one the compiled JSON schema admits).
    pub fn generate_json(
        &mut self,
        messages: &[ChatMessage],
        schema: Option<&serde_json::Value>,
        opts: &GenOpts,
    ) -> Result<String, EngineError> {
        let constraint = match schema {
            Some(s) => OutputConstraint::schema(Arc::new(
                Schema::compile(s).map_err(|e| EngineError::MalformedConfig(format!("schema: {e}")))?,
            )),
            None => OutputConstraint::json(),
        };
        let ids = self.encode_prompt(messages, opts.think);
        self.generate_ids(&ids, opts, Some(constraint), &mut |_| true)
    }

    /// Generate from prompt ids (the templated, tokenized prompt).
    pub fn generate_ids(
        &mut self,
        ids: &[u32],
        opts: &GenOpts,
        constraint: Option<OutputConstraint>,
        on_token: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<String, EngineError> {
        let pool = self.pool.clone();
        pool.install(|| self.generate_inner(ids, opts, constraint, on_token))
    }

    /// The next-token logits after `ids` from an empty cache (tests and
    /// the logits fixture compare these).
    pub fn logits_after(&mut self, ids: &[u32]) -> Result<Vec<f32>, EngineError> {
        self.cached.clear();
        let pool = self.pool.clone();
        pool.install(|| self.prefill(ids, 0).map(|l| l.to_vec()))
    }

    fn generate_inner(
        &mut self,
        ids: &[u32],
        opts: &GenOpts,
        mut constraint: Option<OutputConstraint>,
        on_token: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<String, EngineError> {
        let start = Instant::now();
        let mut stats = GenStats {
            prompt_tokens: ids.len(),
            ..Default::default()
        };
        if ids.is_empty() {
            return Err(EngineError::MalformedConfig("empty prompt".into()));
        }
        if ids.len() >= self.window {
            return Err(EngineError::ContextOverflow {
                position: ids.len(),
                capacity: self.window,
            });
        }
        // Positions below `keep` already hold these tokens' K/V.
        let keep = if self.reuse {
            common_prefix(&self.cached, ids).min(ids.len() - 1)
        } else {
            0
        };
        stats.reused_tokens = keep;
        let mut logits = self.prefill(ids, keep)?.to_vec();
        stats.prefill = start.elapsed();

        let params = if opts.temperature > 0.0 {
            SamplerParams {
                temperature: opts.temperature,
                seed: opts.seed,
                ..SamplerParams::default()
            }
        } else {
            SamplerParams::greedy()
        };
        let mut sampler = Sampler::new(params);
        let mut stream = self.tokenizer.text_stream();
        let mut stops: Vec<String> = self
            .template
            .stop_strings()
            .iter()
            .map(|s| s.to_string())
            .collect();
        stops.extend(opts.stop.iter().filter(|s| !s.is_empty()).cloned());
        let mut text = String::new();
        let mut sent = 0usize;
        let mut pos = ids.len();
        let decode_start = Instant::now();
        stats.stop_reason = "length";
        let mut cut = false;
        // KLUDGE-PATCH: `ban_first` masks the first sampled token only.
        for &id in &opts.ban_first {
            if let Some(l) = logits.get_mut(id as usize) {
                *l = f32::NEG_INFINITY;
            }
        }
        while stats.generated_tokens < opts.max_tokens {
            let tok = match constraint.as_mut() {
                Some(c) => {
                    c.set_budget(opts.max_tokens - stats.generated_tokens);
                    let tk = &self.tokenizer;
                    let c_ref: &OutputConstraint = c;
                    sampler.sample_where(&logits, |id| accepts(c_ref, tk, id))
                }
                None => sampler.sample(&logits),
            };
            sampler.record(tok);
            if self.tokenizer.is_eog(tok) {
                stats.stop_reason = "stop";
                break;
            }
            stats.generated_tokens += 1;
            let bytes = self.tokenizer.token_bytes(tok);
            let done_json = constraint.as_mut().is_some_and(|c| c.commit(bytes));
            text.push_str(&stream.push(bytes));
            if let Some(i) = stops.iter().filter_map(|s| text.find(s.as_str())).min() {
                text.truncate(i);
                stats.stop_reason = "stop";
                cut = true;
            }
            let safe = if cut { text.len() } else { safe_end(&text, &stops) };
            if safe > sent {
                if stats.first_token.is_none() {
                    stats.first_token = Some(start.elapsed());
                }
                if !on_token(&text[sent..safe]) {
                    sent = safe;
                    stats.stop_reason = "stop";
                    break;
                }
                sent = safe;
            }
            if cut || done_json {
                if done_json {
                    stats.stop_reason = "stop";
                }
                break;
            }
            if pos + 1 >= self.window {
                stats.stop_reason = "context";
                break;
            }
            logits = self.step(tok, pos)?.to_vec();
            pos += 1;
        }
        if !cut {
            text.push_str(&stream.finish());
            if text.len() > sent {
                if stats.first_token.is_none() {
                    stats.first_token = Some(start.elapsed());
                }
                on_token(&text[sent..]);
            }
        }
        stats.decode = decode_start.elapsed();
        stats.total = start.elapsed();
        self.last = stats;
        Ok(text)
    }

    /// Prefill `ids[keep..]` (the cache holds `ids[..keep]`) and return
    /// the last token's logits.
    fn prefill(&mut self, ids: &[u32], keep: usize) -> Result<&[f32], EngineError> {
        self.cached.truncate(keep);
        let cfg = &self.cfg;
        let logits: &[f32] = match &mut self.engine {
            Engine::Cpu {
                weights,
                kv,
                state,
                scratch,
            } => {
                let last = ids.len() - 1;
                let mut p = keep;
                while p < last {
                    let n = (last - p).min(CPU_PREFILL_CHUNK);
                    crate::llama::forward_multi_ext(
                        cfg,
                        weights,
                        kv,
                        state,
                        scratch,
                        &ids[p..p + n],
                        p,
                        None,
                        false,
                    )?;
                    p += n;
                }
                crate::llama::forward(cfg, weights, kv, state, ids[last], last)?;
                &state.logits
            }
            #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
            Engine::Metal(fwd) => fwd.forward_prompt_in(0, ids, &[], keep)?,
        };
        self.cached.clear();
        self.cached.extend_from_slice(ids);
        Ok(logits)
    }

    /// Forward one generated token at `pos`; returns the next logits.
    fn step(&mut self, tok: u32, pos: usize) -> Result<&[f32], EngineError> {
        let cfg = &self.cfg;
        let logits: &[f32] = match &mut self.engine {
            Engine::Cpu {
                weights, kv, state, ..
            } => {
                crate::llama::forward(cfg, weights, kv, state, tok, pos)?;
                &state.logits
            }
            #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
            Engine::Metal(fwd) => fwd.forward(tok, pos)?,
        };
        self.cached.push(tok);
        Ok(logits)
    }
}

fn start_engine(
    gguf: &Arc<GgufFile>,
    cfg: &LlamaConfig,
    window: usize,
    opts: &LoadOpts,
    account: &MemoryAccount,
) -> Result<Engine, EngineError> {
    #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
    if opts.compute != ComputeChoice::Cpu {
        let started = crate::llama::metal::shared_context().and_then(|ctx| {
            account.charge(|| {
                crate::llama::metal::MetalForward::new_with_slots(
                    ctx,
                    gguf.clone(),
                    cfg.clone(),
                    window,
                    1,
                    crate::llama::metal::MetalOptions {
                        tuning: opts.metal_tuning,
                        tuning_dir: opts.tuning_dir.clone(),
                        ..Default::default()
                    },
                )
            })
        });
        match started {
            Ok(mut fwd) => {
                // The single slot's rows are reused directly; the prefix
                // snapshot cache would copy them for nothing.
                fwd.set_prefix_cache_budget(0);
                return Ok(Engine::Metal(Box::new(fwd)));
            }
            Err(e) if opts.compute == ComputeChoice::Metal => return Err(e),
            Err(e) => tracing::warn!("Metal path unavailable ({e}); using the CPU path"),
        }
    }
    #[cfg(not(all(feature = "metal", any(target_os = "macos", target_os = "ios"))))]
    {
        let _ = account;
        if opts.compute == ComputeChoice::Metal {
            return Err(EngineError::Metal("this build has no Metal path".into()));
        }
    }
    let weights = Arc::new(LlamaWeights::load(gguf.clone(), cfg)?);
    Ok(Engine::Cpu {
        weights,
        kv: KvCache::for_config(cfg, window, 1),
        state: LlamaState::with_context(cfg, window),
        scratch: BatchScratch::without_logits(cfg, CPU_PREFILL_CHUNK),
    })
}

/// Whether token `id` may come next under `c`: an end token only once the
/// value is complete, no control token inside the value, else its bytes.
/// (Upstream's `TokenConstraint::accepts`, value arm.)
fn accepts(c: &OutputConstraint, tk: &Tokenizer, id: u32) -> bool {
    let forced = c.force_closed().is_some();
    if tk.is_eog(id) {
        return (!c.active() && !forced) || c.is_complete();
    }
    if c.active() && tk.is_control(id) {
        return false;
    }
    c.accepts(tk.token_bytes(id))
}

fn common_prefix(a: &[u32], b: &[u32]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// How much of `text` can be shown: all of it but the longest tail that
/// could still grow into a stop string.
fn safe_end(text: &str, stops: &[String]) -> usize {
    let mut hold = 0usize;
    for s in stops {
        for k in (1..s.len()).rev() {
            if k <= text.len() && text.is_char_boundary(text.len() - k) && s.as_bytes().starts_with(&text.as_bytes()[text.len() - k..]) {
                hold = hold.max(k);
                break;
            }
        }
    }
    let mut end = text.len() - hold;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_stop_string_is_held_back() {
        let stops = vec!["<|im_end|>".to_string()];
        assert_eq!(safe_end("hello <|im", &stops), "hello ".len());
        assert_eq!(safe_end("hello", &stops), 5);
        assert_eq!(safe_end("a<", &stops), 1);
    }

    #[test]
    fn the_common_prefix_is_counted() {
        assert_eq!(common_prefix(&[1, 2, 3], &[1, 2, 4]), 2);
        assert_eq!(common_prefix(&[], &[1]), 0);
    }
}
