//! GPU-resident forward pass on Apple Metal.
//!
//! The CPU pass in `forward.rs` is the oracle; this module encodes the
//! same steps, in the same order, into one command buffer per token step
//! and reads back only the logits. Everything else — activations, the KV
//! cache, the RoPE table — stays on the GPU between tokens. Weights are
//! never copied: the whole GGUF mapping is wrapped as one Metal buffer and
//! each projection is an offset into it.
//!
//! Mixture-of-experts layers (Qwen 3 MoE) route on the host: the router
//! logits come back after each such layer, top-k runs on the CPU, and the
//! selected experts' rows are gathered, run through the expert weights at
//! their offsets in the mapping, and scattered back with their weights —
//! one command-buffer boundary per MoE layer.
//!
//! Not here, on purpose: fused-QKV and fused-gate-up loaders (Phi-3).
//! That is a clear load-time error, never a silent CPU fallback inside
//! this type; the backend decides fallbacks.

use std::sync::Arc;

use aalpaca_gguf::{GgufFile, TensorInfo, TensorKind};
use aalpaca_kernels_metal::buffer::BufferSlice;
use aalpaca_kernels_metal::gemv::{
    EXPERT_MAX_SLOTS, ExpertSelect, FRAG8_MAX_ROWS, Frag8Epilogue, GEMMF_MAX_ROWS, GEMMR_BM,
    GemmTile, GemvMulti, GemvSegment, QuantKind, RmEpilogue, encode_gemm, encode_gemm_frag_rb,
    encode_gemm_frag_rb_xt, encode_gemm_frag8, encode_gemm_frag8_xt, encode_gemm_grouped,
    encode_gemm_grouped_frag_fixed, encode_gemm_grouped_reg, encode_gemm_reg, encode_gemv,
    encode_gemv_experts, encode_gemv_mrhs, encode_gemv_multi, encode_gemv_rm, encode_gemv_rm_ex,
    encode_gemv_rows, encode_gemv_split, frag_xt_bytes, frag8_choices, gemm_frag_tile_cols,
    gemm_tile_cols, has_frag8, has_rm_gemv, has_split_gemv, max_gemm_frag_tiles, max_gemm_tiles,
    mrhs_rows, plan_gemm_frag_tiles, plan_gemm_tiles, rows_per_sg,
};
use aalpaca_kernels_metal::ops::{
    Activation, AttnShape, MoePlanProj, VNorm, attention_scratch_bytes, encode_act_mul, encode_add,
    encode_attention_with_scratch, encode_gather_rows, encode_kv_scatter, encode_moe_combine,
    encode_moe_combine_indexed, encode_moe_plan, encode_moe_topk, encode_qk_norm_rope,
    encode_residual_norm, encode_rmsnorm, encode_rope, encode_scale, encode_softcap,
    rope_table_with_factors,
};
use aalpaca_kernels_metal::{MappedBuffer, MetalContext, MetalError, SharedBuffer};

// KLUDGE-CUT: the registry types live in crate::opts now.
use crate::opts::{GpuTuning, KvCacheType};

use crate::EngineError;

use super::config::{LayerGeometry, LlamaConfig, MlpActivation};
use super::kv_cache::{cache_row, ring_capacity};

/// A projection weight: where it lives in the mapping and how to read it.
#[derive(Debug, Clone, Copy)]
struct Proj {
    offset: usize,
    kind: QuantKind,
    n_out: usize,
    n_in: usize,
}

/// A stacked expert tensor `[n_expert][n_out][n_in]`: expert `e` is the
/// projection at `base + e * stride`.
#[derive(Debug, Clone, Copy)]
struct ExpertProj {
    base: Proj,
    stride: usize,
}

struct MoeLayer {
    router: Proj,
    gate: ExpertProj,
    up: ExpertProj,
    down: ExpertProj,
    n_expert: usize,
    n_used: usize,
    ffn_expert: usize,
}

struct Layer {
    attn_norm: SharedBuffer,
    ffn_norm: SharedBuffer,
    post_attn_norm: Option<SharedBuffer>,
    post_ffn_norm: Option<SharedBuffer>,
    attn_q_norm: Option<SharedBuffer>,
    attn_k_norm: Option<SharedBuffer>,
    attn_q: Proj,
    attn_k: Proj,
    /// `None` on a layer whose V is its raw K projection (Gemma 4 global
    /// layers): the K projection is run a second time into the V rows.
    attn_v: Option<Proj>,
    attn_output: Proj,
    /// Dense FFN (gate, up, down); absent on MoE layers.
    ffn: Option<(Proj, Proj, Proj)>,
    moe: Option<MoeLayer>,
    /// The layer's attention geometry and widths.
    geom: LayerGeometry,
    q_dim: usize,
    kv_dim: usize,
    /// Gemma 4's scalar on the residual stream at the end of the layer.
    output_scale: Option<f32>,
}

/// Load-time choices for the Metal path that a server reads from the
/// model's `[runtime]` table and an app passes directly. Nothing in the
/// path reads the environment for these except the documented
/// `AALPACA_METAL_*` overrides, which apply on top for one run.
#[derive(Debug, Clone)]
pub struct MetalOptions {
    pub tuning: GpuTuning,
    /// Calibration cache directory; `None` means `~/.aalpaca/tuning`, and
    /// no cache at all when there is no home directory.
    pub tuning_dir: Option<std::path::PathBuf>,
    pub warm_pages: bool,
    /// Prompt tokens per GPU pass ([`DEFAULT_MAX_BATCH`] by default).
    /// Sizes the forward scratch, which grows in proportion, and sets
    /// how many rows each expert sees in an MoE prefill tile.
    pub prefill_chunk: usize,
    /// Element type of the K/V cache (`[runtime] kv_cache`; f32 by
    /// default, f16 for models that opt in).
    pub kv_cache: KvCacheType,
}

impl Default for MetalOptions {
    fn default() -> Self {
        Self {
            tuning: GpuTuning::Auto,
            tuning_dir: None,
            warm_pages: true,
            prefill_chunk: DEFAULT_MAX_BATCH,
            kv_cache: KvCacheType::F32,
        }
    }
}

impl MetalOptions {
    // KLUDGE-CUT: `from_runtime` (the registry's `[runtime]` table) is gone;
    // kludge builds `MetalOptions` directly.

    /// The chunk this run uses: the configured value, with
    /// `AALPACA_PREFILL_CHUNK` applying on top for one run (the way
    /// `AALPACA_METAL_TUNE` and `AALPACA_METAL_WARM` do), never below 1.
    fn resolved_prefill_chunk(&self) -> usize {
        match std::env::var("AALPACA_PREFILL_CHUNK") {
            Ok(v) => match v.trim().parse::<usize>() {
                Ok(0) | Err(_) => {
                    tracing::warn!("AALPACA_PREFILL_CHUNK={v:?} is not a token count; ignoring");
                    self.prefill_chunk.max(1)
                }
                Ok(n) => n,
            },
            Err(_) => self.prefill_chunk.max(1),
        }
    }
}

/// Which weights the GPU pass reads, resolved against the GGUF once.
pub struct MetalWeights {
    mapping: MappedBuffer,
    gguf: Arc<GgufFile>,
    token_embd: TensorInfo,
    output: Proj,
    output_norm: SharedBuffer,
    layers: Vec<Layer>,
    /// Per-device kernel choices for this model's shapes (see [`Tuning`]).
    tuning: Tuning,
}

impl MetalWeights {
    pub fn load(
        ctx: &MetalContext,
        gguf: Arc<GgufFile>,
        cfg: &LlamaConfig,
        warm: bool,
    ) -> Result<Self, EngineError> {
        if cfg.arch_flags.fused_qkv || cfg.arch_flags.fused_gate_up {
            return Err(EngineError::UnsupportedArchitecture(format!(
                "{}: fused QKV / gate-up tensors are not supported on the Metal path yet",
                cfg.architecture
            )));
        }
        let mapping = MappedBuffer::from_owner(ctx, gguf.clone())?;
        if warm {
            warm_pages(gguf.clone(), cfg.architecture.clone());
        }

        let token_embd = tensor(&gguf, "token_embd.weight", &[cfg.n_embd, cfg.vocab_size])?.clone();
        let output = match gguf.tensor("output.weight") {
            Some(_) => load_proj(&gguf, "output.weight", cfg.n_embd, cfg.vocab_size)?,
            None => load_proj(&gguf, "token_embd.weight", cfg.n_embd, cfg.vocab_size)?,
        };
        let output_norm = norm(ctx, &gguf, "output_norm.weight", cfg.n_embd)?;

        let mut layers = Vec::with_capacity(cfg.n_layers);
        for i in 0..cfg.n_layers {
            let n = |s: &str| format!("blk.{i}.{s}");
            let geom = cfg.layer(i);
            let (q_dim, kv_dim) = (cfg.layer_q_dim(i), geom.kv_dim());
            let (attn_q_norm, attn_k_norm) = if cfg.arch_flags.qk_norm {
                (
                    Some(norm(ctx, &gguf, &n("attn_q_norm.weight"), geom.head_dim)?),
                    Some(norm(ctx, &gguf, &n("attn_k_norm.weight"), geom.head_dim)?),
                )
            } else {
                (None, None)
            };
            let output_scale = if cfg.arch_flags.layer_output_scale {
                super::weights::load_layer_output_scale(&gguf, i)?
            } else {
                None
            };
            let (ffn, moe) = match cfg.arch_flags.moe {
                Some(m) => (
                    None,
                    Some(MoeLayer {
                        router: load_proj(
                            &gguf,
                            &n("ffn_gate_inp.weight"),
                            cfg.n_embd,
                            m.n_expert,
                        )?,
                        gate: load_expert_proj(
                            &gguf,
                            &n("ffn_gate_exps.weight"),
                            cfg.n_embd,
                            m.ffn_expert,
                            m.n_expert,
                        )?,
                        up: load_expert_proj(
                            &gguf,
                            &n("ffn_up_exps.weight"),
                            cfg.n_embd,
                            m.ffn_expert,
                            m.n_expert,
                        )?,
                        down: load_expert_proj(
                            &gguf,
                            &n("ffn_down_exps.weight"),
                            m.ffn_expert,
                            cfg.n_embd,
                            m.n_expert,
                        )?,
                        n_expert: m.n_expert,
                        n_used: m.n_used,
                        ffn_expert: m.ffn_expert,
                    }),
                ),
                None => (
                    Some((
                        load_proj(&gguf, &n("ffn_gate.weight"), cfg.n_embd, cfg.ffn_size)?,
                        load_proj(&gguf, &n("ffn_up.weight"), cfg.n_embd, cfg.ffn_size)?,
                        load_proj(&gguf, &n("ffn_down.weight"), cfg.ffn_size, cfg.n_embd)?,
                    )),
                    None,
                ),
            };
            layers.push(Layer {
                attn_norm: norm(ctx, &gguf, &n("attn_norm.weight"), cfg.n_embd)?,
                ffn_norm: norm(ctx, &gguf, &n("ffn_norm.weight"), cfg.n_embd)?,
                post_attn_norm: if cfg.arch_flags.post_attn_norm {
                    Some(norm(
                        ctx,
                        &gguf,
                        &n("post_attention_norm.weight"),
                        cfg.n_embd,
                    )?)
                } else {
                    None
                },
                post_ffn_norm: if cfg.arch_flags.post_ffn_norm {
                    Some(norm(
                        ctx,
                        &gguf,
                        &super::weights::post_ffn_norm_name(&gguf, i),
                        cfg.n_embd,
                    )?)
                } else {
                    None
                },
                attn_q_norm,
                attn_k_norm,
                attn_q: load_proj(&gguf, &n("attn_q.weight"), cfg.n_embd, q_dim)?,
                attn_k: load_proj(&gguf, &n("attn_k.weight"), cfg.n_embd, kv_dim)?,
                attn_v: if geom.v_from_k {
                    None
                } else {
                    Some(load_proj(&gguf, &n("attn_v.weight"), cfg.n_embd, kv_dim)?)
                },
                attn_output: load_proj(&gguf, &n("attn_output.weight"), q_dim, cfg.n_embd)?,
                ffn,
                moe,
                geom,
                q_dim,
                kv_dim,
                output_scale,
            });
        }
        Ok(Self {
            mapping,
            gguf,
            token_embd,
            output,
            output_norm,
            layers,
            tuning: Tuning::default(),
        })
    }

    /// Every distinct dense projection shape the pass runs, one `Proj`
    /// each (the calibration's candidates).
    fn shapes(&self) -> Vec<Proj> {
        let mut out: Vec<Proj> = Vec::new();
        let mut push = |p: &Proj| {
            if !out
                .iter()
                .any(|q| q.kind == p.kind && q.n_out == p.n_out && q.n_in == p.n_in)
            {
                out.push(*p);
            }
        };
        for l in &self.layers {
            // q, k, v, o in that order: the order feeds the tuning file's
            // tag, which must not move for models that have every one.
            push(&l.attn_q);
            push(&l.attn_k);
            if let Some(v) = &l.attn_v {
                push(v);
            }
            push(&l.attn_output);
            if let Some((g, u, d)) = &l.ffn {
                push(g);
                push(u);
                push(d);
            }
            if let Some(m) = &l.moe {
                push(&m.router);
            }
        }
        push(&self.output);
        out
    }

    /// Dequantize one embedding row into `dst` (CPU; a few KB per token).
    fn embed(&self, token: u32, dst: &mut [f32]) -> Result<(), EngineError> {
        let n_embd = dst.len() as u64;
        let vocab = self.token_embd.dims[1];
        if u64::from(token) >= vocab {
            return Err(EngineError::MalformedWeights(format!(
                "token {token} out of range for vocab {vocab}"
            )));
        }
        let row_bytes = self.token_embd.kind.byte_len(n_embd) as usize;
        let data = self.gguf.tensor_data(&self.token_embd);
        let start = token as usize * row_bytes;
        let row = data.get(start..start + row_bytes).ok_or_else(|| {
            EngineError::MalformedWeights(format!("embedding row {token} exceeds tensor length"))
        })?;
        aalpaca_quant::dequantize(self.token_embd.kind, row, dst)?;
        Ok(())
    }

    fn slice(&self, p: &Proj) -> BufferSlice<'_> {
        BufferSlice::mapped(&self.mapping, p.offset)
    }

    /// Copy 16 bytes out of the middle of the weight mapping on the GPU:
    /// a command buffer that uses the mapping, so the driver does not
    /// treat it as idle (docs/plans/driver-gap.md).
    fn keepalive(&self, ctx: &MetalContext, sink: &SharedBuffer) -> Result<(), EngineError> {
        let off = (self.mapping.len_bytes() / 2) & !4095;
        ctx.blit_copy(&[(BufferSlice::mapped(&self.mapping, off), sink.slice(), 16)])?;
        Ok(())
    }
}

pub(crate) fn tensor<'a>(
    gguf: &'a GgufFile,
    name: &str,
    dims: &[usize],
) -> Result<&'a TensorInfo, EngineError> {
    let info = gguf
        .tensor(name)
        .ok_or_else(|| EngineError::MissingTensor(name.to_string()))?;
    let got: Vec<usize> = info.dims.iter().map(|&d| d as usize).collect();
    if got != dims {
        return Err(EngineError::MalformedWeights(format!(
            "tensor {name}: expected dims {dims:?}, got {got:?}"
        )));
    }
    Ok(info)
}

pub(crate) fn quant_kind(name: &str, kind: TensorKind) -> Result<QuantKind, EngineError> {
    Ok(match kind {
        TensorKind::Q8_0 => QuantKind::Q8_0,
        TensorKind::Q4_K => QuantKind::Q4_K,
        TensorKind::Q5_K => QuantKind::Q5_K,
        TensorKind::Q6_K => QuantKind::Q6_K,
        TensorKind::Q3_K => QuantKind::Q3_K,
        TensorKind::F32 => QuantKind::F32,
        TensorKind::F16 => QuantKind::F16,
        other => {
            return Err(EngineError::MalformedWeights(format!(
                "tensor {name} uses {other:?}; the Metal path supports F32 / F16 / Q8_0 / Q4_K / Q5_K / Q6_K / Q3_K projections"
            )));
        }
    })
}

fn load_proj(gguf: &GgufFile, name: &str, n_in: usize, n_out: usize) -> Result<Proj, EngineError> {
    let info = tensor(gguf, name, &[n_in, n_out])?;
    Ok(Proj {
        offset: gguf.tensor_file_offset(info),
        kind: quant_kind(name, info.kind)?,
        n_out,
        n_in,
    })
}

fn load_expert_proj(
    gguf: &GgufFile,
    name: &str,
    n_in: usize,
    n_out: usize,
    n_expert: usize,
) -> Result<ExpertProj, EngineError> {
    let info = tensor(gguf, name, &[n_in, n_out, n_expert])?;
    let kind = quant_kind(name, info.kind)?;
    Ok(ExpertProj {
        base: Proj {
            offset: gguf.tensor_file_offset(info),
            kind,
            n_out,
            n_in,
        },
        stride: kind.matrix_bytes(n_out, n_in),
    })
}

/// Norm vectors are tiny and F32 (or F16); they live in their own shared
/// buffers rather than the mapping so an F16 one can be widened once.
pub(crate) fn norm(
    ctx: &MetalContext,
    gguf: &GgufFile,
    name: &str,
    n: usize,
) -> Result<SharedBuffer, EngineError> {
    let info = tensor(gguf, name, &[n])?;
    let mut f = vec![0.0f32; n];
    aalpaca_quant::dequantize(info.kind, gguf.tensor_data(info), &mut f)?;
    Ok(SharedBuffer::from_f32(ctx, &f)?)
}

/// Pull a model's weight pages into memory in the background, in file
/// order, so a cold or reloaded model does not fault them in at random
/// during decode: a mixture of experts reads ~1.8 GB of experts per
/// token, and with the page cache cold its first tokens ran three times
/// slower. Sequential faults run at the SSD's streaming rate and the
/// first request proceeds meanwhile. `AALPACA_METAL_WARM=0` skips it.
fn warm_pages(gguf: Arc<GgufFile>, arch: String) {
    if std::env::var_os("AALPACA_METAL_WARM").is_some_and(|v| v == "0") {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("aalpaca-warm".into())
        .spawn(move || {
            let t0 = std::time::Instant::now();
            let bytes: &[u8] = (*gguf).as_ref();
            let start = (gguf.data_offset() as usize).min(bytes.len());
            let mut acc: u64 = 0;
            let mut i = start;
            while i < bytes.len() {
                acc = acc.wrapping_add(bytes[i] as u64);
                i += 4096;
            }
            std::hint::black_box(acc);
            tracing::info!(
                arch = %arch,
                mb = (bytes.len() - start) >> 20,
                secs = t0.elapsed().as_secs_f64(),
                "weight pages warmed"
            );
        });
}

/// The process-wide Metal context: one device, queue and compiled
/// library shared by every model. Built on first use; a failure is
/// remembered so later callers get the same answer without retrying.
pub fn shared_context() -> Result<Arc<MetalContext>, EngineError> {
    static CONTEXT: std::sync::OnceLock<Result<Arc<MetalContext>, String>> =
        std::sync::OnceLock::new();
    CONTEXT
        .get_or_init(|| MetalContext::new().map(Arc::new).map_err(|e| e.to_string()))
        .clone()
        .map_err(EngineError::Metal)
}

/// Which rows of logits a batched forward should produce.
/// Where a chunk's rows live in the K/V cache.
#[derive(Clone, Copy)]
enum Rows<'a> {
    /// `tokens[r]` at position `pos0 + r` of `slot`.
    Contiguous { slot: usize, pos0: usize },
    /// `tokens[r]` at `(slot, position)` `places[r]`: one decode step
    /// over several sessions.
    Scattered(&'a [(usize, usize)]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogitsFor {
    /// Only the last token's logits (prefill: the next-token distribution).
    Last,
    /// Logits for every token in the batch (speculative verification).
    /// The batch must fit `MetalForward::max_logit_rows`.
    All,
}

/// Scratch for routed experts: router logits, the per-token expert
/// choices laid out expert-major (`idx` = token of each slot, `wts` its
/// weight, `slot_of` the inverse: a token's k slots), the gathered /
/// expert-output rows, and the grouped-GEMM tile lists for prefill.
struct MoeScratch {
    router: SharedBuffer,
    /// Token-major top-k for the prefill planner (`sel_tok[t * k + j]`).
    sel_tok: SharedBuffer,
    wts_tok: SharedBuffer,
    idx: SharedBuffer,
    wts: SharedBuffer,
    slot_of: SharedBuffer,
    xg: SharedBuffer,
    eg: SharedBuffer,
    eu: SharedBuffer,
    ed: SharedBuffer,
    tiles_up: SharedBuffer,
    tiles_down: SharedBuffer,
    /// [`EXACT_ROUTER_MAX_ROWS`] zero indices: the router run per row as
    /// an expert-indexed matvec whose every slot selects matrix 0.
    zero_sel: SharedBuffer,
}

/// Most rows whose router logits run as one-row matvecs (see
/// `run_chunk`); the expert-indexed matvec's limit.
const EXACT_ROUTER_MAX_ROWS: usize = 8;

/// [`EXACT_ROUTER_MAX_ROWS`], or `AALPACA_METAL_EXACT_ROUTER_MAX=N` (1
/// turns it off) to A/B it within one build.
fn exact_router_rows() -> usize {
    static MAX_M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MAX_M.get_or_init(|| {
        std::env::var("AALPACA_METAL_EXACT_ROUTER_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(EXACT_ROUTER_MAX_ROWS)
            .min(EXACT_ROUTER_MAX_ROWS)
    })
}

/// Most rows (a decode step over several sessions) whose experts run as
/// expert-indexed matvecs, one slot per (row, expert), as the one-row
/// path does; longer chunks take the grouped GEMM. Bounded by the
/// matvec's slot cap over the top-k's eight experts.
const MOE_MATVEC_MAX_ROWS: usize = EXPERT_MAX_SLOTS / 8;

/// [`MOE_MATVEC_MAX_ROWS`], or `AALPACA_METAL_MOE_ROWS_MAX=N` (1 turns it
/// off) to A/B it within one build.
fn moe_rows_max() -> usize {
    static MAX_M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MAX_M.get_or_init(|| {
        std::env::var("AALPACA_METAL_MOE_ROWS_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MOE_MATVEC_MAX_ROWS)
            .min(MOE_MATVEC_MAX_ROWS)
    })
}

/// One session's GPU state: KV cache, activations, RoPE table.
pub struct MetalForward {
    /// The model's memory account (current when the forward was built),
    /// charged for prefix-cache snapshots made later on the scheduler
    /// thread so the runner sees what the model holds.
    account: crate::memory::MemoryAccount,
    ctx: Arc<MetalContext>,
    cfg: LlamaConfig,
    weights: MetalWeights,
    max_seq: usize,
    max_batch: usize,
    max_logit_rows: usize,
    /// K/V cache per layer: `n_slots` regions of `kv_rows[layer]` rows
    /// each, so several sessions can be resident and decode together.
    kv_k: Vec<SharedBuffer>,
    kv_v: Vec<SharedBuffer>,
    /// Rows per slot of each layer's cache: `max_seq`, or `ring` on a
    /// sliding layer whose window is shorter than the context.
    kv_rows: Vec<usize>,
    /// The ring sliding layers keep (`kv_cache::ring_capacity` of the
    /// window and `max_batch`), when it is shorter than `max_seq`.
    ring: Option<usize>,
    n_slots: usize,
    /// Batched decode: K and V of the step's rows, projected contiguously
    /// before being scattered to each row's slot and position.
    k_tmp: SharedBuffer,
    v_tmp: SharedBuffer,
    /// Destination cache row (`slot * max_seq + pos`) per batched-decode row.
    row_dst: SharedBuffer,
    /// The same for ring layers: `slot * ring + pos % ring`, per row of
    /// any chunk (a ring layer always stages its K/V and scatters them).
    row_dst_ring: SharedBuffer,
    x: SharedBuffer,
    x_norm: SharedBuffer,
    q: SharedBuffer,
    attn_out: SharedBuffer,
    attn_scratch: SharedBuffer,
    /// Transposed-x scratch for the small-batch (fragment) GEMM: the
    /// widest input row × the most rows it handles (256 gathered expert
    /// slots for a ≤32-token MoE prefill), half.
    xt: SharedBuffer,
    attn_proj: SharedBuffer,
    gate: SharedBuffer,
    up: SharedBuffer,
    ffn_out: SharedBuffer,
    logits: SharedBuffer,
    /// RoPE tables, one per distinct layer configuration (Gemma 4 has
    /// two), and the table each layer reads.
    ropes: Vec<SharedBuffer>,
    rope_of: Vec<usize>,
    /// With an attention temperature (Mistral 3): the same tables with
    /// each position's rows scaled by its Q factor, which Q rotates
    /// through. Empty otherwise.
    q_ropes: Vec<SharedBuffer>,
    /// Ones, `max_head_dim` long: the weight of the unweighted V norm.
    ones: Option<SharedBuffer>,
    moe: Option<MoeScratch>,
    embed_scratch: Vec<f32>,
    /// GPU-busy time of every command buffer run so far (see
    /// [`MetalForward::take_gpu_busy`]).
    gpu_busy: f64,
    /// Kernel dispatches of every command buffer run so far (see
    /// [`MetalForward::take_dispatches`]).
    dispatches: u64,
    /// CPU seconds spent encoding and waiting on command buffers (see
    /// [`MetalForward::take_host_times`]).
    host_encode: f64,
    host_wait: f64,
    host_schedule: f64,
    host_queue: f64,
    /// 16-byte destination for the keepalive blits (one buffer for the
    /// life of the forward, not one per tick).
    keepalive_sink: SharedBuffer,
    /// Single-token steps take the fused layer where a layer allows it
    /// (on by default; see [`MetalForward::set_fused_decode`]).
    fused_decode: bool,
    /// The K/V cache holds f16 (`[runtime] kv_cache = "f16"`: half the
    /// bytes to read per step and to keep resident) rather than f32 (the
    /// default). Staging, scores and the CPU oracle are f32 either way.
    kv_half: bool,
    /// `AALPACA_METAL_PROFILE=1`: GPU timestamps after every kernel of
    /// the forward pass, attributed by name (see
    /// [`MetalForward::take_profile`]). Near-zero overhead: the marks are
    /// counter samples inside the same command buffer.
    profile: Option<std::collections::BTreeMap<&'static str, (f64, u64)>>,
    profiler: Option<aalpaca_kernels_metal::Profiler>,
    prefix: PrefixCache,
    /// Diagnostics only ([`MetalForward::set_layer_capture`]): per-layer
    /// intermediates of the unfused path, `(layer, name, values)`.
    capture: Option<Vec<(usize, &'static str, Vec<f32>)>>,
}

/// One cached prompt prefix: the K/V rows of positions `0..tokens.len()`
/// for every layer, on the GPU.
struct PrefixEntry {
    tokens: Vec<u32>,
    /// Per layer: rows `0..tokens.len()` of a full layer, or a ring
    /// layer's whole ring as it stood after `ring_end` positions.
    k: Vec<SharedBuffer>,
    v: Vec<SharedBuffer>,
    /// Positions the session had written when the snapshot was taken:
    /// a ring layer holds `ring_end - ring ..ring_end` of them.
    ring_end: usize,
    bytes: usize,
    last_used: u64,
}

/// LRU of prompt-prefix KV snapshots (see `prefix_restore`).
struct PrefixCache {
    entries: Vec<PrefixEntry>,
    budget: usize,
    bytes: usize,
    clock: u64,
    hits: u64,
    misses: u64,
    /// Restores refused because a sliding layer's ring no longer held
    /// the window the restore point needs (the prompt is prefilled from
    /// the start instead).
    refused: u64,
}

/// Prompts shorter than this are not worth a snapshot.
const PREFIX_MIN_TOKENS: usize = 16;

/// Whether the register-operand GEMM tile beats the staged tile for a
/// kind. Measured on the M1 Max at 512 rows: Q6_K +6–15%, Q4_K −10–20%,
/// Q8_0 / F16 within noise (docs/plans/everyday-speed.md). The default
/// when a device has not been calibrated.
fn prefer_register_tile(kind: QuantKind) -> bool {
    kind == QuantKind::Q6_K
}

/// Kernel choices measured on the device the model is loaded on: rows
/// per simdgroup for each matvec shape (the decode kernels' tiling),
/// and whether the register-operand GEMM tile beats the staged one per
/// quantization. Every choice so far was measured on one M1 Max; a
/// different GPU (an M4, an M2 Ultra) can prefer other tilings, so the
/// first load of a model on a device times the candidates on its own
/// weights (a few hundred milliseconds, GPU time only, best of five)
/// and keeps the answer in `~/.aalpaca/tuning/`. `AALPACA_METAL_TUNE=0`
/// skips it (the M1 Max defaults apply); `=1` measures again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tuning {
    /// `(kind code, n_out, n_in, rows per simdgroup)`.
    rows: Vec<(u32, usize, usize, usize)>,
    /// `(kind code, register tile wins at 64+ rows)`.
    register_tile: Vec<(u32, bool)>,
    /// `(kind code, row blocks per simdgroup for the ≤ 8-row fragment GEMM)`.
    frag_rb: Vec<(u32, usize)>,
    /// `(kind code, n_out, n_in, rows per threadgroup)` for the shapes
    /// where the split-K matvec beat the best plain tiling (narrow, deep
    /// matrices); the plain choice in `rows` still serves the fused
    /// kernels that cannot split.
    split: Vec<(u32, usize, usize, usize)>,
    /// `(kind code, n_out, n_in, input rows, rows per simdgroup)` for the
    /// small-m matvec at 2 or 3 input rows; rows 0 means the fragment GEMM
    /// or multi-row matvec won there. Measured at every load
    /// ([`Tuning::calibrate_rm`]) and not part of the cache file, so a
    /// cache written by an earlier build stays valid for both.
    rm: Vec<(u32, usize, usize, usize, usize)>,
    /// `(kind code, n_out, n_in, k slices, row blocks)` for the `m <= 8`
    /// fragment GEMM specialisation at four to eight input rows; slices 0
    /// means the incumbent (the multi-row matvec or the fragment GEMM)
    /// won. Measured at every load ([`Tuning::calibrate_frag8`]), never
    /// cached.
    frag8: Vec<(u32, usize, usize, usize, usize)>,
}

/// 2: split-K matvec choices (`split` lines); a version-1 cache is
/// measured again so they get a chance.
const TUNING_VERSION: u64 = 2;

impl Tuning {
    fn rows_for(&self, p: &Proj) -> Option<usize> {
        self.rows
            .iter()
            .find(|r| r.0 == p.kind.code() && r.1 == p.n_out && r.2 == p.n_in)
            .map(|r| r.3)
    }

    /// Rows per threadgroup of the split-K matvec, where it won.
    fn split_for(&self, p: &Proj) -> Option<usize> {
        self.split
            .iter()
            .find(|r| r.0 == p.kind.code() && r.1 == p.n_out && r.2 == p.n_in)
            .map(|r| r.3)
    }

    fn register_tile(&self, kind: QuantKind) -> bool {
        self.register_tile
            .iter()
            .find(|r| r.0 == kind.code())
            .map(|r| r.1)
            .unwrap_or_else(|| prefer_register_tile(kind))
    }

    /// Rows per simdgroup of the small-m matvec for a projection at `m`
    /// input rows (2 or 3), or `None` where the fragment GEMM or the
    /// multi-row matvec is faster. The device's measurement when the shape
    /// has one, the M1 Max's otherwise (see `default_rm_rows`).
    fn rm_rows(&self, p: &Proj, m: usize) -> Option<usize> {
        if !has_rm_gemv(p.kind) || m < 2 || m > small_m_max() {
            return None;
        }
        match self
            .rm
            .iter()
            .find(|r| r.0 == p.kind.code() && r.1 == p.n_out && r.2 == p.n_in && r.3 == m)
        {
            Some(r) => (r.4 != 0).then_some(r.4),
            None => default_rm_rows(p.kind, p.n_out, m),
        }
    }

    /// `(k slices, row blocks)` of the `m <= 8` fragment GEMM
    /// specialisation for a projection at `m` input rows (4 to 8; from 2 for
    /// kinds without a small-m matvec), or
    /// `None` where the incumbent (the multi-row matvec, the fragment
    /// GEMM) is as fast. The device's measurement when the shape has one,
    /// the M1 Max's otherwise (see `default_frag8`).
    fn frag8_choice(&self, p: &Proj, m: usize) -> Option<(usize, usize)> {
        // Kinds with a small-m matvec keep it at two rows (Q4_K, Q6_K;
        // `rm_rows`); the others have nothing between the one-row matvec
        // and the fragment GEMM. `AALPACA_METAL_SMALL_M_MAX` moves the
        // boundary, so the two can be A/B'd at a row count.
        let min_m = if has_rm_gemv(p.kind) {
            small_m_max().max(1) + 1
        } else {
            2
        };
        if !has_frag8(p.kind) || !(min_m..=FRAG8_MAX_ROWS).contains(&m) {
            return None;
        }
        // `AALPACA_METAL_FRAG8_MAX=N` limits the kernel to at most N input
        // rows (3 turns it off), to A/B it within one build.
        static MAX_M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let max_m = *MAX_M.get_or_init(|| {
            std::env::var("AALPACA_METAL_FRAG8_MAX")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(FRAG8_MAX_ROWS)
        });
        if m > max_m {
            return None;
        }
        match self
            .frag8
            .iter()
            .find(|r| r.0 == p.kind.code() && r.1 == p.n_out && r.2 == p.n_in)
        {
            Some(r) => (r.3 != 0).then_some((r.3, r.4)),
            None => default_frag8(p.kind, p.n_out),
        }
    }

    /// Row blocks per simdgroup for the fragment GEMM at `m <= 8`.
    fn frag_rb(&self, kind: QuantKind) -> usize {
        self.frag_rb
            .iter()
            .find(|r| r.0 == kind.code())
            .map(|r| r.1)
            .unwrap_or(1)
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.register_tile.is_empty()
            && self.frag_rb.is_empty()
            && self.split.is_empty()
            && self.rm.is_empty()
            && self.frag8.is_empty()
    }

    /// One line per choice, for logs and tests.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = self
            .rows
            .iter()
            .map(|r| format!("{}x{} {} R={}", r.1, r.2, kind_name(r.0), r.3))
            .collect();
        parts.extend(self.register_tile.iter().map(|r| {
            format!(
                "{} {} tile",
                kind_name(r.0),
                if r.1 { "register" } else { "staged" }
            )
        }));
        parts.extend(
            self.frag_rb
                .iter()
                .map(|r| format!("{} frag rb{}", kind_name(r.0), r.1)),
        );
        parts.extend(
            self.split
                .iter()
                .map(|r| format!("{}x{} {} split-K R={}", r.1, r.2, kind_name(r.0), r.3)),
        );
        parts.join("; ")
    }

    /// A line-oriented text form (no serializer needed): a header with
    /// the version, device and tag, then one `row` or `reg` line per
    /// choice.
    fn to_text(&self, device: &str, tag: &str) -> String {
        let mut out = format!("aalpaca-tuning {TUNING_VERSION} {tag}\ndevice {device}\n");
        for r in &self.rows {
            out.push_str(&format!("row {} {} {} {}\n", r.0, r.1, r.2, r.3));
        }
        for r in &self.register_tile {
            out.push_str(&format!("reg {} {}\n", r.0, u8::from(r.1)));
        }
        for r in &self.frag_rb {
            out.push_str(&format!("frag {} {}\n", r.0, r.1));
        }
        for r in &self.split {
            out.push_str(&format!("split {} {} {} {}\n", r.0, r.1, r.2, r.3));
        }
        out
    }

    fn from_text(text: &str, tag: &str) -> Option<Self> {
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next()?.split_whitespace().collect();
        if head.len() != 3
            || head[0] != "aalpaca-tuning"
            || head[1].parse::<u64>().ok()? != TUNING_VERSION
            || head[2] != tag
        {
            return None;
        }
        let mut t = Self::default();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.first().copied() {
                Some("row") if f.len() == 5 => {
                    let r = f[4].parse::<usize>().ok()?;
                    if !matches!(r, 1 | 2 | 4 | 8) {
                        return None;
                    }
                    t.rows.push((
                        f[1].parse().ok()?,
                        f[2].parse().ok()?,
                        f[3].parse().ok()?,
                        r,
                    ));
                }
                Some("reg") if f.len() == 3 => {
                    t.register_tile.push((f[1].parse().ok()?, f[2] == "1"));
                }
                Some("frag") if f.len() == 3 => {
                    let rb = f[2].parse::<usize>().ok()?;
                    if !matches!(rb, 1 | 2 | 4) {
                        return None;
                    }
                    t.frag_rb.push((f[1].parse().ok()?, rb));
                }
                Some("split") if f.len() == 5 => {
                    let r = f[4].parse::<usize>().ok()?;
                    if !matches!(r, 2 | 4 | 8) {
                        return None;
                    }
                    t.split.push((
                        f[1].parse().ok()?,
                        f[2].parse().ok()?,
                        f[3].parse().ok()?,
                        r,
                    ));
                }
                Some("device") => {}
                _ => return None,
            }
        }
        Some(t)
    }

    /// Architecture plus a hash of the projection shapes: the same file
    /// serves every model with these shapes on this device.
    fn tag(weights: &MetalWeights, cfg: &LlamaConfig) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for p in weights.shapes() {
            for v in [p.kind.code() as u64, p.n_out as u64, p.n_in as u64] {
                h ^= v;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{}-{:016x}", cfg.architecture, h)
    }

    fn file_path(
        dir: Option<&std::path::Path>,
        device: &str,
        tag: &str,
    ) -> Option<std::path::PathBuf> {
        let dir = match dir {
            Some(d) => d.to_path_buf(),
            None => std::path::PathBuf::from(std::env::var_os("HOME")?)
                .join(".aalpaca")
                .join("tuning"),
        };
        let slug: String = device
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        Some(dir.join(format!("{slug}__{tag}.txt")))
    }

    /// The device's choices for this model: from the cache when present,
    /// measured otherwise (and cached). Never fails: on any error the
    /// defaults apply and the reason is logged.
    pub fn load_or_calibrate(
        ctx: &MetalContext,
        weights: &MetalWeights,
        cfg: &LlamaConfig,
        opts: &MetalOptions,
    ) -> Self {
        let mut t = Self::load_or_calibrate_cached(ctx, weights, cfg, opts);
        let off = std::env::var("AALPACA_METAL_TUNE").as_deref() == Ok("0")
            || (opts.tuning == GpuTuning::Off
                && std::env::var("AALPACA_METAL_TUNE").as_deref() != Ok("1"));
        if !off {
            if let Err(e) = t.calibrate_rm(ctx, weights) {
                tracing::warn!("small-m matvec choices not measured: {e}");
                t.rm.clear();
            } else if !t.rm.is_empty() {
                tracing::info!("small-m matvec measured: {}", t.rm_summary());
            }
            if let Err(e) = t.calibrate_frag8(ctx, weights) {
                tracing::warn!("four-to-eight-row GEMM choices not measured: {e}");
                t.frag8.clear();
            } else if !t.frag8.is_empty() {
                tracing::info!("four-to-eight-row GEMM measured: {}", t.frag8_summary());
            }
        }
        t
    }

    /// The measured four-to-eight-row GEMM choices, one per shape.
    pub fn frag8_summary(&self) -> String {
        self.frag8
            .iter()
            .map(|r| format!("{}x{} {} ks={} rb={}", r.1, r.2, kind_name(r.0), r.3, r.4))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn rm_summary(&self) -> String {
        self.rm
            .iter()
            .map(|r| format!("{}x{} {} m={} R={}", r.1, r.2, kind_name(r.0), r.3, r.4))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn load_or_calibrate_cached(
        ctx: &MetalContext,
        weights: &MetalWeights,
        cfg: &LlamaConfig,
        opts: &MetalOptions,
    ) -> Self {
        let mode = match std::env::var("AALPACA_METAL_TUNE").as_deref() {
            Ok("0") => GpuTuning::Off,
            Ok("1") => GpuTuning::Measure,
            _ => opts.tuning,
        };
        if mode == GpuTuning::Off {
            return Self::default();
        }
        let device = ctx.device_name();
        let tag = Self::tag(weights, cfg);
        let path = Self::file_path(opts.tuning_dir.as_deref(), &device, &tag);
        if mode != GpuTuning::Measure {
            if let Some(p) = &path {
                if let Ok(text) = std::fs::read_to_string(p) {
                    if let Some(t) = Self::from_text(&text, &tag) {
                        tracing::info!(device = %device, "GPU tuning loaded: {}", t.summary());
                        return t;
                    }
                }
            }
        }
        let t0 = std::time::Instant::now();
        match Self::calibrate(ctx, weights) {
            Ok(t) => {
                tracing::info!(
                    device = %device,
                    ms = t0.elapsed().as_secs_f64() * 1e3,
                    "GPU tuning measured: {}",
                    t.summary()
                );
                if let Some(p) = &path {
                    if let Some(dir) = p.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if let Err(e) = std::fs::write(p, t.to_text(&device, &tag)) {
                        tracing::debug!("GPU tuning not cached: {e}");
                    }
                }
                t
            }
            Err(e) => {
                tracing::warn!("GPU tuning not applied: {e}");
                Self::default()
            }
        }
    }

    /// Time the candidates on the model's own weights. Only GPU time
    /// counts (command-buffer timestamps, best of five), so a busy CPU
    /// does not skew it; a busy GPU can, which is why the result is
    /// cached rather than measured on every load.
    fn calibrate(ctx: &MetalContext, weights: &MetalWeights) -> Result<Self, EngineError> {
        const M_TILE: usize = 64;
        let shapes = weights.shapes();
        let max_in = shapes.iter().map(|p| p.n_in).max().unwrap_or(1);
        let max_out = shapes.iter().map(|p| p.n_out).max().unwrap_or(1);
        let x = SharedBuffer::zeroed(ctx, M_TILE * max_in * 4)?;
        let y = SharedBuffer::zeroed(ctx, M_TILE * max_out * 4)?;
        let time = |f: &dyn Fn(&aalpaca_kernels_metal::CommandBatch) -> Result<(), MetalError>|
         -> Result<f64, EngineError> {
            let b = ctx.begin()?;
            f(&b)?;
            b.run()?;
            let mut best = f64::MAX;
            for _ in 0..5 {
                let b = ctx.begin()?;
                for _ in 0..3 {
                    f(&b)?;
                }
                best = best.min(b.run()?.gpu_seconds / 3.0);
            }
            Ok(best)
        };
        // A candidate replaces the default only when it is clearly
        // faster: measurements on a shared GPU wobble by a few percent,
        // and the defaults were themselves measured carefully.
        const MARGIN: f64 = 0.95;
        // Contention guard: the widest shape's default is timed first
        // and again at the end; a shared GPU that changed the answer by
        // more than this makes every comparison in between suspect, and
        // the caller keeps the defaults rather than caching the noise.
        const DRIFT: f64 = 0.15;
        let probe = |b: &aalpaca_kernels_metal::CommandBatch| -> Result<(), MetalError> {
            let p = shapes
                .iter()
                .max_by_key(|p| p.n_out * p.n_in)
                .expect("a model has projections");
            encode_gemv_rows(
                ctx,
                b,
                p.kind,
                weights.slice(p),
                p.n_out,
                p.n_in,
                x.slice(),
                y.slice(),
                None,
                Some(rows_per_sg(p.n_out)),
            )
        };
        let probe_before = time(&probe)?;
        let mut rows = Vec::with_capacity(shapes.len());
        let mut split = Vec::new();
        for p in &shapes {
            let default_r = rows_per_sg(p.n_out);
            let mut best = (f64::MAX, default_r);
            for r in [default_r, 1, 2, 4, 8] {
                let t = time(&|b| {
                    encode_gemv_rows(
                        ctx,
                        b,
                        p.kind,
                        weights.slice(p),
                        p.n_out,
                        p.n_in,
                        x.slice(),
                        y.slice(),
                        None,
                        Some(r),
                    )
                })?;
                let bar = if r == default_r { t } else { t / MARGIN };
                if bar < best.0 {
                    best = (bar, r);
                }
            }
            rows.push((p.kind.code(), p.n_out, p.n_in, best.1));
            // The split-K matvec, where it exists, against the best plain
            // tiling (by the same margin).
            if has_split_gemv(p.kind) {
                let mut best_split = (f64::MAX, 0usize);
                for r in [2usize, 4, 8] {
                    let t = time(&|b| {
                        encode_gemv_split(
                            ctx,
                            b,
                            p.kind,
                            weights.slice(p),
                            p.n_out,
                            p.n_in,
                            x.slice(),
                            y.slice(),
                            r,
                        )
                    })?;
                    if t < best_split.0 {
                        best_split = (t, r);
                    }
                }
                if best_split.0 / MARGIN < best.0 {
                    split.push((p.kind.code(), p.n_out, p.n_in, best_split.1));
                }
            }
        }
        let mut register_tile = Vec::new();
        let mut frag_rb = Vec::new();
        let mut kinds: Vec<QuantKind> = shapes.iter().map(|p| p.kind).collect();
        kinds.sort_by_key(|k| k.code());
        kinds.dedup();
        for kind in kinds {
            // The widest shape of the kind stands for the rest.
            let Some(p) = shapes
                .iter()
                .filter(|p| p.kind == kind)
                .max_by_key(|p| p.n_out * p.n_in)
            else {
                continue;
            };
            let staged = time(&|b| {
                encode_gemm(
                    ctx,
                    b,
                    kind,
                    weights.slice(p),
                    p.n_out,
                    p.n_in,
                    x.slice(),
                    p.n_in,
                    y.slice(),
                    p.n_out,
                    M_TILE,
                )
            })?;
            let reg = time(&|b| {
                encode_gemm_reg(
                    ctx,
                    b,
                    kind,
                    weights.slice(p),
                    p.n_out,
                    p.n_in,
                    x.slice(),
                    p.n_in,
                    y.slice(),
                    p.n_out,
                    M_TILE,
                )
            });
            let Ok(reg) = reg else {
                continue; // no register kernel for this kind
            };
            let default_reg = prefer_register_tile(kind);
            let choose_reg = if default_reg {
                staged >= reg * MARGIN
            } else {
                reg < staged * MARGIN
            };
            register_tile.push((kind.code(), choose_reg));
            // Fragment GEMM at 8 rows: row blocks per simdgroup.
            if kind.has_frag_gemm() {
                let xt = SharedBuffer::zeroed(ctx, frag_xt_bytes(max_in, 10))?;
                let mut best = (f64::MAX, 1usize);
                for rb in [1usize, 2, 4] {
                    let t = time(&|b| {
                        encode_gemm_frag_rb(
                            ctx,
                            b,
                            kind,
                            weights.slice(p),
                            p.n_out,
                            p.n_in,
                            x.slice(),
                            p.n_in,
                            xt.slice(),
                            y.slice(),
                            p.n_out,
                            8,
                            rb,
                        )
                    })?;
                    let bar = if rb == 1 { t } else { t / MARGIN };
                    if bar < best.0 {
                        best = (bar, rb);
                    }
                }
                frag_rb.push((kind.code(), best.1));
            }
        }
        let probe_after = time(&probe)?;
        let drift = (probe_after - probe_before).abs() / probe_before.max(1e-9);
        if drift > DRIFT {
            return Err(EngineError::Metal(format!(
                "GPU busy during calibration (the same kernel timed {:.0} then {:.0} us); keeping the defaults",
                probe_before * 1e6,
                probe_after * 1e6
            )));
        }
        Ok(Self {
            rows,
            register_tile,
            frag_rb,
            split,
            rm: Vec::new(),
            frag8: Vec::new(),
        })
    }

    /// The small-m matvec against what `proj` would otherwise run at
    /// 2 or 3 rows (the multi-row matvec where it applies, the fragment
    /// GEMM otherwise), per shape, on the model's own weights: it must
    /// beat the incumbent by a clear margin. About a third of a second
    /// of GPU time per model load.
    fn calibrate_rm(
        &mut self,
        ctx: &MetalContext,
        weights: &MetalWeights,
    ) -> Result<(), EngineError> {
        const M_TILE: usize = 4;
        let shapes = weights.shapes();
        let max_in = shapes.iter().map(|p| p.n_in).max().unwrap_or(1);
        let max_out = shapes.iter().map(|p| p.n_out).max().unwrap_or(1);
        let x = SharedBuffer::zeroed(ctx, M_TILE * max_in * 4)?;
        let y = SharedBuffer::zeroed(ctx, M_TILE * max_out * 4)?;
        let time = |f: &dyn Fn(&aalpaca_kernels_metal::CommandBatch) -> Result<(), MetalError>|
         -> Result<f64, EngineError> {
            let b = ctx.begin()?;
            f(&b)?;
            b.run()?;
            let mut best = f64::MAX;
            for _ in 0..5 {
                let b = ctx.begin()?;
                for _ in 0..3 {
                    f(&b)?;
                }
                best = best.min(b.run()?.gpu_seconds / 3.0);
            }
            Ok(best)
        };
        let frag_rb = self.frag_rb.clone();
        const RM_MARGIN: f64 = 0.90;
        let mut rm = Vec::new();
        let xt = SharedBuffer::zeroed(ctx, frag_xt_bytes(max_in, 4))?;
        for p in shapes.iter().filter(|p| has_rm_gemv(p.kind)) {
            let rb = frag_rb
                .iter()
                .find(|r| r.0 == p.kind.code())
                .map_or(1, |r| r.1);
            for m in 2..=SMALL_M_MAX_ROWS {
                let incumbent = time(&|b| match mrhs_rows(p.kind, p.n_out, p.n_in, m) {
                    Some(r) => encode_gemv_mrhs(
                        ctx,
                        b,
                        p.kind,
                        weights.slice(p),
                        p.n_out,
                        p.n_in,
                        x.slice(),
                        p.n_in,
                        y.slice(),
                        p.n_out,
                        m,
                        Some(r),
                    ),
                    None => encode_gemm_frag_rb(
                        ctx,
                        b,
                        p.kind,
                        weights.slice(p),
                        p.n_out,
                        p.n_in,
                        x.slice(),
                        p.n_in,
                        xt.slice(),
                        y.slice(),
                        p.n_out,
                        m,
                        rb,
                    ),
                })?;
                // Two or four weight rows per simdgroup: at eight the
                // accumulators spill at three rows and the gate/up pair
                // (14336x4096 Q4_K, 2 rows: 491 us against 290 at four),
                // and four wins where two is close, so two must win by
                // the margin.
                let mut best = (f64::MAX, f64::MAX, 0usize);
                for r in [4usize, 2] {
                    let t = time(&|b| {
                        encode_gemv_rm(
                            ctx,
                            b,
                            p.kind,
                            weights.slice(p),
                            p.n_out,
                            p.n_in,
                            x.slice(),
                            p.n_in,
                            y.slice(),
                            p.n_out,
                            m,
                            r,
                        )
                    })?;
                    let bar = if r == 4 { t } else { t / RM_MARGIN };
                    if bar < best.0 {
                        best = (bar, t, r);
                    }
                }
                // A tie goes to the incumbent: a one-percent win measured
                // on the zero-filled calibration input has not survived
                // the real step.
                let r = if best.1 < incumbent * RM_MARGIN {
                    best.2
                } else {
                    0
                };
                rm.push((p.kind.code(), p.n_out, p.n_in, m, r));
            }
        }
        self.rm = rm;
        Ok(())
    }

    /// The `m <= 8` fragment GEMM specialisation against what `proj` would
    /// otherwise run at six rows (the multi-row matvec on the narrow
    /// projections, the fragment GEMM at the calibrated row blocks
    /// elsewhere), per shape, on the model's own weights, over every
    /// `(k slices, row blocks)` choice; the best must beat the incumbent
    /// by a clear margin. Its time does not depend on `m` between 4 and 8
    /// (plan `docs/plans/four-row-decode.md`), so one measurement stands
    /// for all of them. A few hundred milliseconds of GPU time per load.
    fn calibrate_frag8(
        &mut self,
        ctx: &MetalContext,
        weights: &MetalWeights,
    ) -> Result<(), EngineError> {
        const M_CAL: usize = 6;
        const MARGIN: f64 = 0.90;
        let shapes = weights.shapes();
        let max_in = shapes.iter().map(|p| p.n_in).max().unwrap_or(1);
        let max_out = shapes.iter().map(|p| p.n_out).max().unwrap_or(1);
        let x = SharedBuffer::zeroed(ctx, M_CAL * max_in * 4)?;
        let y = SharedBuffer::zeroed(ctx, M_CAL * max_out * 4)?;
        let xt = SharedBuffer::zeroed(ctx, frag_xt_bytes(max_in, M_CAL))?;
        let time = |f: &dyn Fn(&aalpaca_kernels_metal::CommandBatch) -> Result<(), MetalError>|
         -> Result<f64, EngineError> {
            let b = ctx.begin()?;
            f(&b)?;
            b.run()?;
            let mut best = f64::MAX;
            for _ in 0..5 {
                let b = ctx.begin()?;
                for _ in 0..3 {
                    f(&b)?;
                }
                best = best.min(b.run()?.gpu_seconds / 3.0);
            }
            Ok(best)
        };
        let mut out = Vec::new();
        for p in shapes.iter().filter(|p| has_frag8(p.kind)) {
            let rb = self.frag_rb(p.kind);
            let incumbent = time(&|b| match mrhs_rows(p.kind, p.n_out, p.n_in, M_CAL) {
                Some(r) => encode_gemv_mrhs(
                    ctx,
                    b,
                    p.kind,
                    weights.slice(p),
                    p.n_out,
                    p.n_in,
                    x.slice(),
                    p.n_in,
                    y.slice(),
                    p.n_out,
                    M_CAL,
                    Some(r),
                ),
                None => encode_gemm_frag_rb(
                    ctx,
                    b,
                    p.kind,
                    weights.slice(p),
                    p.n_out,
                    p.n_in,
                    x.slice(),
                    p.n_in,
                    xt.slice(),
                    y.slice(),
                    p.n_out,
                    M_CAL,
                    rb,
                ),
            })?;
            let mut best = (f64::MAX, 0usize, 0usize);
            for &(ks, rb) in frag8_choices(p.kind) {
                let t = time(&|b| {
                    encode_gemm_frag8(
                        ctx,
                        b,
                        p.kind,
                        ks,
                        rb,
                        Frag8Epilogue::None,
                        weights.slice(p),
                        p.n_out,
                        p.n_in,
                        x.slice(),
                        p.n_in,
                        xt.slice(),
                        y.slice(),
                        p.n_out,
                        M_CAL,
                    )
                })?;
                if t < best.0 {
                    best = (t, ks, rb);
                }
            }
            // A tie goes to the incumbent: a one-percent win measured on
            // the zero-filled calibration input has not survived the real
            // step.
            let (ks, rb) = if best.0 < incumbent * MARGIN {
                (best.1, best.2)
            } else {
                (0, 0)
            };
            out.push((p.kind.code(), p.n_out, p.n_in, ks, rb));
        }
        self.frag8 = out;
        Ok(())
    }
}

/// The `m <= 8` fragment GEMM specialisation's `(k slices, row blocks)`
/// where the M1 Max measured it ahead of the fragment GEMM and the
/// multi-row matvec (`frag8_bench` in
/// `kernels/aalpaca-kernels-metal/tests/gemm_frag8.rs`; plan
/// `docs/plans/four-row-decode.md`): four k slices everywhere, and as many
/// row blocks as the kind can hold without spilling (Q4_K four, Q6_K two)
/// except on the narrow projections (`n_out <= 2048`), where one row block
/// keeps enough threadgroups in flight. Used until the device has its own
/// measurement.
fn default_frag8(kind: QuantKind, n_out: usize) -> Option<(usize, usize)> {
    let narrow = n_out <= 2048;
    match kind {
        QuantKind::Q4_K => Some((4, if narrow { 1 } else { 4 })),
        QuantKind::Q6_K | QuantKind::Q8_0 => Some((4, if narrow { 1 } else { 2 })),
        _ => None,
    }
}

/// Most input rows the engine serves with the small-m matvec. The kernel
/// takes four, but at four rows the step measured 1.5 to 2.5 ms longer
/// with it than without on the 8B (50.2 to 53.4 ms against 50.1 to
/// 51.3 over four alternated rounds): the wide matrices lose to the
/// fragment GEMM there and the narrow ones tie.
const SMALL_M_MAX_ROWS: usize = 2;

/// Most input rows the small-m matvec takes: `SMALL_M_MAX_ROWS`, or
/// `AALPACA_METAL_SMALL_M_MAX=N` (1 turns the kernel off, 3 gives three
/// rows back to it), to A/B it against the fragment GEMM within one
/// build. Three rows moved to the fragment GEMM on 2026-10-16: on the 8B
/// it steps in 38-41 ms against the matvec's 40-45 (three alternated
/// pairs), while at two rows the matvec keeps 29-35 against 40.
fn small_m_max() -> usize {
    static MAX_M: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MAX_M.get_or_init(|| {
        std::env::var("AALPACA_METAL_SMALL_M_MAX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(SMALL_M_MAX_ROWS)
            .min(3)
    })
}

/// The small-m matvec's rows per simdgroup where the M1 Max measured it
/// ahead of the fragment GEMM and the multi-row matvec
/// (`rm_bandwidth` in `kernels/aalpaca-kernels-metal/tests/gemv.rs`; plan
/// `docs/plans/two-row-decode.md`): Q4_K at two and three rows with four
/// weight rows per simdgroup; Q6_K with two (narrow) or four (wide) at two
/// rows, and at three rows short of the lm_head. Used until the device has
/// its own measurement. The three-row entries are reached only with
/// `AALPACA_METAL_SMALL_M_MAX=3` (see `small_m_max`).
fn default_rm_rows(kind: QuantKind, n_out: usize, m: usize) -> Option<usize> {
    let narrow = n_out <= 2048;
    match (kind, m) {
        (QuantKind::Q4_K, 2 | 3) => Some(4),
        (QuantKind::Q6_K, 2 | 3) if narrow => Some(2),
        (QuantKind::Q6_K, 2) => Some(4),
        (QuantKind::Q6_K, 3) if n_out <= 32768 => Some(4),
        _ => None,
    }
}

fn kind_name(code: u32) -> &'static str {
    match code {
        0 => "Q8_0",
        1 => "Q4_K",
        2 => "Q5_K",
        3 => "Q6_K",
        4 => "Q3_K",
        5 => "F32",
        6 => "F16",
        _ => "?",
    }
}

/// Rows per piece of a routed expert's tokens in a prefill chunk. A
/// 512-token chunk routes ~32 tokens to each of 128 experts, so 64-row
/// tiles ran half empty; 32-row tiles cost a second dequantization
/// for the experts that draw more, which is cheaper than idle rows.
const MOE_PREFILL_PIECE: usize = 32;

/// Tokens per GEMM chunk when a prompt is longer than `max_batch`, and
/// the default for `[runtime] prefill_chunk`. Every per-token scratch
/// buffer below is sized from it, so raising it costs memory in
/// proportion (and, on an MoE, `chunk * n_used` expert slots).
pub const DEFAULT_MAX_BATCH: usize = 512;
/// Rows of logits kept for `LogitsFor::All` (speculative verification
/// needs K + 1, never more than a handful).
pub const DEFAULT_MAX_LOGIT_ROWS: usize = 16;

impl MetalForward {
    /// Allocate a session with room for `max_seq` positions.
    pub fn new(
        ctx: Arc<MetalContext>,
        gguf: Arc<GgufFile>,
        cfg: LlamaConfig,
        max_seq: usize,
    ) -> Result<Self, EngineError> {
        let opts = MetalOptions::default();
        Self::with_limits(
            ctx,
            gguf,
            cfg,
            max_seq,
            opts.resolved_prefill_chunk(),
            DEFAULT_MAX_LOGIT_ROWS,
            1,
            opts,
        )
    }

    /// As [`MetalForward::new`] with `n_slots` resident sessions (K/V
    /// regions), so up to that many can decode in one step.
    pub fn new_with_slots(
        ctx: Arc<MetalContext>,
        gguf: Arc<GgufFile>,
        cfg: LlamaConfig,
        max_seq: usize,
        n_slots: usize,
        opts: MetalOptions,
    ) -> Result<Self, EngineError> {
        // A chunk shorter than the resident sessions would fail
        // `with_limits`' `n_slots <= max_batch` guard: every slot decodes
        // one row per step, and those rows are one batch.
        let max_batch = opts.resolved_prefill_chunk().max(n_slots);
        Self::with_limits(
            ctx,
            gguf,
            cfg,
            max_seq,
            max_batch,
            DEFAULT_MAX_LOGIT_ROWS.max(n_slots),
            n_slots,
            opts,
        )
    }

    /// As [`MetalForward::new`] with explicit chunk and logit-row limits.
    #[allow(clippy::too_many_arguments)]
    pub fn with_limits(
        ctx: Arc<MetalContext>,
        gguf: Arc<GgufFile>,
        cfg: LlamaConfig,
        max_seq: usize,
        max_batch: usize,
        max_logit_rows: usize,
        n_slots: usize,
        opts: MetalOptions,
    ) -> Result<Self, EngineError> {
        if max_seq == 0 || max_batch == 0 || max_logit_rows == 0 || n_slots == 0 {
            return Err(EngineError::MalformedConfig(
                "max_seq, max_batch, max_logit_rows and n_slots must be > 0".into(),
            ));
        }
        if n_slots > max_batch || n_slots > max_logit_rows {
            return Err(EngineError::MalformedConfig(format!(
                "n_slots {n_slots} exceeds max_batch {max_batch} or max_logit_rows {max_logit_rows}"
            )));
        }
        for i in 0..cfg.n_layers {
            let g = cfg.layer(i);
            let hpk = cfg.n_heads / g.n_kv_heads.max(1);
            if g.head_dim % 32 != 0 || g.head_dim > 512 || (g.head_dim == 512 && hpk > 16) {
                return Err(EngineError::UnsupportedArchitecture(format!(
                    "{}: layer {i} head_dim {} ({hpk} query heads per KV head) is not a multiple of 32 <= 256, or 512 with at most 16 query heads per KV head, which the Metal attention kernels require",
                    cfg.architecture, g.head_dim
                )));
            }
        }
        let mut weights = MetalWeights::load(&ctx, gguf, &cfg, opts.warm_pages)?;
        weights.tuning = Tuning::load_or_calibrate(&ctx, &weights, &cfg, &opts);
        let kv_dim = cfg.max_kv_dim();
        let q_dim = cfg.max_q_dim();
        let f32s = |n: usize| SharedBuffer::zeroed(&ctx, n * 4);
        // Sliding layers keep a ring of the window plus one chunk (a
        // chunk writes all its K/V before its attention reads), when that
        // is shorter than the context; everything else a row per position.
        let ring = cfg
            .arch_flags
            .sliding_window
            .map(|w| ring_capacity(w, max_seq, max_batch))
            .filter(|&r| r < max_seq && (0..cfg.n_layers).any(|i| cfg.layer(i).sliding));
        let kv_rows: Vec<usize> = (0..cfg.n_layers)
            .map(|i| match ring {
                Some(r) if cfg.layer(i).sliding => r,
                _ => max_seq,
            })
            .collect();
        let kv_half = opts.kv_cache == KvCacheType::F16;
        let kv_elem = opts.kv_cache.bytes();
        let mut kv_k = Vec::with_capacity(cfg.n_layers);
        let mut kv_v = Vec::with_capacity(cfg.n_layers);
        for (i, &rows) in kv_rows.iter().enumerate() {
            let bytes = n_slots * rows * cfg.layer_kv_dim(i) * kv_elem;
            kv_k.push(SharedBuffer::zeroed(&ctx, bytes)?);
            kv_v.push(SharedBuffer::zeroed(&ctx, bytes)?);
        }
        // One table per distinct RoPE configuration. Llama 3.1's (and
        // Gemma 4's global layers') `rope_freqs` divisors are folded into
        // the table, so the rope kernels need no extra input.
        let mut rope_keys: Vec<(usize, u32, bool)> = Vec::new();
        let mut ropes = Vec::new();
        let mut q_ropes = Vec::new();
        let mut rope_of = Vec::with_capacity(cfg.n_layers);
        for i in 0..cfg.n_layers {
            let g = cfg.layer(i);
            let key = (g.rope_dim, g.rope_theta.to_bits(), g.rope_factors);
            let idx = match rope_keys.iter().position(|k| *k == key) {
                Some(idx) => idx,
                None => {
                    rope_keys.push(key);
                    let table = rope_table_with_factors(
                        max_seq,
                        g.rope_dim,
                        g.rope_theta,
                        cfg.layer_rope_factors(i),
                    );
                    if let Some(t) = cfg.arch_flags.attn_temp {
                        q_ropes.push(SharedBuffer::from_f32(
                            &ctx,
                            &t.scale_rope_table(&table, g.rope_dim / 2),
                        )?);
                    }
                    ropes.push(SharedBuffer::from_f32(&ctx, &table)?);
                    ropes.len() - 1
                }
            };
            rope_of.push(idx);
        }
        let ones = if cfg.arch_flags.v_norm {
            Some(SharedBuffer::from_f32(
                &ctx,
                &vec![1.0f32; cfg.max_head_dim()],
            )?)
        } else {
            None
        };
        let mb = max_batch;
        let widest_in = [cfg.n_embd, cfg.ffn_size, q_dim]
            .into_iter()
            .chain(cfg.arch_flags.moe.map(|m| m.ffn_expert))
            .max()
            .unwrap_or(cfg.n_embd);
        let xt_rows = GEMMF_MAX_ROWS.max(cfg.arch_flags.moe.map(|m| mb * m.n_used).unwrap_or(0));
        let xt_bytes = frag_xt_bytes(widest_in, xt_rows + 2);
        let profiler = if std::env::var_os("AALPACA_METAL_PROFILE").is_some_and(|v| v == "1") {
            // Marks per pass: ~18 per layer on the unfused path (Gemma 4's
            // 60 layers need ~1,100).
            let p = ctx.profiler(1536)?;
            if p.is_none() {
                tracing::warn!(
                    "AALPACA_METAL_PROFILE set but this device cannot sample GPU counters at dispatch boundaries"
                );
            }
            p
        } else {
            None
        };
        let moe = match cfg.arch_flags.moe {
            Some(m) => {
                let slots = mb * m.n_used;
                // Room for either planner: 64-row tiles over all slots, or
                // 32-row fragment tiles with every expert its own piece.
                let tiles = |n_out: usize| {
                    let wide = max_gemm_tiles(slots, m.n_expert, n_out, MOE_PREFILL_PIECE);
                    let frag = (slots.div_ceil(32) + m.n_expert) * n_out.div_ceil(32);
                    SharedBuffer::zeroed(&ctx, wide.max(frag) * GemmTile::BYTES)
                };
                Some(MoeScratch {
                    router: f32s(mb * m.n_expert)?,
                    sel_tok: SharedBuffer::zeroed(&ctx, slots * 4)?,
                    wts_tok: f32s(slots)?,
                    idx: SharedBuffer::zeroed(&ctx, slots * 4)?,
                    wts: f32s(slots)?,
                    slot_of: SharedBuffer::zeroed(&ctx, slots * 4)?,
                    xg: f32s(slots * cfg.n_embd)?,
                    eg: f32s(slots * m.ffn_expert)?,
                    eu: f32s(slots * m.ffn_expert)?,
                    ed: f32s(slots * cfg.n_embd)?,
                    tiles_up: tiles(m.ffn_expert)?,
                    tiles_down: tiles(cfg.n_embd)?,
                    zero_sel: SharedBuffer::zeroed(&ctx, EXACT_ROUTER_MAX_ROWS * 4)?,
                })
            }
            None => None,
        };
        Ok(Self {
            x: f32s(mb * cfg.n_embd)?,
            x_norm: f32s(mb * cfg.n_embd)?,
            q: f32s(mb * q_dim)?,
            // Doubles as an `n_embd`-wide scratch for the Gemma post-norm.
            attn_out: f32s(mb * q_dim.max(cfg.n_embd))?,
            attn_scratch: SharedBuffer::zeroed(
                &ctx,
                attention_scratch_bytes(cfg.n_heads, cfg.max_head_dim()),
            )?,
            xt: SharedBuffer::zeroed(&ctx, xt_bytes)?,
            attn_proj: f32s(mb * cfg.n_embd)?,
            gate: f32s(mb * cfg.ffn_size)?,
            up: f32s(mb * cfg.ffn_size)?,
            ffn_out: f32s(mb * cfg.n_embd)?,
            logits: f32s(max_logit_rows * cfg.vocab_size)?,
            embed_scratch: vec![0.0; cfg.n_embd],
            gpu_busy: 0.0,
            dispatches: 0,
            host_encode: 0.0,
            host_wait: 0.0,
            host_schedule: 0.0,
            host_queue: 0.0,
            keepalive_sink: SharedBuffer::zeroed(&ctx, 16)?,
            fused_decode: true,
            kv_half,
            profile: profiler.as_ref().map(|_| std::collections::BTreeMap::new()),
            profiler,
            capture: None,
            prefix: PrefixCache {
                entries: Vec::new(),
                budget: 512 << 20,
                bytes: 0,
                clock: 0,
                hits: 0,
                misses: 0,
                refused: 0,
            },
            ropes,
            rope_of,
            q_ropes,
            ones,
            moe,
            kv_k,
            kv_v,
            kv_rows,
            ring,
            n_slots,
            k_tmp: f32s(mb * kv_dim)?,
            v_tmp: f32s(mb * kv_dim)?,
            row_dst: SharedBuffer::zeroed(&ctx, mb * 4)?,
            row_dst_ring: SharedBuffer::zeroed(&ctx, mb * 4)?,
            max_seq,
            max_batch,
            max_logit_rows,
            weights,
            cfg,
            ctx,
            account: crate::memory::MemoryAccount::current().unwrap_or_default(),
        })
    }

    pub fn config(&self) -> &LlamaConfig {
        &self.cfg
    }

    pub fn max_seq(&self) -> usize {
        self.max_seq
    }

    /// The K/V cache's element type (`[runtime] kv_cache`).
    pub fn kv_cache_type(&self) -> KvCacheType {
        if self.kv_half {
            KvCacheType::F16
        } else {
            KvCacheType::F32
        }
    }

    /// Bytes of K/V cache over every slot and layer (rings included).
    pub fn kv_cache_bytes(&self) -> usize {
        self.kv_k
            .iter()
            .chain(&self.kv_v)
            .map(|b| b.len_bytes())
            .sum()
    }

    /// The ring sliding layers keep, when shorter than the context.
    pub fn ring_rows(&self) -> Option<usize> {
        self.ring
    }

    pub fn max_batch(&self) -> usize {
        self.max_batch
    }

    pub fn n_slots(&self) -> usize {
        self.n_slots
    }

    /// The kernel choices this forward runs with.
    pub fn tuning(&self) -> &Tuning {
        &self.weights.tuning
    }

    pub fn max_logit_rows(&self) -> usize {
        self.max_logit_rows
    }

    /// Run one token at `position`; returns the next-token logits, which
    /// stay valid until the next call.
    pub fn forward(&mut self, token: u32, position: usize) -> Result<&[f32], EngineError> {
        self.forward_batch(&[token], position, LogitsFor::Last)
    }

    /// One decode step for several resident sessions at once: row `r` is
    /// `(slot, position, token)`, its K/V land in that slot at that
    /// position, and it attends its own slot. Returns `rows.len() *
    /// vocab_size` logits in row order. Dense layers run every row
    /// through one matvec/GEMM, which is the point: a bandwidth-bound
    /// decode costs little more for six rows than for one.
    pub fn decode_rows(&mut self, rows: &[(usize, usize, u32)]) -> Result<&[f32], EngineError> {
        let m = rows.len();
        if m == 0 || m > self.n_slots.min(self.max_batch).min(self.max_logit_rows) {
            return Err(EngineError::MalformedConfig(format!(
                "decode_rows on {m} rows (slots {})",
                self.n_slots
            )));
        }
        for &(slot, pos, _) in rows {
            if slot >= self.n_slots {
                return Err(EngineError::MalformedConfig(format!(
                    "slot {slot} out of {}",
                    self.n_slots
                )));
            }
            if pos >= self.max_seq {
                return Err(EngineError::ContextOverflow {
                    position: pos,
                    capacity: self.max_seq,
                });
            }
        }
        let tokens: Vec<u32> = rows.iter().map(|r| r.2).collect();
        let places: Vec<(usize, usize)> = rows.iter().map(|r| (r.0, r.1)).collect();
        self.run_chunk(
            &tokens,
            Rows::Scattered(&places),
            LogitsFor::All,
            true,
            None,
        )?;
        Ok(&self.logits.as_f32()[..m * self.cfg.vocab_size])
    }

    /// Run `tokens` at positions `pos0..pos0 + tokens.len()`, writing their
    /// K/V into the cache. Longer inputs than `max_batch` are processed in
    /// chunks. Returns `vocab_size` logits (`Last`) or
    /// `tokens.len() * vocab_size` (`All`, which requires
    /// `tokens.len() <= max_logit_rows`).
    pub fn forward_batch(
        &mut self,
        tokens: &[u32],
        pos0: usize,
        want: LogitsFor,
    ) -> Result<&[f32], EngineError> {
        self.forward_batch_in(0, tokens, pos0, want)
    }

    /// [`MetalForward::forward_batch`] into K/V slot `slot`.
    pub fn forward_batch_in(
        &mut self,
        slot: usize,
        tokens: &[u32],
        pos0: usize,
        want: LogitsFor,
    ) -> Result<&[f32], EngineError> {
        if slot >= self.n_slots {
            return Err(EngineError::MalformedConfig(format!(
                "slot {slot} out of {}",
                self.n_slots
            )));
        }
        if tokens.is_empty() {
            return Err(EngineError::MalformedConfig(
                "forward_batch on 0 tokens".into(),
            ));
        }
        if pos0 + tokens.len() > self.max_seq {
            return Err(EngineError::ContextOverflow {
                position: pos0 + tokens.len() - 1,
                capacity: self.max_seq,
            });
        }
        if want == LogitsFor::All && tokens.len() > self.max_logit_rows {
            return Err(EngineError::MalformedConfig(format!(
                "LogitsFor::All on {} tokens exceeds max_logit_rows {}",
                tokens.len(),
                self.max_logit_rows
            )));
        }
        let mut pos = pos0;
        let n_chunks = tokens.len().div_ceil(self.max_batch);
        for (ci, chunk) in tokens.chunks(self.max_batch).enumerate() {
            let last_chunk = ci + 1 == n_chunks;
            let chunk_want = match want {
                LogitsFor::All => LogitsFor::All,
                LogitsFor::Last if last_chunk => LogitsFor::Last,
                LogitsFor::Last => LogitsFor::All, // logits skipped below
            };
            self.run_chunk(
                chunk,
                Rows::Contiguous { slot, pos0: pos },
                chunk_want,
                last_chunk,
                None,
            )?;
            pos += chunk.len();
        }
        let rows = match want {
            LogitsFor::Last => 1,
            LogitsFor::All => tokens.len(),
        };
        Ok(&self.logits.as_f32()[..rows * self.cfg.vocab_size])
    }

    /// Prefill `tokens[pos0..]` of a prompt with images into slot `slot`
    /// and return the last token's logits. Each image span is one chunk
    /// whose rows are the projector's output and attend one another;
    /// text between spans is chunked as [`Self::forward_batch_in`] does.
    /// `pos0` must not fall inside a span, and the prompt must end on
    /// text.
    pub fn forward_prompt_in(
        &mut self,
        slot: usize,
        tokens: &[u32],
        spans: &[crate::vision::ImageSpan],
        pos0: usize,
    ) -> Result<&[f32], EngineError> {
        if spans.is_empty() {
            return self.forward_batch_in(slot, &tokens[pos0..], pos0, LogitsFor::Last);
        }
        if slot >= self.n_slots {
            return Err(EngineError::MalformedConfig(format!(
                "slot {slot} out of {}",
                self.n_slots
            )));
        }
        if tokens.len() > self.max_seq {
            return Err(EngineError::ContextOverflow {
                position: tokens.len() - 1,
                capacity: self.max_seq,
            });
        }
        for sp in spans {
            if sp.end() >= tokens.len() || (sp.start < pos0 && pos0 < sp.end()) {
                return Err(EngineError::MalformedConfig(format!(
                    "image span {}..{} against a prompt of {} from {pos0}",
                    sp.start,
                    sp.end(),
                    tokens.len()
                )));
            }
            if sp.len > self.max_batch {
                return Err(EngineError::MalformedConfig(format!(
                    "an image of {} soft tokens does not fit a prefill chunk of {} (raise prefill_chunk)",
                    sp.len, self.max_batch
                )));
            }
            if sp.rows.len() != sp.len * self.cfg.n_embd {
                return Err(EngineError::MalformedConfig(format!(
                    "image span of {} rows carries {} values",
                    sp.len,
                    sp.rows.len()
                )));
            }
        }
        let mut pos = pos0;
        while pos < tokens.len() {
            if let Some(sp) = spans.iter().find(|s| s.start == pos) {
                self.run_chunk(
                    &tokens[pos..sp.end()],
                    Rows::Contiguous { slot, pos0: pos },
                    LogitsFor::All,
                    false,
                    Some(&sp.rows),
                )?;
                pos = sp.end();
                continue;
            }
            let next = spans
                .iter()
                .map(|s| s.start)
                .filter(|&s| s > pos)
                .min()
                .unwrap_or(tokens.len());
            let end = next.min(pos + self.max_batch);
            let last = end == tokens.len();
            self.run_chunk(
                &tokens[pos..end],
                Rows::Contiguous { slot, pos0: pos },
                if last {
                    LogitsFor::Last
                } else {
                    LogitsFor::All
                },
                last,
                None,
            )?;
            pos = end;
        }
        Ok(&self.logits.as_f32()[..self.cfg.vocab_size])
    }

    /// One chunk of at most `max_batch` tokens: every layer, then (when
    /// `emit_logits`) the final norm + LM head for the requested rows.
    /// Dense models encode the whole chunk into one command buffer; an
    /// MoE layer ends the command buffer after its router so the host can
    /// pick experts, then continues in a fresh one.
    fn run_chunk(
        &mut self,
        tokens: &[u32],
        rows: Rows<'_>,
        want: LogitsFor,
        emit_logits: bool,
        image: Option<&[f32]>,
    ) -> Result<(), EngineError> {
        let m = tokens.len();
        if image.is_some() && !matches!(rows, Rows::Contiguous { .. }) {
            return Err(EngineError::MalformedConfig(
                "an image span is a contiguous chunk".into(),
            ));
        }
        // A single scattered row is a contiguous chunk of one at its own
        // slot and position (and takes the fused single-token path).
        let (slot0, pos0, scattered) = match rows {
            Rows::Contiguous { slot, pos0 } => (slot, pos0, None),
            Rows::Scattered(places) if m == 1 => (places[0].0, places[0].1, None),
            Rows::Scattered(places) => (0, 0, Some(places)),
        };
        // A layer that stages the chunk's K/V in f32 (an f16 cache, a ring
        // layer, or scattered rows) stores each row to its cache row: its
        // slot and position on a full layer, its ring row on a ring layer
        // (a contiguous chunk can wrap around the ring end).
        {
            let dst = self.row_dst.as_mut_u32();
            match scattered {
                Some(places) => {
                    for (r, &(slot, pos)) in places.iter().enumerate() {
                        dst[r] = (slot * self.max_seq + pos) as u32;
                    }
                }
                None => {
                    for (r, d) in dst[..m].iter_mut().enumerate() {
                        *d = (slot0 * self.max_seq + pos0 + r) as u32;
                    }
                }
            }
        }
        if let Some(ring) = self.ring {
            let dst = self.row_dst_ring.as_mut_u32();
            match scattered {
                Some(places) => {
                    for (r, &(slot, pos)) in places.iter().enumerate() {
                        dst[r] = (slot * ring + cache_row(pos, ring)) as u32;
                    }
                }
                None => {
                    for (r, d) in dst[..m].iter_mut().enumerate() {
                        *d = (slot0 * ring + cache_row(pos0 + r, ring)) as u32;
                    }
                }
            }
        }
        let cfg = &self.cfg;
        let n_embd = cfg.n_embd;
        let ffn = cfg.ffn_size;
        let neox = cfg.arch_flags.rope_neox;

        // 1. Embedding lookup on the CPU, one row per token, straight into `x`.
        let scale = if cfg.arch_flags.embedding_scale {
            (n_embd as f32).sqrt()
        } else {
            1.0
        };
        if let Some(img) = image {
            // An image's rows are the projector's output, used as they are.
            self.x.as_mut_f32()[..m * n_embd].copy_from_slice(&img[..m * n_embd]);
        } else {
            let x = self.x.as_mut_f32();
            for (i, &t) in tokens.iter().enumerate() {
                self.weights.embed(t, &mut self.embed_scratch)?;
                for (dst, &src) in x[i * n_embd..(i + 1) * n_embd]
                    .iter_mut()
                    .zip(&self.embed_scratch)
                {
                    *dst = src * scale;
                }
            }
        }

        let ctx = &*self.ctx;
        // Profiling: a GPU timestamp after each kernel (no-op otherwise),
        // folded into `self.profile` once the pass is done.
        let profiler = self.profiler.as_ref();
        let mut prof: Vec<(&'static str, f64)> = Vec::new();
        let mut batch = match profiler {
            Some(p) => ctx.begin_profiled(p)?,
            None => ctx.begin()?,
        };
        macro_rules! tick {
            ($name:expr) => {
                batch.mark($name);
            };
        }
        // A projection's mark names its role and kind (`"down.Q6_K"`);
        // the name is only built when the pass is profiled.
        macro_rules! tick_proj {
            ($role:expr, $p:expr) => {
                if profiler.is_some() {
                    batch.mark(proj_mark($role, $p.kind));
                }
            };
        }
        // Diagnostics: end the command buffer and record `len` values of
        // a buffer (f32, or u32 indices as f32) for layer `$i`.
        macro_rules! capture {
            ($i:expr, $name:expr, $buf:expr, $len:expr, $as_u32:expr) => {
                if self.capture.is_some() {
                    let t = batch.run()?;
                    self.gpu_busy += t.gpu_seconds;
                    prof.extend(t.marks);
                    batch = match profiler {
                        Some(p) => ctx.begin_profiled(p)?,
                        None => ctx.begin()?,
                    };
                    let data: Vec<f32> = if $as_u32 {
                        $buf.as_bytes()[..$len * 4]
                            .chunks_exact(4)
                            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32)
                            .collect()
                    } else {
                        $buf.as_f32()[..$len].to_vec()
                    };
                    if let Some(cap) = self.capture.as_mut() {
                        cap.push(($i, $name, data));
                    }
                }
            };
        }
        let w = &self.weights;
        let act = match cfg.arch_flags.mlp_act {
            MlpActivation::Silu => Activation::Silu,
            MlpActivation::GeluTanh => Activation::GeluTanh,
        };

        // Whether the previous (fused) layer left this layer's
        // pre-attention norm in `x_norm`.
        let mut x_norm_ready = false;
        for (i, layer) in w.layers.iter().enumerate() {
            // This layer's widths and cache layout (Gemma 4 mixes two).
            let (q_dim, kv_dim) = (layer.q_dim, layer.kv_dim);
            let (head_dim, n_kv_heads) = (layer.geom.head_dim, layer.geom.n_kv_heads);
            let rope_dim = layer.geom.rope_dim;
            let rope = self.ropes[self.rope_of[i]].slice();
            // Q's table: the temperature table when the model has one.
            let q_rope = self
                .q_ropes
                .get(self.rope_of[i])
                .map_or(rope, SharedBuffer::slice);
            let rows_l = self.kv_rows[i];
            let ring = (rows_l < self.max_seq).then_some(rows_l);
            let slot_base = slot0 * rows_l * kv_dim * self.kv_elem();
            let cache_rows = self.n_slots * rows_l;
            // Where this chunk's K and V rows are projected to: straight
            // into the cache for a contiguous chunk of a full layer with an
            // f32 cache; otherwise into the f32 staging rows, normalised
            // and rotated there, then stored to each row's slot, position
            // or ring row (`kv_scatter`, converting to f16 on an f16 cache).
            let staged = self.kv_half || scattered.is_some() || ring.is_some();
            let (k_rows, v_rows) = if staged {
                (self.k_tmp.slice(), self.v_tmp.slice())
            } else {
                let off = slot_base + pos0 * kv_dim * 4;
                (
                    BufferSlice::shared(&self.kv_k[i], off),
                    BufferSlice::shared(&self.kv_v[i], off),
                )
            };
            // This layer's cache-row index per chunk row.
            let dst_rows = if ring.is_some() {
                &self.row_dst_ring
            } else {
                &self.row_dst
            };
            if m == 1 && image.is_none() && self.fused_decode && self.layer_is_fusable(layer) {
                let next_norm = w
                    .layers
                    .get(i + 1)
                    .filter(|l| self.layer_is_fusable(l))
                    .map(|l| &l.attn_norm);
                self.decode_layer_fused(
                    ctx,
                    &mut batch,
                    i,
                    layer,
                    slot0,
                    pos0,
                    act,
                    !x_norm_ready,
                    next_norm,
                )?;
                x_norm_ready = next_norm.is_some();
                continue;
            }
            x_norm_ready = false;

            // 2. Pre-attention RMSNorm.
            encode_rmsnorm(
                ctx,
                &batch,
                self.x.slice(),
                layer.attn_norm.slice(),
                self.x_norm.slice(),
                n_embd,
                m,
                cfg.rms_eps,
            )?;
            tick!("rmsnorm");
            // 3. Q, K, V projections (K and V to their rows above). A
            //    layer without `attn_v` takes V from the raw K projection:
            //    the V norm below reads the K rows before K is normalised
            //    (a model with V from K but no V norm, which none is, would
            //    run the K weights a second time into the V rows).
            // One transpose of x_norm for the three (fragment GEMM rows).
            let xt_qkv = Xt::group(self.xt.slice());
            proj(
                ctx,
                &batch,
                w,
                &layer.attn_q,
                self.x_norm.slice(),
                n_embd,
                self.q.slice(),
                q_dim,
                m,
                &xt_qkv,
            )?;
            tick_proj!("q", layer.attn_q);
            proj(
                ctx,
                &batch,
                w,
                &layer.attn_k,
                self.x_norm.slice(),
                n_embd,
                k_rows,
                kv_dim,
                m,
                &xt_qkv,
            )?;
            tick_proj!("k", layer.attn_k);
            if layer.attn_v.is_some() || self.ones.is_none() {
                let v_proj = layer.attn_v.as_ref().unwrap_or(&layer.attn_k);
                proj(
                    ctx,
                    &batch,
                    w,
                    v_proj,
                    self.x_norm.slice(),
                    n_embd,
                    v_rows,
                    kv_dim,
                    m,
                    &xt_qkv,
                )?;
                tick_proj!("v", v_proj);
            }
            // 3a. Gemma 4: unweighted per-head RMSNorm on V (rows of
            //     head_dim, weight of ones), in place or from the raw K.
            if let Some(ones) = &self.ones {
                encode_rmsnorm(
                    ctx,
                    &batch,
                    if layer.attn_v.is_some() {
                        v_rows
                    } else {
                        k_rows
                    },
                    ones.slice(),
                    v_rows,
                    head_dim,
                    m * n_kv_heads,
                    cfg.rms_eps,
                )?;
                tick!("v_norm");
            }
            // 3b. Qwen 3 / Gemma 4: per-head RMSNorm on Q and K (rows of
            //     head_dim, in place).
            if let (Some(qn), Some(kn)) = (&layer.attn_q_norm, &layer.attn_k_norm) {
                encode_rmsnorm(
                    ctx,
                    &batch,
                    self.q.slice(),
                    qn.slice(),
                    self.q.slice(),
                    head_dim,
                    m * cfg.n_heads,
                    cfg.rms_eps,
                )?;
                encode_rmsnorm(
                    ctx,
                    &batch,
                    k_rows,
                    kn.slice(),
                    k_rows,
                    head_dim,
                    m * n_kv_heads,
                    cfg.rms_eps,
                )?;
                tick!("qk_norm");
            }
            let window = if layer.geom.sliding {
                cfg.arch_flags.sliding_window
            } else {
                None
            };
            let shape = |rows: usize, pos0: usize| AttnShape {
                n_heads: cfg.n_heads,
                n_kv_heads,
                head_dim,
                rows,
                pos0,
                q_stride: q_dim,
                out_stride: q_dim,
                window,
                softcap: cfg.arch_flags.attn_logit_softcap,
                // An image span: every row attends the whole span.
                bidirectional_keys: image.map(|_| pos0 + rows),
                scale: cfg.arch_flags.attn_scale,
                ring,
                kv_half: self.kv_half,
            };
            match scattered {
                None => {
                    // 4. RoPE on Q and on the chunk's K rows.
                    encode_rope(
                        ctx,
                        &batch,
                        self.q.slice(),
                        q_rope,
                        cfg.n_heads,
                        head_dim,
                        rope_dim,
                        pos0,
                        m,
                        neox,
                    )?;
                    encode_rope(
                        ctx, &batch, k_rows, rope, n_kv_heads, head_dim, rope_dim, pos0, m, neox,
                    )?;
                    tick!("rope");
                    // 5. Staged rows to their cache rows.
                    if staged {
                        encode_kv_scatter(
                            ctx,
                            &batch,
                            k_rows,
                            v_rows,
                            dst_rows.slice(),
                            self.kv_k[i].slice(),
                            self.kv_v[i].slice(),
                            kv_dim,
                            m,
                            cache_rows,
                            self.kv_half,
                        )?;
                        tick!("kv_scatter");
                    }
                    // 6. Causal attention over the cache.
                    encode_attention_with_scratch(
                        ctx,
                        &batch,
                        self.q.slice(),
                        BufferSlice::shared(&self.kv_k[i], slot_base),
                        BufferSlice::shared(&self.kv_v[i], slot_base),
                        self.attn_out.slice(),
                        Some(self.attn_scratch.slice()),
                        shape(m, pos0),
                    )?;
                    tick!(if window.is_some() {
                        "attention_swa"
                    } else {
                        "attention"
                    });
                }
                Some(places) => {
                    // 4. RoPE per row at its own position, then the
                    // staged K/V rows go to their slots.
                    for (r, &(_, pos)) in places.iter().enumerate() {
                        encode_rope(
                            ctx,
                            &batch,
                            BufferSlice::shared(&self.q, r * q_dim * 4),
                            q_rope,
                            cfg.n_heads,
                            head_dim,
                            rope_dim,
                            pos,
                            1,
                            neox,
                        )?;
                        encode_rope(
                            ctx,
                            &batch,
                            BufferSlice::shared(&self.k_tmp, r * kv_dim * 4),
                            rope,
                            n_kv_heads,
                            head_dim,
                            rope_dim,
                            pos,
                            1,
                            neox,
                        )?;
                    }
                    tick!("rope");
                    encode_kv_scatter(
                        ctx,
                        &batch,
                        k_rows,
                        v_rows,
                        dst_rows.slice(),
                        self.kv_k[i].slice(),
                        self.kv_v[i].slice(),
                        kv_dim,
                        m,
                        cache_rows,
                        self.kv_half,
                    )?;
                    tick!("kv_scatter");
                    // 6. Each row attends its own slot.
                    for (r, &(slot, pos)) in places.iter().enumerate() {
                        let base = slot * rows_l * kv_dim * self.kv_elem();
                        encode_attention_with_scratch(
                            ctx,
                            &batch,
                            BufferSlice::shared(&self.q, r * q_dim * 4),
                            BufferSlice::shared(&self.kv_k[i], base),
                            BufferSlice::shared(&self.kv_v[i], base),
                            BufferSlice::shared(&self.attn_out, r * q_dim * 4),
                            Some(self.attn_scratch.slice()),
                            shape(1, pos),
                        )?;
                    }
                    tick!(if window.is_some() {
                        "attention_swa"
                    } else {
                        "attention"
                    });
                }
            }
            // 7. Output projection (+ Gemma post-norm) and residual.
            // Without a post-norm the small-m matvec adds its result into
            // the residual stream itself.
            let o_in_x = layer.post_attn_norm.is_none()
                && proj_residual(
                    ctx,
                    &batch,
                    w,
                    &layer.attn_output,
                    self.attn_out.slice(),
                    q_dim,
                    self.x.slice(),
                    n_embd,
                    m,
                    self.xt.slice(),
                )?;
            if !o_in_x {
                proj(
                    ctx,
                    &batch,
                    w,
                    &layer.attn_output,
                    self.attn_out.slice(),
                    q_dim,
                    self.attn_proj.slice(),
                    n_embd,
                    m,
                    &Xt::once(self.xt.slice()),
                )?;
            }
            tick_proj!("o", layer.attn_output);
            if let Some(pn) = &layer.post_attn_norm {
                encode_rmsnorm(
                    ctx,
                    &batch,
                    self.attn_proj.slice(),
                    pn.slice(),
                    self.attn_out.slice(),
                    n_embd,
                    m,
                    cfg.rms_eps,
                )?;
                encode_add(
                    ctx,
                    &batch,
                    self.x.slice(),
                    self.attn_out.slice(),
                    m * n_embd,
                )?;
                tick!("add");
            } else if !o_in_x {
                encode_add(
                    ctx,
                    &batch,
                    self.x.slice(),
                    self.attn_proj.slice(),
                    m * n_embd,
                )?;
                tick!("add");
            }
            capture!(i, "attn", self.x, m * n_embd, false);
            // Whether the dense `down` projection already added itself to
            // the residual stream (the small-m matvec's epilogue).
            let mut down_in_x = false;
            // 9. Pre-FFN RMSNorm.
            encode_rmsnorm(
                ctx,
                &batch,
                self.x.slice(),
                layer.ffn_norm.slice(),
                self.x_norm.slice(),
                n_embd,
                m,
                cfg.rms_eps,
            )?;
            tick!("rmsnorm");

            // 10. FFN: dense, or routed through the selected experts.
            if let Some(moe) = &layer.moe {
                let sc = self.moe.as_mut().ok_or_else(|| {
                    EngineError::MalformedConfig("MoE layer without MoE scratch".into())
                })?;
                // Router logits for every token. Two to eight rows (a decode
                // step over several sessions): the one-row f32 matvec once
                // per row in one dispatch (expert-indexed, every "expert"
                // the router), f32 operands as on the single-row path. The
                // fragment GEMM's half operands put ~1e-3 on
                // logits of ~4, and top-k turns a near-tie under that noise
                // into another expert. Longer chunks keep the GEMM: there
                // the half-operand projections upstream dominate the noise.
                if (2..=exact_router_rows()).contains(&m) {
                    encode_gemv_rows(
                        ctx,
                        &batch,
                        moe.router.kind,
                        w.slice(&moe.router),
                        moe.router.n_out,
                        moe.router.n_in,
                        self.x_norm.slice(),
                        sc.router.slice(),
                        Some(ExpertSelect {
                            sel: sc.zero_sel.slice(),
                            n_used: m,
                            stride_bytes: moe
                                .router
                                .kind
                                .matrix_bytes(moe.router.n_out, moe.router.n_in),
                            x_stride: n_embd,
                            y_stride: moe.n_expert,
                            x_div: 1,
                        }),
                        w.tuning.rows_for(&moe.router),
                    )?;
                } else {
                    proj(
                        ctx,
                        &batch,
                        w,
                        &moe.router,
                        self.x_norm.slice(),
                        n_embd,
                        sc.router.slice(),
                        moe.n_expert,
                        m,
                        &Xt::once(self.xt.slice()),
                    )?;
                }
                tick!("router");
                capture!(i, "router", sc.router, m * moe.n_expert, false);
                if m == 1 {
                    // Decode: route on the GPU. Top-k picks the experts,
                    // the expert-indexed matvecs read each chosen
                    // expert's rows straight out of the stacked tensor,
                    // and the combine folds the k outputs with their
                    // weights — no command-buffer boundary, no host copy.
                    let fe = moe.ffn_expert;
                    let k = moe.n_used;
                    encode_moe_topk(
                        ctx,
                        &batch,
                        sc.router.slice(),
                        sc.idx.slice(),
                        sc.wts.slice(),
                        moe.n_expert,
                        k,
                        1,
                    )?;
                    tick!("moe_topk");
                    capture!(i, "experts", sc.idx, k, true);
                    capture!(i, "weights", sc.wts, k, false);
                    let sel = |x_stride: usize, y_stride: usize, p: &ExpertProj| ExpertSelect {
                        sel: sc.idx.slice(),
                        n_used: k,
                        stride_bytes: p.stride,
                        x_stride,
                        y_stride,
                        x_div: 1,
                    };
                    for (p, y) in [(&moe.gate, &sc.eg), (&moe.up, &sc.eu)] {
                        encode_gemv_experts(
                            ctx,
                            &batch,
                            p.base.kind,
                            w.slice(&p.base),
                            fe,
                            n_embd,
                            self.x_norm.slice(),
                            y.slice(),
                            sel(0, fe, p),
                        )?;
                        tick!("expert_gate_up");
                    }
                    encode_act_mul(ctx, &batch, sc.eg.slice(), sc.eu.slice(), k * fe, act)?;
                    tick!("act_mul");
                    encode_gemv_experts(
                        ctx,
                        &batch,
                        moe.down.base.kind,
                        w.slice(&moe.down.base),
                        n_embd,
                        fe,
                        sc.eg.slice(),
                        sc.ed.slice(),
                        sel(fe, n_embd, &moe.down),
                    )?;
                    tick!("expert_down");
                    encode_moe_combine(
                        ctx,
                        &batch,
                        sc.ed.slice(),
                        sc.wts.slice(),
                        self.ffn_out.slice(),
                        n_embd,
                        k,
                        1,
                        false,
                    )?;
                    tick!("moe_combine");
                } else if m * moe.n_used <= EXPERT_MAX_SLOTS && m <= moe_rows_max() {
                    // Two to eight rows (a decode step over several
                    // sessions): the one-row sequence over m * k slots.
                    // At k = 8 of 128 experts the rows rarely share one,
                    // so reading each slot's matrix costs little over the
                    // grouped path's once-per-expert, and the matvec keeps
                    // the activations in registers where the fragment
                    // GEMM pays for 32-wide tiles over one or two rows.
                    // Top-k is token-major (`sel_tok[t * k + j]`): the
                    // gate/up slots read x row `slot / k`, down reads one
                    // activation row per slot, and the combine folds
                    // each token's k rows.
                    let fe = moe.ffn_expert;
                    let k = moe.n_used;
                    let slots = m * k;
                    encode_moe_topk(
                        ctx,
                        &batch,
                        sc.router.slice(),
                        sc.sel_tok.slice(),
                        sc.wts_tok.slice(),
                        moe.n_expert,
                        k,
                        m,
                    )?;
                    tick!("moe_topk");
                    capture!(i, "experts", sc.sel_tok, slots, true);
                    capture!(i, "weights", sc.wts_tok, slots, false);
                    let sel = |x_stride: usize, y_stride: usize, x_div: usize, p: &ExpertProj| {
                        ExpertSelect {
                            sel: sc.sel_tok.slice(),
                            n_used: slots,
                            stride_bytes: p.stride,
                            x_stride,
                            y_stride,
                            x_div,
                        }
                    };
                    // The fused gate/up epilogue knows SiLU and tanh-GELU,
                    // and takes one expert stride for both matrices.
                    let fused = matches!(act, Activation::Silu | Activation::GeluTanh)
                        && moe.gate.base.kind == moe.up.base.kind
                        && moe.gate.stride == moe.up.stride;
                    if fused {
                        encode_gemv_multi(
                            ctx,
                            &batch,
                            GemvMulti {
                                x: self.x_norm.slice(),
                                experts: Some(sel(n_embd, fe, k, &moe.gate)),
                            },
                            &[GemvSegment {
                                kind: moe.gate.base.kind,
                                w: w.slice(&moe.gate.base),
                                n_out: fe,
                                n_in: n_embd,
                                x_off: 0,
                                y: sc.eg.slice(),
                                residual: false,
                                gate_up: Some((w.slice(&moe.up.base), act)),
                                rows_per_sg: None,
                            }],
                        )?;
                        tick!("expert_gate_up");
                    } else {
                        for (p, y) in [(&moe.gate, &sc.eg), (&moe.up, &sc.eu)] {
                            encode_gemv_experts(
                                ctx,
                                &batch,
                                p.base.kind,
                                w.slice(&p.base),
                                fe,
                                n_embd,
                                self.x_norm.slice(),
                                y.slice(),
                                sel(n_embd, fe, k, p),
                            )?;
                            tick!("expert_gate_up");
                        }
                        encode_act_mul(ctx, &batch, sc.eg.slice(), sc.eu.slice(), slots * fe, act)?;
                        tick!("act_mul");
                    }
                    encode_gemv_experts(
                        ctx,
                        &batch,
                        moe.down.base.kind,
                        w.slice(&moe.down.base),
                        n_embd,
                        fe,
                        sc.eg.slice(),
                        sc.ed.slice(),
                        sel(fe, n_embd, 1, &moe.down),
                    )?;
                    tick!("expert_down");
                    encode_moe_combine(
                        ctx,
                        &batch,
                        sc.ed.slice(),
                        sc.wts_tok.slice(),
                        self.ffn_out.slice(),
                        n_embd,
                        k,
                        m,
                        false,
                    )?;
                    tick!("moe_combine");
                } else {
                    // Prefill: group the slots per expert and plan the
                    // grouped GEMMs' tiles. On the GPU (top-k, then the
                    // planner kernel, no command-buffer boundary), or on
                    // the host with `AALPACA_MOE_HOST_ROUTE=1` — one
                    // round trip per layer, kept for comparison.
                    let fe = moe.ffn_expert;
                    let k = moe.n_used;
                    let slots = m * k;
                    let small = m <= GEMMF_MAX_ROWS
                        && moe.gate.base.kind.has_frag_gemm()
                        && moe.down.base.kind.has_frag_gemm();
                    // Register-operand tiles take pieces of up to 64 rows
                    // (W dequantized once per piece, half the multiplies
                    // for a piece of <= 32 rows); the staged tile takes
                    // MOE_PREFILL_PIECE rows.
                    // Per projection: the register-operand tile where it
                    // measured faster (Q6_K), the staged tile elsewhere.
                    let reg_up = !small && w.tuning.register_tile(moe.gate.base.kind);
                    let reg_down = !small && w.tuning.register_tile(moe.down.base.kind);
                    let piece = |reg: bool| if reg { GEMMR_BM } else { MOE_PREFILL_PIECE };
                    let host_route =
                        std::env::var_os("AALPACA_MOE_HOST_ROUTE").is_some_and(|v| v == "1");
                    let (n_up_tiles, n_down_tiles, widest) = if host_route {
                        let t = batch.run()?;
                        self.gpu_busy += t.gpu_seconds;
                        self.dispatches += u64::from(t.dispatches);
                        self.host_encode += t.encode_seconds;
                        self.host_wait += t.wait_seconds;
                        self.host_schedule += t.schedule_seconds;
                        self.host_queue += t.queue_seconds;
                        prof.extend(t.marks);
                        let plan = route_on_host(sc, moe, m);
                        let (up_tiles, down_tiles) = if small {
                            (
                                plan_gemm_frag_tiles(&plan, fe),
                                plan_gemm_frag_tiles(&plan, n_embd),
                            )
                        } else {
                            (
                                plan_gemm_tiles(&plan, fe, piece(reg_up)),
                                plan_gemm_tiles(&plan, n_embd, piece(reg_down)),
                            )
                        };
                        let wrote = GemmTile::write_all(&up_tiles, sc.tiles_up.as_mut_bytes())
                            + GemmTile::write_all(&down_tiles, sc.tiles_down.as_mut_bytes());
                        if wrote != (up_tiles.len() + down_tiles.len()) * GemmTile::BYTES {
                            return Err(EngineError::MalformedConfig(
                                "MoE tile list exceeds its buffer".into(),
                            ));
                        }
                        batch = match profiler {
                            Some(p) => ctx.begin_profiled(p)?,
                            None => ctx.begin()?,
                        };
                        let widest = up_tiles
                            .iter()
                            .chain(&down_tiles)
                            .map(|t| t.rows as usize)
                            .max()
                            .unwrap_or(1);
                        (up_tiles.len(), down_tiles.len(), widest)
                    } else {
                        encode_moe_topk(
                            ctx,
                            &batch,
                            sc.router.slice(),
                            sc.sel_tok.slice(),
                            sc.wts_tok.slice(),
                            moe.n_expert,
                            k,
                            m,
                        )?;
                        let (up, down) = if small {
                            (
                                MoePlanProj {
                                    piece: GEMMF_MAX_ROWS,
                                    cols: gemm_frag_tile_cols(fe),
                                    max_tiles: max_gemm_frag_tiles(slots, moe.n_expert, fe),
                                },
                                MoePlanProj {
                                    piece: GEMMF_MAX_ROWS,
                                    cols: gemm_frag_tile_cols(n_embd),
                                    max_tiles: max_gemm_frag_tiles(slots, moe.n_expert, n_embd),
                                },
                            )
                        } else {
                            (
                                MoePlanProj {
                                    piece: piece(reg_up),
                                    cols: gemm_tile_cols(fe),
                                    max_tiles: max_gemm_tiles(
                                        slots,
                                        moe.n_expert,
                                        fe,
                                        piece(reg_up),
                                    ),
                                },
                                MoePlanProj {
                                    piece: piece(reg_down),
                                    cols: gemm_tile_cols(n_embd),
                                    max_tiles: max_gemm_tiles(
                                        slots,
                                        moe.n_expert,
                                        n_embd,
                                        piece(reg_down),
                                    ),
                                },
                            )
                        };
                        encode_moe_plan(
                            ctx,
                            &batch,
                            sc.sel_tok.slice(),
                            sc.wts_tok.slice(),
                            sc.idx.slice(),
                            sc.wts.slice(),
                            sc.slot_of.slice(),
                            sc.tiles_up.slice(),
                            sc.tiles_down.slice(),
                            m,
                            k,
                            moe.n_expert,
                            up,
                            down,
                        )?;
                        tick!("moe_plan");
                        capture!(i, "experts", sc.sel_tok, m * k, true);
                        capture!(i, "weights", sc.wts_tok, m * k, false);
                        (up.max_tiles, down.max_tiles, GEMMF_MAX_ROWS)
                    };
                    let sc: &MoeScratch = sc;
                    encode_gather_rows(
                        ctx,
                        &batch,
                        self.x_norm.slice(),
                        sc.idx.slice(),
                        sc.xg.slice(),
                        n_embd,
                        slots,
                    )?;
                    tick!("gather_rows");
                    // Up to GEMMF_MAX_ROWS tokens (every expert's slots fit
                    // one fragment tile): the fragment GEMM; else the tiled.
                    let frag = m <= GEMMF_MAX_ROWS
                        && moe.gate.base.kind.has_frag_gemm()
                        && moe.down.base.kind.has_frag_gemm();
                    for (p, y) in [(&moe.gate, &sc.eg), (&moe.up, &sc.eu)] {
                        if frag {
                            encode_gemm_grouped_frag_fixed(
                                ctx,
                                &batch,
                                p.base.kind,
                                w.slice(&p.base),
                                fe,
                                n_embd,
                                sc.xg.slice(),
                                n_embd,
                                self.xt.slice(),
                                y.slice(),
                                fe,
                                slots,
                                sc.tiles_up.slice(),
                                n_up_tiles,
                                widest,
                                p.stride,
                                moe.n_expert,
                            )?;
                        } else if reg_up {
                            encode_gemm_grouped_reg(
                                ctx,
                                &batch,
                                p.base.kind,
                                w.slice(&p.base),
                                fe,
                                n_embd,
                                sc.xg.slice(),
                                n_embd,
                                y.slice(),
                                fe,
                                slots,
                                sc.tiles_up.slice(),
                                n_up_tiles,
                                p.stride,
                                moe.n_expert,
                            )?;
                        } else {
                            encode_gemm_grouped(
                                ctx,
                                &batch,
                                p.base.kind,
                                w.slice(&p.base),
                                fe,
                                n_embd,
                                sc.xg.slice(),
                                n_embd,
                                y.slice(),
                                fe,
                                slots,
                                sc.tiles_up.slice(),
                                n_up_tiles,
                                MOE_PREFILL_PIECE,
                                p.stride,
                                moe.n_expert,
                            )?;
                        }
                        tick!("expert_gemm");
                    }
                    encode_act_mul(ctx, &batch, sc.eg.slice(), sc.eu.slice(), slots * fe, act)?;
                    if frag {
                        encode_gemm_grouped_frag_fixed(
                            ctx,
                            &batch,
                            moe.down.base.kind,
                            w.slice(&moe.down.base),
                            n_embd,
                            fe,
                            sc.eg.slice(),
                            fe,
                            self.xt.slice(),
                            sc.ed.slice(),
                            n_embd,
                            slots,
                            sc.tiles_down.slice(),
                            n_down_tiles,
                            widest,
                            moe.down.stride,
                            moe.n_expert,
                        )?;
                    } else if reg_down {
                        encode_gemm_grouped_reg(
                            ctx,
                            &batch,
                            moe.down.base.kind,
                            w.slice(&moe.down.base),
                            n_embd,
                            fe,
                            sc.eg.slice(),
                            fe,
                            sc.ed.slice(),
                            n_embd,
                            slots,
                            sc.tiles_down.slice(),
                            n_down_tiles,
                            moe.down.stride,
                            moe.n_expert,
                        )?;
                    } else {
                        encode_gemm_grouped(
                            ctx,
                            &batch,
                            moe.down.base.kind,
                            w.slice(&moe.down.base),
                            n_embd,
                            fe,
                            sc.eg.slice(),
                            fe,
                            sc.ed.slice(),
                            n_embd,
                            slots,
                            sc.tiles_down.slice(),
                            n_down_tiles,
                            MOE_PREFILL_PIECE,
                            moe.down.stride,
                            moe.n_expert,
                        )?;
                    }
                    tick!("expert_gemm");
                    encode_moe_combine_indexed(
                        ctx,
                        &batch,
                        sc.ed.slice(),
                        sc.slot_of.slice(),
                        sc.wts.slice(),
                        self.ffn_out.slice(),
                        n_embd,
                        k,
                        m,
                        slots,
                    )?;
                    tick!("moe_combine");
                }
                capture!(i, "ffn_out", self.ffn_out, m * n_embd, false);
            } else if let Some((gate_w, up_w, down_w)) = &layer.ffn {
                // Two to four rows: gate and up in one small-m dispatch
                // with the activation applied in its epilogue.
                // At two rows only: the fused pair holds twice the
                // accumulators, and at three and four rows that spills
                // (14336x4096 Q4_K at m = 3: 607 us fused against 470 for
                // two plain dispatches).
                let gate_up = (m == 2
                    && gate_w.kind == up_w.kind
                    && gate_w.n_out == up_w.n_out
                    && gate_w.n_in == up_w.n_in)
                    .then(|| w.tuning.rm_rows(gate_w, m))
                    .flatten()
                    .filter(|_| w.tuning.rm_rows(up_w, m).is_some());
                if let Some(r) = gate_up {
                    encode_gemv_rm_ex(
                        ctx,
                        &batch,
                        gate_w.kind,
                        w.slice(gate_w),
                        gate_w.n_out,
                        gate_w.n_in,
                        self.x_norm.slice(),
                        n_embd,
                        self.gate.slice(),
                        ffn,
                        m,
                        r,
                        RmEpilogue::GateUp(w.slice(up_w), act),
                    )?;
                    tick_proj!("gate_up", gate_w);
                } else {
                    // One transpose of x_norm for both (fragment GEMM rows).
                    let xt_gate_up = Xt::group(self.xt.slice());
                    proj(
                        ctx,
                        &batch,
                        w,
                        gate_w,
                        self.x_norm.slice(),
                        n_embd,
                        self.gate.slice(),
                        ffn,
                        m,
                        &xt_gate_up,
                    )?;
                    tick_proj!("gate", gate_w);
                    proj(
                        ctx,
                        &batch,
                        w,
                        up_w,
                        self.x_norm.slice(),
                        n_embd,
                        self.up.slice(),
                        ffn,
                        m,
                        &xt_gate_up,
                    )?;
                    tick_proj!("up", up_w);
                    encode_act_mul(
                        ctx,
                        &batch,
                        self.gate.slice(),
                        self.up.slice(),
                        m * ffn,
                        act,
                    )?;
                    tick!("act_mul");
                }
                down_in_x = layer.post_ffn_norm.is_none()
                    && proj_residual(
                        ctx,
                        &batch,
                        w,
                        down_w,
                        self.gate.slice(),
                        ffn,
                        self.x.slice(),
                        n_embd,
                        m,
                        self.xt.slice(),
                    )?;
                if !down_in_x {
                    proj(
                        ctx,
                        &batch,
                        w,
                        down_w,
                        self.gate.slice(),
                        ffn,
                        self.ffn_out.slice(),
                        n_embd,
                        m,
                        &Xt::once(self.xt.slice()),
                    )?;
                }
                tick_proj!("down", down_w);
            } else {
                return Err(EngineError::MalformedWeights(format!(
                    "layer {i} has neither a dense nor an expert FFN"
                )));
            }
            // 10a/11. (Gemma post-norm) and residual.
            if let Some(pn) = &layer.post_ffn_norm {
                encode_rmsnorm(
                    ctx,
                    &batch,
                    self.ffn_out.slice(),
                    pn.slice(),
                    self.attn_proj.slice(),
                    n_embd,
                    m,
                    cfg.rms_eps,
                )?;
                encode_add(
                    ctx,
                    &batch,
                    self.x.slice(),
                    self.attn_proj.slice(),
                    m * n_embd,
                )?;
                tick!("add");
            } else if !down_in_x {
                encode_add(
                    ctx,
                    &batch,
                    self.x.slice(),
                    self.ffn_out.slice(),
                    m * n_embd,
                )?;
                tick!("add");
            }
            // 11a. Gemma 4: the layer's scalar on the residual stream.
            if let Some(sc) = layer.output_scale {
                encode_scale(ctx, &batch, self.x.slice(), m * n_embd, sc)?;
                tick!("layer_scale");
            }
            capture!(i, "x", self.x, m * n_embd, false);
        }

        // 12. Final norm + LM head (+ Gemma logit soft-cap) for the rows asked for.
        if emit_logits {
            let (x_rows, rows) = match want {
                LogitsFor::Last => (BufferSlice::shared(&self.x, (m - 1) * n_embd * 4), 1),
                LogitsFor::All => (self.x.slice(), m),
            };
            encode_rmsnorm(
                ctx,
                &batch,
                x_rows,
                w.output_norm.slice(),
                self.x_norm.slice(),
                n_embd,
                rows,
                cfg.rms_eps,
            )?;
            proj(
                ctx,
                &batch,
                w,
                &w.output,
                self.x_norm.slice(),
                n_embd,
                self.logits.slice(),
                cfg.vocab_size,
                rows,
                &Xt::once(self.xt.slice()),
            )?;
            if let Some(cap) = cfg.arch_flags.final_logit_softcap {
                encode_softcap(ctx, &batch, self.logits.slice(), rows * cfg.vocab_size, cap)?;
            }
        }
        tick!("lm_head");
        let t = batch.run()?;
        self.gpu_busy += t.gpu_seconds;
        self.dispatches += u64::from(t.dispatches);
        self.host_encode += t.encode_seconds;
        self.host_wait += t.wait_seconds;
        self.host_schedule += t.schedule_seconds;
        self.host_queue += t.queue_seconds;
        prof.extend(t.marks);
        if let Some(map) = &mut self.profile {
            for (k, secs) in prof {
                let e = map.entry(k).or_insert((0.0, 0));
                e.0 += secs;
                e.1 += 1;
            }
        }
        Ok(())
    }

    /// Whether the single-token path can run `layer` through the fused
    /// sequence: a gate/up pair that shares kind, shape and (for experts)
    /// stride so one dispatch can run both; V from K only where the V
    /// norm rides on the K norm (Gemma 4's global layers); and on an MoE
    /// layer no post-FFN norm or output scalar, since its combine adds
    /// straight into the residual stream.
    fn layer_is_fusable(&self, layer: &Layer) -> bool {
        let qk_norm = layer.attn_q_norm.is_some() && layer.attn_k_norm.is_some();
        if layer.attn_v.is_none() && !(self.ones.is_some() && qk_norm) {
            return false;
        }
        if let Some(moe) = &layer.moe {
            layer.post_ffn_norm.is_none()
                && layer.output_scale.is_none()
                && self.moe.is_some()
                && moe.gate.base.kind == moe.up.base.kind
                && moe.gate.stride == moe.up.stride
                && moe.gate.base.n_out == moe.up.base.n_out
        } else if let Some((g, u, _)) = &layer.ffn {
            g.kind == u.kind && g.n_out == u.n_out && g.n_in == u.n_in
        } else {
            false
        }
    }

    /// One decode layer with the free fusions: Q/K/V in one dispatch,
    /// QK-norm + RoPE (and Gemma 4's V norm) in one, the residual adds in
    /// the matvec epilogues (o, dense down) or the MoE combine, the
    /// activation in the gate/up dispatch, and the next layer's
    /// pre-attention norm at this layer's tail. A layer with post-norms
    /// (Gemma) or an output scalar (Gemma 4) ends each half in one
    /// residual-norm dispatch instead: post-norm, add, scale and the next
    /// norm. K and V are projected into the f32 staging row and stored
    /// to their cache row (the ring row on a sliding layer that keeps a
    /// ring) after the norms and RoPE, in the cache's element type. Norms
    /// are never folded into a matvec (measured slower: a norm recomputed
    /// per threadgroup costs more than its own kernel). The dispatch
    /// counts per layer are in `docs/plans/gemma4-decode.md`. With
    /// `norm_in`, this layer computes its own pre-attention norm of `x`;
    /// otherwise `x_norm` holds it on entry. On exit, if `next_norm` is
    /// given, `x_norm` holds the next layer's.
    #[allow(clippy::too_many_arguments)]
    fn decode_layer_fused(
        &self,
        ctx: &MetalContext,
        batch: &mut aalpaca_kernels_metal::CommandBatch,
        i: usize,
        layer: &Layer,
        slot: usize,
        pos0: usize,
        act: Activation,
        norm_in: bool,
        next_norm: Option<&SharedBuffer>,
    ) -> Result<(), EngineError> {
        let cfg = &self.cfg;
        let w = &self.weights;
        let n_embd = cfg.n_embd;
        let (kv_dim, q_dim) = (layer.kv_dim, layer.q_dim);
        let head_dim = layer.geom.head_dim;
        let eps = cfg.rms_eps;
        let rows_l = self.kv_rows[i];
        let ring = (rows_l < self.max_seq).then_some(rows_l);
        let slot_base = slot * rows_l * kv_dim * self.kv_elem();
        // An f32 cache on a full layer takes K and V straight into their
        // cache row. Otherwise they are projected into the f32 staging
        // row, normalised and rotated there, then stored to their cache
        // row (the ring row on a ring layer; `run_chunk` filled both index
        // buffers), converted to f16 on an f16 cache.
        let staged = self.kv_half || ring.is_some();
        let (k_rows, v_rows) = if staged {
            (self.k_tmp.slice(), self.v_tmp.slice())
        } else {
            let off = slot_base + pos0 * kv_dim * 4;
            (
                BufferSlice::shared(&self.kv_k[i], off),
                BufferSlice::shared(&self.kv_v[i], off),
            )
        };
        fn seg<'a>(
            w: &'a MetalWeights,
            p: &Proj,
            y: BufferSlice<'a>,
            residual: bool,
        ) -> GemvSegment<'a> {
            GemvSegment {
                kind: p.kind,
                w: w.slice(p),
                n_out: p.n_out,
                n_in: p.n_in,
                x_off: 0,
                y,
                residual,
                gate_up: None,
                rows_per_sg: w.tuning.rows_for(p),
            }
        }
        fn plain(x: BufferSlice<'_>) -> GemvMulti<'_> {
            GemvMulti { x, experts: None }
        }

        if norm_in {
            encode_rmsnorm(
                ctx,
                batch,
                self.x.slice(),
                layer.attn_norm.slice(),
                self.x_norm.slice(),
                n_embd,
                1,
                eps,
            )?;
            batch.mark("rmsnorm");
        }
        // Q, K, V in one dispatch (one per quantization kind and row
        // tiling); K and V land in the staging row. A layer without
        // `attn_v` gets V from the K row in the next dispatch.
        // A projection the calibration gave the split-K matvec runs on
        // its own.
        let mut qkv = Vec::with_capacity(3);
        let projections = [(&layer.attn_q, self.q.slice()), (&layer.attn_k, k_rows)]
            .into_iter()
            .chain(layer.attn_v.as_ref().map(|v| (v, v_rows)));
        for (p, y) in projections {
            match w.tuning.split_for(p) {
                Some(r) => encode_gemv_split(
                    ctx,
                    batch,
                    p.kind,
                    w.slice(p),
                    p.n_out,
                    p.n_in,
                    self.x_norm.slice(),
                    y,
                    r,
                )?,
                None => qkv.push(seg(w, p, y, false)),
            }
        }
        if !qkv.is_empty() {
            encode_gemv_multi(ctx, batch, plain(self.x_norm.slice()), &qkv)?;
        }
        batch.mark("proj_qkv");
        let norms = match (&layer.attn_q_norm, &layer.attn_k_norm) {
            (Some(qn), Some(kn)) => Some((qn.slice(), kn.slice())),
            _ => None,
        };
        let v_norm = self.ones.as_ref().map(|_| {
            if layer.attn_v.is_some() {
                VNorm::InPlace(v_rows)
            } else {
                VNorm::FromK(v_rows)
            }
        });
        if let Some(q_rope) = self.q_ropes.get(self.rope_of[i]) {
            // An attention temperature: Q through its own table, so two
            // rotations where the fused dispatch (one table) is one. No
            // such model has QK or V norms.
            if norms.is_some() || v_norm.is_some() {
                return Err(EngineError::UnsupportedArchitecture(
                    "attention temperature with QK or V norms".into(),
                ));
            }
            let neox = cfg.arch_flags.rope_neox;
            let rope_dim = layer.geom.rope_dim;
            encode_rope(
                ctx,
                batch,
                self.q.slice(),
                q_rope.slice(),
                cfg.n_heads,
                head_dim,
                rope_dim,
                pos0,
                1,
                neox,
            )?;
            encode_rope(
                ctx,
                batch,
                k_rows,
                self.ropes[self.rope_of[i]].slice(),
                layer.geom.n_kv_heads,
                head_dim,
                rope_dim,
                pos0,
                1,
                neox,
            )?;
        } else {
            encode_qk_norm_rope(
                ctx,
                batch,
                self.q.slice(),
                k_rows,
                norms,
                v_norm,
                self.ropes[self.rope_of[i]].slice(),
                cfg.n_heads,
                layer.geom.n_kv_heads,
                head_dim,
                layer.geom.rope_dim,
                pos0,
                cfg.arch_flags.rope_neox,
                eps,
            )?;
        }
        batch.mark("qk_rope");
        if staged {
            encode_kv_scatter(
                ctx,
                batch,
                k_rows,
                v_rows,
                if ring.is_some() {
                    self.row_dst_ring.slice()
                } else {
                    self.row_dst.slice()
                },
                self.kv_k[i].slice(),
                self.kv_v[i].slice(),
                kv_dim,
                1,
                self.n_slots * rows_l,
                self.kv_half,
            )?;
            batch.mark("kv_scatter");
        }
        let window = if layer.geom.sliding {
            cfg.arch_flags.sliding_window
        } else {
            None
        };
        encode_attention_with_scratch(
            ctx,
            batch,
            self.q.slice(),
            BufferSlice::shared(&self.kv_k[i], slot_base),
            BufferSlice::shared(&self.kv_v[i], slot_base),
            self.attn_out.slice(),
            Some(self.attn_scratch.slice()),
            AttnShape {
                n_heads: cfg.n_heads,
                n_kv_heads: layer.geom.n_kv_heads,
                head_dim,
                rows: 1,
                pos0,
                q_stride: q_dim,
                out_stride: q_dim,
                window,
                softcap: cfg.arch_flags.attn_logit_softcap,
                bidirectional_keys: None,
                scale: cfg.arch_flags.attn_scale,
                ring,
                kv_half: self.kv_half,
            },
        )?;
        batch.mark(if window.is_some() {
            "attention_swa"
        } else {
            "attention"
        });
        // Output projection, then the residual: in the matvec's epilogue,
        // or (post-norm) one residual-norm dispatch that also leaves the
        // pre-FFN norm in `x_norm`.
        if let Some(pn) = &layer.post_attn_norm {
            self.decode_matvec(
                ctx,
                batch,
                &layer.attn_output,
                self.attn_out.slice(),
                self.attn_proj.slice(),
            )?;
            batch.mark("proj_o");
            encode_residual_norm(
                ctx,
                batch,
                self.x.slice(),
                self.attn_proj.slice(),
                Some(pn.slice()),
                1.0,
                Some((layer.ffn_norm.slice(), self.x_norm.slice())),
                n_embd,
                1,
                eps,
            )?;
            batch.mark("residual_norm");
        } else {
            encode_gemv_multi(
                ctx,
                batch,
                plain(self.attn_out.slice()),
                &[seg(w, &layer.attn_output, self.x.slice(), true)],
            )?;
            batch.mark("proj_o");
            encode_rmsnorm(
                ctx,
                batch,
                self.x.slice(),
                layer.ffn_norm.slice(),
                self.x_norm.slice(),
                n_embd,
                1,
                eps,
            )?;
            batch.mark("rmsnorm");
        }

        if let Some(moe) = &layer.moe {
            let sc = self.moe.as_ref().ok_or_else(|| {
                EngineError::MalformedConfig("MoE layer without MoE scratch".into())
            })?;
            let fe = moe.ffn_expert;
            let k = moe.n_used;
            encode_gemv(
                ctx,
                batch,
                moe.router.kind,
                w.slice(&moe.router),
                moe.router.n_out,
                moe.router.n_in,
                self.x_norm.slice(),
                sc.router.slice(),
            )?;
            batch.mark("router");
            encode_moe_topk(
                ctx,
                batch,
                sc.router.slice(),
                sc.idx.slice(),
                sc.wts.slice(),
                moe.n_expert,
                k,
                1,
            )?;
            batch.mark("moe_topk");
            // Gate and up for the chosen experts, activation in the epilogue.
            encode_gemv_multi(
                ctx,
                batch,
                GemvMulti {
                    x: self.x_norm.slice(),
                    experts: Some(ExpertSelect {
                        sel: sc.idx.slice(),
                        n_used: k,
                        stride_bytes: moe.gate.stride,
                        x_stride: 0,
                        y_stride: fe,
                        x_div: 1,
                    }),
                },
                &[GemvSegment {
                    kind: moe.gate.base.kind,
                    w: w.slice(&moe.gate.base),
                    n_out: fe,
                    n_in: n_embd,
                    x_off: 0,
                    y: sc.eg.slice(),
                    residual: false,
                    gate_up: Some((w.slice(&moe.up.base), act)),
                    rows_per_sg: None,
                }],
            )?;
            batch.mark("expert_gate_up");
            encode_gemv_experts(
                ctx,
                batch,
                moe.down.base.kind,
                w.slice(&moe.down.base),
                n_embd,
                fe,
                sc.eg.slice(),
                sc.ed.slice(),
                ExpertSelect {
                    sel: sc.idx.slice(),
                    n_used: k,
                    stride_bytes: moe.down.stride,
                    x_stride: fe,
                    y_stride: n_embd,
                    x_div: 1,
                },
            )?;
            batch.mark("expert_down");
            // Weighted combine straight into the residual stream.
            encode_moe_combine(
                ctx,
                batch,
                sc.ed.slice(),
                sc.wts.slice(),
                self.x.slice(),
                n_embd,
                k,
                1,
                true,
            )?;
            batch.mark("moe_combine");
        } else if let Some((gate_w, up_w, down_w)) = &layer.ffn {
            encode_gemv_multi(
                ctx,
                batch,
                plain(self.x_norm.slice()),
                &[GemvSegment {
                    kind: gate_w.kind,
                    w: w.slice(gate_w),
                    n_out: gate_w.n_out,
                    n_in: gate_w.n_in,
                    x_off: 0,
                    y: self.gate.slice(),
                    residual: false,
                    gate_up: Some((w.slice(up_w), act)),
                    rows_per_sg: None,
                }],
            )?;
            batch.mark("proj_gate_up");
            if layer.post_ffn_norm.is_some() || layer.output_scale.is_some() {
                // Down, then post-norm + residual + scalar + the next
                // layer's norm in one dispatch.
                self.decode_matvec(ctx, batch, down_w, self.gate.slice(), self.ffn_out.slice())?;
                batch.mark("proj_down");
                encode_residual_norm(
                    ctx,
                    batch,
                    self.x.slice(),
                    self.ffn_out.slice(),
                    layer.post_ffn_norm.as_ref().map(|b| b.slice()),
                    layer.output_scale.unwrap_or(1.0),
                    next_norm.map(|nn| (nn.slice(), self.x_norm.slice())),
                    n_embd,
                    1,
                    eps,
                )?;
                batch.mark("residual_norm");
                return Ok(());
            }
            encode_gemv_multi(
                ctx,
                batch,
                plain(self.gate.slice()),
                &[seg(w, down_w, self.x.slice(), true)],
            )?;
            batch.mark("proj_down");
        }
        if let Some(nn) = next_norm {
            encode_rmsnorm(
                ctx,
                batch,
                self.x.slice(),
                nn.slice(),
                self.x_norm.slice(),
                n_embd,
                1,
                eps,
            )?;
            batch.mark("rmsnorm");
        }
        Ok(())
    }

    /// One projection of a single-token step into `y` (no residual): the
    /// split-K matvec where the calibration chose it, else the fused
    /// matvec's kernel at the calibrated tiling.
    fn decode_matvec(
        &self,
        ctx: &MetalContext,
        batch: &aalpaca_kernels_metal::CommandBatch,
        p: &Proj,
        x: BufferSlice<'_>,
        y: BufferSlice<'_>,
    ) -> Result<(), EngineError> {
        let w = &self.weights;
        match w.tuning.split_for(p) {
            Some(r) => encode_gemv_split(ctx, batch, p.kind, w.slice(p), p.n_out, p.n_in, x, y, r)?,
            None => encode_gemv_multi(
                ctx,
                batch,
                GemvMulti { x, experts: None },
                &[GemvSegment {
                    kind: p.kind,
                    w: w.slice(p),
                    n_out: p.n_out,
                    n_in: p.n_in,
                    x_off: 0,
                    y,
                    residual: false,
                    gate_up: None,
                    rows_per_sg: w.tuning.rows_for(p),
                }],
            )?,
        }
        Ok(())
    }

    /// Byte budget for the prefix KV cache (0 disables it).
    pub fn set_prefix_cache_budget(&mut self, bytes: usize) {
        self.prefix.budget = bytes;
        self.prefix_evict();
    }

    /// `(hits, misses)` of `prefix_restore` so far.
    pub fn prefix_cache_stats(&self) -> (u64, u64) {
        (self.prefix.hits, self.prefix.misses)
    }

    /// Restore the longest cached K/V prefix of `tokens` into the cache
    /// rows and return its length `L`; the caller prefills `tokens[L..]`
    /// at position `L`. Always leaves at least one token to process so a
    /// prompt that hits in full still produces logits. Rows for positions
    /// below `L` depend only on the tokens below `L`, so any snapshot
    /// sharing that prefix is valid — a cached "system prompt + old
    /// question" serves "system prompt + new question".
    pub fn prefix_restore(&mut self, tokens: &[u32]) -> Result<usize, EngineError> {
        self.prefix_restore_in(0, tokens)
    }

    /// [`MetalForward::prefix_restore`] into K/V slot `slot`.
    pub fn prefix_restore_in(&mut self, slot: usize, tokens: &[u32]) -> Result<usize, EngineError> {
        self.prefix_restore_spans(slot, tokens, &[])
    }

    /// [`MetalForward::prefix_restore_in`] for a prompt with images:
    /// `spans` are its image runs `(start, end)`. A restore point inside
    /// a run moves back to the run's start — an image's rows depend on
    /// the whole image, so a run is restored whole or prefilled whole.
    /// (The soft positions' ids spell the image's hash, so a different
    /// image ends the common prefix inside its run.)
    pub fn prefix_restore_spans(
        &mut self,
        slot: usize,
        tokens: &[u32],
        spans: &[(usize, usize)],
    ) -> Result<usize, EngineError> {
        if self.prefix.budget == 0 || tokens.len() < 2 {
            return Ok(0);
        }
        let limit = tokens.len() - 1;
        let mut best: Option<(usize, usize)> = None; // (entry index, common length)
        // The longest restore a sliding layer's ring could not serve.
        let mut refused_len = 0usize;
        for (i, e) in self.prefix.entries.iter().enumerate() {
            let common = e
                .tokens
                .iter()
                .zip(tokens)
                .take_while(|(a, b)| a == b)
                .count()
                .min(limit);
            let common = crate::vision::snap_out_of_spans(spans, common);
            if common < PREFIX_MIN_TOKENS {
                continue;
            }
            if !self.ring_holds(e.ring_end, common) {
                refused_len = refused_len.max(common);
                continue;
            }
            if best.is_none_or(|(_, l)| common > l) {
                best = Some((i, common));
            }
        }
        if refused_len > best.map_or(0, |(_, l)| l) {
            self.prefix.refused += 1;
            tracing::info!(
                restore = refused_len,
                ring = self.ring,
                window = self.cfg.arch_flags.sliding_window,
                served = best.map_or(0, |(_, l)| l),
                "prefix restore refused: a sliding layer's ring no longer holds the window this restore point needs; prefilling instead"
            );
        }
        let Some((i, len)) = best else {
            self.prefix.misses += 1;
            return Ok(0);
        };
        self.prefix.clock += 1;
        self.prefix.entries[i].last_used = self.prefix.clock;
        let e = &self.prefix.entries[i];
        let mut copies = Vec::with_capacity(2 * self.kv_k.len());
        for l in 0..self.kv_k.len() {
            let kv_dim = self.cfg.layer_kv_dim(l);
            let rows_l = self.kv_rows[l];
            // A full layer's first `len` rows; a ring layer's whole
            // snapshot (rows past `len` are rewritten before they are read).
            let rows = if rows_l < self.max_seq {
                e.ring_end.min(rows_l)
            } else {
                len
            };
            let base = slot * rows_l * kv_dim * self.kv_elem();
            let bytes = rows * kv_dim * self.kv_elem();
            copies.push((
                e.k[l].slice(),
                BufferSlice::shared(&self.kv_k[l], base),
                bytes,
            ));
            copies.push((
                e.v[l].slice(),
                BufferSlice::shared(&self.kv_v[l], base),
                bytes,
            ));
        }
        self.ctx.blit_copy(&copies)?;
        self.prefix.hits += 1;
        Ok(len)
    }

    /// Restores refused because a sliding layer's ring no longer held the
    /// window the restore point needed (see [`MetalForward::prefix_restore`]).
    pub fn prefix_refusals(&self) -> u64 {
        self.prefix.refused
    }

    /// Whether a snapshot taken after `ring_end` positions still holds,
    /// in every ring layer, the window a restore to `len` needs: the
    /// positions `len - window + 1 .. len` must be among the ring's last
    /// `ring` positions. Always true without ring layers.
    fn ring_holds(&self, ring_end: usize, len: usize) -> bool {
        match (self.ring, self.cfg.arch_flags.sliding_window) {
            (Some(r), Some(w)) => {
                len.saturating_sub(w.saturating_sub(1)) >= ring_end.saturating_sub(r)
            }
            _ => true,
        }
    }

    /// Bytes a snapshot of `n` positions takes: `n` rows of each full
    /// layer and at most a ring of each ring layer, K and V.
    fn prefix_bytes(&self, n: usize) -> usize {
        (0..self.kv_k.len())
            .map(|l| 2 * n.min(self.kv_rows[l]) * self.cfg.layer_kv_dim(l) * self.kv_elem())
            .sum()
    }

    /// Snapshot the K/V rows of `tokens` (which must be the prompt just
    /// prefilled at positions `0..tokens.len()`) into the prefix cache,
    /// replacing any entry that is a prefix of it, evicting the least
    /// recently used entries to stay within budget. A prompt too long
    /// for the budget is snapshotted up to the longest prefix that
    /// fits: a long document behind a shared system prompt still lets
    /// the next request skip the system prompt. Sliding layers kept as a
    /// ring snapshot the ring as it stands; a prefix the ring can no
    /// longer serve is not stored.
    pub fn prefix_store(&mut self, tokens: &[u32]) -> Result<(), EngineError> {
        self.prefix_store_in(0, tokens)
    }

    /// [`MetalForward::prefix_store`] from K/V slot `slot`. The snapshot's
    /// buffers are charged to the model's memory account.
    pub fn prefix_store_in(&mut self, slot: usize, tokens: &[u32]) -> Result<(), EngineError> {
        let account = self.account.clone();
        account.charge(|| self.prefix_store_charged(slot, tokens))
    }

    fn prefix_store_charged(&mut self, slot: usize, tokens: &[u32]) -> Result<(), EngineError> {
        let ring_end = tokens.len();
        let budget = self.prefix.budget;
        // The longest prefix whose snapshot fits the budget.
        let n = if self.prefix_bytes(ring_end) <= budget {
            ring_end
        } else {
            let (mut lo, mut hi) = (0usize, ring_end);
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if self.prefix_bytes(mid) <= budget {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            lo
        };
        let tokens = &tokens[..n];
        if budget == 0
            || n < PREFIX_MIN_TOKENS
            || n > self.max_seq
            || !self.ring_holds(ring_end, n.saturating_sub(1))
        {
            return Ok(());
        }
        // Already covered by an entry at least this long (whose rings
        // serve it)? Just touch it.
        self.prefix.clock += 1;
        let clock = self.prefix.clock;
        let covering = self.prefix.entries.iter().position(|e| {
            e.tokens.len() >= n
                && e.tokens[..n] == *tokens
                && self.ring_holds(e.ring_end, n.saturating_sub(1))
        });
        if let Some(i) = covering {
            self.prefix.entries[i].last_used = clock;
            return Ok(());
        }
        // Drop entries this one extends.
        let before: Vec<PrefixEntry> = std::mem::take(&mut self.prefix.entries);
        for e in before {
            if tokens.len() > e.tokens.len() && tokens[..e.tokens.len()] == *e.tokens {
                self.prefix.bytes -= e.bytes;
            } else {
                self.prefix.entries.push(e);
            }
        }
        let total = self.prefix_bytes(n);
        // Per layer: rows to keep and the slot's base offset.
        let plan: Vec<(usize, usize)> = (0..self.kv_k.len())
            .map(|l| {
                let kv_dim = self.cfg.layer_kv_dim(l);
                let rows_l = self.kv_rows[l];
                let rows = if rows_l < self.max_seq {
                    ring_end.min(rows_l)
                } else {
                    n
                };
                let elem = self.kv_elem();
                (rows * kv_dim * elem, slot * rows_l * kv_dim * elem)
            })
            .collect();
        let mut k = Vec::with_capacity(self.kv_k.len());
        let mut v = Vec::with_capacity(self.kv_k.len());
        for &(row_bytes, _) in &plan {
            k.push(SharedBuffer::zeroed(&self.ctx, row_bytes)?);
            v.push(SharedBuffer::zeroed(&self.ctx, row_bytes)?);
        }
        let mut copies = Vec::with_capacity(2 * self.kv_k.len());
        for (l, &(row_bytes, base)) in plan.iter().enumerate() {
            copies.push((
                BufferSlice::shared(&self.kv_k[l], base),
                k[l].slice(),
                row_bytes,
            ));
            copies.push((
                BufferSlice::shared(&self.kv_v[l], base),
                v[l].slice(),
                row_bytes,
            ));
        }
        self.ctx.blit_copy(&copies)?;
        self.prefix.entries.push(PrefixEntry {
            tokens: tokens.to_vec(),
            k,
            v,
            ring_end,
            bytes: total,
            last_used: clock,
        });
        self.prefix.bytes += total;
        self.prefix_evict();
        Ok(())
    }

    fn prefix_evict(&mut self) {
        while self.prefix.bytes > self.prefix.budget && !self.prefix.entries.is_empty() {
            let (i, _) = self
                .prefix
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_used)
                .expect("non-empty");
            let e = self.prefix.entries.swap_remove(i);
            self.prefix.bytes -= e.bytes;
        }
    }

    /// Profiling: GPU seconds and call counts per kernel name since the
    /// last call (empty unless `AALPACA_METAL_PROFILE=1`).
    pub fn take_profile(&mut self) -> Vec<(&'static str, f64, u64)> {
        match &mut self.profile {
            Some(map) => std::mem::take(map)
                .into_iter()
                .map(|(k, (s, n))| (k, s, n))
                .collect(),
            None => Vec::new(),
        }
    }

    /// Seconds the GPU spent executing this session's command buffers
    /// since the last call; the gap to wall-clock time is host work and
    /// submission latency. A bench statistic, not a scheduler input.
    pub fn take_gpu_busy(&mut self) -> f64 {
        std::mem::take(&mut self.gpu_busy)
    }

    /// Whether single-token steps take the fused layer sequence where a
    /// layer allows it (the default). Off runs every layer through the
    /// generic per-kernel path: the same math in more dispatches, the
    /// baseline the fused path is measured and tested against.
    pub fn set_fused_decode(&mut self, on: bool) {
        self.fused_decode = on;
    }

    /// Diagnostics: record per-layer intermediates of the unfused path
    /// (`attn` = the residual after attention, `router` logits,
    /// `experts` / `weights` chosen, `ffn_out`, `x` = the residual after
    /// the layer), ending the command buffer at each one. Slow; for
    /// bisecting a GPU/CPU disagreement, never in serving. Turns the
    /// fused single-token path off while on.
    pub fn set_layer_capture(&mut self, on: bool) {
        self.capture = on.then(Vec::new);
        if on {
            self.fused_decode = false;
        }
    }

    /// The intermediates recorded since the last call (see
    /// [`MetalForward::set_layer_capture`]), in encode order.
    pub fn take_layer_capture(&mut self) -> Vec<(usize, &'static str, Vec<f32>)> {
        self.capture
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Bytes per K / V element in the cache (2 for f16, 4 for f32).
    fn kv_elem(&self) -> usize {
        if self.kv_half { 2 } else { 4 }
    }

    /// `(encode, wait)` CPU seconds since the last call: opening each
    /// command buffer to its commit, and its commit to completion. With
    /// [`MetalForward::take_gpu_busy`] they split a step's wall time into
    /// host encoding, GPU execution, and submission latency.
    pub fn take_host_times(&mut self) -> (f64, f64) {
        (
            std::mem::take(&mut self.host_encode),
            std::mem::take(&mut self.host_wait),
        )
    }

    /// A tiny command buffer that touches the mapping and every K/V
    /// buffer; the first submit after ~2 s of GPU idle otherwise stalls
    /// 100-185 ms on the 8B, see docs/plans/driver-gap.md. The GPU
    /// scheduler calls it while idle inside the `[runtime]
    /// gpu_keepalive_for_s` window.
    pub fn keepalive(&self) -> Result<(), EngineError> {
        self.weights.keepalive(&self.ctx, &self.keepalive_sink)?;
        // The K/V caches go idle the same way (2 GB on the 8B at 8,192
        // positions): touch each layer's.
        let copies: Vec<_> = self
            .kv_k
            .iter()
            .chain(self.kv_v.iter())
            .map(|b| (b.slice(), self.keepalive_sink.slice(), 16))
            .collect();
        self.ctx.blit_copy(&copies)?;
        Ok(())
    }

    /// `(schedule, queue)` seconds since the last call: the driver's
    /// CPU-side scheduling of each command buffer, and the wait from
    /// there to the GPU starting it (diagnostics for the part of
    /// [`MetalForward::take_host_times`]'s wait outside GPU time).
    pub fn take_driver_times(&mut self) -> (f64, f64) {
        (
            std::mem::take(&mut self.host_schedule),
            std::mem::take(&mut self.host_queue),
        )
    }

    /// Kernel dispatches this session encoded since the last call (a
    /// bench statistic: the per-token dispatch count of a decode step).
    pub fn take_dispatches(&mut self) -> u64 {
        std::mem::take(&mut self.dispatches)
    }
}

/// Top-k routing on the host for `m` tokens whose router logits are in
/// `sc.router`. Fills `sc.idx` / `sc.wts` expert-major (all of expert 0's
/// tokens, then expert 1's, …) and returns `(expert, start, count)` for
/// every expert with at least one token. Softmax over all experts, top-k,
/// weights renormalised to sum to one — Qwen 3's `norm_topk_prob`.
fn route_on_host(sc: &mut MoeScratch, moe: &MoeLayer, m: usize) -> Vec<(usize, usize, usize)> {
    let mut per_expert: Vec<Vec<(u32, f32)>> = vec![Vec::new(); moe.n_expert];
    let mut probs = vec![0.0f32; moe.n_expert];
    {
        let logits = &sc.router.as_f32()[..m * moe.n_expert];
        for t in 0..m {
            probs.copy_from_slice(&logits[t * moe.n_expert..(t + 1) * moe.n_expert]);
            aalpaca_tensor::ops::softmax_inplace(&mut probs);
            let chosen = super::forward::top_k_experts(&probs, moe.n_used);
            let total: f32 = chosen.iter().map(|&(_, p)| p).sum();
            for (e, p) in chosen {
                per_expert[e].push((t as u32, p / total));
            }
        }
    }
    let mut plan = Vec::new();
    let mut start = 0usize;
    let idx = sc.idx.as_mut_u32();
    let wts = sc.wts.as_mut_f32();
    let slot_of = sc.slot_of.as_mut_u32();
    let mut filled = vec![0usize; m];
    for (e, list) in per_expert.iter().enumerate() {
        if list.is_empty() {
            continue;
        }
        for (k, &(t, wgt)) in list.iter().enumerate() {
            idx[start + k] = t;
            wts[start + k] = wgt;
            let t = t as usize;
            slot_of[t * moe.n_used + filled[t]] = (start + k) as u32;
            filled[t] += 1;
        }
        plan.push((e, start, list.len()));
        start += list.len();
    }
    plan
}

/// Profile-mark name for a projection: its role and quantization kind
/// (`"down.Q6_K"`), so a profile splits matvec time by kind. Interned:
/// a few dozen distinct names at most, leaked once each. Only called
/// when the pass is profiled.
fn proj_mark(role: &'static str, kind: QuantKind) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Names = Mutex<HashMap<(&'static str, u32), &'static str>>;
    static NAMES: OnceLock<Names> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    names
        .entry((role, kind.code()))
        .or_insert_with(|| Box::leak(format!("{role}.{kind:?}").into_boxed_str()))
}

/// A projection over `m` rows whose result is added into `y` (the
/// residual stream) when the small-m matvec serves it: `Ok(true)` then.
/// `Ok(false)` leaves `y` untouched and the caller runs [`proj`] and the
/// add itself.
#[allow(clippy::too_many_arguments)]
fn proj_residual(
    ctx: &MetalContext,
    batch: &aalpaca_kernels_metal::CommandBatch,
    w: &MetalWeights,
    p: &Proj,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    xt: BufferSlice<'_>,
) -> Result<bool, EngineError> {
    if let Some((ks, rb)) = w.tuning.frag8_choice(p, m) {
        encode_gemm_frag8(
            ctx,
            batch,
            p.kind,
            ks,
            rb,
            Frag8Epilogue::Residual,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            xt,
            y,
            y_stride,
            m,
        )?;
        return Ok(true);
    }
    let Some(r) = w.tuning.rm_rows(p, m) else {
        return Ok(false);
    };
    encode_gemv_rm_ex(
        ctx,
        batch,
        p.kind,
        w.slice(p),
        p.n_out,
        p.n_in,
        x,
        x_stride,
        y,
        y_stride,
        m,
        r,
        RmEpilogue::Residual,
    )?;
    Ok(true)
}

/// Whether projections off one input share its transpose ([`Xt::group`]).
/// On unless `AALPACA_METAL_SHARED_XT=0`, which A/Bs it in one build
/// (every fragment GEMM then transposes its own input, as before).
fn shared_xt() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("AALPACA_METAL_SHARED_XT").map_or(true, |v| v != "0"))
}

/// The scratch the fragment GEMMs read their transposed input from, and
/// which input it holds. [`Xt::group`] spans the projections off one
/// input (q, k and v off `x_norm`; gate and up): the first fragment GEMM
/// of the group transposes, the rest find the same `(buffer, offset,
/// stride, rows, width)` key and skip theirs. A group lives only from
/// just after its input is written to just after its last projection,
/// with nothing in between writing `xt` or the input other than its own
/// projections, so the key cannot go stale; every other call site uses
/// [`Xt::once`], which never reuses.
struct Xt<'a> {
    buf: BufferSlice<'a>,
    share: bool,
    holds: std::cell::Cell<Option<XtKey>>,
}

/// `(input buffer, input offset, x_stride, m, n_in)`.
type XtKey = (usize, usize, usize, usize, usize);

impl<'a> Xt<'a> {
    /// One projection's own transpose, as before sharing existed.
    fn once(buf: BufferSlice<'a>) -> Self {
        Self {
            buf,
            share: false,
            holds: std::cell::Cell::new(None),
        }
    }
    /// A group of projections off one input (see the type).
    fn group(buf: BufferSlice<'a>) -> Self {
        Self {
            share: shared_xt(),
            ..Self::once(buf)
        }
    }
    fn key(x: BufferSlice<'_>, x_stride: usize, m: usize, n_in: usize) -> XtKey {
        let (b, o) = x.identity();
        (b, o, x_stride, m, n_in)
    }
    /// Whether `xt` already holds this input transposed.
    fn ready(&self, key: XtKey) -> bool {
        self.share && self.holds.get() == Some(key)
    }
    /// A fragment GEMM read `xt` for this input (transposing it unless
    /// [`Xt::ready`]).
    fn filled(&self, key: XtKey) {
        if self.share {
            self.holds.set(Some(key));
        }
    }
}

/// A projection over `m` rows: the bandwidth-optimal matvec for one row,
/// the tiled GEMM otherwise. Rows of `x` are `x_stride` apart, rows of
/// `y` are `y_stride` apart. The fragment GEMMs transpose `x` into `xt`
/// first unless `xt` says it already holds it.
#[allow(clippy::too_many_arguments)]
fn proj(
    ctx: &MetalContext,
    batch: &aalpaca_kernels_metal::CommandBatch,
    w: &MetalWeights,
    p: &Proj,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    xt: &Xt<'_>,
) -> Result<(), EngineError> {
    let key = Xt::key(x, x_stride, m, p.n_in);
    if m == 1 {
        match w.tuning.split_for(p) {
            Some(r) => encode_gemv_split(ctx, batch, p.kind, w.slice(p), p.n_out, p.n_in, x, y, r)?,
            None => encode_gemv_rows(
                ctx,
                batch,
                p.kind,
                w.slice(p),
                p.n_out,
                p.n_in,
                x,
                y,
                None,
                w.tuning.rows_for(p),
            )?,
        }
    } else if let Some(r) = w.tuning.rm_rows(p, m) {
        // Two to four rows (a decode step over a few sessions): the
        // weights stream once and the activations stay in registers
        // across `r` weight rows, at about one row's matvec time.
        encode_gemv_rm(
            ctx,
            batch,
            p.kind,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            y,
            y_stride,
            m,
            r,
        )?;
    } else if let Some((ks, rb)) = w.tuning.frag8_choice(p, m) {
        // Four to eight rows: the fragment GEMM with the weights' k split
        // over simdgroups (the device's measurement, or the M1 Max's).
        encode_gemm_frag8_xt(
            ctx,
            batch,
            p.kind,
            ks,
            rb,
            Frag8Epilogue::None,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            xt.buf,
            y,
            y_stride,
            m,
            xt.ready(key),
        )?;
        xt.filled(key);
    } else if let Some(r) = mrhs_rows(p.kind, p.n_out, p.n_in, m) {
        // A few rows (a decode step over several sessions) where the
        // weights stream once against every row: closer to the matvec's
        // bandwidth than the fragment GEMM's dequantize-and-multiply.
        encode_gemv_mrhs(
            ctx,
            batch,
            p.kind,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            y,
            y_stride,
            m,
            Some(r),
        )?;
    } else if m > GEMMF_MAX_ROWS && w.tuning.register_tile(p.kind) {
        encode_gemm_reg(
            ctx,
            batch,
            p.kind,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            y,
            y_stride,
            m,
        )?;
    } else if m <= 8 && p.kind.has_frag_gemm() {
        // A few rows (a decode step over several sessions): the
        // fragment GEMM with the row-block count the device measured.
        if encode_gemm_frag_rb_xt(
            ctx,
            batch,
            p.kind,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            xt.buf,
            y,
            y_stride,
            m,
            w.tuning.frag_rb(p.kind),
            xt.ready(key),
        )? {
            xt.filled(key);
        }
    } else {
        // 2..=32 rows: the fragment GEMM (falls back to the tiled one for
        // kinds it does not dequantize); more rows: the tiled GEMM.
        if encode_gemm_frag_rb_xt(
            ctx,
            batch,
            p.kind,
            w.slice(p),
            p.n_out,
            p.n_in,
            x,
            x_stride,
            xt.buf,
            y,
            y_stride,
            m,
            1,
            xt.ready(key),
        )? {
            xt.filled(key);
        }
    }
    Ok(())
}

// KLUDGE-CUT: `impl GpuForward for MetalForward` (upstream's `gpu_sched`
// multi-session scheduler) is gone; `crate::model` drives one slot.

#[cfg(test)]
mod tuning_tests {
    use super::*;

    #[test]
    fn tuning_round_trips_through_text_and_rejects_other_tags() {
        let t = Tuning {
            rows: vec![(1, 4096, 4096, 8), (3, 1024, 4096, 1)],
            register_tile: vec![(3, true), (1, false)],
            frag_rb: vec![(1, 2)],
            split: vec![(3, 5376, 21504, 8)],
            rm: Vec::new(),
            frag8: Vec::new(),
        };
        let text = t.to_text("Apple M1 Max", "llama-abc");
        assert_eq!(Tuning::from_text(&text, "llama-abc"), Some(t.clone()));
        assert_eq!(Tuning::from_text(&text, "llama-other"), None);
        assert!(t.summary().contains("4096x4096 Q4_K R=8"));
        assert!(t.summary().contains("Q6_K register tile"));
        assert!(t.summary().contains("Q4_K frag rb2"));
        assert_eq!(t.frag_rb(QuantKind::Q4_K), 2);
        assert_eq!(t.frag_rb(QuantKind::Q6_K), 1);
        let p = Proj {
            offset: 0,
            kind: QuantKind::Q4_K,
            n_out: 4096,
            n_in: 4096,
        };
        assert_eq!(t.rows_for(&p), Some(8));
        assert_eq!(t.split_for(&p), None);
        assert_eq!(
            t.rm_rows(&p, 2),
            None.or(default_rm_rows(p.kind, p.n_out, 2))
        );
        let down = Proj {
            offset: 0,
            kind: QuantKind::Q6_K,
            n_out: 5376,
            n_in: 21504,
        };
        assert_eq!(t.split_for(&down), Some(8));
        assert!(t.summary().contains("5376x21504 Q6_K split-K R=8"));
        // A version-1 cache (no split lines) is measured again.
        let v1 = text.replacen("aalpaca-tuning 2 ", "aalpaca-tuning 1 ", 1);
        assert_eq!(Tuning::from_text(&v1, "llama-abc"), None);
        assert!(t.register_tile(QuantKind::Q6_K));
        assert!(!t.register_tile(QuantKind::Q4_K));
        // Unknown kinds fall back to the M1 Max defaults.
        assert!(!Tuning::default().register_tile(QuantKind::Q8_0));
        assert!(Tuning::default().register_tile(QuantKind::Q6_K));
    }

    #[test]
    fn frag8_choice_follows_the_measurement_then_the_defaults() {
        let proj = |kind, n_out, n_in| Proj {
            offset: 0,
            kind,
            n_out,
            n_in,
        };
        let wide = proj(QuantKind::Q4_K, 14336, 4096);
        let narrow = proj(QuantKind::Q6_K, 1024, 4096);
        let q8 = proj(QuantKind::Q8_0, 2048, 8192);
        let mut t = Tuning::default();
        // Defaults: four slices; two rows stay with the small-m matvec
        // for the kinds that have one (three rows moved here 2026-10-16),
        // Q8_0 takes both.
        assert_eq!(t.frag8_choice(&wide, 4), Some((4, 4)));
        assert_eq!(t.frag8_choice(&wide, 8), Some((4, 4)));
        assert_eq!(t.frag8_choice(&narrow, 6), Some((4, 1)));
        assert_eq!(t.frag8_choice(&wide, 3), Some((4, 4)));
        assert_eq!(t.frag8_choice(&wide, 2), None);
        assert_eq!(t.frag8_choice(&wide, 9), None);
        assert_eq!(t.frag8_choice(&wide, 1), None);
        assert_eq!(t.frag8_choice(&q8, 2), Some((4, 1)));
        assert_eq!(t.frag8_choice(&q8, 1), None);
        // A kind without a kernel never gets one.
        assert_eq!(t.frag8_choice(&proj(QuantKind::Q5_K, 4096, 4096), 6), None);
        // A measurement overrides the default, and "incumbent won" (0
        // slices) turns the kernel off for the shape.
        t.frag8 = vec![(1, 14336, 4096, 2, 2), (3, 1024, 4096, 0, 0)];
        assert_eq!(t.frag8_choice(&wide, 6), Some((2, 2)));
        assert_eq!(t.frag8_choice(&narrow, 6), None);
        assert!(t.frag8_summary().contains("14336x4096 Q4_K ks=2 rb=2"));
        // Every default is a choice the kernel library instantiates.
        for (kind, n_out) in [
            (QuantKind::Q4_K, 14336),
            (QuantKind::Q4_K, 1024),
            (QuantKind::Q6_K, 4096),
            (QuantKind::Q6_K, 1024),
            (QuantKind::Q8_0, 8192),
            (QuantKind::Q8_0, 512),
        ] {
            let c = default_frag8(kind, n_out).unwrap();
            assert!(frag8_choices(kind).contains(&c), "{kind:?} {n_out}: {c:?}");
        }
    }
}
