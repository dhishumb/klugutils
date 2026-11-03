// Fused multi-segment matvec for decode. One dispatch runs up to
// GEMV_MAX_SEGS projections ("segments") of one quantization that share
// an input row: each threadgroup finds its segment from the cumulative
// tile counts and runs that kind's row routine at the dispatch's
// rows-per-simdgroup. Per-segment residual epilogue (y += result) and a
// gate/up pair with the activation applied in the epilogue; expert-
// indexed mode (grid y) as in the single-matrix kernels.
//
// Instantiated per kind and per R like the plain kernels: a single
// kernel with every kind's row routine compiled in ran at 384 threads
// per threadgroup against the plain kernel's 576 and measured slower
// than the dispatches it replaced. A norm prologue was tried and
// dropped — a norm recomputed per threadgroup costs more than its own
// kernel (see docs/plans/everyday-speed.md).

constant constexpr uint GEMV_MAX_SEGS = 4;
constant constexpr uint GMF_RESIDUAL = 2u;
constant constexpr uint GMF_GATE_UP = 4u;
constant constexpr uint GMF_GELU = 8u;

struct GemvSeg {
    ulong w_off;          // bytes from W to this segment's matrix
    ulong w2_off;         // bytes from W to the "up" matrix (GMF_GATE_UP)
    uint kind;            // GEMV_KIND_*
    uint n_out;
    uint n_in;
    uint blocks_per_row;
    uint x_off;           // floats from x
    uint y_buf;           // which of y0..y3
    uint y_off;           // floats into that buffer
    uint flags;           // GMF_*
    uint tg0;             // first threadgroup of this segment
    uint expert_stride;   // bytes between stacked experts; 0 = plain
    uint x_stride;        // floats between expert input rows
    uint y_stride;        // floats between expert output rows
    uint x_div;           // slots per input row (>= 1): slot k reads row k / x_div
    uint pad0;
};

struct GemvMultiParams {
    uint n_segs;
    uint n_used;          // expert rows in the grid (1 in plain mode)
    float eps;            // unused (kept for layout)
    uint norm_off;        // unused (kept for layout)
    GemvSeg segs[GEMV_MAX_SEGS];
};

// tanh-GELU with the cubic clamped: past |v| ~ 10 the activation is
// already v or 0 to float precision, and v^3 overflows well before the
// values a synthetic weight set (or a bad layer) can produce.
inline float gemv_act(float v, bool gelu) {
    if (gelu) {
        const float c = clamp(v, -10.0f, 10.0f);
        const float inner = 0.79788456f * (c + 0.044715f * c * c * c);
        return 0.5f * v * (1.0f + tanh(inner));
    }
    return v / (1.0f + exp(-v));
}

#define GEMV_MULTI_KERNEL(NAME, ROWS, R)                                                             \
kernel void NAME(                                                                             \
    device const uchar*  W    [[buffer(0)]],                                                  \
    device const float*  x    [[buffer(1)]],                                                  \
    device float*        y0   [[buffer(2)]],                                                  \
    device float*        y1   [[buffer(3)]],                                                  \
    device float*        y2   [[buffer(4)]],                                                  \
    device float*        y3   [[buffer(5)]],                                                  \
    device const uint*   sel  [[buffer(7)]],                                                  \
    constant GemvMultiParams& p [[buffer(8)]],                                                \
    uint2 tg2 [[threadgroup_position_in_grid]],                                               \
    uint tid  [[thread_index_in_threadgroup]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                             \
    uint lane [[thread_index_in_simdgroup]])                                                  \
{                                                                                             \
    uint s = 0;                                                                               \
    for (uint i = 1; i < p.n_segs; ++i) {                                                     \
        if (tg2.x >= p.segs[i].tg0) {                                                         \
            s = i;                                                                            \
        }                                                                                     \
    }                                                                                         \
    /* A register copy: every field is read in a hot loop, and dynamic */                     \
    /* indexing into the constant array would turn each into a load. */                       \
    const GemvSeg g = p.segs[s];                                                              \
    const uint tg = tg2.x - g.tg0;                                                            \
    device const uchar* w1 = W + g.w_off;                                                     \
    device const uchar* w2 = W + g.w2_off;                                                    \
    device const float* xin = x + g.x_off;                                                    \
    device float* y = ((g.y_buf == 0) ? y0 : (g.y_buf == 1) ? y1 : (g.y_buf == 2) ? y2 : y3) + g.y_off;\
    if (g.expert_stride != 0) {                                                               \
        const uint k = tg2.y;                                                                 \
        const ulong e = (ulong)sel[k] * g.expert_stride;                                      \
        w1 += e;                                                                              \
        w2 += e;                                                                              \
        xin += (ulong)(k / g.x_div) * g.x_stride;                                             \
        y += (ulong)k * g.y_stride;                                                           \
    }                                                                                         \
    const uint row0 = (tg * GEMV_SG_PER_TG + sg) * R;                          \
    const bool has_rows = row0 < g.n_out;                                                     \
    const bool gate_up = (g.flags & GMF_GATE_UP) != 0;                                        \
    float sumf[R];                                                             \
    float sumu[R];                                                             \
    for (uint r = 0; r < R; ++r) {                                             \
        sumf[r] = 0.0f;                                                                       \
        sumu[r] = 0.0f;                                                                       \
    }                                                                                         \
                                                                                              \
    if (has_rows) {                                                                            \
        const DevX xa = { xin };                                                               \
        ROWS<R>(w1, xa, g.n_out, g.blocks_per_row, row0, lane, sumf);                          \
        if (gate_up) {                                                                         \
            ROWS<R>(w2, xa, g.n_out, g.blocks_per_row, row0, lane, sumu);                      \
        }                                                                                      \
    }                                                                                          \
    if (!has_rows) {                                                                          \
        return;                                                                               \
    }                                                                                         \
                                                                                              \
    const bool residual = (g.flags & GMF_RESIDUAL) != 0;                                      \
    const bool gelu = (g.flags & GMF_GELU) != 0;                                              \
    for (uint r = 0; r < R; ++r) {                                             \
        float v = simd_sum(sumf[r]);                                                          \
        if (gate_up) {                                                                        \
            const float u = simd_sum(sumu[r]);                                                \
            v = gemv_act(v, gelu) * u;                                                        \
        }                                                                                     \
        const uint row = row0 + r;                                                            \
        if (lane == 0 && row < g.n_out) {                                                     \
            y[row] = residual ? (y[row] + v) : v;                                             \
        }                                                                                     \
    }                                                                                         \
}

#define GEMV_MULTI_KERNELS_FOR(R)                                                              \
GEMV_MULTI_KERNEL(gemv_multi_q8_0_r##R, gemv_rows_q8_0, R)                                    \
GEMV_MULTI_KERNEL(gemv_multi_q4_k_r##R, gemv_rows_q4_k, R)                                    \
GEMV_MULTI_KERNEL(gemv_multi_q5_k_r##R, gemv_rows_q5_k, R)                                    \
GEMV_MULTI_KERNEL(gemv_multi_q6_k_r##R, gemv_rows_q6_k, R)                                    \
GEMV_MULTI_KERNEL(gemv_multi_q3_k_r##R, gemv_rows_q3_k, R)                                    \
GEMV_MULTI_KERNEL(gemv_multi_f32_r##R, gemv_rows_f32, R)                                      \
GEMV_MULTI_KERNEL(gemv_multi_f16_r##R, gemv_rows_f16, R)

GEMV_MULTI_KERNELS_FOR(1)
GEMV_MULTI_KERNELS_FOR(2)
GEMV_MULTI_KERNELS_FOR(4)
GEMV_MULTI_KERNELS_FOR(8)
