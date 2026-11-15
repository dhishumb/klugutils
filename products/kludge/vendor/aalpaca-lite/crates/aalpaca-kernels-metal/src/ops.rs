//! Everything in a decode step that isn't a matvec: RMSNorm, RoPE, the
//! two-pass single-query attention, the gated activation, residual adds,
//! and Gemma's soft-cap. Each `encode_*` bounds-checks its operands, then
//! binds and dispatches into the caller's [`CommandBatch`]. The CPU
//! functions in `aalpaca_tensor::ops` are the oracle for all of them.

use crate::buffer::BufferSlice;
use crate::context::CommandBatch;
use crate::{MetalContext, MetalError};

#[repr(C)]
#[derive(Clone, Copy)]
struct RmsNormParams {
    n: u32,
    eps: f32,
}

/// `out[r] = x[r] * rsqrt(mean(x[r]²) + eps) * w` for `rows` rows of `n`
/// f32, rows `n` apart.
#[allow(clippy::too_many_arguments)]
pub fn encode_rmsnorm(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    w: BufferSlice<'_>,
    out: BufferSlice<'_>,
    n: usize,
    rows: usize,
    eps: f32,
) -> Result<(), MetalError> {
    if n == 0 || rows == 0 {
        return Err(MetalError::Shape("rmsnorm over 0 elements".into()));
    }
    x.check(rows * n * 4, "rmsnorm x")?;
    w.check(n * 4, "rmsnorm w")?;
    out.check(rows * n * 4, "rmsnorm out")?;
    let params = RmsNormParams { n: n as u32, eps };
    let pipeline = ctx.pipeline("rmsnorm_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(w, 1);
    batch.set_slice(out, 2);
    batch.set_value(&params, 3);
    let threads = n.min(1024).div_ceil(32) * 32;
    batch.dispatch_groups((rows, 1, 1), (threads, 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RopeParams {
    n_heads: u32,
    head_dim: u32,
    rope_dim: u32,
    pos0: u32,
    neox: u32,
}

/// Build the `(cos, sin)` table for positions `0..max_positions` and the
/// `rope_dim / 2` frequency pairs, as interleaved f32, using the same f32
/// expressions as `aalpaca_tensor::ops::rope_inplace` so the GPU rotation
/// matches the CPU's to the ulp of the multiply.
pub fn rope_table(max_positions: usize, rope_dim: usize, theta_base: f32) -> Vec<f32> {
    rope_table_with_factors(max_positions, rope_dim, theta_base, None)
}

/// [`rope_table`] with per-pair frequency divisors (`rope_freqs.weight`,
/// Llama 3.1's long-context scaling, llama.cpp's `freq_factors`): pair
/// `k` at position `pos` rotates by `(pos * freq_k) / factors[k]`. With
/// `None` the table is bit-identical to [`rope_table`]'s; the engine's
/// CPU RoPE evaluates the same f32 expression.
pub fn rope_table_with_factors(
    max_positions: usize,
    rope_dim: usize,
    theta_base: f32,
    factors: Option<&[f32]>,
) -> Vec<f32> {
    let half = rope_dim / 2;
    if let Some(f) = factors {
        assert_eq!(
            f.len(),
            half,
            "rope factors: expected rope_dim / 2 = {half}"
        );
    }
    let mut table = Vec::with_capacity(max_positions * half * 2);
    for pos in 0..max_positions {
        let posf = pos as f32;
        for k in 0..half {
            let freq = theta_base.powf(-2.0 * k as f32 / rope_dim as f32);
            let angle = match factors {
                Some(f) => (posf * freq) / f[k],
                None => posf * freq,
            };
            let (s, c) = angle.sin_cos();
            table.push(c);
            table.push(s);
        }
    }
    table
}

/// Rotate the first `rope_dim` elements of each of `n_heads` heads of
/// `head_dim` in place, for `rows` rows `n_heads * head_dim` apart, row
/// `r` at position `pos0 + r`, reading `(cos, sin)` from a table built by
/// [`rope_table`]. `neox` selects the `(k, k + rope_dim/2)` pairing
/// (Qwen, GPT-NeoX) over Llama's interleaved `(2k, 2k+1)`.
#[allow(clippy::too_many_arguments)]
pub fn encode_rope(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    table: BufferSlice<'_>,
    n_heads: usize,
    head_dim: usize,
    rope_dim: usize,
    pos0: usize,
    rows: usize,
    neox: bool,
) -> Result<(), MetalError> {
    if rope_dim == 0 || rope_dim % 2 != 0 || rope_dim > head_dim {
        return Err(MetalError::Shape(format!(
            "rope_dim {rope_dim} must be even and <= head_dim {head_dim}"
        )));
    }
    if rows == 0 {
        return Err(MetalError::Shape("rope over 0 rows".into()));
    }
    let half = rope_dim / 2;
    x.check(rows * n_heads * head_dim * 4, "rope x")?;
    table.check((pos0 + rows) * half * 8, "rope table")?;
    let params = RopeParams {
        n_heads: n_heads as u32,
        head_dim: head_dim as u32,
        rope_dim: rope_dim as u32,
        pos0: pos0 as u32,
        neox: neox as u32,
    };
    let pipeline = ctx.pipeline("rope_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(table, 1);
    batch.set_value(&params, 2);
    let n = n_heads * half;
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RowsParams {
    n: u32,
    rows: u32,
}

/// `dst[i] = src[idx[i]]` for `rows` rows of `n` f32; `idx` holds `rows`
/// u32 row indices into `src`.
pub fn encode_gather_rows(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    idx: BufferSlice<'_>,
    dst: BufferSlice<'_>,
    n: usize,
    rows: usize,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 {
        return Ok(());
    }
    idx.check(rows * 4, "gather idx")?;
    dst.check(rows * n * 4, "gather dst")?;
    src.check(n * 4, "gather src")?;
    let params = RowsParams {
        n: n as u32,
        rows: rows as u32,
    };
    let pipeline = ctx.pipeline("gather_rows_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(idx, 1);
    batch.set_slice(dst, 2);
    batch.set_value(&params, 3);
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

/// The `_kvh` (f16 K/V cache) twin of an attention kernel's name.
fn kvh_name(f32_name: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashMap<&'static str, &'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    names
        .entry(f32_name)
        .or_insert_with(|| Box::leak(format!("{f32_name}_kvh").into_boxed_str()))
}

/// The K/V cache store: `rows` staged rows of `n` f32 in `k_src` and
/// `v_src` (after the norms and RoPE) go to cache rows `idx[r]` of
/// `k_dst` / `v_dst`, converted to f16 when `half` (the engine's cache)
/// or copied as f32. One dispatch for both. `dst_rows` bounds the
/// caches for the buffer check; indices are trusted to lie in it.
#[allow(clippy::too_many_arguments)]
pub fn encode_kv_scatter(
    ctx: &MetalContext,
    batch: &CommandBatch,
    k_src: BufferSlice<'_>,
    v_src: BufferSlice<'_>,
    idx: BufferSlice<'_>,
    k_dst: BufferSlice<'_>,
    v_dst: BufferSlice<'_>,
    n: usize,
    rows: usize,
    dst_rows: usize,
    half: bool,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 {
        return Ok(());
    }
    let elem = if half { 2 } else { 4 };
    idx.check(rows * 4, "kv_scatter idx")?;
    k_src.check(rows * n * 4, "kv_scatter K src")?;
    v_src.check(rows * n * 4, "kv_scatter V src")?;
    k_dst.check(dst_rows * n * elem, "kv_scatter K dst")?;
    v_dst.check(dst_rows * n * elem, "kv_scatter V dst")?;
    let params = RowsParams {
        n: n as u32,
        rows: rows as u32,
    };
    let pipeline = ctx.pipeline(if half {
        "kv_scatter_f16"
    } else {
        "kv_scatter_f32"
    })?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(k_src, 0);
    batch.set_slice(v_src, 1);
    batch.set_slice(idx, 2);
    batch.set_slice(k_dst, 3);
    batch.set_slice(v_dst, 4);
    batch.set_value(&params, 5);
    batch.dispatch_threads((n, rows, 2), (n.min(256), 1, 1));
    Ok(())
}

/// `dst[idx[i]] = src[i]` for `rows` rows of `n` f32: each source row
/// goes to the destination row `idx[i]` names. `dst_rows` bounds the
/// destination for the buffer check; indices are trusted to lie in it.
#[allow(clippy::too_many_arguments)]
pub fn encode_scatter_rows(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    idx: BufferSlice<'_>,
    dst: BufferSlice<'_>,
    n: usize,
    rows: usize,
    dst_rows: usize,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 {
        return Ok(());
    }
    idx.check(rows * 4, "scatter idx")?;
    src.check(rows * n * 4, "scatter src")?;
    dst.check(dst_rows * n * 4, "scatter dst")?;
    let params = RowsParams {
        n: n as u32,
        rows: rows as u32,
    };
    let pipeline = ctx.pipeline("scatter_rows_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(idx, 1);
    batch.set_slice(dst, 2);
    batch.set_value(&params, 3);
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GatherBiasParams {
    n: u32,
    rows: u32,
    has_bias: u32,
}

/// `dst[i] = f32(src[idx[i]]) + bias` for `rows` rows of `n` f16 in
/// `src`; the token-embedding lookup of an encoder with its token-type
/// row folded in.
#[allow(clippy::too_many_arguments)]
pub fn encode_gather_rows_f16(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    idx: BufferSlice<'_>,
    bias: Option<BufferSlice<'_>>,
    dst: BufferSlice<'_>,
    n: usize,
    rows: usize,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 {
        return Ok(());
    }
    idx.check(rows * 4, "gather idx")?;
    dst.check(rows * n * 4, "gather dst")?;
    src.check(n * 2, "gather src")?;
    if let Some(b) = bias {
        b.check(n * 4, "gather bias")?;
    }
    let params = GatherBiasParams {
        n: n as u32,
        rows: rows as u32,
        has_bias: bias.is_some() as u32,
    };
    let pipeline = ctx.pipeline("gather_rows_f16")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(idx, 1);
    batch.set_slice(bias.unwrap_or(dst), 2);
    batch.set_slice(dst, 3);
    batch.set_value(&params, 4);
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LayerNormParams {
    n: u32,
    eps: f32,
    has_res: u32,
}

/// In place: `x[r] = (x[r] + res[r] - mean) / sqrt(var + eps) * w + b`
/// for `rows` rows of `n` f32 (the residual is optional). The BERT
/// family's post-LayerNorm step; `aalpaca_engine::bert::layernorm_rows`
/// is the oracle.
#[allow(clippy::too_many_arguments)]
pub fn encode_layernorm(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    res: Option<BufferSlice<'_>>,
    w: BufferSlice<'_>,
    b: BufferSlice<'_>,
    n: usize,
    rows: usize,
    eps: f32,
) -> Result<(), MetalError> {
    if n == 0 || rows == 0 {
        return Err(MetalError::Shape("layernorm over 0 elements".into()));
    }
    x.check(rows * n * 4, "layernorm x")?;
    if let Some(r) = res {
        r.check(rows * n * 4, "layernorm residual")?;
    }
    w.check(n * 4, "layernorm w")?;
    b.check(n * 4, "layernorm b")?;
    let params = LayerNormParams {
        n: n as u32,
        eps,
        has_res: res.is_some() as u32,
    };
    let pipeline = ctx.pipeline("layernorm_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(res.unwrap_or(x), 1);
    batch.set_slice(w, 2);
    batch.set_slice(b, 3);
    batch.set_value(&params, 4);
    let threads = n.min(1024).div_ceil(32) * 32;
    batch.dispatch_groups((rows, 1, 1), (threads, 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MoePlanParams {
    m: u32,
    k: u32,
    n_expert: u32,
    piece_up: u32,
    cols_up: u32,
    max_up: u32,
    piece_down: u32,
    cols_down: u32,
    max_down: u32,
}

/// Geometry of one projection's tile plan: rows per piece, output
/// column tiles, and the records its buffer holds (the dispatch count).
#[derive(Debug, Clone, Copy)]
pub struct MoePlanProj {
    pub piece: usize,
    pub cols: usize,
    pub max_tiles: usize,
}

/// Build the MoE prefill plan on the GPU from a token-major top-k
/// (`sel_tok` / `wts_tok`, `m * k` entries): expert-major `idx` / `wts`
/// / `slot_of` as `route_on_host` lays them out, plus tile records for
/// the up and down projections, padded with empty records to each
/// buffer's capacity (see `moe_plan` in moe.metal).
#[allow(clippy::too_many_arguments)]
pub fn encode_moe_plan(
    ctx: &MetalContext,
    batch: &CommandBatch,
    sel_tok: BufferSlice<'_>,
    wts_tok: BufferSlice<'_>,
    idx: BufferSlice<'_>,
    wts: BufferSlice<'_>,
    slot_of: BufferSlice<'_>,
    tiles_up: BufferSlice<'_>,
    tiles_down: BufferSlice<'_>,
    m: usize,
    k: usize,
    n_expert: usize,
    up: MoePlanProj,
    down: MoePlanProj,
) -> Result<(), MetalError> {
    if m == 0 || k == 0 || n_expert == 0 || n_expert > 256 {
        return Err(MetalError::Shape(format!(
            "moe_plan: m {m}, k {k}, n_expert {n_expert} (1..=256)"
        )));
    }
    for (name, pr) in [("up", up), ("down", down)] {
        if pr.piece == 0 || pr.cols == 0 || pr.max_tiles == 0 {
            return Err(MetalError::Shape(format!("moe_plan: empty {name} plan")));
        }
    }
    let slots = m * k;
    sel_tok.check(slots * 4, "moe_plan sel_tok")?;
    wts_tok.check(slots * 4, "moe_plan wts_tok")?;
    idx.check(slots * 4, "moe_plan idx")?;
    wts.check(slots * 4, "moe_plan wts")?;
    slot_of.check(slots * 4, "moe_plan slot_of")?;
    tiles_up.check(up.max_tiles * 16, "moe_plan tiles_up")?;
    tiles_down.check(down.max_tiles * 16, "moe_plan tiles_down")?;
    let params = MoePlanParams {
        m: m as u32,
        k: k as u32,
        n_expert: n_expert as u32,
        piece_up: up.piece as u32,
        cols_up: up.cols as u32,
        max_up: up.max_tiles as u32,
        piece_down: down.piece as u32,
        cols_down: down.cols as u32,
        max_down: down.max_tiles as u32,
    };
    let pipeline = ctx.pipeline("moe_plan")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(sel_tok, 0);
    batch.set_slice(wts_tok, 1);
    batch.set_slice(idx, 2);
    batch.set_slice(wts, 3);
    batch.set_slice(slot_of, 4);
    batch.set_slice(tiles_up, 5);
    batch.set_slice(tiles_down, 6);
    batch.set_value(&params, 7);
    batch.dispatch_groups((1, 1, 1), (256, 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TopkParams {
    n_expert: u32,
    n_used: u32,
    rows: u32,
}

/// Mixture-of-experts routing on the GPU: per row of `n_expert` router
/// logits, softmax, the `n_used` largest, weights renormalised to sum to
/// one. Writes `rows * n_used` expert ids to `sel` (u32) and weights to
/// `wts` (f32).
#[allow(clippy::too_many_arguments)]
pub fn encode_moe_topk(
    ctx: &MetalContext,
    batch: &CommandBatch,
    logits: BufferSlice<'_>,
    sel: BufferSlice<'_>,
    wts: BufferSlice<'_>,
    n_expert: usize,
    n_used: usize,
    rows: usize,
) -> Result<(), MetalError> {
    if n_used == 0 || n_used > 8 || n_used > n_expert || rows == 0 || n_expert > 256 {
        return Err(MetalError::Shape(format!(
            "moe_topk: n_used {n_used} must be 1..=8 and <= n_expert {n_expert} (<= 256), rows {rows} > 0"
        )));
    }
    logits.check(rows * n_expert * 4, "topk logits")?;
    sel.check(rows * n_used * 4, "topk sel")?;
    wts.check(rows * n_used * 4, "topk wts")?;
    let params = TopkParams {
        n_expert: n_expert as u32,
        n_used: n_used as u32,
        rows: rows as u32,
    };
    let pipeline = ctx.pipeline("moe_topk")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(logits, 0);
    batch.set_slice(sel, 1);
    batch.set_slice(wts, 2);
    batch.set_value(&params, 3);
    // One simdgroup (32 lanes) per row; the grid is a whole number of
    // simdgroups so every simd reduction sees a full one.
    batch.dispatch_threads((rows * 32, 1, 1), (128.min(rows * 32), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CombineParams {
    n: u32,
    n_used: u32,
    rows: u32,
    accumulate: u32,
}

/// `out[row] = Σ_j wts[row*n_used + j] · src[row*n_used + j]` over rows
/// of `n` f32: the weighted sum of the selected experts' outputs. With
/// `accumulate` the sum is added into `out` (the residual add, fused).
#[allow(clippy::too_many_arguments)]
pub fn encode_moe_combine(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    wts: BufferSlice<'_>,
    out: BufferSlice<'_>,
    n: usize,
    n_used: usize,
    rows: usize,
    accumulate: bool,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 || n_used == 0 {
        return Err(MetalError::Shape("moe_combine over empty shape".into()));
    }
    src.check(rows * n_used * n * 4, "combine src")?;
    wts.check(rows * n_used * 4, "combine wts")?;
    out.check(rows * n * 4, "combine out")?;
    let params = CombineParams {
        n: n as u32,
        n_used: n_used as u32,
        rows: rows as u32,
        accumulate: accumulate as u32,
    };
    let pipeline = ctx.pipeline("moe_combine")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(wts, 1);
    batch.set_slice(out, 2);
    batch.set_value(&params, 3);
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

/// Which gated activation the MLP uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Silu,
    GeluTanh,
    /// `x * sigmoid(1.702 x)` (ggml's `gelu_quick`): the Gemma 4 vision
    /// tower's MLP.
    GeluQuick,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ActMulParams {
    n: u32,
    act: u32,
}

/// `gate[i] = act(gate[i]) * up[i]` over `n` f32.
pub fn encode_act_mul(
    ctx: &MetalContext,
    batch: &CommandBatch,
    gate: BufferSlice<'_>,
    up: BufferSlice<'_>,
    n: usize,
    act: Activation,
) -> Result<(), MetalError> {
    gate.check(n * 4, "act_mul gate")?;
    up.check(n * 4, "act_mul up")?;
    let params = ActMulParams {
        n: n as u32,
        act: match act {
            Activation::Silu => 0,
            Activation::GeluTanh => 1,
            Activation::GeluQuick => 2,
        },
    };
    let pipeline = ctx.pipeline("act_mul_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(gate, 0);
    batch.set_slice(up, 1);
    batch.set_value(&params, 2);
    batch.dispatch_threads((n.max(1), 1, 1), (n.clamp(1, 256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ElemParams {
    n: u32,
    scalar: f32,
}

/// `x[i] += y[i]` over `n` f32.
pub fn encode_add(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    n: usize,
) -> Result<(), MetalError> {
    x.check(n * 4, "add x")?;
    y.check(n * 4, "add y")?;
    let params = ElemParams {
        n: n as u32,
        scalar: 0.0,
    };
    let pipeline = ctx.pipeline("add_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(y, 1);
    batch.set_value(&params, 2);
    batch.dispatch_threads((n.max(1), 1, 1), (n.clamp(1, 256), 1, 1));
    Ok(())
}

/// `x[i] *= scale` over `n` f32 (the CPU's `ops::scale_inplace`).
pub fn encode_scale(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    n: usize,
    scale: f32,
) -> Result<(), MetalError> {
    x.check(n * 4, "scale x")?;
    let params = ElemParams {
        n: n as u32,
        scalar: scale,
    };
    let pipeline = ctx.pipeline("scale_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_value(&params, 1);
    batch.dispatch_threads((n.max(1), 1, 1), (n.clamp(1, 256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ResidualNormParams {
    n: u32,
    eps: f32,
    scale: f32,
    norm_y: u32,
    norm_next: u32,
}

/// The residual step of a decode layer with post-norms, for `rows` rows
/// of `n` f32: `x = (x + t) * scale` where `t` is `y` RMS-normalised with
/// weight `y_norm` when given (else `y` itself), then, when `next` is
/// `Some((wn, xn))`, `xn = RMSNorm(x)` with weight `wn`. One dispatch for
/// what is otherwise a norm, an add, a scale and the next layer's norm;
/// both norms reduce exactly as [`encode_rmsnorm`] does.
#[allow(clippy::too_many_arguments)]
pub fn encode_residual_norm(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_norm: Option<BufferSlice<'_>>,
    scale: f32,
    next: Option<(BufferSlice<'_>, BufferSlice<'_>)>,
    n: usize,
    rows: usize,
    eps: f32,
) -> Result<(), MetalError> {
    if n == 0 || rows == 0 {
        return Err(MetalError::Shape("residual_norm over 0 elements".into()));
    }
    x.check(rows * n * 4, "residual_norm x")?;
    y.check(rows * n * 4, "residual_norm y")?;
    if let Some(wy) = &y_norm {
        wy.check(n * 4, "residual_norm y weight")?;
    }
    if let Some((wn, xn)) = &next {
        wn.check(n * 4, "residual_norm next weight")?;
        xn.check(rows * n * 4, "residual_norm next out")?;
    }
    let params = ResidualNormParams {
        n: n as u32,
        eps,
        scale,
        norm_y: y_norm.is_some() as u32,
        norm_next: next.is_some() as u32,
    };
    let pipeline = ctx.pipeline("residual_norm_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(y, 1);
    // Unused slots are bound to an operand so none is left unbound.
    batch.set_slice(y_norm.unwrap_or(y), 2);
    let (wn, xn) = next.unwrap_or((y, x));
    batch.set_slice(wn, 3);
    batch.set_slice(xn, 4);
    batch.set_value(&params, 5);
    // The thread count rmsnorm_f32 runs with, so the reductions match.
    let threads = n.min(1024).div_ceil(32) * 32;
    batch.dispatch_groups((rows, 1, 1), (threads, 1, 1));
    Ok(())
}

/// `x[i] = cap * tanh(x[i] / cap)` over `n` f32.
pub fn encode_softcap(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    n: usize,
    cap: f32,
) -> Result<(), MetalError> {
    if cap <= 0.0 {
        return Err(MetalError::Shape(format!("softcap must be > 0, got {cap}")));
    }
    x.check(n * 4, "softcap x")?;
    let params = ElemParams {
        n: n as u32,
        scalar: cap,
    };
    let pipeline = ctx.pipeline("softcap_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_value(&params, 1);
    batch.dispatch_threads((n.max(1), 1, 1), (n.clamp(1, 256), 1, 1));
    Ok(())
}

/// Shape of one attention call.
#[derive(Debug, Clone, Copy)]
pub struct AttnShape {
    pub n_heads: usize,
    pub n_kv_heads: usize,
    pub head_dim: usize,
    /// Number of query rows; row `r` is at position `pos0 + r`.
    pub rows: usize,
    /// Position of query row 0.
    pub pos0: usize,
    /// Elements between query rows.
    pub q_stride: usize,
    /// Elements between output rows.
    pub out_stride: usize,
    /// Sliding-window length; `None` = full causal attention.
    pub window: Option<usize>,
    /// Gemma-style soft cap on the scores; `None` = off.
    pub softcap: Option<f32>,
    /// `Some(n)`: every query row attends keys up to `n - 1` whatever
    /// its own position (bidirectional attention); `None`: causal, row
    /// `r` attends up to its own position. Without a window that is an
    /// encoder's `[0, n)`. With a window (and a ring) it is a span of
    /// rows that attend one another inside a decoder — an image's soft
    /// tokens — and `n` must be `pos0 + rows`: each row still starts at
    /// its own window, measured from its own position.
    pub bidirectional_keys: Option<usize>,
    /// Score scale; `None` is `1 / sqrt(head_dim)` (Gemma 4 uses 1.0).
    pub scale: Option<f32>,
    /// `Some(r)`: the K/V cache is a ring of `r` rows and position `t`
    /// lives in row `t % r` (a sliding-window layer that keeps only its
    /// last positions). Needs a window, and `r >= window + rows - 1` so
    /// no row this call reads was overwritten by a later row's K/V.
    pub ring: Option<usize>,
    /// The K and V caches hold f16 (the engine's KV cache) rather than
    /// f32; scores and accumulation stay f32 either way.
    pub kv_half: bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AttnParams {
    n_heads: u32,
    n_kv_heads: u32,
    head_dim: u32,
    kv_dim: u32,
    pos0: u32,
    window: u32,
    q_stride: u32,
    out_stride: u32,
    scale: f32,
    softcap: f32,
    rows: u32,
    n_splits: u32,
    keys_per_split: u32,
    n_keys: u32,
    ring: u32,
}

/// Most key splits the decode kernel uses; sizes [`attention_scratch_bytes`].
pub const ATTN_MAX_SPLITS: usize = 32;
/// Most (row × split) items the scratch holds per head: the decode kernel
/// uses 1 × 32, the flash kernel `rows × splits` up to this.
pub const ATTN_SCRATCH_ITEMS: usize = 64;

/// Bytes of scratch `encode_attention_with_scratch` needs for a model's
/// attention: per head, per (row, split) item, `(m, l)` and `head_dim`
/// partial outputs.
pub fn attention_scratch_bytes(n_heads: usize, head_dim: usize) -> usize {
    n_heads * ATTN_SCRATCH_ITEMS * (head_dim + 2) * 4
}

/// Causal attention for `rows` query rows over a `[max_seq, kv_dim]` K
/// and V cache that already holds positions `0..pos0 + rows`. Writes
/// `n_heads * head_dim` f32 per row into `out`.
#[allow(clippy::too_many_arguments)]
pub fn encode_attention(
    ctx: &MetalContext,
    batch: &CommandBatch,
    q: BufferSlice<'_>,
    k_cache: BufferSlice<'_>,
    v_cache: BufferSlice<'_>,
    out: BufferSlice<'_>,
    shape: AttnShape,
) -> Result<(), MetalError> {
    encode_attention_with_scratch(ctx, batch, q, k_cache, v_cache, out, None, shape)
}

/// [`encode_attention`] with a scratch buffer (see
/// [`attention_scratch_bytes`]) that lets a single-row call split a long
/// context over many threadgroups; without it decode runs one threadgroup
/// per block of heads.
#[allow(clippy::too_many_arguments)]
pub fn encode_attention_with_scratch(
    ctx: &MetalContext,
    batch: &CommandBatch,
    q: BufferSlice<'_>,
    k_cache: BufferSlice<'_>,
    v_cache: BufferSlice<'_>,
    out: BufferSlice<'_>,
    scratch: Option<BufferSlice<'_>>,
    shape: AttnShape,
) -> Result<(), MetalError> {
    let AttnShape {
        n_heads,
        n_kv_heads,
        head_dim,
        rows,
        pos0,
        q_stride,
        out_stride,
        window,
        softcap,
        bidirectional_keys,
        scale,
        ring,
        kv_half,
    } = shape;
    if n_kv_heads == 0 || n_heads % n_kv_heads != 0 {
        return Err(MetalError::Shape(format!(
            "n_heads {n_heads} must be a multiple of n_kv_heads {n_kv_heads}"
        )));
    }
    // One row (decode) splits the keys across simdgroups; several rows
    // (prefill) stream K/V tiles through threadgroup memory shared by all
    // rows and heads of a KV head — on the matrix units up to head_dim
    // 128, with a scalar tiled fallback for 256 and 512. A ring cache
    // (a sliding layer keeping only its last positions) takes the scalar
    // kernels' ring variants at every width.
    let tiled = rows > 1;
    let ring = ring.filter(|&r| r > 0);
    let kernel_f32 = match (head_dim, tiled, ring.is_some()) {
        (32, false, false) => "attn_fused_hd32",
        (64, false, false) => "attn_fused_hd64",
        (96, false, false) => "attn_fused_hd96",
        (128, false, false) => "attn_fused_hd128",
        (256, false, false) => "attn_fused_hd256",
        (512, false, false) => "attn_fused_hd512",
        (32, true, false) => "attn_flash_hd32",
        (64, true, false) => "attn_flash_hd64",
        (96, true, false) => "attn_flash_hd96",
        (128, true, false) => "attn_flash_hd128",
        (256, true, false) => "attn_tiled_hd256",
        (512, true, false) => "attn_tiled_hd512",
        (32, false, true) => "attn_fused_ring_hd32",
        (64, false, true) => "attn_fused_ring_hd64",
        (96, false, true) => "attn_fused_ring_hd96",
        (128, false, true) => "attn_fused_ring_hd128",
        (256, false, true) => "attn_fused_ring_hd256",
        (512, false, true) => "attn_fused_ring_hd512",
        (32, true, true) => "attn_tiled_ring_hd32",
        (64, true, true) => "attn_tiled_ring_hd64",
        (96, true, true) => "attn_tiled_ring_hd96",
        (128, true, true) => "attn_tiled_ring_hd128",
        (256, true, true) => "attn_tiled_ring_hd256",
        (512, true, true) => "attn_tiled_ring_hd512",
        _ => {
            return Err(MetalError::Shape(format!(
                "head_dim {head_dim} has no attention kernel (32, 64, 96, 128, 256, 512)"
            )));
        }
    };
    let kernel = if kv_half {
        kvh_name(kernel_f32)
    } else {
        kernel_f32
    };
    // Bytes per cached K / V element.
    let kv_elem = if kv_half { 2 } else { 4 };
    // Whether the multi-row call runs the flash (matrix-unit) kernel,
    // the only one with key splits.
    let flash = tiled && head_dim <= 128 && ring.is_none();
    // Threads per threadgroup: the flash kernels run 8 simdgroups of 8
    // (row, head) items each (64 items share every K/V tile), the scalar
    // kernels 4.
    let threads = if flash { 256 } else { 128 };
    // The scalar tiled kernels hold 32 (row, head) items per threadgroup,
    // the 512-wide one 16, the flash kernels 64 (see attention.metal).
    let items = if flash {
        64
    } else if head_dim == 512 {
        16
    } else {
        32
    };
    // The flash kernels stage K/V four elements at a time.
    if flash && (k_cache.offset % (4 * kv_elem) != 0 || v_cache.offset % (4 * kv_elem) != 0) {
        return Err(MetalError::Shape(format!(
            "flash attention reads K/V four elements at a time: cache offsets must be {}-byte aligned",
            4 * kv_elem
        )));
    }
    if rows == 0 {
        return Err(MetalError::Shape("attention over 0 rows".into()));
    }
    if let Some(r) = ring {
        match window {
            Some(w) if w + rows - 1 <= r => {}
            _ => {
                return Err(MetalError::Shape(format!(
                    "a ring of {r} rows needs a sliding window of at most {r} - rows + 1 \
                     (window {window:?}, rows {rows})"
                )));
            }
        }
    }
    let width = n_heads * head_dim;
    if q_stride < width || out_stride < width {
        return Err(MetalError::Shape(format!(
            "attention strides {q_stride}/{out_stride} smaller than n_heads*head_dim {width}"
        )));
    }
    let kv_dim = n_kv_heads * head_dim;
    if let Some(n) = bidirectional_keys {
        if n == 0 {
            return Err(MetalError::Shape(
                "bidirectional attention over 0 keys".into(),
            ));
        }
        // A windowed (decoder) span attends exactly its own rows' keys:
        // a later key would not be in the cache yet, and the ring bound
        // above assumes the call's last row is the newest position.
        if (window.is_some() || ring.is_some()) && n != pos0 + rows {
            return Err(MetalError::Shape(format!(
                "a bidirectional span with a window attends keys up to its last row \
                 (keys {n}, pos0 {pos0}, rows {rows})"
            )));
        }
    }
    // Rows of K / V the call reads: up to the last position, or the
    // whole ring once positions wrap around it.
    let last = match ring {
        Some(r) => r.min(pos0 + rows),
        None => bidirectional_keys.unwrap_or(pos0 + rows),
    };
    q.check(((rows - 1) * q_stride + width) * 4, "attention q")?;
    k_cache.check(last * kv_dim * kv_elem, "attention K cache")?;
    v_cache.check(last * kv_dim * kv_elem, "attention V cache")?;
    out.check(((rows - 1) * out_stride + width) * 4, "attention out")?;
    let params = AttnParams {
        n_heads: n_heads as u32,
        n_kv_heads: n_kv_heads as u32,
        head_dim: head_dim as u32,
        kv_dim: kv_dim as u32,
        pos0: pos0 as u32,
        window: window.unwrap_or(0) as u32,
        q_stride: q_stride as u32,
        out_stride: out_stride as u32,
        scale: scale.unwrap_or_else(|| 1.0 / (head_dim as f32).sqrt()),
        softcap: softcap.unwrap_or(0.0),
        rows: rows as u32,
        n_splits: 1,
        keys_per_split: 0,
        n_keys: bidirectional_keys.unwrap_or(0) as u32,
        ring: ring.unwrap_or(0) as u32,
    };
    let heads_per_kv = n_heads / n_kv_heads;
    if tiled && heads_per_kv > items {
        return Err(MetalError::Shape(format!(
            "heads_per_kv {heads_per_kv} > {items} is not supported by the tiled attention kernel at head_dim {head_dim}"
        )));
    }
    // Decode: split-key kernel when the shape has one (head_dim 64, 128,
    // 256 or 512, over a plain cache or a ring). Heads per threadgroup:
    // the largest of 4/2/1 dividing heads_per_kv, at most 2 at head_dim
    // 512 (four heads' per-lane state would not stay in registers). (An
    // 8-head variant fits fewer registers — max 384 threads per
    // threadgroup against 576 — and measured 2x slower per key.)
    let hb = [4usize, 2, 1]
        .into_iter()
        .find(|&hb| heads_per_kv % hb == 0 && (head_dim < 512 || hb <= 2))
        .unwrap_or(1);
    let start = window
        .filter(|w| pos0 + 1 > *w)
        .map(|w| pos0 + 1 - w)
        .unwrap_or(0);
    let keys = bidirectional_keys
        .map(|n| n - start)
        .unwrap_or(pos0 + 1 - start);
    // Split-key decode pays two dispatches; under ~128 keys the
    // per-(head, row) kernel's 32+ threadgroups are already enough.
    if let Some(sc) =
        scratch.filter(|_| !tiled && keys > 128 && matches!(head_dim, 64 | 128 | 256 | 512))
    {
        // Enough splits to put ~128 threadgroups on the GPU, but never
        // more than there are keys.
        let head_blocks = n_heads / hb;
        let n_splits = (128 / head_blocks).clamp(1, ATTN_MAX_SPLITS).min(keys);
        let mut params = params;
        params.n_splits = n_splits as u32;
        params.keys_per_split = keys.div_ceil(n_splits) as u32;
        let name: &'static str = match (head_dim, hb, ring.is_some()) {
            (64, 1, false) => "attn_decode_hd64_h1",
            (64, 2, false) => "attn_decode_hd64_h2",
            (64, 4, false) => "attn_decode_hd64_h4",
            (128, 1, false) => "attn_decode_hd128_h1",
            (128, 2, false) => "attn_decode_hd128_h2",
            (128, 4, false) => "attn_decode_hd128_h4",
            (256, 1, false) => "attn_decode_hd256_h1",
            (256, 2, false) => "attn_decode_hd256_h2",
            (256, 4, false) => "attn_decode_hd256_h4",
            (512, 1, false) => "attn_decode_hd512_h1",
            (512, 2, false) => "attn_decode_hd512_h2",
            (64, 1, true) => "attn_decode_ring_hd64_h1",
            (64, 2, true) => "attn_decode_ring_hd64_h2",
            (64, 4, true) => "attn_decode_ring_hd64_h4",
            (128, 1, true) => "attn_decode_ring_hd128_h1",
            (128, 2, true) => "attn_decode_ring_hd128_h2",
            (128, 4, true) => "attn_decode_ring_hd128_h4",
            (256, 1, true) => "attn_decode_ring_hd256_h1",
            (256, 2, true) => "attn_decode_ring_hd256_h2",
            (256, 4, true) => "attn_decode_ring_hd256_h4",
            (512, 1, true) => "attn_decode_ring_hd512_h1",
            (512, 2, true) => "attn_decode_ring_hd512_h2",
            _ => unreachable!("decode kernel name"),
        };
        let name = if kv_half { kvh_name(name) } else { name };
        let pipeline = ctx.pipeline(name)?;
        batch.set_pipeline(&pipeline);
        batch.set_slice(q, 0);
        batch.set_slice(k_cache, 1);
        batch.set_slice(v_cache, 2);
        batch.set_slice(out, 3);
        batch.set_value(&params, 4);
        sc.check(n_heads * n_splits * (head_dim + 2) * 4, "attention scratch")?;
        batch.set_slice(sc, 5);
        batch.dispatch_groups((head_blocks, n_splits, 1), (128, 1, 1));
        if n_splits > 1 {
            let merge = ctx.pipeline("attn_merge_splits")?;
            batch.set_pipeline(&merge);
            batch.set_slice(sc, 0);
            batch.set_slice(out, 1);
            batch.set_value(&params, 2);
            batch.dispatch_groups((n_heads, 1, 1), (128, 1, 1));
        }
        return Ok(());
    }
    let pipeline = ctx.pipeline(kernel)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(q, 0);
    batch.set_slice(k_cache, 1);
    batch.set_slice(v_cache, 2);
    batch.set_slice(out, 3);
    batch.set_value(&params, 4);
    if tiled {
        let rows_per_block = items / heads_per_kv;
        let blocks = rows.div_ceil(rows_per_block);
        // Key splits for the flash kernels: a short chunk over a long
        // context (a prefix-cache suffix, a speculative batch) yields
        // too few threadgroups to fill the GPU, so split the keys and
        // merge the partials, within the scratch's item budget.
        let mut n_splits = 1usize;
        if let Some(sc) = scratch.filter(|_| flash) {
            let tgs = n_kv_heads * blocks;
            let keys = pos0 + rows;
            let want = (64 / tgs.max(1))
                .clamp(1, ATTN_MAX_SPLITS)
                .min(keys.div_ceil(64).max(1));
            let fit = (ATTN_SCRATCH_ITEMS / rows).max(1);
            let need = |s: usize| rows * n_heads * s * (head_dim + 2) * 4;
            n_splits = want.min(fit);
            while n_splits > 1 && sc.check(need(n_splits), "attention scratch").is_err() {
                n_splits -= 1;
            }
        }
        if n_splits > 1 {
            let mut params = params;
            params.n_splits = n_splits as u32;
            params.keys_per_split = (pos0 + rows).div_ceil(n_splits) as u32;
            batch.set_value(&params, 4);
            let sc = scratch.expect("checked above");
            batch.set_slice(sc, 5);
            batch.dispatch_groups((n_kv_heads, blocks, n_splits), (threads, 1, 1));
            let merge = ctx.pipeline("attn_merge_splits")?;
            batch.set_pipeline(&merge);
            batch.set_slice(sc, 0);
            batch.set_slice(out, 1);
            batch.set_value(&params, 2);
            batch.dispatch_groups((n_heads, rows, 1), (128, 1, 1));
            return Ok(());
        }
        batch.set_slice(out, 5);
        batch.dispatch_groups((n_kv_heads, blocks, 1), (threads, 1, 1));
    } else {
        batch.dispatch_groups((n_heads, rows, 1), (128, 1, 1));
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RopeRowsParams {
    n_heads: u32,
    head_dim: u32,
    rope_dim: u32,
    offset: u32,
    rows: u32,
}

/// NeoX RoPE over elements `[offset, offset + rope_dim)` of each of
/// `n_heads` heads of `head_dim`, in place, for `rows` rows `n_heads *
/// head_dim` apart; row `r` rotates by table row `pos[r]` (`pos` holds
/// `rows` u32), read from a table built by [`rope_table`] for
/// `rope_dim`. The image encoder's 2D rotation is two calls: the patch
/// column on the first half of each head, the row on the second.
#[allow(clippy::too_many_arguments)]
pub fn encode_rope_rows(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    table: BufferSlice<'_>,
    pos: BufferSlice<'_>,
    table_rows: usize,
    n_heads: usize,
    head_dim: usize,
    rope_dim: usize,
    offset: usize,
    rows: usize,
) -> Result<(), MetalError> {
    if rope_dim == 0 || rope_dim % 2 != 0 || offset + rope_dim > head_dim || rows == 0 {
        return Err(MetalError::Shape(format!(
            "rope_rows: rope_dim {rope_dim} at offset {offset} of head_dim {head_dim}, rows {rows}"
        )));
    }
    let half = rope_dim / 2;
    x.check(rows * n_heads * head_dim * 4, "rope_rows x")?;
    table.check(table_rows * half * 8, "rope_rows table")?;
    pos.check(rows * 4, "rope_rows pos")?;
    let params = RopeRowsParams {
        n_heads: n_heads as u32,
        head_dim: head_dim as u32,
        rope_dim: rope_dim as u32,
        offset: offset as u32,
        rows: rows as u32,
    };
    let pipeline = ctx.pipeline("rope_rows_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(table, 1);
    batch.set_slice(pos, 2);
    batch.set_value(&params, 3);
    let n = n_heads * half;
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CopyRowsParams {
    rows: u32,
    cols: u32,
    src_stride: u32,
    dst_stride: u32,
    dst_cols: u32,
}

/// `dst[r][c] = src[r][c]` for `c < cols` and `0` for `cols <= c <
/// dst_cols`, over `rows` rows with their own strides (elements). Pads
/// heads to a width the attention kernels serve (`cols < dst_cols`) and
/// strips the padding again (`cols == dst_cols`).
#[allow(clippy::too_many_arguments)]
pub fn encode_copy_rows(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    dst: BufferSlice<'_>,
    rows: usize,
    cols: usize,
    src_stride: usize,
    dst_stride: usize,
    dst_cols: usize,
) -> Result<(), MetalError> {
    if rows == 0 || cols == 0 || cols > dst_cols || cols > src_stride || dst_cols > dst_stride {
        return Err(MetalError::Shape(format!(
            "copy_rows: rows {rows}, cols {cols}/{dst_cols}, strides {src_stride}/{dst_stride}"
        )));
    }
    src.check(((rows - 1) * src_stride + cols) * 4, "copy_rows src")?;
    dst.check(((rows - 1) * dst_stride + dst_cols) * 4, "copy_rows dst")?;
    let params = CopyRowsParams {
        rows: rows as u32,
        cols: cols as u32,
        src_stride: src_stride as u32,
        dst_stride: dst_stride as u32,
        dst_cols: dst_cols as u32,
    };
    let pipeline = ctx.pipeline("copy_rows_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(dst, 1);
    batch.set_value(&params, 2);
    batch.dispatch_threads((dst_cols, rows, 1), (dst_cols.min(256), 1, 1));
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PoolParams {
    n: u32,
    nx: u32,
    ny: u32,
    k: u32,
    scale: f32,
}

/// The image projector's pooling: `x` holds `nx * ny` rows of `n` in
/// raster order; output row `my * (nx / k) + mx` is the mean of the
/// `k x k` block at `(k mx, k my)`, times `scale`, minus `bias`, times
/// `std_scale` (both `n` long), the order and f32 expressions of the
/// engine's CPU encoder. `nx` and `ny` must be multiples of `k`.
#[allow(clippy::too_many_arguments)]
pub fn encode_pool_std(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    bias: BufferSlice<'_>,
    std_scale: BufferSlice<'_>,
    out: BufferSlice<'_>,
    n: usize,
    nx: usize,
    ny: usize,
    k: usize,
    scale: f32,
) -> Result<(), MetalError> {
    if n == 0 || k == 0 || nx == 0 || ny == 0 || nx % k != 0 || ny % k != 0 {
        return Err(MetalError::Shape(format!(
            "pool_std: grid {nx}x{ny} is not a multiple of {k}, or empty"
        )));
    }
    let out_rows = (nx / k) * (ny / k);
    x.check(nx * ny * n * 4, "pool_std x")?;
    bias.check(n * 4, "pool_std bias")?;
    std_scale.check(n * 4, "pool_std scale")?;
    out.check(out_rows * n * 4, "pool_std out")?;
    let params = PoolParams {
        n: n as u32,
        nx: nx as u32,
        ny: ny as u32,
        k: k as u32,
        scale,
    };
    let pipeline = ctx.pipeline("pool_std_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(bias, 1);
    batch.set_slice(std_scale, 2);
    batch.set_slice(out, 3);
    batch.set_value(&params, 4);
    batch.dispatch_threads((n, out_rows, 1), (n.min(256), 1, 1));
    Ok(())
}

/// Which two elements of an 8x8 `simdgroup_matrix` each lane holds, as
/// flat `row * 8 + col` indices: `[lane * 6 + {0, 1}]` after a
/// `simdgroup_load`, `[lane * 6 + {2, 3}]` after a multiply-accumulate,
/// `[lane * 6 + {4, 5}]` after a multiply-accumulate whose half operand
/// was written through `thread_elements()` with the closed form. The
/// flash attention kernels edit accumulators and build P through this
/// map, so a test pins it to the closed form the kernels use.
pub fn simd_element_layout(ctx: &MetalContext) -> Result<Vec<u32>, MetalError> {
    let out = crate::buffer::SharedBuffer::zeroed(ctx, 32 * 6 * 4)?;
    let batch = ctx.begin()?;
    batch.set_pipeline(&ctx.pipeline("simd_element_layout")?);
    batch.set_slice(out.slice(), 0);
    batch.dispatch_groups((1, 1, 1), (32, 1, 1));
    batch.run()?;
    Ok(out
        .as_bytes()
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

/// Prefill-side combine: `out[t] = Σ_j wts[s] · src[s]` with
/// `s = slots[t * n_used + j]`, for `rows` tokens whose expert outputs
/// live in expert-major slots (`src` holds `n_slots` rows of `n`).
#[allow(clippy::too_many_arguments)]
pub fn encode_moe_combine_indexed(
    ctx: &MetalContext,
    batch: &CommandBatch,
    src: BufferSlice<'_>,
    slots: BufferSlice<'_>,
    wts: BufferSlice<'_>,
    out: BufferSlice<'_>,
    n: usize,
    n_used: usize,
    rows: usize,
    n_slots: usize,
) -> Result<(), MetalError> {
    if rows == 0 || n == 0 || n_used == 0 || n_slots < rows * n_used {
        return Err(MetalError::Shape(format!(
            "moe_combine_idx: rows {rows}, n {n}, n_used {n_used}, slots {n_slots}"
        )));
    }
    src.check(n_slots * n * 4, "combine src")?;
    slots.check(rows * n_used * 4, "combine slots")?;
    wts.check(n_slots * 4, "combine wts")?;
    out.check(rows * n * 4, "combine out")?;
    let params = CombineParams {
        n: n as u32,
        n_used: n_used as u32,
        rows: rows as u32,
        accumulate: 0,
    };
    let pipeline = ctx.pipeline("moe_combine_idx")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(src, 0);
    batch.set_slice(slots, 1);
    batch.set_slice(wts, 2);
    batch.set_slice(out, 3);
    batch.set_value(&params, 4);
    batch.dispatch_threads((n, rows, 1), (n.min(256), 1, 1));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{rope_table, rope_table_with_factors};

    /// Bits of `rope_table(4, 8, 500_000.0)` taken before the factor
    /// support landed: the no-factor table must not move.
    #[test]
    fn rope_table_without_factors_is_unchanged() {
        let pins: [(usize, usize, u32, u32); 3] = [
            (3, 1, 0x3f7e5f60, 0x3de68fc7),
            (3, 3, 0x3f800000, 0x39274c93),
            (2, 2, 0x3f7fffbd, 0x3b395d12),
        ];
        for t in [
            rope_table(4, 8, 500_000.0),
            rope_table_with_factors(4, 8, 500_000.0, None),
        ] {
            for &(pos, k, c, s) in &pins {
                let o = (pos * 4 + k) * 2;
                assert_eq!(t[o].to_bits(), c, "cos pos {pos} pair {k}");
                assert_eq!(t[o + 1].to_bits(), s, "sin pos {pos} pair {k}");
            }
        }
        // Unit factors divide by exactly 1.0: still the same table.
        assert_eq!(
            rope_table_with_factors(4, 8, 500_000.0, Some(&[1.0; 4])),
            rope_table(4, 8, 500_000.0)
        );
    }

    #[test]
    fn rope_table_divides_angles_by_factors() {
        let factors = [1.0f32, 2.0, 8.0, 32.0];
        let t = rope_table_with_factors(5, 8, 10_000.0, Some(&factors));
        // Hand-computed: pair k, pos p rotates by p * 10000^(-k/4) / f_k.
        let inv = [1.0f32, 0.1, 0.01, 0.001];
        for pos in 0..5 {
            for k in 0..4 {
                let want = pos as f32 * inv[k] / factors[k];
                let o = (pos * 4 + k) * 2;
                assert!((t[o] - want.cos()).abs() < 1e-6, "cos pos {pos} pair {k}");
                assert!(
                    (t[o + 1] - want.sin()).abs() < 1e-6,
                    "sin pos {pos} pair {k}"
                );
            }
        }
    }

    #[test]
    fn rope_table_matches_cpu_expressions() {
        let t = rope_table(3, 8, 10_000.0);
        assert_eq!(t.len(), 3 * 4 * 2);
        // position 0: every pair is (cos 0, sin 0) = (1, 0)
        for k in 0..4 {
            assert_eq!(t[2 * k], 1.0);
            assert_eq!(t[2 * k + 1], 0.0);
        }
        // position 2, pair 1: same arithmetic the CPU does
        let freq = 10_000f32.powf(-2.0 * 1.0 / 8.0);
        let (s, c) = (2.0f32 * freq).sin_cos();
        let row = 2 * 4;
        assert_eq!(t[(row + 1) * 2], c);
        assert_eq!(t[(row + 1) * 2 + 1], s);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct QkRopeParams {
    n_heads: u32,
    n_kv_heads: u32,
    head_dim: u32,
    rope_dim: u32,
    pos: u32,
    neox: u32,
    has_norm: u32,
    eps: f32,
    v_mode: u32,
}

/// Gemma 4's unweighted per-head V norm, folded into
/// [`encode_qk_norm_rope`].
#[derive(Clone, Copy)]
pub enum VNorm<'a> {
    /// Normalise the heads of this V row in place.
    InPlace(BufferSlice<'a>),
    /// A layer whose V is its raw K projection: write the K row's heads,
    /// normalised without the K weight, to this V row before K is
    /// normalised and rotated (needs the QK norm).
    FromK(BufferSlice<'a>),
}

/// Decode-time fusion of the per-head QK RMSNorm (when `norms` is given:
/// `(q_weights, k_weights)`, each `head_dim` f32) and RoPE at position
/// `pos` for one token: `q` holds `n_heads` heads, `k_row` `n_kv_heads`
/// heads (a KV-cache row), both rotated in place. One dispatch instead
/// of up to four; with `v`, Gemma 4's V norm too (see [`VNorm`]).
#[allow(clippy::too_many_arguments)]
pub fn encode_qk_norm_rope(
    ctx: &MetalContext,
    batch: &CommandBatch,
    q: BufferSlice<'_>,
    k_row: BufferSlice<'_>,
    norms: Option<(BufferSlice<'_>, BufferSlice<'_>)>,
    v: Option<VNorm<'_>>,
    table: BufferSlice<'_>,
    n_heads: usize,
    n_kv_heads: usize,
    head_dim: usize,
    rope_dim: usize,
    pos: usize,
    neox: bool,
    eps: f32,
) -> Result<(), MetalError> {
    if n_heads == 0 || n_kv_heads == 0 || head_dim == 0 || rope_dim > head_dim || rope_dim % 2 != 0
    {
        return Err(MetalError::Shape(format!(
            "qk_norm_rope: n_heads {n_heads}, n_kv_heads {n_kv_heads}, head_dim {head_dim}, rope_dim {rope_dim}"
        )));
    }
    q.check(n_heads * head_dim * 4, "qk_norm_rope q")?;
    k_row.check(n_kv_heads * head_dim * 4, "qk_norm_rope k")?;
    table.check((pos + 1) * (rope_dim / 2) * 8, "qk_norm_rope table")?;
    if let Some((qw, kw)) = &norms {
        qw.check(head_dim * 4, "qk_norm_rope q norm")?;
        kw.check(head_dim * 4, "qk_norm_rope k norm")?;
    }
    let (v_mode, v_row) = match v {
        None => (0u32, None),
        Some(VNorm::InPlace(r)) => (1, Some(r)),
        Some(VNorm::FromK(r)) => {
            if norms.is_none() {
                return Err(MetalError::Shape(
                    "qk_norm_rope: V from K rides on the K norm, which is absent".into(),
                ));
            }
            (2, Some(r))
        }
    };
    if let Some(r) = &v_row {
        r.check(n_kv_heads * head_dim * 4, "qk_norm_rope v")?;
    }
    let params = QkRopeParams {
        n_heads: n_heads as u32,
        n_kv_heads: n_kv_heads as u32,
        head_dim: head_dim as u32,
        rope_dim: rope_dim as u32,
        pos: pos as u32,
        neox: neox as u32,
        has_norm: norms.is_some() as u32,
        eps,
        v_mode,
    };
    let pipeline = ctx.pipeline("qk_norm_rope_f32")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(q, 0);
    batch.set_slice(k_row, 1);
    let (qw, kw) = norms.unwrap_or((q, k_row));
    batch.set_slice(qw, 2);
    batch.set_slice(kw, 3);
    batch.set_slice(table, 4);
    batch.set_value(&params, 5);
    batch.set_slice(v_row.unwrap_or(k_row), 6);
    let v_groups = if v_mode == 1 { n_kv_heads } else { 0 };
    batch.dispatch_groups(
        (n_heads + n_kv_heads + v_groups, 1, 1),
        (head_dim.min(128), 1, 1),
    );
    Ok(())
}
