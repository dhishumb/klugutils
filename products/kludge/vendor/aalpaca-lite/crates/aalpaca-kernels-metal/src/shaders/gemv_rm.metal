// Small-m matvec (m = 2..4 input rows): weights stream once, are
// converted once per weight row to half (q is an integer 0..15, exact),
// and multiply the m rows' activations held in registers as half2 pairs.
//
// Why it exists: the multi-row matvec (gemv_mrhs) re-reads x for every
// weight row it handles (R <= 2: the unpacked weights spill beyond that),
// so each extra input row costs a whole matvec's worth of L1 traffic
// (14336x4096 Q4_K: 143 us at m = 1, +140 us per extra row), and the
// fragment GEMM is flat at ~275 us for every m in 2..8. Here a lane
// loads its x slice for all m rows once per block sweep and reuses it for
// R weight rows (R = 4 or 8, the one-row matvec's own amortisation), with
// weights converted on the fly instead of held unpacked.
//
// Arithmetic per lane, block and weight row: 32 weights = four 8-weight
// segments, one per (sub-block, lane); per segment and input row four
// half2 FMAs over (weight pair, x pair) with the two halves of the pair
// being weights k and k+2 (the pairing the nibble-bias trick yields for
// free), then one float conversion and the segment's scale. The k-quant
// min term uses the float sum of the segment's x like the one-row matvec.
// x is rounded to half, as in the fragment GEMM; accumulation is half
// over four pairs (eight products), then float.

// One Q4_K weight row's block for this lane against the m rows' held
// activations: adds the block's contribution for each input row j to acc[j].
template <uint M>
inline void rm_q4k_row(device const uchar* blk, uint iq, uint ir,
                       thread const half2 (&xh)[M][4][4], thread const float (&xs)[M][4],
                       thread float* acc)
{
    const uint shift16 = 16 * iq;
    const uint4 h = *reinterpret_cast<device const uint4*>(blk);
    const half2 hd = as_type<half2>(h.x);
    const float d = float(hd.x);
    const float dmin = float(hd.y);
    const uint s0 = (h.y >> shift16) & 0xFFFFu;
    const uint s2 = (h.z >> shift16) & 0xFFFFu;
    const uint s4 = (h.w >> shift16) & 0xFFFFu;
    const uint sc_lo = s0 & 0x3F3Fu;
    const uint mn_lo = s2 & 0x3F3Fu;
    const uint sc_hi = (s4 & 0x0F0Fu) | ((s0 & 0xC0C0u) >> 2);
    const uint mn_hi = ((s4 >> 4) & 0x0F0Fu) | ((s2 & 0xC0C0u) >> 2);
    const float4 sk = float4(float(sc_lo & 0xFFu), float(sc_lo >> 8),
                             float(sc_hi & 0xFFu), float(sc_hi >> 8));
    const float4 sm = float4(float(mn_lo & 0xFFu), float(mn_lo >> 8),
                             float(mn_hi & 0xFFu), float(mn_hi >> 8));
    const uint2 q1 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + ir * 8);
    const uint2 q2 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + 64 + ir * 8);
    // Segment s's four weight pairs (k, k+2), (k+1, k+3), ... as exact halves.
    half2 q[4][4];
    const uint words[4] = { q1.x, q1.y, q2.x, q2.y };
    _Pragma("clang loop unroll(full)")
    for (uint s = 0; s < 4; ++s) {
        const uint sh = (s & 1) * 4;
        const uint wa = words[(s >> 1) * 2];
        const uint wb = words[(s >> 1) * 2 + 1];
        q[s][0] = as_type<half2>(((wa >> sh) & 0x000F000Fu) | BIAS_HALF2) - half2(1024.0h);
        q[s][1] = as_type<half2>(((wa >> (sh + 8)) & 0x000F000Fu) | BIAS_HALF2) - half2(1024.0h);
        q[s][2] = as_type<half2>(((wb >> sh) & 0x000F000Fu) | BIAS_HALF2) - half2(1024.0h);
        q[s][3] = as_type<half2>(((wb >> (sh + 8)) & 0x000F000Fu) | BIAS_HALF2) - half2(1024.0h);
    }
    _Pragma("clang loop unroll(full)")
    for (uint j = 0; j < M; ++j) {
        float sc = 0.0f;
        float mn = 0.0f;
        _Pragma("clang loop unroll(full)")
        for (uint s = 0; s < 4; ++s) {
            half2 a = q[s][0] * xh[j][s][0];
            a = fma(q[s][1], xh[j][s][1], a);
            a = fma(q[s][2], xh[j][s][2], a);
            a = fma(q[s][3], xh[j][s][3], a);
            sc = fma(sk[s], float(a.x) + float(a.y), sc);
            mn = fma(sm[s], xs[j][s], mn);
        }
        acc[j] += d * sc - dmin * mn;
    }
}

// `GU`: W2 is a second matrix of the same shape (the "up" of a gate/up
// pair) accumulated into sumu from the same activation registers, so a
// gate/up dispatch loads and converts x once for both.
template <uint R, uint M, bool GU>
inline void gemv_rm_q4_k(device const uchar* W, device const uchar* W2,
                         device const float* x, uint x_stride,
                         uint n_out, uint blocks_per_row, uint row0, uint lane,
                         thread float* sumf, thread float* sumu)
{
    const uint n_rows = min(uint(R), n_out - row0);
    const uint ix = lane >> 3;
    const uint iq = (lane >> 2) & 1;
    const uint ir = lane & 3;
    const ulong row_stride = (ulong)blocks_per_row * Q4_K_BYTES;
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < R * M; ++i) {
        sumf[i] = 0.0f;
        if (GU) {
            sumu[i] = 0.0f;
        }
    }
    for (uint it = 0; it < blocks_per_row; it += 4) {
        const uint b = it + ix;
        if (b >= blocks_per_row) {
            break;
        }
        const uint xb = b * QK_K + iq * 64 + ir * 8;
        // Segment s of row j: weights xb + {0, 32, 128, 160} + 0..8.
        half2 xh[M][4][4];
        float xs[M][4];
        _Pragma("clang loop unroll(full)")
        for (uint j = 0; j < M; ++j) {
            device const float* xr = x + (ulong)j * x_stride + xb;
            _Pragma("clang loop unroll(full)")
            for (uint s = 0; s < 4; ++s) {
                const uint off = (s & 1) * 32 + (s >> 1) * 128;
                const float4 a = *reinterpret_cast<device const float4*>(xr + off);
                const float4 c = *reinterpret_cast<device const float4*>(xr + off + 4);
                xh[j][s][0] = half2(half(a.x), half(a.z));
                xh[j][s][1] = half2(half(a.y), half(a.w));
                xh[j][s][2] = half2(half(c.x), half(c.z));
                xh[j][s][3] = half2(half(c.y), half(c.w));
                xs[j][s] = hsum(a) + hsum(c);
            }
        }
        _Pragma("clang loop unroll(full)")
        for (uint r = 0; r < R; ++r) {
            // A row past n_out reads the last valid row; its sums are never written.
            const uint rr = min(r, n_rows - 1);
            const ulong off = (row0 + rr) * row_stride + b * Q4_K_BYTES;
            rm_q4k_row<M>(W + off, iq, ir, xh, xs, sumf + r * M);
            if (GU) {
                rm_q4k_row<M>(W2 + off, iq, ir, xh, xs, sumu + r * M);
            }
        }
    }
}

// Q6_K: one block per simdgroup sweep, a lane owns two consecutive l values
// of four runs (positions 0, 32, 64, 96 of its half-block), i.e. four
// weight pairs per block and weight row, each with its own group scale.
// (q - 32) is exact in half; the pair's product is scaled in float.
template <uint M>
inline void rm_q6k_row(device const uchar* blk, uint half_sel, uint l0, uint is,
                       thread const half2 (&xh)[M][4], thread float* acc)
{
    const uint ql_a = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0);
    const uint ql_b = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0 + 32);
    const uint qh_v = *reinterpret_cast<device const ushort*>(blk + 128 + half_sel * 32 + l0);
    device const uchar* scp = blk + 192 + half_sel * 8 + is;
    const float4 sc = float4(float(char(scp[0])), float(char(scp[2])),
                             float(char(scp[4])), float(char(scp[6])));
    const float d = f16_at(blk + 208);
    // Run s: low (s = 0, 1) or high (s = 2, 3) nibble of ql_a (s even)
    // or ql_b (s odd) plus the two high bits (qh_v >> 2s).
    const uint v0 = (ql_a & 0x0F0Fu) | ((qh_v & 0x0303u) << 4);
    const uint v1 = (ql_b & 0x0F0Fu) | (((qh_v >> 2) & 0x0303u) << 4);
    const uint v2 = ((ql_a >> 4) & 0x0F0Fu) | (((qh_v >> 4) & 0x0303u) << 4);
    const uint v3 = ((ql_b >> 4) & 0x0F0Fu) | (((qh_v >> 6) & 0x0303u) << 4);
    half2 q[4];
    const uint vs[4] = { v0, v1, v2, v3 };
    _Pragma("clang loop unroll(full)")
    for (uint s = 0; s < 4; ++s) {
        const uint u = (vs[s] & 0x00FFu) | ((vs[s] & 0xFF00u) << 8);
        q[s] = as_type<half2>(u | BIAS_HALF2) - half2(1056.0h);
    }
    _Pragma("clang loop unroll(full)")
    for (uint j = 0; j < M; ++j) {
        float2 t = float2(0.0f);
        _Pragma("clang loop unroll(full)")
        for (uint s = 0; s < 4; ++s) {
            t = fma(float2(q[s] * xh[j][s]), float2(sc[s]), t);
        }
        acc[j] += d * (t.x + t.y);
    }
}

template <uint R, uint M, bool GU>
inline void gemv_rm_q6_k(device const uchar* W, device const uchar* W2,
                         device const float* x, uint x_stride,
                         uint n_out, uint blocks_per_row, uint row0, uint lane,
                         thread float* sumf, thread float* sumu)
{
    const uint half_sel = lane >> 4;
    const uint l0 = (lane & 15) * 2;
    const uint is = l0 >> 4;
    const ulong row_stride = (ulong)blocks_per_row * Q6_K_BYTES;
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < R * M; ++i) {
        sumf[i] = 0.0f;
        if (GU) {
            sumu[i] = 0.0f;
        }
    }
    for (uint b = 0; b < blocks_per_row; ++b) {
        const uint xb = b * QK_K + half_sel * 128 + l0;
        half2 xh[M][4];
        _Pragma("clang loop unroll(full)")
        for (uint j = 0; j < M; ++j) {
            device const float* xr = x + (ulong)j * x_stride + xb;
            _Pragma("clang loop unroll(full)")
            for (uint s = 0; s < 4; ++s) {
                const float2 v = *reinterpret_cast<device const float2*>(xr + 32 * s);
                xh[j][s] = half2(half(v.x), half(v.y));
            }
        }
        _Pragma("clang loop unroll(full)")
        for (uint r = 0; r < R; ++r) {
            const uint row = min(row0 + r, n_out - 1);
            const ulong off = row * row_stride + b * Q6_K_BYTES;
            rm_q6k_row<M>(W + off, half_sel, l0, is, xh, sumf + r * M);
            if (GU) {
                rm_q6k_row<M>(W2 + off, half_sel, l0, is, xh, sumu + r * M);
            }
        }
    }
}

// Epilogue flags are gemv_multi's (GMF_RESIDUAL, GMF_GATE_UP, GMF_GELU).
struct GemvRmParams {
    uint n_out;
    uint n_in;
    uint blocks_per_row;
    uint flags;
    uint x_stride;
    uint y_stride;
};

// y[j] (+)= W x[j]: plain, with the residual add folded in when
// GMF_RESIDUAL is set.
#define GEMV_RM_KERNEL(NAME, ROWS, R, M)                                                       \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  x [[buffer(1)]],                                                      \
    device float*        y [[buffer(2)]],                                                      \
    constant GemvRmParams& p [[buffer(3)]],                                                    \
    uint tg   [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    const uint row0 = (tg * GEMV_SG_PER_TG + sg) * R;                                          \
    if (row0 >= p.n_out) {                                                                     \
        return;                                                                                \
    }                                                                                          \
    float sumf[R * M];                                                                         \
    ROWS<R, M, false>(W, W, x, p.x_stride, p.n_out, p.blocks_per_row, row0, lane, sumf, sumf); \
    const bool residual = (p.flags & GMF_RESIDUAL) != 0;                                       \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < R * M; ++i) {                                                         \
        const float total = simd_sum(sumf[i]);                                                 \
        const uint r = i / M, j = i % M;                                                       \
        if (lane == 0 && row0 + r < p.n_out) {                                                 \
            device float* dst = y + (ulong)j * p.y_stride + row0 + r;                          \
            *dst = residual ? (*dst + total) : total;                                          \
        }                                                                                      \
    }                                                                                          \
}

// y[j] = act(Wg x[j]) * (Wu x[j]): the gate and up matrices (same shape
// and kind) in one dispatch with the activation applied in the epilogue.
#define GEMV_RMG_KERNEL(NAME, ROWS, R, M)                                                      \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  x [[buffer(1)]],                                                      \
    device float*        y [[buffer(2)]],                                                      \
    constant GemvRmParams& p [[buffer(3)]],                                                    \
    device const uchar*  W2 [[buffer(4)]],                                                     \
    uint tg   [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    const uint row0 = (tg * GEMV_SG_PER_TG + sg) * R;                                          \
    if (row0 >= p.n_out) {                                                                     \
        return;                                                                                \
    }                                                                                          \
    float sumf[R * M];                                                                         \
    float sumu[R * M];                                                                         \
    ROWS<R, M, true>(W, W2, x, p.x_stride, p.n_out, p.blocks_per_row, row0, lane, sumf, sumu);  \
    const bool gelu = (p.flags & GMF_GELU) != 0;                                               \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < R * M; ++i) {                                                         \
        const float g = simd_sum(sumf[i]);                                                     \
        const float u = simd_sum(sumu[i]);                                                     \
        const uint r = i / M, j = i % M;                                                       \
        if (lane == 0 && row0 + r < p.n_out) {                                                 \
            y[(ulong)j * p.y_stride + row0 + r] = gemv_act(g, gelu) * u;                       \
        }                                                                                      \
    }                                                                                          \
}

#define GEMV_RM_Q4_K_FOR_R(R)                                                                  \
GEMV_RM_KERNEL(gemv_q4_k_rm2_r##R, gemv_rm_q4_k, R, 2)                                         \
GEMV_RM_KERNEL(gemv_q4_k_rm3_r##R, gemv_rm_q4_k, R, 3)                                         \
GEMV_RM_KERNEL(gemv_q4_k_rm4_r##R, gemv_rm_q4_k, R, 4)                                         \
GEMV_RMG_KERNEL(gemv_q4_k_rmg2_r##R, gemv_rm_q4_k, R, 2)                                       \
GEMV_RMG_KERNEL(gemv_q4_k_rmg3_r##R, gemv_rm_q4_k, R, 3)                                       \
GEMV_RMG_KERNEL(gemv_q4_k_rmg4_r##R, gemv_rm_q4_k, R, 4)

#define GEMV_RM_Q6_K_FOR_R(R)                                                                  \
GEMV_RM_KERNEL(gemv_q6_k_rm2_r##R, gemv_rm_q6_k, R, 2)                                         \
GEMV_RM_KERNEL(gemv_q6_k_rm3_r##R, gemv_rm_q6_k, R, 3)                                         \
GEMV_RM_KERNEL(gemv_q6_k_rm4_r##R, gemv_rm_q6_k, R, 4)                                         \
GEMV_RMG_KERNEL(gemv_q6_k_rmg2_r##R, gemv_rm_q6_k, R, 2)                                       \
GEMV_RMG_KERNEL(gemv_q6_k_rmg3_r##R, gemv_rm_q6_k, R, 3)                                       \
GEMV_RMG_KERNEL(gemv_q6_k_rmg4_r##R, gemv_rm_q6_k, R, 4)

GEMV_RM_Q6_K_FOR_R(1)
GEMV_RM_Q6_K_FOR_R(2)
GEMV_RM_Q6_K_FOR_R(4)
GEMV_RM_Q6_K_FOR_R(8)

GEMV_RM_Q4_K_FOR_R(1)
GEMV_RM_Q4_K_FOR_R(2)
GEMV_RM_Q4_K_FOR_R(4)
GEMV_RM_Q4_K_FOR_R(8)
