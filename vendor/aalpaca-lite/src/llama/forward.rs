//! Llama-family single-token forward pass.
//!
//! State buffers are allocated once and reused for every forward call, so the
//! per-token allocation cost is zero outside the categorical sample step.

// Attention score loops index the KV cache by position on purpose.
#![allow(clippy::needless_range_loop)]

use std::time::Instant;

use aalpaca_kernels_portable::matmul::{dot_f32, saxpy_inplace};
use aalpaca_tensor::ops;

use crate::EngineError;

use super::config::{LlamaConfig, MlpActivation};
use super::kv_cache::{KvCache, cache_row};
use super::weights::{LayerWeights, LlamaWeights, MatmulTarget, MoeWeights, Weight};

/// RoPE for `x = [n_heads][head_dim]` at `position` on layer `layer_i`,
/// honouring the architecture's pairing (interleaved vs NeoX), the
/// layer's partial rotation, base and frequency factors (Gemma 4 has two
/// RoPE configurations; every other model the same one on every layer).
fn rope_heads(cfg: &LlamaConfig, layer_i: usize, x: &mut [f32], n_heads: usize, position: usize) {
    let g = cfg.layer(layer_i);
    let (head_dim, rope_dim, theta) = (g.head_dim, g.rope_dim, g.rope_theta);
    if let Some(factors) = cfg.layer_rope_factors(layer_i) {
        // Llama 3.1's per-pair divisors. The general loops compute the
        // same f32 expressions as the full-head ops when rope_dim ==
        // head_dim, plus the division the Metal table folds in.
        let f = Some(factors);
        if cfg.arch_flags.rope_neox {
            partial_rope_neox(x, n_heads, head_dim, rope_dim, position, theta, f);
        } else {
            partial_rope(x, n_heads, head_dim, rope_dim, position, theta, f);
        }
    } else if cfg.arch_flags.rope_neox {
        if rope_dim == head_dim {
            ops::rope_neox_inplace(x, n_heads, head_dim, position, theta);
        } else {
            partial_rope_neox(x, n_heads, head_dim, rope_dim, position, theta, None);
        }
    } else if rope_dim == head_dim {
        ops::rope_inplace(x, n_heads, head_dim, position, theta);
    } else {
        partial_rope(x, n_heads, head_dim, rope_dim, position, theta, None);
    }
}

/// Qwen 3's per-head RMSNorm on Q / K (weights of length `head_dim`),
/// in place.
fn qk_norm_heads(x: &mut [f32], n_heads: usize, head_dim: usize, w: &[f32], eps: f32) {
    let mut tmp = vec![0.0f32; head_dim];
    for h in 0..n_heads {
        let head = &mut x[h * head_dim..(h + 1) * head_dim];
        ops::rmsnorm(head, w, eps, &mut tmp);
        head.copy_from_slice(&tmp);
    }
}

/// Gemma 4's unweighted per-head RMSNorm on V, in place: the same f32
/// expression as [`ops::rmsnorm`] with a weight of ones.
fn v_norm_heads(x: &mut [f32], n_heads: usize, head_dim: usize, eps: f32) {
    for h in 0..n_heads {
        let head = &mut x[h * head_dim..(h + 1) * head_dim];
        let mut sum_sq = 0.0f32;
        for &v in head.iter() {
            sum_sq += v * v;
        }
        let inv = (sum_sq / head_dim as f32 + eps).sqrt().recip();
        for v in head.iter_mut() {
            // `x * inv * 1.0` is exactly `x * inv`.
            *v *= inv;
        }
    }
}

/// Q / K / V post-processing shared by every forward variant, for one
/// row of layer `layer_i` whose projections are in `q` / `k` / `v`
/// (each the layer's width): V from the raw K on layers without `attn_v`,
/// then the unweighted V norm (Gemma 4), the optional QK-norm, and RoPE
/// on Q and K.
fn finish_qkv(
    cfg: &LlamaConfig,
    layer_i: usize,
    layer: &LayerWeights,
    q: &mut [f32],
    k: &mut [f32],
    v: &mut [f32],
    position: usize,
) {
    let g = cfg.layer(layer_i);
    if g.v_from_k {
        v.copy_from_slice(k);
    }
    if cfg.arch_flags.v_norm {
        v_norm_heads(v, g.n_kv_heads, g.head_dim, cfg.rms_eps);
    }
    if let (Some(qn), Some(kn)) = (&layer.attn_q_norm, &layer.attn_k_norm) {
        qk_norm_heads(q, cfg.n_heads, g.head_dim, qn, cfg.rms_eps);
        qk_norm_heads(k, g.n_kv_heads, g.head_dim, kn, cfg.rms_eps);
    }
    rope_heads(cfg, layer_i, q, cfg.n_heads, position);
    rope_heads(cfg, layer_i, k, g.n_kv_heads, position);
    // Mistral 3: Llama 4's attention temperature, 1 below its band width.
    if let Some(t) = cfg.arch_flags.attn_temp {
        let s = t.q_scale(position);
        if s != 1.0 {
            q.iter_mut().for_each(|x| *x *= s);
        }
    }
}

/// Attention for one query row at `position` of layer `layer_i`, whose
/// K / V for positions `..=last` are in `kv`: per head, scores against
/// the active window (all positions up to `last`, or on a sliding layer
/// those from the window's start measured from `position`), the optional
/// soft-cap, softmax, and the weighted sum of V into `out` (`n_heads *
/// head_dim`). `last` is `position` on a causal row; a row inside an
/// image's span attends up to the span's last position.
///
/// The two hot inner loops (Q·K^T and the V-weighted accumulate) go
/// through the NEON kernels — `dot_f32` for the score per position,
/// `saxpy_inplace` for `out += score[t] * V_row[t]`; softmax through the
/// NEON `softmax_inplace`. `scores` holds `n_heads` disjoint
/// `scores_per_head`-wide slices indexed by position.
///
/// Decode runs one row's heads serially: `par_chunks_mut` over heads
/// added per-head dispatch overhead (~262K tasks per 256-token request)
/// without net speedup. Prompt chunks and multi-session steps run their
/// rows in parallel instead ([`attend_rows`], `forward_batch`).
#[allow(clippy::too_many_arguments)]
fn attend(
    cfg: &LlamaConfig,
    layer_i: usize,
    kv: &KvCache,
    q: &[f32],
    position: usize,
    last: usize,
    scores: &mut [f32],
    scores_per_head: usize,
    out: &mut [f32],
) {
    debug_assert!(last >= position);
    let g = cfg.layer(layer_i);
    let head_dim = g.head_dim;
    let heads_per_kv = cfg.n_heads / g.n_kv_heads;
    let scale = cfg.attn_scale(head_dim);
    // Sliding layers exclude positions older than `position - window + 1`.
    let start_t = if g.sliding {
        cfg.arch_flags
            .sliding_window
            .map(|w| position.saturating_sub(w.saturating_sub(1)))
            .unwrap_or(0)
    } else {
        0
    };
    let (k_all, v_all, kv_dim, rows) = kv.layer_buffers(layer_i);
    // The row of position `t`: itself on a full layer (`t < rows` always),
    // modulo the ring on a sliding layer's ring once it has wrapped.
    let row = |t: usize| if t < rows { t } else { cache_row(t, rows) };
    for h in 0..cfg.n_heads {
        let kv_head = h / heads_per_kv;
        let q_slice = &q[h * head_dim..(h + 1) * head_dim];
        let score_chunk = &mut scores[h * scores_per_head..(h + 1) * scores_per_head];
        let out_chunk = &mut out[h * head_dim..(h + 1) * head_dim];
        let head_off = kv_head * head_dim;

        // Scores against every cached position in the active window.
        for t in start_t..=last {
            let off = row(t) * kv_dim + head_off;
            score_chunk[t] = dot_f32(q_slice, &k_all[off..off + head_dim]) * scale;
        }
        // Gemma 2 soft-caps the per-head scores before softmax.
        if let Some(cap) = cfg.arch_flags.attn_logit_softcap {
            ops::softcap_inplace(&mut score_chunk[start_t..=last], cap);
        }
        ops::softmax_inplace(&mut score_chunk[start_t..=last]);
        // Weighted sum of V into this head's output slot.
        out_chunk.fill(0.0);
        for t in start_t..=last {
            let off = row(t) * kv_dim + head_off;
            saxpy_inplace(out_chunk, score_chunk[t], &v_all[off..off + head_dim]);
        }
    }
}

/// Whether a `t_count`-row causal chunk ending at `last_position` can
/// append all of its K/V on `layer_i` before any of its rows attends:
/// always on a full layer or a ring that has not wrapped by
/// `last_position`; on a sliding layer's ring when it keeps `window +
/// t_count - 1` rows, so the chunk's last write lands past the first
/// row's window.
fn chunk_fits_ring(
    cfg: &LlamaConfig,
    kv: &KvCache,
    layer_i: usize,
    last_position: usize,
    t_count: usize,
) -> bool {
    let rows = kv.layer_rows(layer_i);
    if rows >= kv.max_seq_len || last_position < rows {
        return true;
    }
    match (cfg.layer(layer_i).sliding, cfg.arch_flags.sliding_window) {
        (true, Some(w)) => rows + 1 >= w + t_count,
        _ => false,
    }
}

thread_local! {
    /// Per-thread attention scratch for [`attend_rows`]: the score rows
    /// and a copy of the query row. Grown on demand, never shrunk, so a
    /// pool thread allocates once per process rather than per row.
    static ATTEND_SCRATCH: std::cell::RefCell<(Vec<f32>, Vec<f32>)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// [`attend`] for the consecutive query rows in `q` (`q_dim` each, the
/// first at `start_position`), every row's output replacing its query,
/// in parallel over rows. A row attends up to its own position, or up
/// to `last` (an image span's rows) when given. The rows' K/V must all
/// be in `kv`.
///
/// Each row is one task: its whole attention (every head over up to the
/// session's context) is far more work than a task's bookkeeping, and
/// it runs between the matmuls, not inside one's fan-out. Each row is
/// computed exactly as the serial loop computed it; the score stride
/// (the row's own `last + 1`) does not enter the arithmetic.
fn attend_rows(
    cfg: &LlamaConfig,
    layer_i: usize,
    kv: &KvCache,
    q: &mut [f32],
    q_dim: usize,
    start_position: usize,
    last: Option<usize>,
) {
    use rayon::prelude::*;
    let row = |t: usize, slot: &mut [f32]| {
        ATTEND_SCRATCH.with_borrow_mut(|(scores, q_row)| {
            let position = start_position + t;
            let last = last.unwrap_or(position);
            let per_head = last + 1;
            if scores.len() < cfg.n_heads * per_head {
                scores.resize(cfg.n_heads * per_head, 0.0);
            }
            q_row.clear();
            q_row.extend_from_slice(slot);
            attend(
                cfg, layer_i, kv, q_row, position, last, scores, per_head, slot,
            );
        })
    };
    if q.len() <= q_dim {
        row(0, q);
    } else {
        q.par_chunks_mut(q_dim)
            .enumerate()
            .for_each(|(t, slot)| row(t, slot));
    }
}

/// `AALPACA_CPU_PROFILE=1`: the CPU prompt-chunk forward logs the wall
/// time of each of its sections per chunk, to find where prefill goes.
fn cpu_profile_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AALPACA_CPU_PROFILE").is_some_and(|v| v == "1"))
}

/// Wall time per section of one forward call, when profiling is on;
/// otherwise every call is a branch on a constant.
struct SectionClock {
    last: Option<Instant>,
    ms: [f64; SECTIONS.len()],
    /// Mixture-of-experts layers: summed task time spent gathering
    /// rows, and summed task time overall, in nanoseconds (the expert
    /// tasks run in parallel, so these are thread time, not wall time).
    moe_task_ns: [u64; 2],
}

/// The sections [`SectionClock`] reports, in order. A dense layer's FFN
/// is all `ffn`; a mixture-of-experts layer's is the norm and residual
/// in `ffn` plus the three `moe_*` sections of [`moe_ffn_rows`].
const SECTIONS: [&str; 9] = [
    "qkv",
    "rope_append",
    "attention",
    "out_proj",
    "ffn",
    "lm_head",
    "moe_route",
    "moe_experts",
    "moe_scatter",
];

/// Section indices of [`moe_ffn_rows`].
const SEC_FFN: usize = 4;
const SEC_MOE_ROUTE: usize = 6;
const SEC_MOE_EXPERTS: usize = 7;
const SEC_MOE_SCATTER: usize = 8;

impl SectionClock {
    fn new() -> Self {
        Self {
            last: cpu_profile_on().then(Instant::now),
            ms: [0.0; SECTIONS.len()],
            moe_task_ns: [0; 2],
        }
    }

    /// A clock that never measures (the single-token and multi-session
    /// forwards, which do not report sections).
    fn off() -> Self {
        Self {
            last: None,
            ms: [0.0; SECTIONS.len()],
            moe_task_ns: [0; 2],
        }
    }

    fn on(&self) -> bool {
        self.last.is_some()
    }

    /// Charge the time since the previous mark to section `i`.
    #[inline]
    fn mark(&mut self, i: usize) {
        if let Some(last) = self.last {
            let now = Instant::now();
            self.ms[i] += (now - last).as_secs_f64() * 1e3;
            self.last = Some(now);
        }
    }

    fn log(&self, what: &str, rows: usize, start: usize) {
        if self.last.is_some() {
            let total: f64 = self.ms.iter().sum();
            let parts: Vec<String> = SECTIONS
                .iter()
                .zip(&self.ms)
                .map(|(n, ms)| format!("{n}={ms:.2}"))
                .collect();
            let [gather_ns, task_ns] = self.moe_task_ns;
            let moe = if task_ns > 0 {
                format!(" moe_gather_share={:.3}", gather_ns as f64 / task_ns as f64)
            } else {
                String::new()
            };
            tracing::info!(
                target: "aalpaca::cpu_profile",
                "{what} rows={rows} start={start} total_ms={total:.2} {}{moe}",
                parts.join(" ")
            );
        }
    }
}

/// Scratch for [`moe_ffn_rows`] over up to `rows` rows, allocated once
/// with the rest of a forward's buffers. Every expert block is sized for
/// the worst case, `rows · n_used` (row, expert) pairs.
pub(crate) struct MoeScratch {
    rows: usize,
    /// `[rows][n_expert]` router probabilities.
    router: Vec<f32>,
    /// `[rows][n_used]`: each row's selected experts with their
    /// renormalised weights, largest first.
    choice: Vec<(usize, f32)>,
    /// Pairs per expert, the first slot of each expert's block, and a
    /// fill cursor (each `n_expert` long; `start` one more).
    count: Vec<usize>,
    start: Vec<usize>,
    cursor: Vec<usize>,
    /// `[rows · n_used]`: the row whose input fills each slot, and the
    /// slot of each `(row, choice)` pair.
    slot_row: Vec<usize>,
    row_slot: Vec<usize>,
    /// `[rows · n_used][n_embd]` gathered inputs, `[rows · n_used][ffn_expert]`
    /// gate and up, `[rows · n_used][n_embd]` expert outputs; expert `e`'s
    /// rows are slots `start[e]..start[e] + count[e]`.
    gather: Vec<f32>,
    gate: Vec<f32>,
    up: Vec<f32>,
    down: Vec<f32>,
}

impl MoeScratch {
    /// The scratch for `rows` rows of `cfg`'s experts, or `None` on a
    /// dense model.
    fn for_config(cfg: &LlamaConfig, rows: usize) -> Option<Self> {
        let m = cfg.arch_flags.moe?;
        let pairs = rows * m.n_used;
        Some(Self {
            rows,
            router: vec![0.0; rows * m.n_expert],
            choice: vec![(0, 0.0); pairs],
            count: vec![0; m.n_expert],
            start: vec![0; m.n_expert + 1],
            cursor: vec![0; m.n_expert],
            slot_row: vec![0; pairs],
            row_slot: vec![0; pairs],
            gather: vec![0.0; pairs * cfg.n_embd],
            gate: vec![0.0; pairs * m.ffn_expert],
            up: vec![0.0; pairs * m.ffn_expert],
            down: vec![0.0; pairs * cfg.n_embd],
        })
    }
}

/// One active expert's share of [`moe_ffn_rows`]: the slots it serves
/// (as the rows whose inputs fill them) and its disjoint blocks of the
/// scratch.
struct ExpertTask<'a> {
    expert: usize,
    rows: &'a [usize],
    x: &'a mut [f32],
    gate: &'a mut [f32],
    up: &'a mut [f32],
    down: &'a mut [f32],
}

/// Routed-experts FFN for every row of `x_norm` (`[T][n_embd]`) into
/// `out` (`[T][n_embd]`): the router for all rows in one matmul,
/// softmax and top-k per row with the weights renormalised over the
/// selected experts, then the rows bucketed by expert. Each active
/// expert gathers its rows into a contiguous block, runs gate and up as
/// one fused batched matmul on one activation panel, the activation and
/// product, and down, all on its block; the experts run in parallel.
/// Last, each row sums its experts' outputs by weight, in its own
/// largest-first order.
///
/// The experts run in parallel at every row count, each task's matmuls
/// still fanning out inside it. At one row (decode) that measured 26
/// tok/s on Qwen3 30B-A3B against 20 for the experts one after another,
/// and the same as putting all eight experts' gate and up in one fused
/// call on the shared input.
///
/// At T = 1 every step is the single-token arithmetic of the expert loop
/// this replaces (`moe_ffn_reference` in the tests): the batched router
/// and matmuls take their single-row paths at one row, gate and up see
/// the same quantised input in the fused driver as alone, and the sum
/// runs in the same order. At T > 1 each expert's projections go
/// through the batched int8 tiles, which accumulate in a different
/// order from the single-row dot.
fn moe_ffn_rows(
    cfg: &LlamaConfig,
    moe: &MoeWeights,
    x_norm: &[f32],
    out: &mut [f32],
    s: &mut MoeScratch,
    clock: &mut SectionClock,
) {
    use rayon::prelude::*;
    let n = cfg.n_embd;
    let (fe, ne, k) = (moe.ffn_expert, moe.n_expert, moe.n_used);
    let t_count = x_norm.len() / n;
    debug_assert_eq!(x_norm.len(), t_count * n);
    debug_assert_eq!(out.len(), t_count * n);
    assert!(
        t_count <= s.rows,
        "{t_count} rows exceed the MoE scratch's {}",
        s.rows
    );
    assert!(k <= ne, "{k} experts used of {ne}");

    // Router for every row, then per row softmax, top-k, renormalise.
    let router = &mut s.router[..t_count * ne];
    moe.router.matmul_batched(ne, n, x_norm, router, t_count);
    s.count.fill(0);
    for (t, probs) in router.chunks_exact_mut(ne).enumerate() {
        ops::softmax_inplace(probs);
        let selected = top_k_experts(probs, k);
        let total: f32 = selected.iter().map(|&(_, p)| p).sum();
        for (j, &(e, p)) in selected.iter().enumerate() {
            s.choice[t * k + j] = (e, p / total);
            s.count[e] += 1;
        }
    }

    // Bucket the (row, expert) pairs: expert e's slots are contiguous.
    let mut acc = 0;
    for e in 0..ne {
        s.start[e] = acc;
        s.cursor[e] = acc;
        acc += s.count[e];
    }
    s.start[ne] = acc;
    let pairs = t_count * k;
    debug_assert_eq!(acc, pairs);
    for (i, &(e, _)) in s.choice[..pairs].iter().enumerate() {
        let slot = s.cursor[e];
        s.cursor[e] += 1;
        s.slot_row[slot] = i / k;
        s.row_slot[i] = slot;
    }
    clock.mark(SEC_MOE_ROUTE);

    // One task per active expert over its disjoint blocks.
    let (mut x_rest, mut gate_rest, mut up_rest, mut down_rest) = (
        &mut s.gather[..pairs * n],
        &mut s.gate[..pairs * fe],
        &mut s.up[..pairs * fe],
        &mut s.down[..pairs * n],
    );
    let mut tasks: Vec<ExpertTask<'_>> = Vec::new();
    for e in 0..ne {
        let r = s.count[e];
        if r == 0 {
            continue;
        }
        let (x, xr) = std::mem::take(&mut x_rest).split_at_mut(r * n);
        let (gate, gr) = std::mem::take(&mut gate_rest).split_at_mut(r * fe);
        let (up, ur) = std::mem::take(&mut up_rest).split_at_mut(r * fe);
        let (down, dr) = std::mem::take(&mut down_rest).split_at_mut(r * n);
        (x_rest, gate_rest, up_rest, down_rest) = (xr, gr, ur, dr);
        tasks.push(ExpertTask {
            expert: e,
            rows: &s.slot_row[s.start[e]..s.start[e] + r],
            x,
            gate,
            up,
            down,
        });
    }
    let gate_stride = moe.gate_exps.matrix_bytes(fe, n);
    let up_stride = moe.up_exps.matrix_bytes(fe, n);
    let down_stride = moe.down_exps.matrix_bytes(n, fe);
    let profile = clock.on();
    let gather_ns = std::sync::atomic::AtomicU64::new(0);
    let task_ns = std::sync::atomic::AtomicU64::new(0);
    let run = |task: ExpertTask<'_>| {
        let t0 = profile.then(Instant::now);
        let (e, r) = (task.expert, task.rows.len());
        // A single row's input is `x_norm` itself; more rows are gathered.
        let x: &[f32] = if t_count == 1 {
            x_norm
        } else {
            for (dst, &row) in task.x.chunks_exact_mut(n).zip(task.rows) {
                dst.copy_from_slice(&x_norm[row * n..(row + 1) * n]);
            }
            task.x
        };
        let t1 = profile.then(Instant::now);
        Weight::matmul_many_batched(
            &mut [
                MatmulTarget::at(&moe.gate_exps, e * gate_stride, fe, task.gate),
                MatmulTarget::at(&moe.up_exps, e * up_stride, fe, task.up),
            ],
            n,
            x,
            r,
        );
        match cfg.arch_flags.mlp_act {
            MlpActivation::Silu => ops::silu_inplace(task.gate),
            MlpActivation::GeluTanh => ops::gelu_tanh_inplace(task.gate),
        }
        ops::mul_inplace(task.gate, task.up);
        moe.down_exps
            .matmul_at_batched(e * down_stride, n, fe, task.gate, task.down, r);
        if let (Some(t0), Some(t1)) = (t0, t1) {
            use std::sync::atomic::Ordering::Relaxed;
            gather_ns.fetch_add((t1 - t0).as_nanos() as u64, Relaxed);
            task_ns.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
        }
    };
    if tasks.len() > 1 {
        tasks.into_par_iter().for_each(run);
    } else {
        tasks.into_iter().for_each(run);
    }
    clock.moe_task_ns[0] += gather_ns.into_inner();
    clock.moe_task_ns[1] += task_ns.into_inner();
    clock.mark(SEC_MOE_EXPERTS);

    // Each row: the weighted sum of its experts' outputs, largest first.
    let (choice, row_slot, down) = (&s.choice, &s.row_slot, &s.down);
    let scatter = |t: usize, o: &mut [f32]| {
        o.fill(0.0);
        for j in 0..k {
            let (_, w) = choice[t * k + j];
            let slot = row_slot[t * k + j];
            for (o, d) in o.iter_mut().zip(&down[slot * n..(slot + 1) * n]) {
                *o += w * d;
            }
        }
    };
    if t_count >= 4 {
        out.par_chunks_exact_mut(n)
            .enumerate()
            .for_each(|(t, o)| scatter(t, o));
    } else {
        for (t, o) in out.chunks_exact_mut(n).enumerate() {
            scatter(t, o);
        }
    }
    clock.mark(SEC_MOE_SCATTER);
}

/// The single-token expert loop [`moe_ffn_rows`] replaced, kept as the
/// reference its tests compare against: softmax router, top-k with
/// renormalised weights, weighted sum of the selected experts' outputs,
/// one expert after another through the single-row matmuls.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn moe_ffn_reference(
    cfg: &LlamaConfig,
    moe: &MoeWeights,
    x_norm: &[f32],
    router: &mut [f32],
    gate: &mut [f32],
    up: &mut [f32],
    tmp: &mut [f32],
    out: &mut [f32],
) {
    let n = cfg.n_embd;
    let fe = moe.ffn_expert;
    moe.router
        .matmul(moe.n_expert, n, x_norm, &mut router[..moe.n_expert]);
    ops::softmax_inplace(&mut router[..moe.n_expert]);
    let selected = top_k_experts(&router[..moe.n_expert], moe.n_used);
    let total: f32 = selected.iter().map(|&(_, p)| p).sum();
    out.fill(0.0);
    let gate_stride = moe.gate_exps.matrix_bytes(fe, n);
    let up_stride = moe.up_exps.matrix_bytes(fe, n);
    let down_stride = moe.down_exps.matrix_bytes(n, fe);
    for &(e, p) in &selected {
        moe.gate_exps
            .matmul_at(e * gate_stride, fe, n, x_norm, &mut gate[..fe]);
        moe.up_exps
            .matmul_at(e * up_stride, fe, n, x_norm, &mut up[..fe]);
        match cfg.arch_flags.mlp_act {
            MlpActivation::Silu => ops::silu_inplace(&mut gate[..fe]),
            MlpActivation::GeluTanh => ops::gelu_tanh_inplace(&mut gate[..fe]),
        }
        ops::mul_inplace(&mut gate[..fe], &up[..fe]);
        moe.down_exps
            .matmul_at(e * down_stride, n, fe, &gate[..fe], &mut tmp[..n]);
        let w = p / total;
        for (o, t) in out.iter_mut().zip(&tmp[..n]) {
            *o += w * t;
        }
    }
}

/// The `k` largest probabilities with their expert indices, largest first.
pub fn top_k_experts(probs: &[f32], k: usize) -> Vec<(usize, f32)> {
    let mut idx: Vec<usize> = (0..probs.len()).collect();
    idx.sort_by(|&a, &b| {
        probs[b]
            .partial_cmp(&probs[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    idx.into_iter().take(k).map(|i| (i, probs[i])).collect()
}

/// Pre-allocated activation buffers for one forward pass.
pub struct LlamaState {
    x: Vec<f32>,
    /// Final post-RMSNorm hidden state for the *current* token. The forward
    /// pass writes this after the last RMSNorm and before the LM head matmul;
    /// `LlamaBackend::embed` reads it for last-token-pooled embeddings.
    pub x_norm: Vec<f32>,
    q: Vec<f32>,
    k: Vec<f32>,
    v: Vec<f32>,
    attn_out: Vec<f32>,
    attn_proj: Vec<f32>,
    gate: Vec<f32>,
    up: Vec<f32>,
    ffn_out: Vec<f32>,
    /// Mixture-of-experts scratch for one row (`None` on a dense model).
    moe: Option<MoeScratch>,
    /// Attention scores. Sized `n_heads * scores_per_head` so each head owns a
    /// disjoint `scores_per_head`-wide slice — required for the rayon-parallel
    /// per-head attention loop in `forward`.
    scores: Vec<f32>,
    /// Per-head score-buffer stride: the positions one head can attend
    /// over. Set by [`LlamaState::with_context`] and grown by
    /// [`LlamaState::reserve_positions`] before a pass that would attend
    /// past it.
    scores_per_head: usize,
    pub logits: Vec<f32>,
}

impl LlamaState {
    /// Scratch for a session of the default window,
    /// `min(context_length, DEFAULT_SESSION_CONTEXT_CAP)` positions (see
    /// [`Self::with_context`]); the attention scores grow if a pass goes
    /// past it.
    pub fn new(cfg: &LlamaConfig) -> Self {
        Self::with_context(
            cfg,
            cfg.context_length
                .min(super::DEFAULT_SESSION_CONTEXT_CAP),
        )
    }

    /// Scratch for a session of `context` positions: the K/V window the
    /// session's cache holds (the model's `max_context_tokens`, capped at
    /// its declared context), which is as far as attention can reach, so
    /// the scores are sized once here and never grow. They are sized to
    /// the session's window rather than the model's declared context
    /// (Llama 3.2 declares 131072: 16 MB of scores per session for
    /// nothing). A pass at a later position still works:
    /// [`Self::reserve_positions`] grows them first.
    pub fn with_context(cfg: &LlamaConfig, context: usize) -> Self {
        // Per-layer widths vary on Gemma 4: size for the widest layer and
        // slice per layer. `attn_out` doubles as an `n_embd` scratch.
        let kv_dim = cfg.max_kv_dim();
        let q_dim = cfg.max_q_dim();
        // Truncated to `..=position` per head in the forward pass.
        let scores_per_head = context.max(1);
        Self {
            x: vec![0.0; cfg.n_embd],
            x_norm: vec![0.0; cfg.n_embd],
            q: vec![0.0; q_dim],
            k: vec![0.0; kv_dim],
            v: vec![0.0; kv_dim],
            attn_out: vec![0.0; q_dim.max(cfg.n_embd)],
            attn_proj: vec![0.0; cfg.n_embd],
            gate: vec![0.0; cfg.ffn_size],
            up: vec![0.0; cfg.ffn_size],
            ffn_out: vec![0.0; cfg.n_embd],
            moe: MoeScratch::for_config(cfg, 1),
            scores: vec![0.0; cfg.n_heads * scores_per_head],
            scores_per_head,
            logits: vec![0.0; cfg.vocab_size],
        }
    }

    /// Make the attention scores hold `positions` per head: a pass that
    /// attends at position `p` needs `p + 1`. A no-op when they already
    /// do (every session sized by [`Self::with_context`]); otherwise they
    /// grow once, where indexing past them used to abort the process.
    pub fn reserve_positions(&mut self, cfg: &LlamaConfig, positions: usize) {
        if positions > self.scores_per_head {
            self.scores_per_head = positions;
            self.scores.resize(cfg.n_heads * positions, 0.0);
        }
    }

    /// Positions per head the attention scores hold.
    pub fn score_positions(&self) -> usize {
        self.scores_per_head
    }
}

/// One forward pass for a single token at `position`. Writes the next-token
/// logits into `state.logits`.
pub fn forward(
    cfg: &LlamaConfig,
    weights: &LlamaWeights,
    kv: &mut KvCache,
    state: &mut LlamaState,
    token: u32,
    position: usize,
) -> Result<(), EngineError> {
    state.reserve_positions(cfg, position + 1);
    // 1. Embedding lookup.
    weights
        .token_embd
        .lookup_row(token as usize, cfg.n_embd, &mut state.x)?;

    // 1a. Gemma 2 scales the input embedding by sqrt(n_embd).
    if cfg.arch_flags.embedding_scale {
        let scale = (cfg.n_embd as f32).sqrt();
        ops::scale_inplace(&mut state.x, scale);
    }

    for layer_i in 0..cfg.n_layers {
        let layer = &weights.layers[layer_i];
        let g = cfg.layer(layer_i);
        let (q_dim, kv_dim) = (cfg.n_heads * g.head_dim, g.kv_dim());

        // 2. Pre-attention RMSNorm.
        ops::rmsnorm(&state.x, &layer.attn_norm, cfg.rms_eps, &mut state.x_norm);

        // 3. Q, K, V projections in one fused call (no V projection on a
        //    layer whose V is its raw K).
        {
            let mut targets = vec![
                MatmulTarget::new(&layer.attn_q, q_dim, &mut state.q[..q_dim]),
                MatmulTarget::new(&layer.attn_k, kv_dim, &mut state.k[..kv_dim]),
            ];
            if !g.v_from_k {
                targets.push(MatmulTarget::new(
                    &layer.attn_v,
                    kv_dim,
                    &mut state.v[..kv_dim],
                ));
            }
            Weight::matmul_many(&mut targets, cfg.n_embd, &state.x_norm);
        }

        // 4. V from K / V norm (Gemma 4), QK-norm (Qwen 3, Gemma 4), then
        //    RoPE — interleaved or NeoX pairing, full or partial rotation,
        //    per the architecture flags and the layer's geometry.
        finish_qkv(
            cfg,
            layer_i,
            layer,
            &mut state.q[..q_dim],
            &mut state.k[..kv_dim],
            &mut state.v[..kv_dim],
            position,
        );

        // 5. Append K, V to the cache at the current position.
        kv.append(layer_i, position, &state.k[..kv_dim], &state.v[..kv_dim])?;

        // 6. Attention over the cache (sliding window on sliding layers).
        attend(
            cfg,
            layer_i,
            kv,
            &state.q[..q_dim],
            position,
            position,
            &mut state.scores,
            state.scores_per_head,
            &mut state.attn_out[..q_dim],
        );

        // 7. Output projection.
        layer.attn_output.matmul(
            cfg.n_embd,
            q_dim,
            &state.attn_out[..q_dim],
            &mut state.attn_proj,
        );

        // 7a. Gemma 2: post-attention RMSNorm before the residual add.
        if let Some(post_norm) = layer.post_attn_norm.as_ref() {
            let scratch = &mut state.attn_out[..cfg.n_embd];
            ops::rmsnorm(&state.attn_proj, post_norm, cfg.rms_eps, scratch);
            state.attn_proj.copy_from_slice(scratch);
        }

        // 8. Residual.
        ops::add_inplace(&mut state.x, &state.attn_proj);

        // 9. Pre-FFN RMSNorm.
        ops::rmsnorm(&state.x, &layer.ffn_norm, cfg.rms_eps, &mut state.x_norm);

        // 10. *GLU MLP: down(act(gate(x)) * up(x)), dense or routed through
        //     the selected experts. Activation depends on arch.
        if let Some(moe) = layer.moe.as_ref() {
            moe_ffn_rows(
                cfg,
                moe,
                &state.x_norm,
                &mut state.ffn_out,
                state.moe.as_mut().expect("MoE scratch on an MoE model"),
                &mut SectionClock::off(),
            );
        } else {
            Weight::matmul_many(
                &mut [
                    MatmulTarget::new(&layer.ffn_gate, cfg.ffn_size, &mut state.gate[..]),
                    MatmulTarget::new(&layer.ffn_up, cfg.ffn_size, &mut state.up[..]),
                ],
                cfg.n_embd,
                &state.x_norm,
            );
            match cfg.arch_flags.mlp_act {
                MlpActivation::Silu => ops::silu_inplace(&mut state.gate),
                MlpActivation::GeluTanh => ops::gelu_tanh_inplace(&mut state.gate),
            }
            ops::mul_inplace(&mut state.gate, &state.up);
            layer
                .ffn_down
                .matmul(cfg.n_embd, cfg.ffn_size, &state.gate, &mut state.ffn_out);
        }

        // 10a. Gemma 2: post-FFN RMSNorm before the residual add.
        if let Some(post_norm) = layer.post_ffn_norm.as_ref() {
            let scratch = &mut state.gate[..cfg.n_embd];
            ops::rmsnorm(&state.ffn_out, post_norm, cfg.rms_eps, scratch);
            state.ffn_out.copy_from_slice(scratch);
        }

        // 11. Residual.
        ops::add_inplace(&mut state.x, &state.ffn_out);

        // 11a. Gemma 4: the layer's scalar on the residual stream.
        if let Some(scale) = layer.layer_output_scale {
            ops::scale_inplace(&mut state.x, scale);
        }
    }

    // 12. Final RMSNorm + LM head.
    ops::rmsnorm(
        &state.x,
        &weights.output_norm,
        cfg.rms_eps,
        &mut state.x_norm,
    );
    weights
        .output
        .matmul(cfg.vocab_size, cfg.n_embd, &state.x_norm, &mut state.logits);

    // 12a. Gemma 2: soft-cap the final logits.
    if let Some(cap) = cfg.arch_flags.final_logit_softcap {
        ops::softcap_inplace(&mut state.logits, cap);
    }

    Ok(())
}

/// Scratch buffers reused across calls to [`forward_batch`]. Sized for a
/// specific `max_batch` × the model's projection widths. Allocated once
/// per scheduler boot; the per-tick batch size can be anything in
/// `1..=max_batch`.
pub struct BatchScratch {
    max_batch: usize,
    /// `[B, n_embd]` — holds the pre-matmul `x` for the Q/K/V projections,
    /// then the attn-out for the output projection, then the
    /// post-final-norm hidden state for the LM head. Reused across stages.
    x: Vec<f32>,
    /// `[B, q_proj_size]` — output of the Q matmul.
    q: Vec<f32>,
    /// `[B, kv_proj_size]` — output of the K matmul.
    k: Vec<f32>,
    /// `[B, kv_proj_size]` — output of the V matmul.
    v: Vec<f32>,
    /// `[B, n_embd]` — output of the attention output projection.
    attn_proj: Vec<f32>,
    /// `[B, ffn_size]` — output of the FFN gate matmul (in-place with the
    /// activation + element-wise mul against `up`).
    gate: Vec<f32>,
    /// `[B, ffn_size]` — output of the FFN up matmul.
    up: Vec<f32>,
    /// `[B, n_embd]` — output of the FFN down matmul.
    ffn_out: Vec<f32>,
    /// `[B, vocab_size]` — final logits, one row per session.
    logits: Vec<f32>,
    /// Mixture-of-experts scratch for `B` rows (`None` on a dense model).
    moe: Option<MoeScratch>,
}

impl BatchScratch {
    pub fn new(cfg: &LlamaConfig, max_batch: usize) -> Self {
        let big = max_batch.max(1);
        Self {
            max_batch: big,
            x: vec![0.0; big * cfg.n_embd],
            // Widest layer; `k` doubles as an `n_embd` scratch in
            // `forward_multi`.
            q: vec![0.0; big * cfg.max_q_dim()],
            k: vec![0.0; (big * cfg.max_kv_dim()).max(cfg.n_embd)],
            v: vec![0.0; big * cfg.max_kv_dim()],
            attn_proj: vec![0.0; big * cfg.n_embd],
            gate: vec![0.0; big * cfg.ffn_size],
            up: vec![0.0; big * cfg.ffn_size],
            ffn_out: vec![0.0; big * cfg.n_embd],
            logits: vec![0.0; big * cfg.vocab_size],
            moe: MoeScratch::for_config(cfg, big),
        }
    }
    /// Scratch for [`forward_multi_ext`] chunks that skip the LM head
    /// (image spans): every buffer but the `max_batch × vocab` logits.
    pub fn without_logits(cfg: &LlamaConfig, max_batch: usize) -> Self {
        let mut s = Self::new(
            &LlamaConfig {
                vocab_size: 0,
                ..cfg.clone()
            },
            max_batch,
        );
        s.logits = Vec::new();
        s
    }

    pub fn max_batch(&self) -> usize {
        self.max_batch
    }

    /// Per-row logits buffer. Sized `[max_batch, vocab_size]`. After
    /// [`forward_multi`] returns, the per-position logits live at
    /// `logits()[t * vocab_size .. (t+1) * vocab_size]` for
    /// `t in 0..tokens.len()`. After [`forward_batch`], the logits
    /// are scattered back into each session's `state.logits` so this
    /// buffer is just intermediate scratch.
    pub fn logits(&self) -> &[f32] {
        &self.logits
    }
}

/// One per-session input + mutable state slot for [`forward_batch`].
/// The scheduler builds a `Vec<SessionView>` from its session map
/// each tick.
pub struct SessionView<'a> {
    pub token: u32,
    pub position: usize,
    pub kv: &'a mut KvCache,
    pub state: &'a mut LlamaState,
}

/// Batched single-step forward for N concurrent sessions sharing one
/// `LlamaWeights`. Matches the math of N independent `forward()` calls
/// element-wise within numerical noise; the gather + scatter through
/// the batched matmul kernels is the win.
///
/// On entry `sessions[b].token` is the token to forward at
/// `sessions[b].position` against the session's own KV cache. On exit
/// each session's `state.logits` holds the next-token logits.
pub fn forward_batch(
    cfg: &LlamaConfig,
    weights: &LlamaWeights,
    scratch: &mut BatchScratch,
    sessions: &mut [SessionView<'_>],
) -> Result<(), EngineError> {
    let batch = sessions.len();
    if batch == 0 {
        return Ok(());
    }
    debug_assert!(
        batch <= scratch.max_batch,
        "batch {batch} exceeds scratch.max_batch {}",
        scratch.max_batch
    );

    // 1. Embedding lookup per session.
    for sv in sessions.iter_mut() {
        sv.state.reserve_positions(cfg, sv.position + 1);
        weights
            .token_embd
            .lookup_row(sv.token as usize, cfg.n_embd, &mut sv.state.x)?;
        if cfg.arch_flags.embedding_scale {
            let s = (cfg.n_embd as f32).sqrt();
            ops::scale_inplace(&mut sv.state.x, s);
        }
    }

    for layer_i in 0..cfg.n_layers {
        let layer = &weights.layers[layer_i];
        let g = cfg.layer(layer_i);
        let (q_dim, kv_dim) = (cfg.n_heads * g.head_dim, g.kv_dim());

        // 2 + 3. Per-session pre-attention RMSNorm into x_norm, then
        // gather into scratch.x for the batched Q/K/V projections.
        for (b, sv) in sessions.iter_mut().enumerate() {
            ops::rmsnorm(
                &sv.state.x,
                &layer.attn_norm,
                cfg.rms_eps,
                &mut sv.state.x_norm,
            );
            scratch.x[b * cfg.n_embd..(b + 1) * cfg.n_embd].copy_from_slice(&sv.state.x_norm);
        }

        {
            let mut targets = vec![
                MatmulTarget::new(&layer.attn_q, q_dim, &mut scratch.q[..batch * q_dim]),
                MatmulTarget::new(&layer.attn_k, kv_dim, &mut scratch.k[..batch * kv_dim]),
            ];
            if !g.v_from_k {
                targets.push(MatmulTarget::new(
                    &layer.attn_v,
                    kv_dim,
                    &mut scratch.v[..batch * kv_dim],
                ));
            }
            Weight::matmul_many_batched(
                &mut targets,
                cfg.n_embd,
                &scratch.x[..batch * cfg.n_embd],
                batch,
            );
        }

        // 4 + 5. Per-session: scatter Q/K/V back, RoPE on its own
        // position, KV cache append.
        for (b, sv) in sessions.iter_mut().enumerate() {
            sv.state.q[..q_dim].copy_from_slice(&scratch.q[b * q_dim..(b + 1) * q_dim]);
            sv.state.k[..kv_dim].copy_from_slice(&scratch.k[b * kv_dim..(b + 1) * kv_dim]);
            if !g.v_from_k {
                sv.state.v[..kv_dim].copy_from_slice(&scratch.v[b * kv_dim..(b + 1) * kv_dim]);
            }
            let position = sv.position;
            finish_qkv(
                cfg,
                layer_i,
                layer,
                &mut sv.state.q[..q_dim],
                &mut sv.state.k[..kv_dim],
                &mut sv.state.v[..kv_dim],
                position,
            );
            sv.kv.append(
                layer_i,
                position,
                &sv.state.k[..kv_dim],
                &sv.state.v[..kv_dim],
            )?;
        }

        // 6. Attention, per session against its own KV history, the
        //    sessions in parallel (each owns its scores and output).
        let attend_session = |sv: &mut SessionView<'_>| {
            let st = &mut *sv.state;
            attend(
                cfg,
                layer_i,
                sv.kv,
                &st.q[..q_dim],
                sv.position,
                sv.position,
                &mut st.scores,
                st.scores_per_head,
                &mut st.attn_out[..q_dim],
            );
        };
        if batch > 1 {
            use rayon::prelude::*;
            sessions.par_iter_mut().for_each(attend_session);
        } else {
            attend_session(&mut sessions[0]);
        }

        // 7. Gather attn_out (q_dim wide) into scratch.q, batched output projection.
        for (b, sv) in sessions.iter().enumerate() {
            scratch.q[b * q_dim..(b + 1) * q_dim].copy_from_slice(&sv.state.attn_out[..q_dim]);
        }
        layer.attn_output.matmul_batched(
            cfg.n_embd,
            q_dim,
            &scratch.q[..batch * q_dim],
            &mut scratch.attn_proj[..batch * cfg.n_embd],
            batch,
        );

        // 7a + 8. Per-session post-attn norm (Gemma 2) + residual.
        for (b, sv) in sessions.iter_mut().enumerate() {
            let attn_proj_row = &mut scratch.attn_proj[b * cfg.n_embd..(b + 1) * cfg.n_embd];
            if let Some(post_norm) = layer.post_attn_norm.as_ref() {
                // Use the session's own attn_out as scratch.
                let scratch_row: &mut [f32] = &mut sv.state.attn_out[..cfg.n_embd];
                ops::rmsnorm(attn_proj_row, post_norm, cfg.rms_eps, scratch_row);
                attn_proj_row.copy_from_slice(scratch_row);
            }
            ops::add_inplace(&mut sv.state.x, attn_proj_row);
        }

        // 9 + 10. Pre-FFN RMSNorm per session, gather, batched FFN.
        for (b, sv) in sessions.iter_mut().enumerate() {
            ops::rmsnorm(
                &sv.state.x,
                &layer.ffn_norm,
                cfg.rms_eps,
                &mut sv.state.x_norm,
            );
            scratch.x[b * cfg.n_embd..(b + 1) * cfg.n_embd].copy_from_slice(&sv.state.x_norm);
        }
        if let Some(moe) = layer.moe.as_ref() {
            moe_ffn_rows(
                cfg,
                moe,
                &scratch.x[..batch * cfg.n_embd],
                &mut scratch.ffn_out[..batch * cfg.n_embd],
                scratch.moe.as_mut().expect("MoE scratch on an MoE model"),
                &mut SectionClock::off(),
            );
        } else {
            Weight::matmul_many_batched(
                &mut [
                    MatmulTarget::new(
                        &layer.ffn_gate,
                        cfg.ffn_size,
                        &mut scratch.gate[..batch * cfg.ffn_size],
                    ),
                    MatmulTarget::new(
                        &layer.ffn_up,
                        cfg.ffn_size,
                        &mut scratch.up[..batch * cfg.ffn_size],
                    ),
                ],
                cfg.n_embd,
                &scratch.x[..batch * cfg.n_embd],
                batch,
            );
            for b in 0..batch {
                let gate_row = &mut scratch.gate[b * cfg.ffn_size..(b + 1) * cfg.ffn_size];
                let up_row = &scratch.up[b * cfg.ffn_size..(b + 1) * cfg.ffn_size];
                match cfg.arch_flags.mlp_act {
                    MlpActivation::Silu => ops::silu_inplace(gate_row),
                    MlpActivation::GeluTanh => ops::gelu_tanh_inplace(gate_row),
                }
                ops::mul_inplace(gate_row, up_row);
            }
            layer.ffn_down.matmul_batched(
                cfg.n_embd,
                cfg.ffn_size,
                &scratch.gate[..batch * cfg.ffn_size],
                &mut scratch.ffn_out[..batch * cfg.n_embd],
                batch,
            );
        }

        // 10a + 11. Per-session post-FFN norm (Gemma 2) + residual.
        for (b, sv) in sessions.iter_mut().enumerate() {
            let ffn_row = &mut scratch.ffn_out[b * cfg.n_embd..(b + 1) * cfg.n_embd];
            if let Some(post_norm) = layer.post_ffn_norm.as_ref() {
                let scratch_row = &mut sv.state.gate[..cfg.n_embd];
                ops::rmsnorm(ffn_row, post_norm, cfg.rms_eps, scratch_row);
                ffn_row.copy_from_slice(scratch_row);
            }
            ops::add_inplace(&mut sv.state.x, ffn_row);
            if let Some(scale) = layer.layer_output_scale {
                ops::scale_inplace(&mut sv.state.x, scale);
            }
        }
    }

    // 12. Final RMSNorm per session, gather, batched LM head.
    for (b, sv) in sessions.iter_mut().enumerate() {
        ops::rmsnorm(
            &sv.state.x,
            &weights.output_norm,
            cfg.rms_eps,
            &mut sv.state.x_norm,
        );
        scratch.x[b * cfg.n_embd..(b + 1) * cfg.n_embd].copy_from_slice(&sv.state.x_norm);
    }
    weights.output.matmul_batched(
        cfg.vocab_size,
        cfg.n_embd,
        &scratch.x[..batch * cfg.n_embd],
        &mut scratch.logits[..batch * cfg.vocab_size],
        batch,
    );

    // Scatter logits + final Gemma 2 soft-cap per session.
    for (b, sv) in sessions.iter_mut().enumerate() {
        let logits_row = &scratch.logits[b * cfg.vocab_size..(b + 1) * cfg.vocab_size];
        sv.state.logits.copy_from_slice(logits_row);
        if let Some(cap) = cfg.arch_flags.final_logit_softcap {
            ops::softcap_inplace(&mut sv.state.logits, cap);
        }
    }

    Ok(())
}

/// **Speculative-decoding slice 1:** T-position forward pass for ONE
/// session. Same numerical result as T sequential `forward()` calls
/// for tokens `tokens[0..T]` at positions `start_position..start_position+T`;
/// the win is that every per-row matmul (Q/K/V projections, output
/// projection, FFN gate/up/down, LM head) is batched across T, so
/// the dequant-once + NEON-broadcast batched dot kernels carry their
/// own weight reuse across all T rows.
///
/// Attention stays per-row: each row at position `start+t` causally
/// attends to KV positions `[0, start+t]`, which requires the KV
/// writes for positions `start..start+t-1` to be visible before
/// row t's attention runs. That dependency chain serializes the
/// attention but the matmul savings dominate at the K values that
/// matter for spec decoding (typically 4-8 draft tokens).
///
/// Output layout: per-position logits land in `scratch.logits[t*vocab..(t+1)*vocab]`.
/// The caller slices to extract each row.
///
/// Preconditions:
///   - `tokens.len() <= scratch.max_batch`
///   - `start_position + tokens.len() <= session_ctx` (KV cache capacity)
///   - `kv` has the layer count + per-layer KV-head dim matching `cfg`
pub fn forward_multi(
    cfg: &LlamaConfig,
    weights: &LlamaWeights,
    kv: &mut KvCache,
    state: &mut LlamaState,
    scratch: &mut BatchScratch,
    tokens: &[u32],
    start_position: usize,
) -> Result<(), EngineError> {
    forward_multi_ext(
        cfg,
        weights,
        kv,
        state,
        scratch,
        tokens,
        start_position,
        None,
        true,
    )
}

/// [`forward_multi`] for one image's span, or any chunk whose logits
/// nobody reads:
///
/// - `image_rows` (`tokens.len() × n_embd`): the rows replace the token
///   embeddings (unscaled — they are the projector's output), and every
///   row attends every row of the chunk, its window still measured from
///   its own position. All of the chunk's K/V are written before any row
///   attends, so a sliding layer's ring needs `tokens.len()` rows of
///   slack.
/// - `want_logits = false` skips the final norm and LM head (the
///   scratch may then be one built by [`BatchScratch::without_logits`]).
#[allow(clippy::too_many_arguments)]
pub fn forward_multi_ext(
    cfg: &LlamaConfig,
    weights: &LlamaWeights,
    kv: &mut KvCache,
    state: &mut LlamaState,
    scratch: &mut BatchScratch,
    tokens: &[u32],
    start_position: usize,
    image_rows: Option<&[f32]>,
    want_logits: bool,
) -> Result<(), EngineError> {
    let t_count = tokens.len();
    if t_count == 0 {
        return Ok(());
    }
    state.reserve_positions(cfg, start_position + t_count);
    debug_assert!(
        t_count <= scratch.max_batch,
        "t_count {t_count} exceeds scratch.max_batch {}",
        scratch.max_batch
    );

    let n_embd = cfg.n_embd;

    // 1. Embedding lookup per t into `scratch.x` (= the T-row residual
    //    stream), or an image's projector rows as they are.
    if let Some(rows) = image_rows {
        if rows.len() != t_count * n_embd {
            return Err(EngineError::MalformedConfig(format!(
                "image span: {} values for {t_count} rows of {n_embd}",
                rows.len()
            )));
        }
        scratch.x[..t_count * n_embd].copy_from_slice(rows);
    } else {
        for (t, &tok) in tokens.iter().enumerate() {
            let row = &mut scratch.x[t * n_embd..(t + 1) * n_embd];
            weights.token_embd.lookup_row(tok as usize, n_embd, row)?;
            if cfg.arch_flags.embedding_scale {
                let s = (n_embd as f32).sqrt();
                ops::scale_inplace(row, s);
            }
        }
    }
    let bidirectional = image_rows.is_some();
    let last_position = start_position + t_count - 1;
    let mut clock = SectionClock::new();

    for layer_i in 0..cfg.n_layers {
        let layer = &weights.layers[layer_i];
        let g = cfg.layer(layer_i);
        let (q_dim, kv_dim) = (cfg.n_heads * g.head_dim, g.kv_dim());

        // 2. Per-row pre-attention RMSNorm into `scratch.attn_proj`. We borrow
        //    `scratch.attn_proj` here as the "T-row x_norm" buffer; it's free
        //    between RMSNorm and the batched output-projection step below.
        for t in 0..t_count {
            let off = t * n_embd;
            ops::rmsnorm(
                &scratch.x[off..off + n_embd],
                &layer.attn_norm,
                cfg.rms_eps,
                &mut scratch.attn_proj[off..off + n_embd],
            );
        }

        // 3. Batched Q/K/V projections across T rows, in one fused call.
        {
            let mut targets = vec![
                MatmulTarget::new(&layer.attn_q, q_dim, &mut scratch.q[..t_count * q_dim]),
                MatmulTarget::new(&layer.attn_k, kv_dim, &mut scratch.k[..t_count * kv_dim]),
            ];
            if !g.v_from_k {
                targets.push(MatmulTarget::new(
                    &layer.attn_v,
                    kv_dim,
                    &mut scratch.v[..t_count * kv_dim],
                ));
            }
            Weight::matmul_many_batched(
                &mut targets,
                n_embd,
                &scratch.attn_proj[..t_count * n_embd],
                t_count,
            );
        }
        clock.mark(0);

        // 4 + 5 + 6. RoPE, KV append, attention; afterwards
        // `scratch.q[t * q_dim..(t + 1) * q_dim]` holds row t's attention
        // output (Q is consumed by its own row's attention, so the slot
        // is free).
        //
        // Every row's K/V go into the cache first, in row order, then
        // the rows attend in parallel: row t reads positions up to its
        // own (an image span's rows up to the span's last), all written
        // by then. That needs the chunk's writes not to evict a sliding
        // ring row an earlier row of the chunk still attends; when the
        // ring is too short for that, the rows run one at a time with
        // each row's append just before its attention, as before.
        if bidirectional || chunk_fits_ring(cfg, kv, layer_i, last_position, t_count) {
            for t in 0..t_count {
                let position = start_position + t;
                let (q_off, k_off) = (t * q_dim, t * kv_dim);
                finish_qkv(
                    cfg,
                    layer_i,
                    layer,
                    &mut scratch.q[q_off..q_off + q_dim],
                    &mut scratch.k[k_off..k_off + kv_dim],
                    &mut scratch.v[k_off..k_off + kv_dim],
                    position,
                );
                kv.append(
                    layer_i,
                    position,
                    &scratch.k[k_off..k_off + kv_dim],
                    &scratch.v[k_off..k_off + kv_dim],
                )?;
            }
            clock.mark(1);
            attend_rows(
                cfg,
                layer_i,
                kv,
                &mut scratch.q[..t_count * q_dim],
                q_dim,
                start_position,
                bidirectional.then_some(last_position),
            );
            clock.mark(2);
        } else {
            for t in 0..t_count {
                let position = start_position + t;
                let (q_off, k_off) = (t * q_dim, t * kv_dim);
                finish_qkv(
                    cfg,
                    layer_i,
                    layer,
                    &mut scratch.q[q_off..q_off + q_dim],
                    &mut scratch.k[k_off..k_off + kv_dim],
                    &mut scratch.v[k_off..k_off + kv_dim],
                    position,
                );
                kv.append(
                    layer_i,
                    position,
                    &scratch.k[k_off..k_off + kv_dim],
                    &scratch.v[k_off..k_off + kv_dim],
                )?;
                clock.mark(1);
                let scores_per_head = state.scores_per_head;
                attend(
                    cfg,
                    layer_i,
                    kv,
                    &scratch.q[q_off..q_off + q_dim],
                    position,
                    position,
                    &mut state.scores,
                    scores_per_head,
                    &mut state.attn_out[..q_dim],
                );
                scratch.q[q_off..q_off + q_dim].copy_from_slice(&state.attn_out[..q_dim]);
                clock.mark(2);
            }
        }

        // 7. Batched output projection: T × q_dim → T × n_embd.
        layer.attn_output.matmul_batched(
            n_embd,
            q_dim,
            &scratch.q[..t_count * q_dim],
            &mut scratch.attn_proj[..t_count * n_embd],
            t_count,
        );

        // 7a. Per-row post-attention RMSNorm (Gemma 2 only). We reuse
        //     `scratch.k[..n_embd]` per row as the scratch buffer.
        if let Some(post_norm) = layer.post_attn_norm.as_ref() {
            for t in 0..t_count {
                let off = t * n_embd;
                ops::rmsnorm(
                    &scratch.attn_proj[off..off + n_embd],
                    post_norm,
                    cfg.rms_eps,
                    &mut scratch.k[..n_embd],
                );
                scratch.attn_proj[off..off + n_embd].copy_from_slice(&scratch.k[..n_embd]);
            }
        }

        // 8. Residual: scratch.x += scratch.attn_proj, row by row.
        for t in 0..t_count {
            let off = t * n_embd;
            let (x_row, proj_row) = (
                &mut scratch.x[off..off + n_embd],
                &scratch.attn_proj[off..off + n_embd],
            );
            ops::add_inplace(x_row, proj_row);
        }

        clock.mark(3);

        // 9. Per-row pre-FFN RMSNorm into scratch.attn_proj (reused as
        //    the [T, n_embd] FFN-input buffer).
        for t in 0..t_count {
            let off = t * n_embd;
            ops::rmsnorm(
                &scratch.x[off..off + n_embd],
                &layer.ffn_norm,
                cfg.rms_eps,
                &mut scratch.attn_proj[off..off + n_embd],
            );
        }

        // 10. *GLU MLP, batched across T; gate and up in one call, or
        //     the rows routed through their experts.
        if let Some(moe) = layer.moe.as_ref() {
            clock.mark(SEC_FFN);
            moe_ffn_rows(
                cfg,
                moe,
                &scratch.attn_proj[..t_count * n_embd],
                &mut scratch.ffn_out[..t_count * n_embd],
                scratch.moe.as_mut().expect("MoE scratch on an MoE model"),
                &mut clock,
            );
        } else {
            Weight::matmul_many_batched(
                &mut [
                    MatmulTarget::new(
                        &layer.ffn_gate,
                        cfg.ffn_size,
                        &mut scratch.gate[..t_count * cfg.ffn_size],
                    ),
                    MatmulTarget::new(
                        &layer.ffn_up,
                        cfg.ffn_size,
                        &mut scratch.up[..t_count * cfg.ffn_size],
                    ),
                ],
                n_embd,
                &scratch.attn_proj[..t_count * n_embd],
                t_count,
            );
            match cfg.arch_flags.mlp_act {
                MlpActivation::Silu => {
                    ops::silu_inplace(&mut scratch.gate[..t_count * cfg.ffn_size])
                }
                MlpActivation::GeluTanh => {
                    ops::gelu_tanh_inplace(&mut scratch.gate[..t_count * cfg.ffn_size])
                }
            }
            ops::mul_inplace(
                &mut scratch.gate[..t_count * cfg.ffn_size],
                &scratch.up[..t_count * cfg.ffn_size],
            );
            layer.ffn_down.matmul_batched(
                n_embd,
                cfg.ffn_size,
                &scratch.gate[..t_count * cfg.ffn_size],
                &mut scratch.ffn_out[..t_count * n_embd],
                t_count,
            );
        }

        // 10a. Per-row post-FFN RMSNorm (Gemma 2 only).
        if let Some(post_norm) = layer.post_ffn_norm.as_ref() {
            for t in 0..t_count {
                let off = t * n_embd;
                ops::rmsnorm(
                    &scratch.ffn_out[off..off + n_embd],
                    post_norm,
                    cfg.rms_eps,
                    &mut scratch.k[..n_embd],
                );
                scratch.ffn_out[off..off + n_embd].copy_from_slice(&scratch.k[..n_embd]);
            }
        }

        // 11. Residual: scratch.x += scratch.ffn_out.
        for t in 0..t_count {
            let off = t * n_embd;
            let (x_row, ffn_row) = (
                &mut scratch.x[off..off + n_embd],
                &scratch.ffn_out[off..off + n_embd],
            );
            ops::add_inplace(x_row, ffn_row);
        }

        // 11a. Gemma 4: the layer's scalar on the residual stream.
        if let Some(scale) = layer.layer_output_scale {
            ops::scale_inplace(&mut scratch.x[..t_count * n_embd], scale);
        }
        clock.mark(SEC_FFN);
    }

    if !want_logits {
        clock.log("forward_multi", t_count, start_position);
        return Ok(());
    }

    // 12. Final RMSNorm + LM head, batched across T.
    for t in 0..t_count {
        let off = t * n_embd;
        ops::rmsnorm(
            &scratch.x[off..off + n_embd],
            &weights.output_norm,
            cfg.rms_eps,
            &mut scratch.attn_proj[off..off + n_embd],
        );
    }
    weights.output.matmul_batched(
        cfg.vocab_size,
        n_embd,
        &scratch.attn_proj[..t_count * n_embd],
        &mut scratch.logits[..t_count * cfg.vocab_size],
        t_count,
    );

    // 12a. Gemma 2 final-logit soft-cap, per row.
    if let Some(cap) = cfg.arch_flags.final_logit_softcap {
        for t in 0..t_count {
            let off = t * cfg.vocab_size;
            ops::softcap_inplace(&mut scratch.logits[off..off + cfg.vocab_size], cap);
        }
    }
    clock.mark(5);
    clock.log("forward_multi", t_count, start_position);

    Ok(())
}

/// The rotation angle of pair `k` at `pos`: `pos * freq`, divided by
/// the pair's frequency factor when the model carries them. The same f32
/// expression as `aalpaca_kernels_metal::ops::rope_table_with_factors`,
/// so the CPU and Metal rotations agree bit for bit.
#[inline]
fn rope_angle(pos: f32, freq: f32, factors: Option<&[f32]>, k: usize) -> f32 {
    match factors {
        Some(f) => (pos * freq) / f[k],
        None => pos * freq,
    }
}

/// RoPE on the first `rope_dim` elements of each head (NeoX pairing),
/// with optional per-pair frequency divisors (`rope_dim / 2` of them).
fn partial_rope_neox(
    x: &mut [f32],
    n_heads: usize,
    head_dim: usize,
    rope_dim: usize,
    position: usize,
    theta_base: f32,
    factors: Option<&[f32]>,
) {
    let half = rope_dim / 2;
    debug_assert!(factors.is_none_or(|f| f.len() == half));
    let pos = position as f32;
    for h in 0..n_heads {
        let base = h * head_dim;
        for k in 0..half {
            let freq = theta_base.powf(-2.0 * k as f32 / rope_dim as f32);
            let (s, c) = rope_angle(pos, freq, factors, k).sin_cos();
            let (a, b) = (x[base + k], x[base + k + half]);
            x[base + k] = a * c - b * s;
            x[base + k + half] = a * s + b * c;
        }
    }
}

/// RoPE on the first `rope_dim` elements of each head (Llama's
/// interleaved pairing), with optional per-pair frequency divisors.
fn partial_rope(
    x: &mut [f32],
    n_heads: usize,
    head_dim: usize,
    rope_dim: usize,
    position: usize,
    theta_base: f32,
    factors: Option<&[f32]>,
) {
    debug_assert!(rope_dim <= head_dim);
    debug_assert_eq!(rope_dim % 2, 0);
    let half = rope_dim / 2;
    debug_assert!(factors.is_none_or(|f| f.len() == half));
    let pos = position as f32;
    for h in 0..n_heads {
        let base = h * head_dim;
        for k in 0..half {
            let freq = theta_base.powf(-2.0 * k as f32 / rope_dim as f32);
            let angle = rope_angle(pos, freq, factors, k);
            let (s, c) = angle.sin_cos();
            let i0 = base + 2 * k;
            let i1 = i0 + 1;
            let a = x[i0];
            let b = x[i1];
            x[i0] = a * c - b * s;
            x[i1] = a * s + b * c;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::config::{ArchFlags, LlamaConfig};
    use super::super::kv_cache::KvCache;
    use super::{BatchScratch, LlamaState, attend, attend_rows, forward_multi_ext, rope_heads};
    use super::{
        MoeScratch, SectionClock, SessionView, forward, forward_batch, moe_ffn_reference,
        moe_ffn_rows, top_k_experts,
    };
    use crate::llama::config::MoeConfig;
    use crate::llama::weights::{MoeWeights, Raw, Weight};

    /// `top_k_experts`: the `k` largest probabilities, largest first,
    /// with their indices; a tie keeps the lower index first.
    #[test]
    fn top_k_experts_picks_the_largest_first() {
        let p = [0.1f32, 0.4, 0.05, 0.3, 0.15];
        assert_eq!(top_k_experts(&p, 2), vec![(1, 0.4), (3, 0.3)]);
        assert_eq!(top_k_experts(&p, 3), vec![(1, 0.4), (3, 0.3), (4, 0.15)]);
        let tie = [0.25f32, 0.5, 0.25];
        assert_eq!(top_k_experts(&tie, 2), vec![(1, 0.5), (0, 0.25)]);
    }

    /// A 4-wide model with three experts of width 2, two used per row.
    fn moe_cfg(n_embd: usize, n_expert: usize, n_used: usize, ffn_expert: usize) -> LlamaConfig {
        let mut cfg = crate::llama::test_support::tiny_cfg(64);
        cfg.n_embd = n_embd;
        cfg.arch_flags.moe = Some(MoeConfig {
            n_expert,
            n_used,
            ffn_expert,
        });
        cfg
    }

    fn pattern(n: usize, seed: f32) -> Vec<f32> {
        (0..n)
            .map(|i| ((i as f32 + seed) * 0.731).sin() * 0.5)
            .collect()
    }

    /// F32 experts: the router is the identity on the first three input
    /// dimensions, so the rows below pick overlapping expert pairs
    /// ({0,1}, {2,1}, {0,2}, {2,0}).
    fn f32_experts(cfg: &LlamaConfig, seed: f32) -> MoeWeights {
        let m = cfg.arch_flags.moe.unwrap();
        let n = cfg.n_embd;
        let mut router = vec![0.0f32; m.n_expert * n];
        for e in 0..m.n_expert {
            router[e * n + e % n] = 1.0;
        }
        MoeWeights {
            router: Weight::F32(router),
            gate_exps: Weight::F32(pattern(m.n_expert * m.ffn_expert * n, seed)),
            up_exps: Weight::F32(pattern(m.n_expert * m.ffn_expert * n, seed + 100.0)),
            down_exps: Weight::F32(pattern(m.n_expert * n * m.ffn_expert, seed + 200.0)),
            n_expert: m.n_expert,
            n_used: m.n_used,
            ffn_expert: m.ffn_expert,
        }
    }

    fn w_f32(w: &Weight) -> &[f32] {
        match w {
            Weight::F32(v) => v,
            _ => unreachable!(),
        }
    }

    /// Four rows routed to overlapping expert sets through
    /// `moe_ffn_rows`, against the routing done by hand in f64: softmax,
    /// top two, weights renormalised over the pair, SwiGLU per expert,
    /// weighted sum. Each row is also bit-identical to the single-token
    /// reference (F32 weights take the same dots batched or not).
    #[test]
    fn grouped_experts_bucket_and_scatter_rows_by_hand() {
        let cfg = moe_cfg(4, 3, 2, 2);
        let moe = f32_experts(&cfg, 1.0);
        let (n, fe) = (4usize, 2usize);
        let x: Vec<f32> = vec![
            3.0, 2.0, 0.0, 0.1, // experts 0, 1
            0.0, 2.0, 3.0, 0.0, // experts 2, 1
            3.0, 0.0, 2.0, 0.0, // experts 0, 2
            1.2, 1.0, 1.5, 0.0, // experts 2, 0
        ];
        let want_sets = [[0usize, 1], [2, 1], [0, 2], [2, 0]];
        let mut scratch = MoeScratch::for_config(&cfg, 4).unwrap();
        let mut got = vec![0.0f32; 4 * n];
        moe_ffn_rows(
            &cfg,
            &moe,
            &x,
            &mut got,
            &mut scratch,
            &mut SectionClock::off(),
        );
        // Expert 0 serves rows 0, 2, 3; expert 1 rows 0, 1; expert 2 rows 1, 2, 3.
        assert_eq!(&scratch.count[..], &[3, 2, 3]);
        assert_eq!(&scratch.slot_row[..8], &[0, 2, 3, 0, 1, 1, 2, 3]);

        let (gate, up, down) = (
            w_f32(&moe.gate_exps),
            w_f32(&moe.up_exps),
            w_f32(&moe.down_exps),
        );
        for t in 0..4 {
            let xr: Vec<f64> = x[t * n..(t + 1) * n].iter().map(|&v| v as f64).collect();
            // Router logits are the first three inputs.
            let logits = &xr[..3];
            let m = logits.iter().cloned().fold(f64::MIN, f64::max);
            let z: f64 = logits.iter().map(|l| (l - m).exp()).sum();
            let probs: Vec<f64> = logits.iter().map(|l| (l - m).exp() / z).collect();
            let set = want_sets[t];
            assert!(probs[set[0]] > probs[set[1]]);
            let total = probs[set[0]] + probs[set[1]];
            let mut want = vec![0.0f64; n];
            for &e in &set {
                let mut h = vec![0.0f64; fe];
                for (j, hj) in h.iter_mut().enumerate() {
                    let row = e * fe * n + j * n;
                    let g: f64 = (0..n).map(|i| gate[row + i] as f64 * xr[i]).sum();
                    let u: f64 = (0..n).map(|i| up[row + i] as f64 * xr[i]).sum();
                    *hj = g / (1.0 + (-g).exp()) * u;
                }
                for (o, wo) in want.iter_mut().enumerate() {
                    let row = e * n * fe + o * fe;
                    let d: f64 = (0..fe).map(|j| down[row + j] as f64 * h[j]).sum();
                    *wo += probs[e] / total * d;
                }
            }
            for o in 0..n {
                let g = got[t * n + o] as f64;
                assert!(
                    (g - want[o]).abs() < 1e-5,
                    "row {t} out {o}: {g} vs hand {}",
                    want[o]
                );
            }

            let (mut router, mut gt, mut ut, mut tmp, mut one) = (
                vec![0.0; 3],
                vec![0.0; fe],
                vec![0.0; fe],
                vec![0.0; n],
                vec![0.0; n],
            );
            moe_ffn_reference(
                &cfg,
                &moe,
                &x[t * n..(t + 1) * n],
                &mut router,
                &mut gt,
                &mut ut,
                &mut tmp,
                &mut one,
            );
            for o in 0..n {
                assert_eq!(
                    got[t * n + o].to_bits(),
                    one[o].to_bits(),
                    "row {t} out {o}"
                );
            }
        }
    }

    /// Q8_0 bytes for `rows` rows of `n_in` (power-of-two scales, so
    /// every value is exact in f16).
    fn q8_0_rows(rows: usize, n_in: usize, seed: u32) -> Weight {
        let mut b = Vec::new();
        let mut state = seed.wrapping_mul(2654435761).wrapping_add(1);
        for r in 0..rows {
            for blk in 0..n_in / 32 {
                let d = half::f16::from_f32(1.0 / (64 << ((r + blk) % 3)) as f32);
                b.extend_from_slice(&d.to_bits().to_le_bytes());
                for _ in 0..32 {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    b.push((state % 255) as u8);
                }
            }
        }
        Weight::Q8_0(Raw::owned(b))
    }

    /// Quantised experts through the int8 drivers: one row is the
    /// single-token reference bit for bit (the fused gate/up driver and
    /// the batched down at one row take the same dots on the same
    /// quantised input); four rows, whose experts get several rows each
    /// and so go through the batched tiles, agree to the tiles'
    /// accumulation order.
    #[test]
    fn quantised_experts_match_the_single_token_reference() {
        let (n, ne, k, fe) = (64usize, 6usize, 3usize, 32usize);
        let cfg = moe_cfg(n, ne, k, fe);
        let moe = MoeWeights {
            router: Weight::F32(pattern(ne * n, 7.0)),
            gate_exps: q8_0_rows(ne * fe, n, 1),
            up_exps: q8_0_rows(ne * fe, n, 2),
            down_exps: q8_0_rows(ne * n, fe, 3),
            n_expert: ne,
            n_used: k,
            ffn_expert: fe,
        };
        let rows = 4;
        let x = pattern(rows * n, 3.0);
        let mut reference = vec![0.0f32; rows * n];
        for t in 0..rows {
            let (mut router, mut gt, mut ut, mut tmp) =
                (vec![0.0; ne], vec![0.0; fe], vec![0.0; fe], vec![0.0; n]);
            moe_ffn_reference(
                &cfg,
                &moe,
                &x[t * n..(t + 1) * n],
                &mut router,
                &mut gt,
                &mut ut,
                &mut tmp,
                &mut reference[t * n..(t + 1) * n],
            );
        }
        let mut scratch = MoeScratch::for_config(&cfg, rows).unwrap();
        for t in 0..rows {
            let mut one = vec![0.0f32; n];
            moe_ffn_rows(
                &cfg,
                &moe,
                &x[t * n..(t + 1) * n],
                &mut one,
                &mut scratch,
                &mut SectionClock::off(),
            );
            for o in 0..n {
                assert_eq!(
                    one[o].to_bits(),
                    reference[t * n + o].to_bits(),
                    "row {t} out {o}"
                );
            }
        }
        let mut got = vec![0.0f32; rows * n];
        moe_ffn_rows(
            &cfg,
            &moe,
            &x,
            &mut got,
            &mut scratch,
            &mut SectionClock::off(),
        );
        let scale = reference.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        for (i, (g, r)) in got.iter().zip(&reference).enumerate() {
            assert!(
                (g - r).abs() <= 1e-4 * scale,
                "element {i}: batched {g} vs reference {r}"
            );
        }
    }

    /// Past position 8192 on the CPU path. The attention scores were
    /// sized `min(context_length, 8192)` per head whatever the session's
    /// window, so a decode step beyond 8192 indexed past them and the
    /// process aborted (S3 found it on a 32K prompt). A tiny model with a
    /// window of 8200: the prompt is prefilled in 512-token chunks with
    /// every row's logits kept as the reference, then the same prompt's
    /// first 8190 tokens again and the rest decoded one token at a time,
    /// once through `forward` on a state sized for the default window
    /// (4096, which has to grow) and once through the multi-session step
    /// on a state sized for the session's; the logits at each decoded
    /// position equal the prefill's bit for bit (F32 weights).
    #[test]
    fn cpu_forward_runs_past_position_8192() {
        let window = 8200;
        let cfg = crate::llama::test_support::tiny_cfg(window);
        let weights = crate::llama::test_support::tiny_weights(&cfg);
        let v = cfg.vocab_size;
        let tokens: Vec<u32> = (0..window).map(|i| ((i * 7 + 3) % 8) as u32).collect();
        let chunk = 512;
        let prefill = |state: &mut LlamaState, kv: &mut KvCache, upto: usize| {
            let mut scratch = BatchScratch::new(&cfg, chunk);
            let mut rows = Vec::new();
            for start in (0..upto).step_by(chunk) {
                let end = (start + chunk).min(upto);
                forward_multi_ext(
                    &cfg,
                    &weights,
                    kv,
                    state,
                    &mut scratch,
                    &tokens[start..end],
                    start,
                    None,
                    true,
                )
                .unwrap();
                rows.extend_from_slice(&scratch.logits()[..(end - start) * v]);
            }
            rows
        };
        let mut kv = KvCache::for_config(&cfg, window, chunk);
        let mut state = LlamaState::with_context(&cfg, window);
        let want = prefill(&mut state, &mut kv, window);

        let from = 8190;
        let check = |pos: usize, got: &[f32], path: &str| {
            for (i, (g, w)) in got.iter().zip(&want[pos * v..(pos + 1) * v]).enumerate() {
                assert_eq!(g.to_bits(), w.to_bits(), "{path} position {pos} logit {i}");
            }
        };

        let mut kv = KvCache::for_config(&cfg, window, chunk);
        let mut state = LlamaState::new(&cfg);
        assert_eq!(state.score_positions(), 4096);
        prefill(&mut state, &mut kv, from);
        for (pos, &t) in tokens.iter().enumerate().skip(from) {
            forward(&cfg, &weights, &mut kv, &mut state, t, pos).unwrap();
            check(pos, &state.logits, "forward");
        }
        assert_eq!(state.score_positions(), window);

        let mut kv = KvCache::for_config(&cfg, window, chunk);
        let mut state = LlamaState::with_context(&cfg, window);
        prefill(&mut state, &mut kv, from);
        let mut batch = BatchScratch::new(&cfg, 1);
        for (pos, &t) in tokens.iter().enumerate().skip(from) {
            let mut views = [SessionView {
                token: t,
                position: pos,
                kv: &mut kv,
                state: &mut state,
            }];
            forward_batch(&cfg, &weights, &mut batch, &mut views).unwrap();
            check(pos, &state.logits, "forward_batch");
        }
        assert_eq!(state.score_positions(), window, "sized once, never grown");
    }

    /// A tiny MoE model with F32 weights: the prompt-chunk forward and
    /// the multi-session step agree bit for bit with the single-token
    /// forward (F32 weights take the same dot batched or not, so this
    /// pins the routing, bucketing and scatter on every path).
    #[test]
    fn moe_prefill_and_batched_decode_match_single_token_forward() {
        let mut cfg = crate::llama::test_support::tiny_cfg(64);
        cfg.arch_flags.moe = Some(MoeConfig {
            n_expert: 4,
            n_used: 2,
            ffn_expert: 6,
        });
        let mut weights = crate::llama::test_support::tiny_weights(&cfg);
        for (i, layer) in weights.layers.iter_mut().enumerate() {
            let mut moe = f32_experts(&cfg, 10.0 * i as f32);
            moe.router = Weight::F32(pattern(4 * cfg.n_embd, 5.0 + i as f32));
            layer.moe = Some(moe);
        }
        let tokens: Vec<u32> = (0..9).map(|i| (i * 5 + 2) % 8).collect();
        let v = cfg.vocab_size;

        let mut kv = KvCache::for_config(&cfg, 64, 64);
        let mut state = LlamaState::new(&cfg);
        let mut want = Vec::new();
        for (p, &t) in tokens.iter().enumerate() {
            forward(&cfg, &weights, &mut kv, &mut state, t, p).unwrap();
            want.extend_from_slice(&state.logits);
        }

        let mut kv = KvCache::for_config(&cfg, 64, 64);
        let mut state = LlamaState::new(&cfg);
        let mut scratch = BatchScratch::new(&cfg, tokens.len());
        forward_multi_ext(
            &cfg,
            &weights,
            &mut kv,
            &mut state,
            &mut scratch,
            &tokens,
            0,
            None,
            true,
        )
        .unwrap();
        for (i, (g, w)) in scratch.logits()[..tokens.len() * v]
            .iter()
            .zip(&want)
            .enumerate()
        {
            assert_eq!(g.to_bits(), w.to_bits(), "prefill logit {i}");
        }

        // Three sessions, each fed the same prompt from a different
        // offset, stepped together; each must match its own solo run.
        let mut kvs: Vec<KvCache> = (0..3).map(|_| KvCache::for_config(&cfg, 64, 64)).collect();
        let mut states: Vec<LlamaState> = (0..3).map(|_| LlamaState::new(&cfg)).collect();
        let mut batch_scratch = BatchScratch::new(&cfg, 3);
        for step in 0..6 {
            let mut views: Vec<SessionView<'_>> = kvs
                .iter_mut()
                .zip(states.iter_mut())
                .enumerate()
                .map(|(b, (kv, state))| SessionView {
                    token: tokens[step + b],
                    position: step,
                    kv,
                    state,
                })
                .collect();
            forward_batch(&cfg, &weights, &mut batch_scratch, &mut views).unwrap();
        }
        for b in 0..3 {
            let mut kv = KvCache::for_config(&cfg, 64, 64);
            let mut st = LlamaState::new(&cfg);
            for step in 0..6 {
                forward(&cfg, &weights, &mut kv, &mut st, tokens[step + b], step).unwrap();
            }
            for (i, (g, w)) in states[b].logits.iter().zip(&st.logits).enumerate() {
                assert_eq!(g.to_bits(), w.to_bits(), "session {b} logit {i}");
            }
        }
    }

    /// `attend_rows` (parallel over rows, per-thread scratch with each
    /// row's own score stride) against the serial per-row `attend` with
    /// the state's fixed stride, bit for bit: causal rows, an image
    /// span's rows (every row up to the last), and a sliding layer.
    #[test]
    fn parallel_attention_rows_match_serial_bit_for_bit() {
        for window in [None, Some(7)] {
            let mut cfg = crate::llama::test_support::tiny_cfg(64);
            cfg.arch_flags.sliding_window = window;
            cfg.arch_flags.sliding_layer_stride = 1;
            let (q_dim, kv_dim) = (cfg.q_proj_size(), cfg.kv_proj_size());
            let positions = 45;
            let mut kv = KvCache::for_config(&cfg, 64, 64);
            for p in 0..positions {
                let k: Vec<f32> = (0..kv_dim)
                    .map(|i| ((p * 7 + i) as f32 * 0.37).sin())
                    .collect();
                let v: Vec<f32> = (0..kv_dim)
                    .map(|i| ((p * 5 + i) as f32 * 0.21).cos())
                    .collect();
                kv.append(0, p, &k, &v).unwrap();
            }
            let (start, rows) = (8usize, 37usize);
            let q: Vec<f32> = (0..rows * q_dim)
                .map(|i| (i as f32 * 0.13).sin() * 2.0)
                .collect();
            for last in [None, Some(start + rows - 1)] {
                let mut state = LlamaState::new(&cfg);
                let mut want = q.clone();
                for t in 0..rows {
                    let sph = state.scores_per_head;
                    let position = start + t;
                    attend(
                        &cfg,
                        0,
                        &kv,
                        &q[t * q_dim..(t + 1) * q_dim],
                        position,
                        last.unwrap_or(position),
                        &mut state.scores,
                        sph,
                        &mut state.attn_out[..q_dim],
                    );
                    want[t * q_dim..(t + 1) * q_dim].copy_from_slice(&state.attn_out[..q_dim]);
                }
                let mut got = q.clone();
                attend_rows(&cfg, 0, &kv, &mut got, q_dim, start, last);
                for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                    assert_eq!(
                        g.to_bits(),
                        w.to_bits(),
                        "window {window:?} last {last:?} element {i}"
                    );
                }
            }
        }
    }

    /// A prompt longer than the sliding window, in chunks: with a ring
    /// one row past the window (the chunks fall back to appending and
    /// attending one row at a time) and with a ring of a chunk's slack
    /// (every chunk appends first, then attends in parallel), the logits
    /// agree bit for bit.
    #[test]
    fn chunked_prefill_on_a_sliding_ring_matches_the_serial_order() {
        let mut cfg = crate::llama::test_support::tiny_cfg(64);
        cfg.arch_flags.sliding_window = Some(5);
        cfg.arch_flags.sliding_layer_stride = 2;
        let weights = crate::llama::test_support::tiny_weights(&cfg);
        let tokens: Vec<u32> = (0..30).map(|i| (i * 3 + 1) % 8).collect();
        let chunk = 8;
        let run = |slack: usize| {
            let mut kv = KvCache::for_config(&cfg, 64, slack);
            let mut state = LlamaState::new(&cfg);
            let mut scratch = BatchScratch::new(&cfg, chunk);
            let mut logits = Vec::new();
            for (c, toks) in tokens.chunks(chunk).enumerate() {
                forward_multi_ext(
                    &cfg,
                    &weights,
                    &mut kv,
                    &mut state,
                    &mut scratch,
                    toks,
                    c * chunk,
                    None,
                    true,
                )
                .unwrap();
                logits.extend_from_slice(&scratch.logits()[..toks.len() * cfg.vocab_size]);
            }
            logits
        };
        let (serial, parallel) = (run(1), run(chunk));
        assert_eq!(serial.len(), tokens.len() * cfg.vocab_size);
        for (i, (s, p)) in serial.iter().zip(&parallel).enumerate() {
            assert_eq!(s.to_bits(), p.to_bits(), "logit {i}: {s} vs {p}");
        }
    }

    fn rope_cfg(neox: bool, theta: f32, factors: Option<Vec<f32>>) -> LlamaConfig {
        LlamaConfig {
            architecture: "llama".to_string(),
            n_embd: 16,
            n_layers: 1,
            n_heads: 2,
            n_kv_heads: 2,
            head_dim: 8,
            ffn_size: 16,
            vocab_size: 8,
            context_length: 16,
            rms_eps: 1e-5,
            rope_theta: theta,
            rope_dim: 8,
            rope_freq_factors: factors,
            arch_flags: ArchFlags {
                rope_neox: neox,
                ..ArchFlags::default()
            },
            layer_geometry: Vec::new(),
        }
    }

    /// Rotate unit vectors `(1, 0)` in every pair of both heads at
    /// `pos`, returning `(cos, sin)` per pair as the rotation leaves
    /// them (exact: `1*c - 0*s == c`, `1*s + 0*c == s`).
    fn rotated_unit(cfg: &LlamaConfig, pos: usize) -> Vec<(f32, f32)> {
        let (hd, half) = (cfg.head_dim, cfg.rope_dim / 2);
        let mut x = vec![0.0f32; cfg.n_heads * hd];
        for h in 0..cfg.n_heads {
            for k in 0..half {
                let i0 = if cfg.arch_flags.rope_neox {
                    h * hd + k
                } else {
                    h * hd + 2 * k
                };
                x[i0] = 1.0;
            }
        }
        rope_heads(cfg, 0, &mut x, cfg.n_heads, pos);
        let mut out = Vec::new();
        for h in 0..cfg.n_heads {
            for k in 0..half {
                let (i0, i1) = if cfg.arch_flags.rope_neox {
                    (h * hd + k, h * hd + k + half)
                } else {
                    (h * hd + 2 * k, h * hd + 2 * k + 1)
                };
                out.push((x[i0], x[i1]));
            }
        }
        out
    }

    /// Bits from the RoPE as it was before frequency factors existed
    /// (theta 500000, rope_dim 8): models without `rope_freqs` must not
    /// move, on either pairing.
    #[test]
    fn rope_without_factors_is_unchanged() {
        let pins: [(usize, usize, u32, u32); 3] = [
            (3, 1, 0x3f7e5f60, 0x3de68fc7),
            (3, 3, 0x3f800000, 0x39274c93),
            (2, 2, 0x3f7fffbd, 0x3b395d12),
        ];
        for neox in [false, true] {
            let cfg = rope_cfg(neox, 500_000.0, None);
            for &(pos, k, c, s) in &pins {
                let got = rotated_unit(&cfg, pos);
                for h in 0..cfg.n_heads {
                    let (gc, gs) = got[h * 4 + k];
                    assert_eq!(gc.to_bits(), c, "neox {neox} cos pos {pos} pair {k}");
                    assert_eq!(gs.to_bits(), s, "neox {neox} sin pos {pos} pair {k}");
                }
            }
            // Unit factors take the factor path and still land on the
            // same bits (x / 1.0 is exact).
            let unit = rope_cfg(neox, 500_000.0, Some(vec![1.0; 4]));
            for pos in [0, 1, 2, 3, 7, 15] {
                let a: Vec<_> = rotated_unit(&cfg, pos)
                    .iter()
                    .map(|(c, s)| (c.to_bits(), s.to_bits()))
                    .collect();
                let b: Vec<_> = rotated_unit(&unit, pos)
                    .iter()
                    .map(|(c, s)| (c.to_bits(), s.to_bits()))
                    .collect();
                assert_eq!(a, b, "neox {neox} pos {pos}");
            }
        }
    }

    /// With factors, pair `i` at `pos` rotates by `pos * theta_i / f_i`,
    /// `theta_i = 10000^(-2i/8)`.
    #[test]
    fn rope_divides_angles_by_factors() {
        let factors = vec![1.0f32, 2.0, 8.0, 32.0];
        let inv = [1.0f32, 0.1, 0.01, 0.001];
        for neox in [false, true] {
            let cfg = rope_cfg(neox, 10_000.0, Some(factors.clone()));
            for pos in [0usize, 1, 5, 13] {
                let got = rotated_unit(&cfg, pos);
                for h in 0..cfg.n_heads {
                    for k in 0..4 {
                        let want = pos as f32 * inv[k] / factors[k];
                        let (c, s) = got[h * 4 + k];
                        assert!(
                            (c - want.cos()).abs() < 1e-6,
                            "neox {neox} pos {pos} pair {k}"
                        );
                        assert!(
                            (s - want.sin()).abs() < 1e-6,
                            "neox {neox} pos {pos} pair {k}"
                        );
                    }
                }
            }
        }
    }

    /// The CPU rotation and the Metal path's precomputed table agree bit
    /// for bit with Llama 3.1-style factors (no GPU needed: the GPU only
    /// reads `(cos, sin)` from this table and multiplies).
    #[cfg(all(feature = "metal", any(target_os = "macos", target_os = "ios")))]
    #[test]
    fn rope_factors_match_metal_table_bits() {
        use aalpaca_kernels_metal::ops::rope_table_with_factors;
        let factors = vec![1.0f32, 1.5, 4.0, 8.0];
        let table = rope_table_with_factors(64, 8, 500_000.0, Some(&factors));
        for neox in [false, true] {
            let cfg = rope_cfg(neox, 500_000.0, Some(factors.clone()));
            for pos in [0usize, 1, 2, 17, 63] {
                let got = rotated_unit(&cfg, pos);
                for h in 0..cfg.n_heads {
                    for k in 0..4 {
                        let o = (pos * 4 + k) * 2;
                        let (c, s) = got[h * 4 + k];
                        assert_eq!(c.to_bits(), table[o].to_bits(), "pos {pos} pair {k}");
                        assert_eq!(s.to_bits(), table[o + 1].to_bits(), "pos {pos} pair {k}");
                    }
                }
            }
        }
    }
}
