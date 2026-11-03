// Small-batch GEMM (m <= 32) without threadgroup staging, and without
// per-weight dequantisation for the K-quants.
//
// Every lane holds the weights it owns in each 8x8 matrix-unit operand
// directly in registers (the lane -> element map pinned by the ops
// tests), the x operand arrives transposed (k-major) so a lane's two
// elements are one float2 load, and a simdgroup owns 8 output rows for
// the whole of k: no threadgroup memory, no barriers, weights read once
// at matvec-like bandwidth.
//
// The K-quants are not dequantized to value before the multiply; the
// format's scales are applied to sums instead of to weights, exactly:
//
// Q4_K: w = d·sc_j·q − dmin·mn_j per 32-weight sub-block j of a 256-block.
//   The A operand is sc_j·q, an integer of at most 63·15 = 945, exact in
//   half (a nibble ORed into the mantissa of 1024.0, then one fused
//   multiply-add by sc_j with −1024·sc_j: exact). The matrix unit sums
//   x_k·(sc_j·q_k) over all eight sub-blocks of the block in float; the
//   block's d multiplies that sum once per block. The min term is
//   −dmin·mn_j·S_j with S_j the sum of the sub-block's x (precomputed
//   once per GEMM by transpose_xt), one float fma per accumulator
//   element and sub-block.
// Q6_K: w = d·sc_g·(q − 32) per 16-weight group g; sc_g·(q − 32) needs
//   13 bits, so the A operand is q − 32 (exact in half) and d·sc_g
//   multiplies each group's float partial sum, once per element.
//
// Half-by-half products are exact in float, so no rounding enters
// beyond the float sums (and the weights are no longer rounded to half,
// as they were).
//
// Per simdgroup: rows r0..r0+8·RB; MB fragments of 8 x-columns
// (m <= 8·MB); accumulators f32. Per 32-wide sub-block: the lane's eight
// weights feed four A fragments, 4·MB B fragments (half2 loads),
// 4·MB multiply-accumulates.

struct GemmFragParams {
    uint m;               // x columns (rows of the original X) in this call
    uint n_out;
    uint n_in;
    uint blocks_per_row;
    uint xt_stride;       // elements between consecutive k rows of Xᵀ (= total x rows)
    uint y_stride;        // elements between consecutive rows of Y
    uint expert_stride;   // grouped mode: bytes between stacked experts; 0 = plain
};

constant constexpr uint GEMMF_ROWS_PER_TG = 32;   // 4 simdgroups × 8 rows

// k is permuted inside every 32-wide sub-block. Weight kk (0..32) sits in
// A fragment f at column r (a lane holding columns 2q, 2q+1 owns row
// parts q = r/2, i = r%2) where, with g = kk/16, u = kk%16, q = u/4,
// v = u%4:  f = 2g + (v&1),  r = 2q + (v>>1). So fragments 0 and 1 hold
// the first 16 weights (Q6_K's first scale group), fragments 2 and 3 the
// second 16, and a lane's four weights of one group are four consecutive
// weights 4q..4q+3 of it: one 32-bit load, and the pairs (0,2) and (1,3)
// of those four land in fragments 2g and 2g+1 as a half2 each. The B
// operand (x) uses the same map (transpose_xt, the register GEMM's
// staging), so the dot product is unchanged.
inline void frag_slot(uint kk, thread uint& f, thread uint& r) {
    const uint g = kk >> 4;
    const uint u = kk & 15;
    const uint v = u & 3;
    f = 2 * g + (v & 1);
    r = 2 * (u >> 2) + (v >> 1);
}

// Four consecutive weights of each scale group -> the four half2s of the
// sub-block's A fragments: out[2g] = (w_g0, w_g2), out[2g+1] = (w_g1, w_g3).
inline void unpack_groups(float4 lo, float4 hi, thread half2 (&out)[4]) {
    out[0] = half2(half(lo.x), half(lo.z));
    out[1] = half2(half(lo.y), half(lo.w));
    out[2] = half2(half(hi.x), half(hi.z));
    out[3] = half2(half(hi.y), half(hi.w));
}

constant constexpr uint BIAS_HALF2 = 0x64006400u;   // two halves of 1024.0

// Two 4-bit quants of one 32-bit word (bytes 0 and 2 after the shift) as
// the halves 1024 + q.
inline half2 bias_lo(uint w, uint shift) {
    return as_type<half2>(((w >> shift) & 0x000F000Fu) | BIAS_HALF2);
}

// ---- raw (undequantized) K-quant operands --------------------------------

struct RawQ4K {
    uint3 s;
    float d, dmin;
    uint blk;
    uint w[8];
    inline void prep(device const uchar* row, uint b) {
        blk = b;
        device const uchar* p = row + b * Q4_K_BYTES;
        const uint4 h = *reinterpret_cast<device const uint4*>(p);
        const half2 dd = as_type<half2>(h.x);
        d = float(dd.x);
        dmin = float(dd.y);
        s = uint3(h.y, h.z, h.w);
    }
    /* The whole 256-weight block's words for this lane up front (so the   */
    /* loads of all eight sub-blocks are in flight together): w[2t] and    */
    /* w[2t+1] are bytes q4.. and 16+q4.. of the 32-byte pair t, shared by */
    /* sub-blocks 2t (low nibbles) and 2t+1 (high nibbles).                */
    inline void load_block(device const uchar* row, uint b, uint q4) {
        prep(row, b);
        device const uchar* p = row + b * Q4_K_BYTES + 16 + q4;
        _Pragma("clang loop unroll(full)")
        for (uint t = 0; t < 4; ++t) {
            w[2 * t] = *reinterpret_cast<device const uint*>(p + t * 32);
            w[2 * t + 1] = *reinterpret_cast<device const uint*>(p + t * 32 + 16);
        }
    }
    /* A halves sc_j·q (exact) from the words w0 (weights 4q..4q+3 of the   */
    /* first 16) and w1 (of the second 16); cs = −dmin·mn_j.               */
    inline void make(uint j, uint w0, uint w1, thread half2 (&a)[4], thread float& cs) {
        float sc, mn;
        scale_min_k4(j, s, sc, mn);
        cs = -dmin * mn;
        const half2 m = half2(half(sc));
        const half2 nb = half2(half(-1024.0f * sc));
        const uint sh = (j & 1) * 4;
        a[0] = fma(bias_lo(w0, sh), m, nb);
        a[1] = fma(bias_lo(w0, sh + 8), m, nb);
        a[2] = fma(bias_lo(w1, sh), m, nb);
        a[3] = fma(bias_lo(w1, sh + 8), m, nb);
    }
    /* Sub-block j of the block load_block read (j a compile-time constant). */
    inline void sub_j(uint j, thread half2 (&a)[4], thread float& cs) {
        make(j, w[2 * (j >> 1)], w[2 * (j >> 1) + 1], a, cs);
    }
    /* Sub-block kb straight from memory (the register GEMM steps one at a time). */
    inline void sub(device const uchar* row, uint kb, uint q4, thread half2 (&a)[4],
                    thread float& cs) {
        const uint b = kb >> 3;
        if (b != blk) {
            prep(row, b);
        }
        const uint j = kb & 7;
        device const uchar* p = row + b * Q4_K_BYTES + 16 + (j >> 1) * 32 + q4;
        make(j, *reinterpret_cast<device const uint*>(p),
             *reinterpret_cast<device const uint*>(p + 16), a, cs);
    }
};

struct RawQ6K {
    float d;
    uint blk;
    /* Block-wide loads, as RawQ4K::load_block: ql words indexed          */
    /* (h*2 + r&1)*2 + g, qh words h*2 + g, the 16 scale bytes as ushorts. */
    uint ql[8], qh[4];
    ushort scb[8];
    inline void prep(device const uchar* row, uint b) {
        blk = b;
        d = f16_at(row + b * Q6_K_BYTES + 208);
    }
    inline void load_block(device const uchar* row, uint b, uint q4) {
        prep(row, b);
        device const uchar* p = row + b * Q6_K_BYTES;
        _Pragma("clang loop unroll(full)")
        for (uint i = 0; i < 8; ++i) {
            const uint h = i >> 2, rr = (i >> 1) & 1, g = i & 1;
            ql[i] = as_type<uint>(uchar4(*reinterpret_cast<device const packed_uchar4*>(
                p + h * 64 + rr * 32 + 16 * g + q4)));
            scb[i] = *reinterpret_cast<device const ushort*>(p + 192 + 2 * i);
        }
        _Pragma("clang loop unroll(full)")
        for (uint i = 0; i < 4; ++i) {
            const uint h = i >> 1, g = i & 1;
            qh[i] = as_type<uint>(uchar4(*reinterpret_cast<device const packed_uchar4*>(
                p + 128 + h * 32 + 16 * g + q4)));
        }
    }
    /* A halves q − 32 (exact) for group g from the ql/qh words:           */
    /* 1024 + q − 1056.                                                    */
    inline void make(uint r, uint g, uint ql_w, uint qh_w, thread half2 (&a)[4]) {
        const uint sh = (r < 2) ? 0u : 4u;
        const uint qq = ((ql_w >> sh) & 0x0F0F0F0Fu) | (((qh_w >> (2 * r)) & 0x03030303u) << 4);
        a[2 * g] = as_type<half2>((qq & 0x00FF00FFu) | BIAS_HALF2) - half2(1056.0h);
        a[2 * g + 1] = as_type<half2>(((qq >> 8) & 0x00FF00FFu) | BIAS_HALF2) - half2(1056.0h);
    }
    /* c1[g] = d·sc_g, the float scale of group g's partial sum. */
    inline void sub_j(uint sb, thread half2 (&a)[4], thread float (&c1)[2]) {
        const uint h = sb >> 2;
        const uint r = sb & 3;
        _Pragma("clang loop unroll(full)")
        for (uint g = 0; g < 2; ++g) {
            const uint si = h * 8 + g + 2 * r;
            c1[g] = d * float(char(scb[si >> 1] >> (8 * (si & 1))));
            make(r, g, ql[(h * 2 + (r & 1)) * 2 + g], qh[h * 2 + g], a);
        }
    }
    inline void sub(device const uchar* row, uint kb, uint q4, thread half2 (&a)[4],
                    thread float (&c1)[2]) {
        const uint b = kb >> 3;
        if (b != blk) {
            prep(row, b);
        }
        device const uchar* p = row + b * Q6_K_BYTES;
        const uint sb = kb & 7;
        const uint h = sb >> 2;
        const uint r = sb & 3;
        _Pragma("clang loop unroll(full)")
        for (uint g = 0; g < 2; ++g) {
            c1[g] = d * float(char(p[192 + h * 8 + g + 2 * r]));
            /* 210-byte blocks are only 2-byte aligned: byte-granular loads. */
            const uint qlw = as_type<uint>(uchar4(*reinterpret_cast<device const packed_uchar4*>(
                p + h * 64 + (r & 1) * 32 + 16 * g + q4)));
            const uint qhw = as_type<uint>(uchar4(*reinterpret_cast<device const packed_uchar4*>(
                p + 128 + h * 32 + 16 * g + q4)));
            make(r, g, qlw, qhw, a);
        }
    }
};

// ---- per-kind lane dequantizers for the kinds that are not raw ----------
//
// `span(row, kb, q4, out)`: the lane's eight weights of sub-block kb
// (four consecutive weights at q4 of each 16-weight group) as the four
// half2s of the A fragments, scaled to value.

struct DqQ80 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint kb, uint q4, thread half2 (&out)[4]) {
        device const uchar* p = row + kb * Q8_0_BYTES;
        const float d = float(*reinterpret_cast<device const half*>(p));
        device const packed_char4* q0 = reinterpret_cast<device const packed_char4*>(p + 2 + q4);
        device const packed_char4* q1 = reinterpret_cast<device const packed_char4*>(p + 18 + q4);
        unpack_groups(float4(char4(q0[0])) * d, float4(char4(q1[0])) * d, out);
    }
};

struct DqF16 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint kb, uint q4, thread half2 (&out)[4]) {
        device const half4* p = reinterpret_cast<device const half4*>(row + (kb * 32 + q4) * 2);
        unpack_groups(float4(p[0]), float4(p[4]), out);
    }
};

struct DqF32 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint kb, uint q4, thread half2 (&out)[4]) {
        device const float4* p = reinterpret_cast<device const float4*>(row + (kb * 32 + q4) * 4);
        unpack_groups(p[0], p[4], out);
    }
};

// Xᵀ in fragment-major order, half: for weight k (sub-block kb = k/32,
// kk = k%32; f and r from frag_slot(kk)) and x row m, the element sits at
// ((kb*8 + r) * xt_stride + m) * 4 + f — so a lane (B row e_row = r)
// finds its four fragments' values for x rows c, c+1 in eight
// consecutive halves. Filled by transpose_xt. After the n_in * xt_stride
// halves come the activation sums Q4_K's min term needs, as floats over
// the half-rounded x: S[kb][m] for each 32-wide sub-block (n_in/32 rows
// of xt_stride).
struct TransposeParams {
    uint m;
    uint n_in;
    uint x_stride;
    uint xt_stride;
};

// One simdgroup (32 consecutive k of one x row) per sub-block: the host
// dispatches n_in x m threads in threadgroups a multiple of 32 wide, n_in
// a multiple of 32, so a simdgroup never straddles a row or a sub-block.
kernel void transpose_xt(
    device const float* x  [[buffer(0)]],
    device half*        xt [[buffer(1)]],
    constant TransposeParams& p [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]],
    uint lane [[thread_index_in_simdgroup]])
{
    const uint k = gid.x;
    const uint kb = k >> 5;
    const uint kk = k & 31;
    uint f, r;
    frag_slot(kk, f, r);
    const ulong idx = (((ulong)(kb * 8 + r) * p.xt_stride) + gid.y) * 4 + f;
    const half xh = half(x[(ulong)gid.y * p.x_stride + k]);
    xt[idx] = xh;
    const float total = simd_sum(float(xh));
    if (lane == 0) {
        device float* sums = reinterpret_cast<device float*>(xt + (ulong)p.n_in * p.xt_stride);
        sums[(ulong)kb * p.xt_stride + gid.y] = total;
    }
}

// Tile prologue shared by the kernel bodies: grouped-mode offsets.
#define GEMM_FRAG_PROLOGUE(S0, RB)                                                             \
    uint n0 = tg.x * GEMMF_ROWS_PER_TG * RB;                                                   \
    uint m0 = 0;                                                                               \
    uint m_lim = p.m;                                                                          \
    if (p.expert_stride != 0) {                                                                \
        const GemmTile t = tiles[tg.x];                                                        \
        if (t.rows == 0) {                                                                     \
            return;    /* past a GPU-built plan: nothing to do */                               \
        }                                                                                      \
        W += (ulong)t.expert * p.expert_stride;                                                \
        XT += (ulong)t.row0 * 4;   /* fragment-major: four halves per x row */                \
        S0 += (ulong)t.row0;                                                                   \
        Y += (ulong)t.row0 * p.y_stride;                                                       \
        n0 = t.n_tile * GEMMF_ROWS_PER_TG * RB;                                                \
        m_lim = t.rows;                                                                        \
    }

// The x fragments (B operands) of sub-block kb for MB column blocks: this
// lane's elements for all four fragments and x rows c, c+1.
#define GEMM_FRAG_LOAD_B(MB)                                                                   \
        device const half* xrow = XT + ((ulong)(kb * 8 + e_row) * p.xt_stride + m0) * 4;      \
        simdgroup_half8x8 b[MB][4];                                                            \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < MB; ++j) {                                                        \
            const uint c = j * 8 + e_col;                                                      \
            half4 v0 = 0, v1 = 0;                                                              \
            if (c < m_lim) {                                                                   \
                device const half4* src = reinterpret_cast<device const half4*>(xrow + c * 4); \
                v0 = src[0];                                                                   \
                if (c + 1 < m_lim) {                                                           \
                    v1 = src[1];                                                               \
                }                                                                              \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint f = 0; f < 4; ++f) {                                                     \
                b[j][f].thread_elements()[0] = v0[f];                                          \
                b[j][f].thread_elements()[1] = v1[f];                                          \
            }                                                                                  \
        }

// The lane's sums for columns c, c+1 of each column block.
#define GEMM_FRAG_LOAD_S(MB)                                                                   \
        float2 sv[MB];                                                                         \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < MB; ++j) {                                                        \
            const uint c = j * 8 + e_col;                                                      \
            sv[j] = 0.0f;                                                                      \
            if (c < m_lim) {                                                                   \
                device const float* sp = S0 + (ulong)kb * p.xt_stride + m0 + c;                \
                sv[j].x = sp[0];                                                               \
                if (c + 1 < m_lim) {                                                           \
                    sv[j].y = sp[1];                                                           \
                }                                                                              \
            }                                                                                  \
        }

#define GEMM_FRAG_STORE(RB, MB)                                                                \
    /* acc[rb][j] element (e_row, e_col + h) = Y[m0 + 8j + e_col + h][r0 + 8rb + e_row]. */    \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < RB; ++rb) {                                                         \
        const uint n = r0 + rb * 8 + e_row;                                                    \
        if (n < p.n_out) {                                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < MB; ++j) {                                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    const uint mm = m0 + j * 8 + e_col + h;                                    \
                    if (mm < m_lim) {                                                          \
                        Y[(ulong)mm * p.y_stride + n] = acc[rb][j].thread_elements()[h];       \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }

// Kernel head shared by all bodies: signature, lane map, row pointers,
// accumulators.
#define GEMM_FRAG_BEGIN(NAME, DQ, BLOCK_BYTES, MB, RB)                                         \
kernel void NAME(                                                                              \
    device const uchar*  W  [[buffer(0)]],                                                     \
    device const half*   XT [[buffer(1)]],                                                     \
    device float*        Y  [[buffer(2)]],                                                     \
    constant GemmFragParams& p [[buffer(3)]],                                                  \
    device const GemmTile* tiles [[buffer(4)]],                                                \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    /* Activation sums (Q4_K): right after Xᵀ, see transpose_xt. */                            \
    device const float* S0 = reinterpret_cast<device const float*>(XT + (ulong)p.n_in * p.xt_stride); \
    GEMM_FRAG_PROLOGUE(S0, RB)                                                                 \
    const uint r0 = n0 + sg * 8 * RB;                                                          \
    if (r0 >= p.n_out) {                                                                       \
        return;                                                                                \
    }                                                                                          \
    const uint e_row = ((lane >> 4) << 2) + ((lane & 7) >> 1);                                 \
    const uint e_col = ((lane >> 3) & 1) * 4 + (lane & 1) * 2;                                 \
    const ulong row_stride = (ulong)p.blocks_per_row * BLOCK_BYTES;                            \
    device const uchar* wrow[RB];                                                              \
    DQ dq[RB];                                                                                 \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < RB; ++rb) {                                                         \
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);  /* clamp; masked at store */  \
        wrow[rb] = W + row * row_stride;                                                       \
        dq[rb].prep(wrow[rb], 0);                                                              \
    }                                                                                          \
    const uint q4 = 2 * e_col;   /* 4 * (e_col / 2) */                                         \
    simdgroup_float8x8 acc[RB][MB];                                                            \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < RB; ++rb) {                                                         \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < MB; ++j) {                                                        \
            acc[rb][j] = simdgroup_float8x8(0.0f);                                             \
        }                                                                                      \
    }

#define GEMM_FRAG_END(RB, MB)                                                                  \
    GEMM_FRAG_STORE(RB, MB)                                                                    \
}

// RB row blocks (of 8 rows) per simdgroup: the x fragments are loaded
// and built once per sub-block and multiplied into RB accumulators, so
// the x side of the work is amortised over 8·RB rows. Rows per
// threadgroup = 4 simdgroups × 8 × RB; the host mirrors this when it
// sizes the dispatch. The calibration picks RB per device and kind.

// Dequantizing kinds (Q8_0, F16, F32): the weights are scaled to half
// before the multiply.
#define GEMM_FRAG_DQ_BODY(MB, RB)                                                              \
    for (uint kb = 0; kb < p.n_in / 32; ++kb) {                                                \
        GEMM_FRAG_LOAD_B(MB)                                                                   \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            half2 wv[4];                                                                       \
            dq[rb].span(wrow[rb], kb, q4, wv);                                                 \
            simdgroup_half8x8 a[4];                                                            \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint f = 0; f < 4; ++f) {                                                     \
                a[f].thread_elements()[0] = wv[f].x;                                           \
                a[f].thread_elements()[1] = wv[f].y;                                           \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < MB; ++j) {                                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint f = 0; f < 4; ++f) {                                                 \
                    simdgroup_multiply_accumulate(acc[rb][j], a[f], b[j][f], acc[rb][j]);      \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }

// Q4_K: eight sub-blocks of sc_j·q accumulate into `bacc` (one float
// sum per block), the block's d applies once, the min term per sub-block.
#define GEMM_FRAG_Q4K_BODY(MB, RB)                                                             \
    for (uint bi = 0; bi < p.n_in / 256; ++bi) {                                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            dq[rb].load_block(wrow[rb], bi, q4);                                               \
        }                                                                                      \
        simdgroup_float8x8 bacc[RB][MB];                                                       \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < MB; ++j) {                                                    \
                bacc[rb][j] = simdgroup_float8x8(0.0f);                                        \
            }                                                                                  \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint sbi = 0; sbi < 8; ++sbi) {                                                   \
            const uint kb = bi * 8 + sbi;                                                      \
            GEMM_FRAG_LOAD_B(MB)                                                               \
            GEMM_FRAG_LOAD_S(MB)                                                               \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint rb = 0; rb < RB; ++rb) {                                                 \
                half2 wv[4];                                                                   \
                float cs;                                                                      \
                dq[rb].sub_j(sbi, wv, cs);                                                     \
                simdgroup_half8x8 a[4];                                                        \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint f = 0; f < 4; ++f) {                                                 \
                    a[f].thread_elements()[0] = wv[f].x;                                       \
                    a[f].thread_elements()[1] = wv[f].y;                                       \
                }                                                                              \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint j = 0; j < MB; ++j) {                                                \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint f = 0; f < 4; ++f) {                                             \
                        simdgroup_multiply_accumulate(bacc[rb][j], a[f], b[j][f], bacc[rb][j]); \
                    }                                                                          \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint h = 0; h < 2; ++h) {                                             \
                        acc[rb][j].thread_elements()[h] =                                      \
                            fma(cs, sv[j][h], acc[rb][j].thread_elements()[h]);                \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < MB; ++j) {                                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    acc[rb][j].thread_elements()[h] = fma(dq[rb].d,                            \
                        bacc[rb][j].thread_elements()[h], acc[rb][j].thread_elements()[h]);    \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }

// Q6_K: per 16-weight group a float partial of (q − 32)·x, scaled by the
// group's d·sc once.
#define GEMM_FRAG_Q6K_BODY(MB, RB)                                                             \
    const simdgroup_float8x8 zero = simdgroup_float8x8(0.0f);                                  \
    for (uint bi = 0; bi < p.n_in / 256; ++bi) {                                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            dq[rb].load_block(wrow[rb], bi, q4);                                               \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint sbi = 0; sbi < 8; ++sbi) {                                                   \
            const uint kb = bi * 8 + sbi;                                                      \
            GEMM_FRAG_LOAD_B(MB)                                                               \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint rb = 0; rb < RB; ++rb) {                                                 \
                half2 wv[4];                                                                   \
                float c1[2];                                                                   \
                dq[rb].sub_j(sbi, wv, c1);                                                     \
                simdgroup_half8x8 a[4];                                                        \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint f = 0; f < 4; ++f) {                                                 \
                    a[f].thread_elements()[0] = wv[f].x;                                       \
                    a[f].thread_elements()[1] = wv[f].y;                                       \
                }                                                                              \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint j = 0; j < MB; ++j) {                                                \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint g = 0; g < 2; ++g) {                                             \
                        simdgroup_float8x8 P;                                                  \
                        simdgroup_multiply_accumulate(P, a[2 * g], b[j][2 * g], zero);         \
                        simdgroup_multiply_accumulate(P, a[2 * g + 1], b[j][2 * g + 1], P);    \
                        _Pragma("clang loop unroll(full)")                                     \
                        for (uint h = 0; h < 2; ++h) {                                         \
                            acc[rb][j].thread_elements()[h] =                                  \
                                fma(c1[g], P.thread_elements()[h], acc[rb][j].thread_elements()[h]); \
                        }                                                                      \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }

#define GEMM_FRAG_KERNEL(NAME, DQ, BYTES, BODY, MB, RB)                                        \
    GEMM_FRAG_BEGIN(NAME, DQ, BYTES, MB, RB)                                                   \
    BODY(MB, RB)                                                                               \
    GEMM_FRAG_END(RB, MB)

#define GEMM_FRAG_KERNELS_FOR(MB, RB, SUFFIX)                                                  \
GEMM_FRAG_KERNEL(gemmf_q4_k_##SUFFIX, RawQ4K, Q4_K_BYTES, GEMM_FRAG_Q4K_BODY, MB, RB)          \
GEMM_FRAG_KERNEL(gemmf_q6_k_##SUFFIX, RawQ6K, Q6_K_BYTES, GEMM_FRAG_Q6K_BODY, MB, RB)          \
GEMM_FRAG_KERNEL(gemmf_q8_0_##SUFFIX, DqQ80, Q8_0_BYTES, GEMM_FRAG_DQ_BODY, MB, RB)            \
GEMM_FRAG_KERNEL(gemmf_f16_##SUFFIX, DqF16, 2, GEMM_FRAG_DQ_BODY, MB, RB)                      \
GEMM_FRAG_KERNEL(gemmf_f32_##SUFFIX, DqF32, 4, GEMM_FRAG_DQ_BODY, MB, RB)

GEMM_FRAG_KERNELS_FOR(1, 1, m8)
GEMM_FRAG_KERNELS_FOR(1, 2, m8_rb2)
GEMM_FRAG_KERNELS_FOR(1, 4, m8_rb4)
GEMM_FRAG_KERNELS_FOR(2, 1, m16)
GEMM_FRAG_KERNELS_FOR(4, 1, m32)
