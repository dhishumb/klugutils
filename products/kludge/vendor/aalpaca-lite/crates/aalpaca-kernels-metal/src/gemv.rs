//! Matrix-vector products: `y[n_out] = W[n_out, n_in] · x[n_in]` with the
//! weight dequantized in-shader. One kernel per quant kind.

use crate::buffer::BufferSlice;
use crate::context::CommandBatch;
use crate::{MetalContext, MetalError};

// Must match the GEMV_* constants in common.metal.
/// Rows per simdgroup for a matvec over `total_rows` output rows (all
/// experts of an expert-indexed dispatch counted). A threadgroup's fixed
/// cost is paid per `4 * R` rows and each x load serves R rows, so wide
/// matrices take R = 8; narrow ones take fewer rows per threadgroup so
/// enough threadgroups exist to fill the GPU. Measured on an M1 Max at
/// the Qwen3-30B-A3B and Llama 8B decode shapes (gemv.rs bench).
pub fn rows_per_sg(total_rows: usize) -> usize {
    match total_rows {
        0..=1023 => 1,
        1024..=4095 => 4,
        _ => 8,
    }
}

const SG_PER_TG: usize = 4;
const THREADS_PER_TG: usize = SG_PER_TG * 32;

/// Weight quantization kinds the GPU matvec supports. Block geometry
/// mirrors `aalpaca-quant`; duplicated rather than imported so this crate
/// sits below `aalpaca-quant` in the dependency graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(non_camel_case_types)] // matches ggml / aalpaca-gguf spelling
pub enum QuantKind {
    Q8_0,
    Q4_K,
    Q5_K,
    Q6_K,
    Q3_K,
    /// Unquantized f32 (MoE routers, norms used as matrices).
    F32,
    /// Unquantized f16 (Qwen 3's V projections in Q4_K_M files).
    F16,
}

impl QuantKind {
    /// Discriminant shared with `GEMV_KIND_*` in gemv_rows.metal.
    pub fn code(self) -> u32 {
        match self {
            QuantKind::Q8_0 => 0,
            QuantKind::Q4_K => 1,
            QuantKind::Q5_K => 2,
            QuantKind::Q6_K => 3,
            QuantKind::Q3_K => 4,
            QuantKind::F32 => 5,
            QuantKind::F16 => 6,
        }
    }

    /// Weights per block.
    pub const fn block_size(self) -> usize {
        match self {
            QuantKind::Q8_0 => 32,
            QuantKind::Q4_K | QuantKind::Q5_K | QuantKind::Q6_K | QuantKind::Q3_K => 256,
            QuantKind::F32 | QuantKind::F16 => 1,
        }
    }
    /// Bytes per block.
    pub const fn bytes_per_block(self) -> usize {
        match self {
            QuantKind::Q8_0 => 34,
            QuantKind::Q4_K => 144,
            QuantKind::Q5_K => 176,
            QuantKind::Q6_K => 210,
            QuantKind::Q3_K => 110,
            QuantKind::F32 => 4,
            QuantKind::F16 => 2,
        }
    }
    /// Name of the kernel function in the shader library.
    /// Name of the matvec kernel for this kind at `rows_per_sg` rows per
    /// simdgroup (1, 2, 4 or 8; see [`rows_per_sg`]).
    pub const fn kernel_name(self, rows_per_sg: usize) -> &'static str {
        macro_rules! names {
            ($base:literal) => {
                match rows_per_sg {
                    1 => concat!($base, "_r1"),
                    2 => concat!($base, "_r2"),
                    4 => concat!($base, "_r4"),
                    _ => concat!($base, "_r8"),
                }
            };
        }
        match self {
            QuantKind::Q8_0 => names!("gemv_q8_0"),
            QuantKind::Q4_K => names!("gemv_q4_k"),
            QuantKind::Q5_K => names!("gemv_q5_k"),
            QuantKind::Q6_K => names!("gemv_q6_k"),
            QuantKind::Q3_K => names!("gemv_q3_k"),
            QuantKind::F32 => names!("gemv_f32"),
            QuantKind::F16 => names!("gemv_f16"),
        }
    }
    /// Name of the fused multi-segment matvec kernel for this kind at
    /// `rows_per_sg` rows per simdgroup.
    pub const fn multi_kernel_name(self, rows_per_sg: usize) -> &'static str {
        macro_rules! names {
            ($base:literal) => {
                match rows_per_sg {
                    1 => concat!($base, "_r1"),
                    2 => concat!($base, "_r2"),
                    4 => concat!($base, "_r4"),
                    _ => concat!($base, "_r8"),
                }
            };
        }
        match self {
            QuantKind::Q8_0 => names!("gemv_multi_q8_0"),
            QuantKind::Q4_K => names!("gemv_multi_q4_k"),
            QuantKind::Q5_K => names!("gemv_multi_q5_k"),
            QuantKind::Q6_K => names!("gemv_multi_q6_k"),
            QuantKind::Q3_K => names!("gemv_multi_q3_k"),
            QuantKind::F32 => names!("gemv_multi_f32"),
            QuantKind::F16 => names!("gemv_multi_f16"),
        }
    }
    /// Name of the batched (GEMM) kernel for this kind.
    pub const fn gemm_kernel_name(self) -> &'static str {
        match self {
            QuantKind::Q8_0 => "gemm_q8_0",
            QuantKind::Q4_K => "gemm_q4_k",
            QuantKind::Q5_K => "gemm_q5_k",
            QuantKind::Q6_K => "gemm_q6_k",
            QuantKind::Q3_K => "gemm_q3_k",
            QuantKind::F32 => "gemm_f32",
            QuantKind::F16 => "gemm_f16",
        }
    }
    /// Name of the narrow (2..8 row) batched kernel for this kind.
    /// Name of the narrow GEMM kernel for this kind at `rows` (8, 16 or
    /// 32) rows per tile.
    pub const fn gemm_narrow_kernel_name(self, rows: usize) -> &'static str {
        macro_rules! names {
            ($base:literal) => {
                match rows {
                    8 => concat!("gemm8_", $base),
                    16 => concat!("gemm16_", $base),
                    _ => concat!("gemm32_", $base),
                }
            };
        }
        match self {
            QuantKind::Q8_0 => names!("q8_0"),
            QuantKind::Q4_K => names!("q4_k"),
            QuantKind::Q5_K => names!("q5_k"),
            QuantKind::Q6_K => names!("q6_k"),
            QuantKind::Q3_K => names!("q3_k"),
            QuantKind::F32 => names!("f32"),
            QuantKind::F16 => names!("f16"),
        }
    }
    /// Bytes occupied by an `n_out × n_in` matrix of this kind.
    pub const fn matrix_bytes(self, n_out: usize, n_in: usize) -> usize {
        n_out * (n_in / self.block_size()) * self.bytes_per_block()
    }
    pub const ALL: [QuantKind; 7] = [
        QuantKind::Q8_0,
        QuantKind::Q4_K,
        QuantKind::Q5_K,
        QuantKind::Q6_K,
        QuantKind::Q3_K,
        QuantKind::F32,
        QuantKind::F16,
    ];
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GemvParams {
    n_out: u32,
    n_in: u32,
    blocks_per_row: u32,
    expert_stride: u32,
    x_stride: u32,
    y_stride: u32,
    x_div: u32,
}

/// Most slots one expert-indexed dispatch takes: eight rows of a decode
/// step times eight experts each.
pub const EXPERT_MAX_SLOTS: usize = 64;

/// Expert-indexed matvec: grid row `k` (`0..n_used`) runs the matrix of
/// expert `sel[k]` at `w + sel[k] * stride_bytes`, on x row `k / x_div`
/// and into y row `k`.
#[derive(Clone, Copy)]
pub struct ExpertSelect<'a> {
    pub sel: BufferSlice<'a>,
    pub n_used: usize,
    pub stride_bytes: usize,
    pub x_stride: usize,
    pub y_stride: usize,
    /// Slots per x row (1 = one x row per slot). A decode step over `m`
    /// tokens with `k` experts each passes `k` with token-major `sel`, so
    /// the `k` slots of token `t` all read x row `t`. Ignored when
    /// `x_stride` is 0 (every slot reads row 0).
    pub x_div: usize,
}

impl ExpertSelect<'_> {
    /// Shape checks shared by the expert-indexed entry points; returns
    /// the number of x rows the slots read.
    fn x_rows(&self, what: &str) -> Result<usize, MetalError> {
        if self.n_used == 0 || self.n_used > EXPERT_MAX_SLOTS {
            return Err(MetalError::Shape(format!(
                "{what}: 1..={EXPERT_MAX_SLOTS} expert slots, got {}",
                self.n_used
            )));
        }
        if self.x_div == 0 || self.x_div > u32::MAX as usize {
            return Err(MetalError::Shape(format!(
                "{what}: x_div must be 1..=u32::MAX, got {}",
                self.x_div
            )));
        }
        self.sel
            .check(self.n_used * 4, &format!("{what} expert sel"))?;
        Ok((self.n_used - 1) / self.x_div + 1)
    }
}

/// Encode a matvec into `batch`. `w` must point at `n_out` rows of
/// `n_in / block_size` blocks laid out row-major exactly as in the GGUF;
/// `x` holds at least `n_in` f32; `y` receives `n_out` f32. `x` and `y`
/// are slices so a projection can read from, or write straight into, a
/// larger buffer such as a KV-cache row.
#[allow(clippy::too_many_arguments)] // kernel signature: context, batch, kind, weights, shape, in, out
pub fn encode_gemv(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
) -> Result<(), MetalError> {
    encode_gemv_impl(ctx, batch, kind, w, n_out, n_in, x, y, None)
}

/// [`encode_gemv`] over `experts.n_used` experts at once — one grid row
/// per selected expert, the expert index read from `experts.sel` on the
/// GPU. This is the mixture-of-experts decode step without a host
/// round-trip.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_experts(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    experts: ExpertSelect<'_>,
) -> Result<(), MetalError> {
    encode_gemv_impl(ctx, batch, kind, w, n_out, n_in, x, y, Some(experts))
}

#[allow(clippy::too_many_arguments)]
fn encode_gemv_impl(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    experts: Option<ExpertSelect<'_>>,
) -> Result<(), MetalError> {
    encode_gemv_rows(ctx, batch, kind, w, n_out, n_in, x, y, experts, None)
}

/// [`encode_gemv`] / [`encode_gemv_experts`] with an explicit rows-per-
/// simdgroup (1, 2, 4, 8) instead of the [`rows_per_sg`] heuristic;
/// for benchmarks.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_rows(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    experts: Option<ExpertSelect<'_>>,
    rows: Option<usize>,
) -> Result<(), MetalError> {
    let bs = kind.block_size();
    if n_in % bs != 0 || n_in % 4 != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?}: n_in {n_in} is not a multiple of {bs} (and of 4)"
        )));
    }
    if n_out == 0 || n_in == 0 {
        return Err(MetalError::Shape("empty matvec".into()));
    }
    let blocks_per_row = n_in / bs;
    let one = kind.matrix_bytes(n_out, n_in);
    let (n_used, stride, x_stride, y_stride, x_div, x_rows) = match experts {
        None => (1usize, 0usize, 0usize, 0usize, 1usize, 1usize),
        Some(e) => {
            let x_rows = e.x_rows("expert-indexed gemv")?;
            // x_stride 0 means every expert reads the same input row (the
            // decode case); otherwise rows must not overlap.
            if e.stride_bytes < one || (e.x_stride != 0 && e.x_stride < n_in) || e.y_stride < n_out
            {
                return Err(MetalError::Shape(
                    "expert-indexed gemv: stride smaller than one matrix / row".into(),
                ));
            }
            (
                e.n_used,
                e.stride_bytes,
                e.x_stride,
                e.y_stride,
                e.x_div,
                x_rows,
            )
        }
    };
    // Bounds: the weights are checked for one matrix; the expert index is
    // data (read on the GPU), so the caller guarantees `sel[k] < n_expert`
    // and that the stacked tensor spans every expert.
    w.check(one, &format!("{kind:?} weights"))?;
    x.check(((x_rows - 1) * x_stride + n_in) * 4, "gemv x")?;
    y.check(((n_used - 1) * y_stride + n_out) * 4, "gemv y")?;
    let params = GemvParams {
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: blocks_per_row as u32,
        expert_stride: stride as u32,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        x_div: x_div as u32,
    };
    let r = rows.unwrap_or_else(|| rows_per_sg(n_out * n_used));
    if !matches!(r, 1 | 2 | 4 | 8) {
        return Err(MetalError::Shape(format!(
            "rows per simdgroup must be 1, 2, 4 or 8, got {r}"
        )));
    }
    let pipeline = ctx.pipeline(kind.kernel_name(r))?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    // Plain mode never reads `sel`; bind the weights again so the slot is
    // never left unbound.
    batch.set_slice(experts.map(|e| e.sel).unwrap_or(w), 4);
    batch.dispatch_groups(
        (n_out.div_ceil(r * SG_PER_TG), n_used, 1),
        (THREADS_PER_TG, 1, 1),
    );
    Ok(())
}

/// Whether a multi-right-hand-side matvec ([`encode_gemv_mrhs`]) exists
/// for `kind`.
pub fn has_mrhs_gemv(kind: QuantKind) -> bool {
    matches!(kind, QuantKind::Q4_K | QuantKind::Q6_K)
}

/// Most input rows one [`encode_gemv_mrhs`] dispatch takes.
pub const MRHS_MAX_ROWS: usize = 8;

/// `y[j] = W x[j]` for `m` (2..=[`MRHS_MAX_ROWS`]) input rows in one
/// pass over the weights: the decode step over a few sessions costs
/// about one row's weight traffic instead of the fragment GEMM's
/// dequantize-and-multiply. Rows of `x` are `x_stride` floats apart and
/// rows of `y` are `y_stride` apart. `rows` is the weight rows per
/// simdgroup (1, 2 or 4; [`mrhs_rows`] when
/// `None`). Q4_K and Q6_K only ([`has_mrhs_gemv`]).
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_mrhs(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    rows: Option<usize>,
) -> Result<(), MetalError> {
    if !has_mrhs_gemv(kind) {
        return Err(MetalError::Shape(format!(
            "no multi-row matvec for {kind:?}"
        )));
    }
    if !(2..=MRHS_MAX_ROWS).contains(&m) {
        return Err(MetalError::Shape(format!(
            "multi-row matvec takes 2..={MRHS_MAX_ROWS} rows, got {m}"
        )));
    }
    let bs = kind.block_size();
    if n_in % bs != 0 || n_in % 4 != 0 || n_out == 0 || n_in == 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?}: bad multi-row matvec shape {n_out}x{n_in}"
        )));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape(
            "multi-row matvec: stride smaller than a row".into(),
        ));
    }
    w.check(kind.matrix_bytes(n_out, n_in), &format!("{kind:?} weights"))?;
    x.check(((m - 1) * x_stride + n_in) * 4, "mrhs x")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "mrhs y")?;
    let r = rows
        .or_else(|| mrhs_rows(kind, n_out, n_in, m))
        .unwrap_or(2);
    macro_rules! names {
        ($k:literal) => {
            match (m, r) {
                (2, 1) => concat!("gemv_", $k, "_mrhs2_r1"),
                (2, 2) => concat!("gemv_", $k, "_mrhs2_r2"),
                (2, 4) => concat!("gemv_", $k, "_mrhs2_r4"),
                (3, 1) => concat!("gemv_", $k, "_mrhs3_r1"),
                (3, 2) => concat!("gemv_", $k, "_mrhs3_r2"),
                (3, 4) => concat!("gemv_", $k, "_mrhs3_r4"),
                (4, 1) => concat!("gemv_", $k, "_mrhs4_r1"),
                (4, 2) => concat!("gemv_", $k, "_mrhs4_r2"),
                (4, 4) => concat!("gemv_", $k, "_mrhs4_r4"),
                (5, 1) => concat!("gemv_", $k, "_mrhs5_r1"),
                (5, 2) => concat!("gemv_", $k, "_mrhs5_r2"),
                (5, 4) => concat!("gemv_", $k, "_mrhs5_r4"),
                (6, 1) => concat!("gemv_", $k, "_mrhs6_r1"),
                (6, 2) => concat!("gemv_", $k, "_mrhs6_r2"),
                (6, 4) => concat!("gemv_", $k, "_mrhs6_r4"),
                (7, 1) => concat!("gemv_", $k, "_mrhs7_r1"),
                (7, 2) => concat!("gemv_", $k, "_mrhs7_r2"),
                (7, 4) => concat!("gemv_", $k, "_mrhs7_r4"),
                (8, 1) => concat!("gemv_", $k, "_mrhs8_r1"),
                (8, 2) => concat!("gemv_", $k, "_mrhs8_r2"),
                (8, 4) => concat!("gemv_", $k, "_mrhs8_r4"),
                _ => {
                    return Err(MetalError::Shape(format!(
                        "rows per simdgroup must be 1, 2 or 4, got {r}"
                    )));
                }
            }
        };
    }
    if kind == QuantKind::Q4_K && r == 4 {
        return Err(MetalError::Shape(
            "Q4_K multi-row matvec has no 4-row variant (it spills)".into(),
        ));
    }
    let name = match kind {
        QuantKind::Q4_K => names!("q4_k"),
        _ => names!("q6_k"),
    };
    let params = GemvParams {
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        expert_stride: 0,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        x_div: 1,
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.dispatch_groups(
        (n_out.div_ceil(r * SG_PER_TG), 1, 1),
        (THREADS_PER_TG, 1, 1),
    );
    Ok(())
}

/// Weight rows per simdgroup for [`encode_gemv_mrhs`] on a `n_out` x
/// `n_in` matrix at `m` input rows, or `None` when the fragment GEMM is
/// faster there (or no multi-row matvec exists for `kind`).
///
/// With the dequant-light fragment GEMM the multi-row matvec wins only on
/// the narrow projections (the K/V matrices, `n_out <= 2048`): the GEMM's
/// cost there is its fixed per-launch dequantise-and-stage work, which a
/// 1024-row matrix cannot amortise (Q4_K 1024x4096 at 8 rows: 76 us
/// against 103), and the engine's step is 1.5 to 2 ms shorter with it.
/// On the wide matrices it ties at two rows and loses from three (Q4_K
/// 14336x4096 at 3 rows: 424 us against 275), so those go to the GEMM.
/// Measured on an M1 Max (`mrhs_bandwidth` in `tests/gemv.rs`, then the
/// 8B's `batched_decode_tokens_per_second`).
pub fn mrhs_rows(kind: QuantKind, n_out: usize, _n_in: usize, m: usize) -> Option<usize> {
    if !(2..=MRHS_MAX_ROWS).contains(&m) || n_out > 2048 {
        return None;
    }
    match kind {
        QuantKind::Q4_K => Some(1),
        QuantKind::Q6_K => Some(2),
        _ => None,
    }
}

/// Whether the small-m matvec ([`encode_gemv_rm`]) exists for `kind`.
pub fn has_rm_gemv(kind: QuantKind) -> bool {
    matches!(kind, QuantKind::Q4_K | QuantKind::Q6_K)
}

/// Most input rows one [`encode_gemv_rm`] dispatch takes.
pub const RM_MAX_ROWS: usize = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct GemvRmParams {
    n_out: u32,
    n_in: u32,
    blocks_per_row: u32,
    flags: u32,
    x_stride: u32,
    y_stride: u32,
}

/// Epilogue of [`encode_gemv_rm_ex`].
pub enum RmEpilogue<'a> {
    /// `y[j] = W x[j]`.
    None,
    /// `y[j] += W x[j]` (the residual add folded into the matvec).
    Residual,
    /// `y[j] = act(W x[j]) * (W2 x[j])`: `w` is the gate matrix, this the
    /// up matrix of the same shape and kind. SiLU and tanh-GELU only.
    GateUp(BufferSlice<'a>, crate::ops::Activation),
}

/// `y[j] = W x[j]` for `m` (2..=[`RM_MAX_ROWS`]) input rows with the
/// activations held in registers across `rows` (1, 2, 4 or 8) weight rows
/// per simdgroup and half-precision multiply-accumulate (see
/// `gemv_rm.metal`). Agrees with the CPU to half-rounded-x accuracy, the
/// fragment GEMM's. Rows of `x` are `x_stride` floats apart, rows of `y`
/// `y_stride`.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_rm(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    rows: usize,
) -> Result<(), MetalError> {
    encode_gemv_rm_ex(
        ctx,
        batch,
        kind,
        w,
        n_out,
        n_in,
        x,
        x_stride,
        y,
        y_stride,
        m,
        rows,
        RmEpilogue::None,
    )
}

/// [`encode_gemv_rm`] with an epilogue: the residual add, or a gate/up
/// pair with the activation applied.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_rm_ex(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    rows: usize,
    epilogue: RmEpilogue<'_>,
) -> Result<(), MetalError> {
    if !has_rm_gemv(kind) {
        return Err(MetalError::Shape(format!("no small-m matvec for {kind:?}")));
    }
    if !(2..=RM_MAX_ROWS).contains(&m) {
        return Err(MetalError::Shape(format!(
            "small-m matvec takes 2..={RM_MAX_ROWS} rows, got {m}"
        )));
    }
    let bs = kind.block_size();
    if n_in % bs != 0 || n_in % 4 != 0 || n_out == 0 || n_in == 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?}: bad small-m matvec shape {n_out}x{n_in}"
        )));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape(
            "small-m matvec: stride smaller than a row".into(),
        ));
    }
    w.check(kind.matrix_bytes(n_out, n_in), &format!("{kind:?} weights"))?;
    x.check(((m - 1) * x_stride + n_in) * 4, "rm x")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "rm y")?;
    let (gate_up, flags) = match &epilogue {
        RmEpilogue::None => (None, 0),
        RmEpilogue::Residual => (None, GMF_RESIDUAL),
        RmEpilogue::GateUp(w2, act) => {
            w2.check(
                kind.matrix_bytes(n_out, n_in),
                &format!("{kind:?} up weights"),
            )?;
            let flags = match act {
                crate::ops::Activation::Silu => GMF_GATE_UP,
                crate::ops::Activation::GeluTanh => GMF_GATE_UP | GMF_GELU,
                crate::ops::Activation::GeluQuick => {
                    return Err(MetalError::Shape(
                        "small-m gate/up: SiLU and tanh-GELU only".into(),
                    ));
                }
            };
            (Some(*w2), flags)
        }
    };
    macro_rules! names {
        ($k:literal) => {
            match (gate_up.is_some(), m, rows) {
                (false, 2, 1) => concat!("gemv_", $k, "_rm2_r1"),
                (false, 2, 2) => concat!("gemv_", $k, "_rm2_r2"),
                (false, 2, 4) => concat!("gemv_", $k, "_rm2_r4"),
                (false, 2, 8) => concat!("gemv_", $k, "_rm2_r8"),
                (false, 3, 1) => concat!("gemv_", $k, "_rm3_r1"),
                (false, 3, 2) => concat!("gemv_", $k, "_rm3_r2"),
                (false, 3, 4) => concat!("gemv_", $k, "_rm3_r4"),
                (false, 3, 8) => concat!("gemv_", $k, "_rm3_r8"),
                (false, 4, 1) => concat!("gemv_", $k, "_rm4_r1"),
                (false, 4, 2) => concat!("gemv_", $k, "_rm4_r2"),
                (false, 4, 4) => concat!("gemv_", $k, "_rm4_r4"),
                (false, 4, 8) => concat!("gemv_", $k, "_rm4_r8"),
                (true, 2, 1) => concat!("gemv_", $k, "_rmg2_r1"),
                (true, 2, 2) => concat!("gemv_", $k, "_rmg2_r2"),
                (true, 2, 4) => concat!("gemv_", $k, "_rmg2_r4"),
                (true, 2, 8) => concat!("gemv_", $k, "_rmg2_r8"),
                (true, 3, 1) => concat!("gemv_", $k, "_rmg3_r1"),
                (true, 3, 2) => concat!("gemv_", $k, "_rmg3_r2"),
                (true, 3, 4) => concat!("gemv_", $k, "_rmg3_r4"),
                (true, 3, 8) => concat!("gemv_", $k, "_rmg3_r8"),
                (true, 4, 1) => concat!("gemv_", $k, "_rmg4_r1"),
                (true, 4, 2) => concat!("gemv_", $k, "_rmg4_r2"),
                (true, 4, 4) => concat!("gemv_", $k, "_rmg4_r4"),
                (true, 4, 8) => concat!("gemv_", $k, "_rmg4_r8"),
                _ => {
                    return Err(MetalError::Shape(format!(
                        "rows per simdgroup must be 1, 2, 4 or 8, got {rows}"
                    )));
                }
            }
        };
    }
    let name = match kind {
        QuantKind::Q4_K => names!("q4_k"),
        _ => names!("q6_k"),
    };
    let params = GemvRmParams {
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        flags,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    if let Some(w2) = gate_up {
        batch.set_slice(w2, 4);
    }
    batch.dispatch_groups(
        (n_out.div_ceil(rows * SG_PER_TG), 1, 1),
        (THREADS_PER_TG, 1, 1),
    );
    Ok(())
}

/// Whether a split-K matvec ([`encode_gemv_split`]) exists for `kind`.
pub fn has_split_gemv(kind: QuantKind) -> bool {
    matches!(kind, QuantKind::Q4_K | QuantKind::Q6_K)
}

/// The split-K matvec: `y = W x` with each threadgroup's four simdgroups
/// sharing `rows` (2, 4 or 8) rows and splitting the row's blocks four
/// ways, so a narrow, deep matrix (few rows, long rows) keeps a large
/// row count per x load and still fills the GPU. Q4_K and Q6_K only
/// ([`has_split_gemv`]).
#[allow(clippy::too_many_arguments)]
pub fn encode_gemv_split(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
    rows: usize,
) -> Result<(), MetalError> {
    let name = match (kind, rows) {
        (QuantKind::Q4_K, 2) => "gemv_q4_k_s4_r2",
        (QuantKind::Q4_K, 4) => "gemv_q4_k_s4_r4",
        (QuantKind::Q4_K, 8) => "gemv_q4_k_s4_r8",
        (QuantKind::Q6_K, 2) => "gemv_q6_k_s4_r2",
        (QuantKind::Q6_K, 4) => "gemv_q6_k_s4_r4",
        (QuantKind::Q6_K, 8) => "gemv_q6_k_s4_r8",
        _ => {
            return Err(MetalError::Shape(format!(
                "no split-K matvec for {kind:?} at {rows} rows (Q4_K / Q6_K at 2, 4, 8)"
            )));
        }
    };
    let bs = kind.block_size();
    if n_out == 0 || n_in == 0 || n_in % bs != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?}: n_in {n_in} is not a positive multiple of {bs}"
        )));
    }
    w.check(kind.matrix_bytes(n_out, n_in), &format!("{kind:?} weights"))?;
    x.check(n_in * 4, "gemv x")?;
    y.check(n_out * 4, "gemv y")?;
    let params = GemvParams {
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        expert_stride: 0,
        x_stride: 0,
        y_stride: 0,
        x_div: 1,
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(w, 4);
    batch.dispatch_groups((n_out.div_ceil(rows), 1, 1), (THREADS_PER_TG, 1, 1));
    Ok(())
}

// Must match GEMM_BM / GEMM_BN / GEMM_BK / GEMM_THREADS in gemm.metal.
const GEMM_BM: usize = 64;
const GEMM_BN: usize = 64;
const GEMM_BK: usize = 32;
const GEMM_THREADS: usize = 128;
/// Rows per tile of the narrow kernel; batches up to this size use it.
/// Largest row count the narrow GEMM tiles cover (8, 16 or 32 rows).
const GEMM_NARROW_MAX: usize = 32;

#[repr(C)]
#[derive(Clone, Copy)]
struct GemmParams {
    m: u32,
    n_out: u32,
    n_in: u32,
    blocks_per_row: u32,
    x_stride: u32,
    y_stride: u32,
    expert_stride: u32,
}

/// One threadgroup's work in a grouped GEMM: up to 64 consecutive rows
/// of X / Y, all routed to `expert`, against output tile `n_tile`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GemmTile {
    pub expert: u32,
    pub row0: u32,
    pub rows: u32,
    pub n_tile: u32,
}

impl GemmTile {
    /// Byte size of one tile record as the kernel reads it.
    pub const BYTES: usize = 16;

    /// Serialise tiles into `dst` (little-endian u32s), returning the
    /// number of bytes written.
    pub fn write_all(tiles: &[GemmTile], dst: &mut [u8]) -> usize {
        for (t, chunk) in tiles.iter().zip(dst.chunks_exact_mut(Self::BYTES)) {
            for (i, v) in [t.expert, t.row0, t.rows, t.n_tile].into_iter().enumerate() {
                chunk[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        tiles.len().min(dst.len() / Self::BYTES) * Self::BYTES
    }
}

/// Tile list for a grouped GEMM over `groups` of `(expert, row0, rows)`
/// (each group's rows are consecutive) against an `n_out`-wide
/// projection: every group is cut into pieces of at most `piece` rows
/// (8, 16, 32 or 64 — [`encode_gemm_grouped`] picks the tile kernel
/// from the largest piece), each crossed with every 64-wide output
/// tile. Smaller pieces waste less of a tile when groups are small
/// (an MoE prefill routes ~32 tokens per expert) at the cost of
/// dequantizing a group's weights once per piece.
pub fn plan_gemm_tiles(
    groups: &[(usize, usize, usize)],
    n_out: usize,
    piece: usize,
) -> Vec<GemmTile> {
    let n_tiles = n_out.div_ceil(GEMM_BN);
    let piece = piece.clamp(1, GEMM_BM);
    let mut out = Vec::new();
    for &(expert, row0, rows) in groups {
        let mut r = 0;
        while r < rows {
            let here = (rows - r).min(piece);
            for n_tile in 0..n_tiles {
                out.push(GemmTile {
                    expert: expert as u32,
                    row0: (row0 + r) as u32,
                    rows: here as u32,
                    n_tile: n_tile as u32,
                });
            }
            r += here;
        }
    }
    out
}

/// Upper bound on `plan_gemm_tiles` output for `slots` rows spread over
/// at most `n_groups` groups with pieces of at least `piece` rows:
/// sizes the tile buffer once.
pub fn max_gemm_tiles(slots: usize, n_groups: usize, n_out: usize, piece: usize) -> usize {
    (slots.div_ceil(piece.clamp(1, GEMM_BM)) + n_groups) * gemm_tile_cols(n_out)
}

/// Output-column tiles of the staged and register GEMMs for `n_out`.
pub fn gemm_tile_cols(n_out: usize) -> usize {
    n_out.div_ceil(GEMM_BN)
}

/// Batched matmul `Y[m, n_out] = X[m, n_in] · W^T`, weights dequantized
/// in-shader. `x_stride` / `y_stride` are the element strides between
/// rows of X and Y, so Y can be written straight into KV-cache rows.
/// For `m == 1` prefer [`encode_gemv`], which streams the weights at
/// full bandwidth; this kernel exists so a prompt costs one weight read
/// per 64 tokens instead of one per token.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
) -> Result<(), MetalError> {
    let bs = kind.block_size();
    if n_in % bs != 0 || n_in % GEMM_BK != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?} gemm: n_in {n_in} must be a multiple of {bs} and {GEMM_BK}"
        )));
    }
    if m == 0 || n_out == 0 {
        return Err(MetalError::Shape("empty gemm".into()));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape(format!(
            "gemm strides too small: x_stride {x_stride} < n_in {n_in} or y_stride {y_stride} < n_out {n_out}"
        )));
    }
    w.check(
        kind.matrix_bytes(n_out, n_in),
        &format!("{kind:?} gemm weights"),
    )?;
    x.check(((m - 1) * x_stride + n_in) * 4, "gemm x")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "gemm y")?;
    let params = GemmParams {
        m: m as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: 0,
    };
    // Tile rows: the smallest narrow tile that holds m, else the 64-row
    // kernel. A 64-row tile costs the same for 9 rows as for 64.
    let bm = match m {
        0..=8 => 8,
        9..=16 => 16,
        17..=GEMM_NARROW_MAX => 32,
        _ => GEMM_BM,
    };
    let pipeline = ctx.pipeline(if bm < GEMM_BM {
        kind.gemm_narrow_kernel_name(bm)
    } else {
        kind.gemm_kernel_name()
    })?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(w, 4); // tiles slot: unused in plain mode, must be bound
    batch.dispatch_groups(
        (n_out.div_ceil(GEMM_BN), m.div_ceil(bm), 1),
        (GEMM_THREADS, 1, 1),
    );
    Ok(())
}

/// Grouped GEMM over stacked expert matrices: one dispatch runs every
/// tile in `tiles` (see [`plan_gemm_tiles`]), each reading expert
/// `tile.expert`'s `[n_out, n_in]` matrix at `w + expert *
/// expert_stride` and rows `row0 .. row0 + rows` of X / Y. `n_rows`
/// bounds the row space of X and Y for the buffer checks; the tile
/// records themselves are trusted to lie inside it.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_grouped(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    n_rows: usize,
    tiles: BufferSlice<'_>,
    n_tiles: usize,
    tile_rows: usize,
    expert_stride: usize,
    n_expert: usize,
) -> Result<(), MetalError> {
    let bs = kind.block_size();
    if n_in % bs != 0 || n_in % GEMM_BK != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?} grouped gemm: n_in {n_in} must be a multiple of {bs} and {GEMM_BK}"
        )));
    }
    if n_rows == 0 || n_out == 0 || n_tiles == 0 || n_expert == 0 {
        return Err(MetalError::Shape("empty grouped gemm".into()));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape(format!(
            "grouped gemm strides too small: x_stride {x_stride} < n_in {n_in} or y_stride {y_stride} < n_out {n_out}"
        )));
    }
    if expert_stride < kind.matrix_bytes(n_out, n_in) || expert_stride > u32::MAX as usize {
        return Err(MetalError::Shape(format!(
            "grouped gemm: expert stride {expert_stride} bytes does not hold a {n_out}x{n_in} {kind:?} matrix"
        )));
    }
    w.check(
        (n_expert - 1) * expert_stride + kind.matrix_bytes(n_out, n_in),
        &format!("{kind:?} grouped gemm weights"),
    )?;
    x.check(((n_rows - 1) * x_stride + n_in) * 4, "grouped gemm x")?;
    y.check(((n_rows - 1) * y_stride + n_out) * 4, "grouped gemm y")?;
    tiles.check(n_tiles * GemmTile::BYTES, "grouped gemm tiles")?;
    let params = GemmParams {
        m: n_rows as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: expert_stride as u32,
    };
    // The tile kernel with the smallest height that holds every piece.
    let name = match tile_rows {
        0..=8 => kind.gemm_narrow_kernel_name(8),
        9..=16 => kind.gemm_narrow_kernel_name(16),
        17..=GEMM_NARROW_MAX => kind.gemm_narrow_kernel_name(32),
        _ => kind.gemm_kernel_name(),
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(tiles, 4);
    batch.dispatch_groups((n_tiles, 1, 1), (GEMM_THREADS, 1, 1));
    Ok(())
}

/// One-shot convenience: encode, run, wait. The forward pass never uses
/// this (it batches a whole token step); tests and the kernel bench do.
pub fn gemv(
    ctx: &MetalContext,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    y: BufferSlice<'_>,
) -> Result<(), MetalError> {
    let batch = ctx.begin()?;
    encode_gemv(ctx, &batch, kind, w, n_out, n_in, x, y)?;
    batch.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_geometry_matches_aalpaca_quant() {
        assert_eq!(QuantKind::Q8_0.matrix_bytes(4, 64), 4 * 2 * 34);
        assert_eq!(QuantKind::Q4_K.matrix_bytes(1, 256), 144);
        assert_eq!(QuantKind::Q5_K.matrix_bytes(1, 512), 352);
        assert_eq!(QuantKind::Q6_K.matrix_bytes(2, 256), 420);
        assert_eq!(QuantKind::Q3_K.matrix_bytes(1, 256), 110);
        for k in QuantKind::ALL {
            assert!(k.kernel_name(4).starts_with("gemv_"));
        }
    }
}

// ---- fused multi-segment matvec (decode) --------------------------------

/// Most segments one `encode_gemv_multi` dispatch runs.
pub const GEMV_MULTI_MAX_SEGS: usize = 4;
const GMF_RESIDUAL: u32 = 2;
const GMF_GATE_UP: u32 = 4;
const GMF_GELU: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GemvSegRaw {
    w_off: u64,
    w2_off: u64,
    kind: u32,
    n_out: u32,
    n_in: u32,
    blocks_per_row: u32,
    x_off: u32,
    y_buf: u32,
    y_off: u32,
    flags: u32,
    tg0: u32,
    expert_stride: u32,
    x_stride: u32,
    y_stride: u32,
    x_div: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GemvMultiParams {
    n_segs: u32,
    n_used: u32,
    eps: f32,
    norm_off: u32,
    segs: [GemvSegRaw; GEMV_MULTI_MAX_SEGS],
}

/// One projection in a fused dispatch: `y = W · x` over `n_out` rows,
/// reading `x` at `x_off` floats past the call's input. With `residual`
/// the result is added into `y`; with `gate_up` this is the gate matrix
/// and the paired "up" matrix of the same shape and kind is multiplied
/// in after the activation (`y = act(gate · x) * (up · x)`).
pub struct GemvSegment<'a> {
    pub kind: QuantKind,
    pub w: BufferSlice<'a>,
    pub n_out: usize,
    pub n_in: usize,
    pub x_off: usize,
    pub y: BufferSlice<'a>,
    pub residual: bool,
    pub gate_up: Option<(BufferSlice<'a>, crate::ops::Activation)>,
    /// Rows per simdgroup for this segment; `None` picks by `n_out`
    /// ([`rows_per_sg`]). Set from a per-device calibration.
    pub rows_per_sg: Option<usize>,
}

/// What the segments of one fused call share: the input row and an
/// optional expert selection (grid row `k` runs every segment for
/// expert `sel[k]`, with the strides of [`ExpertSelect`]).
pub struct GemvMulti<'a> {
    pub x: BufferSlice<'a>,
    pub experts: Option<ExpertSelect<'a>>,
}

/// Encode the segments in `segs` (1 to [`GEMV_MULTI_MAX_SEGS`]): one
/// dispatch per group of segments that share a quantization and a
/// rows-per-simdgroup choice (so a 4096-row projection and a 512-row
/// one do not force each other's tiling). All weight slices must come
/// from the same buffer (the GGUF mapping); outputs may target up to
/// four buffers per dispatch.
pub fn encode_gemv_multi(
    ctx: &MetalContext,
    batch: &CommandBatch,
    call: GemvMulti<'_>,
    segs: &[GemvSegment<'_>],
) -> Result<(), MetalError> {
    if segs.is_empty() || segs.len() > GEMV_MULTI_MAX_SEGS {
        return Err(MetalError::Shape(format!(
            "gemv_multi takes 1..={GEMV_MULTI_MAX_SEGS} segments, got {}",
            segs.len()
        )));
    }
    let n_used = call.experts.as_ref().map(|e| e.n_used).unwrap_or(1);
    let key = |s: &GemvSegment<'_>| {
        (
            s.kind.code(),
            s.rows_per_sg
                .unwrap_or_else(|| rows_per_sg(s.n_out * n_used)),
        )
    };
    let mut done = vec![false; segs.len()];
    for i in 0..segs.len() {
        if done[i] {
            continue;
        }
        let k = key(&segs[i]);
        let mut group: Vec<&GemvSegment<'_>> = Vec::new();
        for (j, s) in segs.iter().enumerate() {
            if !done[j] && key(s) == k {
                done[j] = true;
                group.push(s);
            }
        }
        encode_gemv_multi_group(ctx, batch, &call, &group, k.1)?;
    }
    Ok(())
}

fn encode_gemv_multi_group(
    ctx: &MetalContext,
    batch: &CommandBatch,
    call: &GemvMulti<'_>,
    segs: &[&GemvSegment<'_>],
    r: usize,
) -> Result<(), MetalError> {
    let kind = segs[0].kind;
    let w_raw = segs[0].w.raw;
    let (n_used, stride, x_stride, y_stride, x_div, x_rows) = match &call.experts {
        None => (1usize, 0usize, 0usize, 0usize, 1usize, 1usize),
        Some(e) => {
            let x_rows = e.x_rows("gemv_multi")?;
            (
                e.n_used,
                e.stride_bytes,
                e.x_stride,
                e.y_stride,
                e.x_div,
                x_rows,
            )
        }
    };
    let mut y_bufs: Vec<&crate::buffer::RawBuffer> = Vec::new();
    let mut raw = [GemvSegRaw::default(); GEMV_MULTI_MAX_SEGS];
    let mut tiles = 0usize;
    let rows_per_tg = r * SG_PER_TG;
    for (i, seg) in segs.iter().enumerate() {
        let bs = seg.kind.block_size();
        if seg.n_in % bs != 0 || seg.n_in % 4 != 0 || seg.n_out == 0 {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: {:?} n_out {} n_in {} (n_in must be a multiple of {bs} and 4)",
                seg.kind, seg.n_out, seg.n_in
            )));
        }
        if !std::ptr::eq(seg.w.raw, w_raw) {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: weights are not in the same buffer as segment 0"
            )));
        }
        let one = seg.kind.matrix_bytes(seg.n_out, seg.n_in);
        if stride != 0 && stride < one {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: expert stride {stride} < one matrix ({one} bytes)"
            )));
        }
        seg.w.check(one, "gemv_multi weights")?;
        if x_stride != 0 && x_stride < seg.n_in {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: x_stride {x_stride} < n_in {}",
                seg.n_in
            )));
        }
        if stride != 0 && y_stride < seg.n_out {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: y_stride {y_stride} < n_out {}",
                seg.n_out
            )));
        }
        call.x.check(
            (seg.x_off + (x_rows - 1) * x_stride + seg.n_in) * 4,
            "gemv_multi x",
        )?;
        seg.y
            .check(((n_used - 1) * y_stride + seg.n_out) * 4, "gemv_multi y")?;
        if seg.y.offset % 4 != 0 {
            return Err(MetalError::Shape(format!(
                "gemv_multi segment {i}: y offset {} is not float-aligned",
                seg.y.offset
            )));
        }
        let y_buf = match y_bufs.iter().position(|b| std::ptr::eq(*b, seg.y.raw)) {
            Some(p) => p,
            None => {
                if y_bufs.len() == 4 {
                    return Err(MetalError::Shape(
                        "gemv_multi: more than four output buffers".into(),
                    ));
                }
                y_bufs.push(seg.y.raw);
                y_bufs.len() - 1
            }
        };
        let mut flags = 0u32;
        if seg.residual {
            flags |= GMF_RESIDUAL;
        }
        let mut w2_off = 0u64;
        if let Some((w2, act)) = &seg.gate_up {
            if !std::ptr::eq(w2.raw, w_raw) {
                return Err(MetalError::Shape(format!(
                    "gemv_multi segment {i}: up weights are not in the weights buffer"
                )));
            }
            w2.check(one, "gemv_multi up weights")?;
            flags |= GMF_GATE_UP;
            if matches!(act, crate::ops::Activation::GeluTanh) {
                flags |= GMF_GELU;
            }
            w2_off = w2.offset as u64;
        }
        raw[i] = GemvSegRaw {
            w_off: seg.w.offset as u64,
            w2_off,
            kind: seg.kind.code(),
            n_out: seg.n_out as u32,
            n_in: seg.n_in as u32,
            blocks_per_row: (seg.n_in / bs) as u32,
            x_off: seg.x_off as u32,
            y_buf: y_buf as u32,
            y_off: (seg.y.offset / 4) as u32,
            flags,
            tg0: tiles as u32,
            expert_stride: stride as u32,
            x_stride: x_stride as u32,
            y_stride: y_stride as u32,
            x_div: x_div as u32,
            _pad: 0,
        };
        tiles += seg.n_out.div_ceil(rows_per_tg);
    }
    let params = GemvMultiParams {
        n_segs: segs.len() as u32,
        n_used: n_used as u32,
        eps: 0.0,
        norm_off: 0,
        segs: raw,
    };
    let pipeline = ctx.pipeline(kind.multi_kernel_name(r))?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(
        BufferSlice {
            raw: w_raw,
            offset: 0,
        },
        0,
    );
    batch.set_slice(call.x, 1);
    for slot in 0..4 {
        let b = y_bufs.get(slot).copied().unwrap_or(y_bufs[0]);
        batch.set_slice(BufferSlice { raw: b, offset: 0 }, 2 + slot);
    }
    batch.set_slice(call.experts.as_ref().map(|e| e.sel).unwrap_or(segs[0].w), 7);
    batch.set_value(&params, 8);
    batch.dispatch_groups((tiles, n_used, 1), (THREADS_PER_TG, 1, 1));
    Ok(())
}

// ---- register-fragment small-batch GEMM (m <= 32) -------------------------

/// Rows per output tile of the fragment GEMM (four simdgroups × 8).
pub const GEMMF_ROWS_PER_TG: usize = 32;
/// Most rows one fragment-GEMM call (or grouped tile) covers.
pub const GEMMF_MAX_ROWS: usize = 32;

#[repr(C)]
#[derive(Clone, Copy)]
struct GemmFragParams {
    m: u32,
    n_out: u32,
    n_in: u32,
    blocks_per_row: u32,
    xt_stride: u32,
    y_stride: u32,
    expert_stride: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TransposeParams {
    m: u32,
    n_in: u32,
    x_stride: u32,
    xt_stride: u32,
}

impl QuantKind {
    /// Whether the fragment GEMM has a dequantizer for this kind.
    pub const fn has_frag_gemm(self) -> bool {
        matches!(
            self,
            QuantKind::Q4_K | QuantKind::Q6_K | QuantKind::Q8_0 | QuantKind::F16 | QuantKind::F32
        )
    }

    fn frag_kernel_name(self, m: usize, rb: usize) -> &'static str {
        macro_rules! names {
            ($base:literal) => {
                match (m, rb) {
                    (0..=8, 2) => concat!("gemmf_", $base, "_m8_rb2"),
                    (0..=8, 4) => concat!("gemmf_", $base, "_m8_rb4"),
                    (0..=8, _) => concat!("gemmf_", $base, "_m8"),
                    (9..=16, _) => concat!("gemmf_", $base, "_m16"),
                    _ => concat!("gemmf_", $base, "_m32"),
                }
            };
        }
        match self {
            QuantKind::Q4_K => names!("q4_k"),
            QuantKind::Q6_K => names!("q6_k"),
            QuantKind::Q8_0 => names!("q8_0"),
            QuantKind::F16 => names!("f16"),
            _ => names!("f32"),
        }
    }
}

/// Bytes of scratch the fragment GEMMs need for `xt_rows` activation rows
/// of width `n_in`: the transposed x (`n_in * xt_stride` halves,
/// `xt_stride` = rows rounded up to even) followed by the per-sub-block
/// activation sums the Q4_K / Q6_K kernels correct with (per 32-wide
/// sub-block and x row, one f32).
/// Size every `xt` buffer with this.
pub fn frag_xt_bytes(n_in: usize, xt_rows: usize) -> usize {
    let xt_stride = xt_rows.next_multiple_of(2);
    n_in * xt_stride * 2 + (n_in / 32) * xt_stride * 4
}

/// Transpose `m` rows of `n_in` f32 (rows `x_stride` apart) into `xt`
/// (fragment-major, then the activation sums; see transpose_xt in the
/// shader and [`frag_xt_bytes`]). `xt_stride` is `m` rounded up to even.
#[allow(clippy::too_many_arguments)]
fn encode_transpose_xt(
    ctx: &MetalContext,
    batch: &CommandBatch,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    xt_stride: usize,
    m: usize,
    n_in: usize,
) -> Result<(), MetalError> {
    x.check(((m - 1) * x_stride + n_in) * 4, "transpose x")?;
    xt.check(frag_xt_bytes(n_in, xt_stride), "transpose xt")?;
    let params = TransposeParams {
        m: m as u32,
        n_in: n_in as u32,
        x_stride: x_stride as u32,
        xt_stride: xt_stride as u32,
    };
    let pipeline = ctx.pipeline("transpose_xt")?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(x, 0);
    batch.set_slice(xt, 1);
    batch.set_value(&params, 2);
    batch.dispatch_threads((n_in, m, 1), (256.min(n_in), 1, 1));
    Ok(())
}

/// Small-batch GEMM (`m` <= [`GEMMF_MAX_ROWS`]) that dequantizes straight
/// into matrix-unit operands: `y[m, n_out] = x[m, n_in] · W^T`. `xt` is
/// scratch for the transposed x (`n_in * (m rounded up to even)` f16). Kinds without a
/// fragment dequantizer (Q5_K, Q3_K) fall back to [`encode_gemm`].
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
) -> Result<(), MetalError> {
    encode_gemm_frag_rb(
        ctx, batch, kind, w, n_out, n_in, x, x_stride, xt, y, y_stride, m, 1,
    )
}

/// [`encode_gemm_frag`] with `rb` row blocks (of 8 rows) per simdgroup
/// for `m <= 8`: the x fragments are shared across `8 * rb` rows. Which
/// `rb` is fastest is a per-device choice (see the engine's calibration).
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag_rb(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    rb: usize,
) -> Result<(), MetalError> {
    encode_gemm_frag_rb_xt(
        ctx, batch, kind, w, n_out, n_in, x, x_stride, xt, y, y_stride, m, rb, false,
    )
    .map(|_| ())
}

/// [`encode_gemm_frag_rb`] that skips the transpose of `x` into `xt`
/// when `xt_ready` (an earlier call left the same `x`, `x_stride`, `m`
/// and `n_in` transposed there, and nothing has written `xt` or `x`
/// since). Returns whether the dispatch read `xt`, that is whether `xt`
/// holds this `x` transposed afterwards: `false` when the kind or shape
/// fell back to [`encode_gemm`], which neither reads nor writes `xt`.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag_rb_xt(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    rb: usize,
    xt_ready: bool,
) -> Result<bool, MetalError> {
    if !kind.has_frag_gemm() || m > GEMMF_MAX_ROWS || !matches!(rb, 1 | 2 | 4) || (rb > 1 && m > 8)
    {
        encode_gemm(
            ctx, batch, kind, w, n_out, n_in, x, x_stride, y, y_stride, m,
        )?;
        return Ok(false);
    }
    let bs = kind.block_size();
    if m == 0 || n_out == 0 || n_in % bs != 0 || n_in % 32 != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?} fragment gemm: m {m}, n_out {n_out}, n_in {n_in} (n_in must be a multiple of {bs} and 32)"
        )));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape("fragment gemm strides too small".into()));
    }
    w.check(kind.matrix_bytes(n_out, n_in), "fragment gemm weights")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "fragment gemm y")?;
    let xt_stride = m.next_multiple_of(2);
    xt.check(frag_xt_bytes(n_in, xt_stride), "fragment gemm xt")?;
    if xt_ready {
        x.check(((m - 1) * x_stride + n_in) * 4, "fragment gemm x")?;
    } else {
        encode_transpose_xt(ctx, batch, x, x_stride, xt, xt_stride, m, n_in)?;
    }
    let params = GemmFragParams {
        m: m as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        xt_stride: xt_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: 0,
    };
    let pipeline = ctx.pipeline(kind.frag_kernel_name(m, rb))?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(xt, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(w, 4);
    batch.dispatch_groups(
        (n_out.div_ceil(GEMMF_ROWS_PER_TG * rb), 1, 1),
        (GEMM_THREADS, 1, 1),
    );
    Ok(true)
}

/// Most rows the `m <= 8` fragment GEMM specialisation serves.
pub const FRAG8_MAX_ROWS: usize = 8;

/// Epilogue of [`encode_gemm_frag8`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frag8Epilogue {
    /// `y[j] = W x[j]`.
    None,
    /// `y[j] += W x[j]` (the residual add folded in).
    Residual,
}

/// Whether [`encode_gemm_frag8`] has a kernel for this kind (Q4_K, Q6_K,
/// Q8_0).
pub const fn has_frag8(kind: QuantKind) -> bool {
    matches!(kind, QuantKind::Q4_K | QuantKind::Q6_K | QuantKind::Q8_0)
}

/// The `(k slices, row blocks per simdgroup)` choices [`encode_gemm_frag8`]
/// instantiates for a kind, the first being the fragment GEMM's own
/// tiling. Q6_K stops at two row blocks: four spill (1000 us against 300
/// at 4096x14336).
pub fn frag8_choices(kind: QuantKind) -> &'static [(usize, usize)] {
    const Q4K: &[(usize, usize)] = &[
        (1, 1),
        (1, 2),
        (1, 4),
        (2, 1),
        (2, 2),
        (2, 4),
        (4, 1),
        (4, 2),
        (4, 4),
    ];
    const Q6K: &[(usize, usize)] = &[(1, 1), (1, 2), (2, 1), (2, 2), (4, 1), (4, 2)];
    match kind {
        QuantKind::Q4_K => Q4K,
        QuantKind::Q6_K | QuantKind::Q8_0 => Q6K,
        _ => &[],
    }
}

/// Kernel names are built from the choice; each distinct one is leaked
/// once (a few dozen in a process's life) because pipeline lookup wants
/// `&'static str`.
fn frag8_name(base: &str, ks: usize, rb: usize, epi: usize) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let name = format!("gemmf8_{base}_ks{ks}_rb{rb}_e{epi}");
    let mut names = NAMES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("frag8 name table poisoned");
    if let Some(n) = names.get(&name) {
        return n;
    }
    let leaked: &'static str = Box::leak(name.clone().into_boxed_str());
    names.insert(name, leaked);
    leaked
}

/// `y[m, n_out] = x[m, n_in] · W^T` for `m` in 1..=[`FRAG8_MAX_ROWS`] on
/// the fragment GEMM's operands (Q4_K, Q6_K) with `ks` simdgroups
/// splitting k and `rb` row blocks per simdgroup (see
/// [`frag8_choices`]; `shaders/gemm_frag8.metal`). `xt` is scratch of
/// [`frag_xt_bytes`]`(n_in, m)`.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag8(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    ks: usize,
    rb: usize,
    epilogue: Frag8Epilogue,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
) -> Result<(), MetalError> {
    encode_frag8_kernel(
        ctx, batch, kind, ks, rb, epilogue, w, n_out, n_in, x, x_stride, xt, y, y_stride, m, false,
    )
}

/// [`encode_gemm_frag8`] that skips the transpose of `x` into `xt` when
/// `xt_ready`: an earlier [`encode_gemm_frag8_xt`] or
/// [`encode_gemm_frag_rb_xt`] left the same `x`, `x_stride`, `m` and
/// `n_in` transposed there (the layout is the same for both), and
/// nothing has written `xt` or `x` since. Several projections off one
/// input (q, k and v; gate and up) then pay for one transpose.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag8_xt(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    ks: usize,
    rb: usize,
    epilogue: Frag8Epilogue,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    xt_ready: bool,
) -> Result<(), MetalError> {
    encode_frag8_kernel(
        ctx, batch, kind, ks, rb, epilogue, w, n_out, n_in, x, x_stride, xt, y, y_stride, m,
        xt_ready,
    )
}

/// The weight loads of the fragment GEMM's access pattern at `rb` row
/// blocks and nothing else (the bandwidth floor of that pattern; the
/// result in `y` is meaningless). For the floor table in
/// `docs/plans/four-row-decode.md`.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_frag8_loads(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    rb: usize,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    m: usize,
) -> Result<(), MetalError> {
    let name = match (kind, rb) {
        (QuantKind::Q4_K, 1) => "gemmf8_q4_k_loads_rb1",
        (QuantKind::Q4_K, 2) => "gemmf8_q4_k_loads_rb2",
        (QuantKind::Q4_K, 4) => "gemmf8_q4_k_loads_rb4",
        (QuantKind::Q6_K, 1) => "gemmf8_q6_k_loads_rb1",
        (QuantKind::Q6_K, 2) => "gemmf8_q6_k_loads_rb2",
        (QuantKind::Q6_K, 4) => "gemmf8_q6_k_loads_rb4",
        _ => {
            return Err(MetalError::Shape(
                "frag8 loads: Q4_K/Q6_K, rb 1, 2, 4".into(),
            ));
        }
    };
    let params = frag8_params(kind, n_out, n_in, n_out, m);
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(xt, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.dispatch_groups((n_out.div_ceil(32 * rb), 1, 1), (GEMM_THREADS, 1, 1));
    Ok(())
}

fn frag8_params(
    kind: QuantKind,
    n_out: usize,
    n_in: usize,
    y_stride: usize,
    m: usize,
) -> GemmFragParams {
    GemmFragParams {
        m: m as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / kind.block_size()) as u32,
        xt_stride: m.next_multiple_of(2) as u32,
        y_stride: y_stride as u32,
        expert_stride: 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_frag8_kernel(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    ks: usize,
    rb: usize,
    epilogue: Frag8Epilogue,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
    xt_ready: bool,
) -> Result<(), MetalError> {
    let base = match kind {
        QuantKind::Q4_K => "q4_k",
        QuantKind::Q6_K => "q6_k",
        QuantKind::Q8_0 => "q8_0",
        _ => return Err(MetalError::Shape(format!("no frag8 kernel for {kind:?}"))),
    };
    if !frag8_choices(kind).contains(&(ks, rb)) {
        return Err(MetalError::Shape(format!(
            "frag8 {kind:?}: no kernel for ks {ks}, rb {rb}"
        )));
    }
    let bs = kind.block_size();
    if m == 0 || m > FRAG8_MAX_ROWS || n_out == 0 || n_in == 0 || n_in % bs != 0 {
        return Err(MetalError::Shape(format!(
            "frag8 {kind:?}: m {m} (1..={FRAG8_MAX_ROWS}), n_out {n_out}, n_in {n_in} (multiple of {bs})"
        )));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape("frag8 strides too small".into()));
    }
    w.check(kind.matrix_bytes(n_out, n_in), "frag8 weights")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "frag8 y")?;
    let xt_stride = m.next_multiple_of(2);
    xt.check(frag_xt_bytes(n_in, xt_stride), "frag8 xt")?;
    if xt_ready {
        x.check(((m - 1) * x_stride + n_in) * 4, "frag8 x")?;
    } else {
        encode_transpose_xt(ctx, batch, x, x_stride, xt, xt_stride, m, n_in)?;
    }
    let params = frag8_params(kind, n_out, n_in, y_stride, m);
    let epi = usize::from(epilogue == Frag8Epilogue::Residual);
    let pipeline = ctx.pipeline(frag8_name(base, ks, rb, epi))?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(xt, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    let rows_per_tg = (4 / ks) * 8 * rb;
    batch.dispatch_groups((n_out.div_ceil(rows_per_tg), 1, 1), (GEMM_THREADS, 1, 1));
    Ok(())
}

/// Tile list for [`encode_gemm_grouped_frag`]: every group is cut into
/// pieces of at most [`GEMMF_MAX_ROWS`] rows, each crossed with every
/// 32-row output tile.
/// Output-column tiles of the fragment GEMM for `n_out`.
pub fn gemm_frag_tile_cols(n_out: usize) -> usize {
    n_out.div_ceil(GEMMF_ROWS_PER_TG)
}

/// Upper bound on `plan_gemm_frag_tiles` output (see [`max_gemm_tiles`]).
pub fn max_gemm_frag_tiles(slots: usize, n_groups: usize, n_out: usize) -> usize {
    (slots.div_ceil(GEMMF_MAX_ROWS) + n_groups) * gemm_frag_tile_cols(n_out)
}

pub fn plan_gemm_frag_tiles(groups: &[(usize, usize, usize)], n_out: usize) -> Vec<GemmTile> {
    let n_tiles = n_out.div_ceil(GEMMF_ROWS_PER_TG);
    let mut out = Vec::new();
    for &(expert, row0, rows) in groups {
        let mut r = 0;
        while r < rows {
            let here = (rows - r).min(GEMMF_MAX_ROWS);
            for n_tile in 0..n_tiles {
                out.push(GemmTile {
                    expert: expert as u32,
                    row0: (row0 + r) as u32,
                    rows: here as u32,
                    n_tile: n_tile as u32,
                });
            }
            r += here;
        }
    }
    out
}

/// Grouped fragment GEMM over stacked experts (see [`encode_gemm_grouped`]
/// for the contract): `x` holds `n_rows` gathered rows, `xt` is scratch
/// for their transpose (`n_in * (n_rows rounded up to even)` f16), and every tile's rows are
/// consecutive slots of it. The largest tile decides the kernel width.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_grouped_frag(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    n_rows: usize,
    tiles: BufferSlice<'_>,
    tile_list: &[GemmTile],
    expert_stride: usize,
    n_expert: usize,
) -> Result<(), MetalError> {
    let widest = tile_list.iter().map(|t| t.rows as usize).max().unwrap_or(0);
    if tile_list.is_empty()
        || tile_list
            .iter()
            .any(|t| (t.row0 + t.rows) as usize > n_rows)
    {
        return Err(MetalError::Shape(
            "grouped fragment gemm: empty plan or tile outside the row space".into(),
        ));
    }
    encode_gemm_grouped_frag_fixed(
        ctx,
        batch,
        kind,
        w,
        n_out,
        n_in,
        x,
        x_stride,
        xt,
        y,
        y_stride,
        n_rows,
        tiles,
        tile_list.len(),
        widest,
        expert_stride,
        n_expert,
    )
}

/// [`encode_gemm_grouped_frag`] for a plan built on the GPU: `n_tiles`
/// records are dispatched (empty ones return at once) with the kernel
/// for tiles of up to `widest` rows.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_grouped_frag_fixed(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    xt: BufferSlice<'_>,
    y: BufferSlice<'_>,
    y_stride: usize,
    n_rows: usize,
    tiles: BufferSlice<'_>,
    n_tiles: usize,
    widest: usize,
    expert_stride: usize,
    n_expert: usize,
) -> Result<(), MetalError> {
    if !kind.has_frag_gemm() {
        return Err(MetalError::Shape(format!("{kind:?} has no fragment gemm")));
    }
    let bs = kind.block_size();
    if n_rows == 0
        || n_out == 0
        || n_in % bs != 0
        || n_in % 32 != 0
        || n_tiles == 0
        || n_expert == 0
        || widest == 0
        || widest > GEMMF_MAX_ROWS
    {
        return Err(MetalError::Shape(
            "grouped fragment gemm: empty or misaligned shape".into(),
        ));
    }
    if x_stride < n_in || y_stride < n_out || expert_stride < kind.matrix_bytes(n_out, n_in) {
        return Err(MetalError::Shape(
            "grouped fragment gemm: strides too small".into(),
        ));
    }
    w.check(
        (n_expert - 1) * expert_stride + kind.matrix_bytes(n_out, n_in),
        "grouped fragment gemm weights",
    )?;
    y.check(
        ((n_rows - 1) * y_stride + n_out) * 4,
        "grouped fragment gemm y",
    )?;
    tiles.check(n_tiles * GemmTile::BYTES, "grouped fragment gemm tiles")?;
    let xt_stride = n_rows.next_multiple_of(2);
    xt.check(frag_xt_bytes(n_in, xt_stride), "grouped fragment gemm xt")?;
    encode_transpose_xt(ctx, batch, x, x_stride, xt, xt_stride, n_rows, n_in)?;
    let params = GemmFragParams {
        m: n_rows as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        xt_stride: xt_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: expert_stride as u32,
    };
    let pipeline = ctx.pipeline(kind.frag_kernel_name(widest, 1))?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(xt, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(tiles, 4);
    batch.dispatch_groups((n_tiles, 1, 1), (GEMM_THREADS, 1, 1));
    Ok(())
}

// ---- register-operand tiled GEMM (any m) ---------------------------------

/// Rows per tile of the register-operand GEMM.
pub const GEMMR_BM: usize = 64;

impl QuantKind {
    fn reg_kernel_name(self) -> Option<&'static str> {
        match self {
            QuantKind::Q4_K => Some("gemmr_q4_k"),
            QuantKind::Q6_K => Some("gemmr_q6_k"),
            QuantKind::Q8_0 => Some("gemmr_q8_0"),
            QuantKind::F16 => Some("gemmr_f16"),
            QuantKind::F32 => Some("gemmr_f32"),
            _ => None,
        }
    }
}

/// Tiled GEMM that builds the weight operand in registers (see
/// gemm_reg.metal): `y[m, n_out] = x[m, n_in] · W^T` for any `m`, 64×64
/// tiles. Kinds without a register dequantizer fall back to the staged
/// tile.
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_reg(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    m: usize,
) -> Result<(), MetalError> {
    let Some(name) = kind.reg_kernel_name() else {
        return encode_gemm(
            ctx, batch, kind, w, n_out, n_in, x, x_stride, y, y_stride, m,
        );
    };
    let bs = kind.block_size();
    if m == 0 || n_out == 0 || n_in % bs != 0 || n_in % 32 != 0 {
        return Err(MetalError::Shape(format!(
            "{kind:?} register gemm: m {m}, n_out {n_out}, n_in {n_in} (n_in must be a multiple of {bs} and 32)"
        )));
    }
    if x_stride < n_in || y_stride < n_out {
        return Err(MetalError::Shape("register gemm strides too small".into()));
    }
    w.check(kind.matrix_bytes(n_out, n_in), "register gemm weights")?;
    x.check(((m - 1) * x_stride + n_in) * 4, "register gemm x")?;
    y.check(((m - 1) * y_stride + n_out) * 4, "register gemm y")?;
    let params = GemmParams {
        m: m as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: 0,
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(w, 4);
    batch.dispatch_groups(
        (n_out.div_ceil(GEMM_BN), m.div_ceil(GEMMR_BM), 1),
        (GEMM_THREADS, 1, 1),
    );
    Ok(())
}

/// Grouped register-operand GEMM over stacked experts (contract as
/// [`encode_gemm_grouped`]; tiles from [`plan_gemm_tiles`] with pieces
/// of at most [`GEMMR_BM`] rows).
#[allow(clippy::too_many_arguments)]
pub fn encode_gemm_grouped_reg(
    ctx: &MetalContext,
    batch: &CommandBatch,
    kind: QuantKind,
    w: BufferSlice<'_>,
    n_out: usize,
    n_in: usize,
    x: BufferSlice<'_>,
    x_stride: usize,
    y: BufferSlice<'_>,
    y_stride: usize,
    n_rows: usize,
    tiles: BufferSlice<'_>,
    n_tiles: usize,
    expert_stride: usize,
    n_expert: usize,
) -> Result<(), MetalError> {
    let Some(name) = kind.reg_kernel_name() else {
        return Err(MetalError::Shape(format!("{kind:?} has no register gemm")));
    };
    let bs = kind.block_size();
    if n_rows == 0
        || n_out == 0
        || n_in % bs != 0
        || n_in % 32 != 0
        || n_tiles == 0
        || n_expert == 0
    {
        return Err(MetalError::Shape(
            "grouped register gemm: empty or misaligned shape".into(),
        ));
    }
    if x_stride < n_in || y_stride < n_out || expert_stride < kind.matrix_bytes(n_out, n_in) {
        return Err(MetalError::Shape(
            "grouped register gemm: strides too small".into(),
        ));
    }
    w.check(
        (n_expert - 1) * expert_stride + kind.matrix_bytes(n_out, n_in),
        "grouped register gemm weights",
    )?;
    x.check(
        ((n_rows - 1) * x_stride + n_in) * 4,
        "grouped register gemm x",
    )?;
    y.check(
        ((n_rows - 1) * y_stride + n_out) * 4,
        "grouped register gemm y",
    )?;
    tiles.check(n_tiles * GemmTile::BYTES, "grouped register gemm tiles")?;
    let params = GemmParams {
        m: n_rows as u32,
        n_out: n_out as u32,
        n_in: n_in as u32,
        blocks_per_row: (n_in / bs) as u32,
        x_stride: x_stride as u32,
        y_stride: y_stride as u32,
        expert_stride: expert_stride as u32,
    };
    let pipeline = ctx.pipeline(name)?;
    batch.set_pipeline(&pipeline);
    batch.set_slice(w, 0);
    batch.set_slice(x, 1);
    batch.set_slice(y, 2);
    batch.set_value(&params, 3);
    batch.set_slice(tiles, 4);
    batch.dispatch_groups((n_tiles, 1, 1), (GEMM_THREADS, 1, 1));
    Ok(())
}
