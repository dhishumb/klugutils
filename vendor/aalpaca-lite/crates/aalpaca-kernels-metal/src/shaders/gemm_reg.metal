// Tiled GEMM with the weight operand built in registers.
//
// The staged tile (gemm.metal) dequantizes W into threadgroup memory a
// 32-wide k step at a time, with two barriers per step; subtraction
// experiments put its skeleton near 7.8 TFLOPS with the maths at 6.25.
// Here a simdgroup owns 16 output rows for all 64 x rows of the tile,
// and each lane dequantizes the eight consecutive weights it holds per
// 32-wide sub-block straight into two A fragments' element slots (k
// permuted inside the sub-block as in gemm_frag.metal), so W is read
// and dequantized exactly once per threadgroup with no staging. Only x
// goes through threadgroup memory — 64 rows × 32 k, half, staged by
// all 128 threads in the same permuted order, double-buffered so a
// step needs one barrier.
//
// Per simdgroup per step: 2 spans (16 weights per lane), 8 A
// fragments, 32 B loads, 64 multiply-accumulates into acc[2][8].
// Grouped (per-expert) mode as in the other GEMMs: one threadgroup per
// GemmTile of up to 64 rows.

constant constexpr uint GEMMR_BM = 64;        // x rows per tile
constant constexpr uint GEMMR_BN = 64;        // outputs per tile (4 simdgroups × 16)
constant constexpr uint GEMMR_BK = 32;        // k per step (one dequant sub-block)

// Dequantizers for this kernel: each lane dequantizes eight consecutive
// weights (`span(row, k0)`, k0 a multiple of 8) and x is staged in the
// matching permuted order (xs_off). They predate gemm_frag.metal's
// dequant-light layout and stay private to this file.

inline void rg_unpack4_pairs(thread float4 (&v)[2], thread half2 (&out)[4]) {
    out[0] = half2(half(v[0].x), half(v[0].y));
    out[1] = half2(half(v[0].z), half(v[0].w));
    out[2] = half2(half(v[1].x), half(v[1].y));
    out[3] = half2(half(v[1].z), half(v[1].w));
}

struct RgQ4K {
    float dsc[8];   // d * sc_j
    float dmn[8];   // dmin * mn_j
    uint blk;
    inline void prep(device const uchar* row, uint b) {
        blk = b;
        device const uchar* p = row + b * Q4_K_BYTES;
        const uint4 h = *reinterpret_cast<device const uint4*>(p);
        const half2 dd = as_type<half2>(h.x);
        const float d = float(dd.x);
        const float dmin = float(dd.y);
        const uint3 s = uint3(h.y, h.z, h.w);
        _Pragma("clang loop unroll(full)")
        for (uint j = 0; j < 8; ++j) {
            float sc, mn;
            scale_min_k4(j, s, sc, mn);
            dsc[j] = d * sc;
            dmn[j] = dmin * mn;
        }
    }
    inline void span(device const uchar* row, uint k0, thread half2 (&out)[4]) {
        const uint b = k0 >> 8;
        if (b != blk) {
            prep(row, b);
        }
        const uint kk = k0 & 255;
        const uint j = kk >> 5;
        const uint e = kk & 31;
        device const uchar* p = row + b * Q4_K_BYTES + 16 + (j >> 1) * 32 + e;
        const uint2 q = *reinterpret_cast<device const uint2*>(p);
        const uchar4 a0 = as_type<uchar4>(q.x), a1 = as_type<uchar4>(q.y);
        const float4 q0 = (j & 1) ? float4(a0 >> 4) : float4(a0 & 0xFu);
        const float4 q1 = (j & 1) ? float4(a1 >> 4) : float4(a1 & 0xFu);
        float4 v[2] = { q0 * dsc[j] - dmn[j], q1 * dsc[j] - dmn[j] };
        rg_unpack4_pairs(v, out);
    }
};

struct RgQ6K {
    float d;
    uint blk;
    inline void prep(device const uchar* row, uint b) {
        blk = b;
        d = f16_at(row + b * Q6_K_BYTES + 208);
    }
    inline void span(device const uchar* row, uint k0, thread half2 (&out)[4]) {
        const uint b = k0 >> 8;
        if (b != blk) {
            prep(row, b);
        }
        device const uchar* p = row + b * Q6_K_BYTES;
        const uint kk = k0 & 255;
        const uint h = kk >> 7;
        const uint rem = kk & 127;
        const uint r = rem >> 5;
        const uint l = rem & 31;
        /* 210-byte blocks are only 2-byte aligned: byte-granular loads. */
        device const packed_uchar4* ql = reinterpret_cast<device const packed_uchar4*>(p + h * 64 + l + (r & 1) * 32);
        device const packed_uchar4* qh = reinterpret_cast<device const packed_uchar4*>(p + 128 + h * 32 + l);
        const float ds = d * float(char(p[192 + h * 8 + (l >> 4) + 2 * r]));
        const uchar4 la = uchar4(ql[0]), lb = uchar4(ql[1]);
        const uchar4 ha = uchar4(qh[0]), hb = uchar4(qh[1]);
        const uchar4 na = (r < 2) ? (la & 0xFu) : (la >> 4);
        const uchar4 nb = (r < 2) ? (lb & 0xFu) : (lb >> 4);
        const uchar4 ea = ((ha >> (2 * r)) & 3u) << 4;
        const uchar4 eb = ((hb >> (2 * r)) & 3u) << 4;
        float4 v[2] = { (float4(na | ea) - 32.0f) * ds, (float4(nb | eb) - 32.0f) * ds };
        rg_unpack4_pairs(v, out);
    }
};

struct RgQ80 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint k0, thread half2 (&out)[4]) {
        device const uchar* p = row + (k0 >> 5) * Q8_0_BYTES;
        const float d = float(*reinterpret_cast<device const half*>(p));
        device const packed_char4* q = reinterpret_cast<device const packed_char4*>(p + 2 + (k0 & 31));
        float4 v[2] = { float4(char4(q[0])) * d, float4(char4(q[1])) * d };
        rg_unpack4_pairs(v, out);
    }
};

struct RgF16 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint k0, thread half2 (&out)[4]) {
        device const half2* p = reinterpret_cast<device const half2*>(row + k0 * 2);
        out[0] = p[0]; out[1] = p[1]; out[2] = p[2]; out[3] = p[3];
    }
};

struct RgF32 {
    inline void prep(device const uchar*, uint) {}
    inline void span(device const uchar* row, uint k0, thread half2 (&out)[4]) {
        device const float4* p = reinterpret_cast<device const float4*>(row + k0 * 4);
        float4 v[2] = { p[0], p[1] };
        rg_unpack4_pairs(v, out);
    }
};

// Xᵀ in fragment-major order, half: for weight k (sub-block kb = k/32,
// kk = k%32, q = kk/8, t = kk%8, f = t/2, i = t%2) and x row m, the
// element sits at ((kb*8 + 2q + i) * xt_stride + m) * 4 + f — so a lane
// (B row e_row = 2q + i) finds its four fragments' values for x rows

// x tile element (m, k_local) for fragment f, permuted row r:
// k_local = 8*(r/2) + 2f + (r&1); stored k-major: block (m/8, f), row r, col m%8.
inline uint xs_off(uint m, uint f, uint r) {
    return ((m >> 3) * 4 + f) * 64 + r * 8 + (m & 7);
}

#define GEMM_REG_KERNEL(NAME, DQ, BLOCK_BYTES)                                                 \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  X [[buffer(1)]],                                                      \
    device float*        Y [[buffer(2)]],                                                      \
    constant GemmParams& p [[buffer(3)]],                                                      \
    device const GemmTile* tiles [[buffer(4)]],                                                \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    threadgroup half xs[2][GEMMR_BM * GEMMR_BK];                                               \
    uint n0 = tg.x * GEMMR_BN;                                                                 \
    uint m0 = tg.y * GEMMR_BM;                                                                 \
    uint m_lim = p.m;                                                                          \
    if (p.expert_stride != 0) {                                                                \
        const GemmTile t = tiles[tg.x];                                                        \
        if (t.rows == 0) {                                                                     \
            return;    /* past a GPU-built plan: nothing to do */                               \
        }                                                                                      \
        W += (ulong)t.expert * p.expert_stride;                                                \
        X += (ulong)t.row0 * p.x_stride;                                                       \
        Y += (ulong)t.row0 * p.y_stride;                                                       \
        n0 = t.n_tile * GEMMR_BN;                                                              \
        m0 = 0;                                                                                \
        m_lim = t.rows;                                                                        \
    }                                                                                          \
    const uint e_row = ((lane >> 4) << 2) + ((lane & 7) >> 1);                                 \
    const uint e_col = ((lane >> 3) & 1) * 4 + (lane & 1) * 2;                                 \
    const uint a_k = 8 * (e_col >> 1);                                                         \
    const ulong row_stride = (ulong)p.blocks_per_row * BLOCK_BYTES;                            \
    /* This simdgroup's 16 output rows: two 8-row blocks. */                                   \
    device const uchar* wrow[2];                                                               \
    DQ dq[2];                                                                                  \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < 2; ++rb) {                                                          \
        const uint row = min(n0 + sg * 16 + rb * 8 + e_row, p.n_out - 1);                      \
        wrow[rb] = W + row * row_stride;                                                       \
        dq[rb].prep(wrow[rb], 0);                                                              \
    }                                                                                          \
    simdgroup_float8x8 acc[2][8];                                                              \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < 2; ++rb) {                                                          \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint mb = 0; mb < 8; ++mb) {                                                      \
            acc[rb][mb] = simdgroup_float8x8(0.0f);                                            \
        }                                                                                      \
    }                                                                                          \
    /* A tile holding <= 32 rows (an MoE expert's share of a chunk)      */                   \
    /* multiplies only the first four x row blocks; W is dequantized     */                   \
    /* once either way. */                                                                     \
    const bool half_tile = (m_lim - m0) <= 32;                                                 \
    /* x staging: thread -> row (tid & 63), k half (tid >> 6) * 16. */                         \
    const uint xm = tid & 63;                                                                  \
    const uint xk0 = (tid >> 6) * 16;                                                          \
    const uint n_steps = p.n_in / GEMMR_BK;                                                    \
    for (uint step = 0; step < n_steps; ++step) {                                              \
        const uint k0 = step * GEMMR_BK;                                                       \
        const uint buf = step & 1;                                                             \
        {                                                                                      \
            const uint xr = m0 + xm;                                                           \
            float v[16];                                                                       \
            if (xr < m_lim) {                                                                  \
                device const float4* src = reinterpret_cast<device const float4*>(             \
                    X + (ulong)xr * p.x_stride + k0 + xk0);                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint i = 0; i < 4; ++i) {                                                 \
                    const float4 t4 = src[i];                                                  \
                    v[4 * i] = t4.x; v[4 * i + 1] = t4.y; v[4 * i + 2] = t4.z; v[4 * i + 3] = t4.w; \
                }                                                                              \
            } else {                                                                           \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint i = 0; i < 16; ++i) {                                                \
                    v[i] = 0.0f;                                                               \
                }                                                                              \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint i = 0; i < 16; ++i) {                                                    \
                const uint kk = xk0 + i;                                                       \
                const uint q = kk >> 3;                                                        \
                const uint t = kk & 7;                                                         \
                xs[buf][xs_off(xm, t >> 1, 2 * q + (t & 1))] = half(v[i]);                     \
            }                                                                                  \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
        half2 wv[2][4];                                                                        \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < 2; ++rb) {                                                      \
            dq[rb].span(wrow[rb], k0 + a_k, wv[rb]);                                           \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint f = 0; f < 4; ++f) {                                                         \
            simdgroup_half8x8 a[2];                                                            \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint rb = 0; rb < 2; ++rb) {                                                  \
                a[rb].thread_elements()[0] = wv[rb][f].x;                                      \
                a[rb].thread_elements()[1] = wv[rb][f].y;                                      \
            }                                                                                  \
            /* Two fully unrolled paths (a data-dependent index into an   */                  \
            /* array of simdgroup matrices sends it to memory): all eight */                   \
            /* x row blocks, or the first four when the tile has <= 32.  */                    \
            if (half_tile) {                                                                   \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint mb = 0; mb < 4; ++mb) {                                              \
                    simdgroup_half8x8 b;                                                       \
                    simdgroup_load(b, xs[buf] + (mb * 4 + f) * 64, 8);                         \
                    simdgroup_multiply_accumulate(acc[0][mb], a[0], b, acc[0][mb]);            \
                    simdgroup_multiply_accumulate(acc[1][mb], a[1], b, acc[1][mb]);            \
                }                                                                              \
            } else {                                                                           \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint mb = 0; mb < 8; ++mb) {                                              \
                    simdgroup_half8x8 b;                                                       \
                    simdgroup_load(b, xs[buf] + (mb * 4 + f) * 64, 8);                         \
                    simdgroup_multiply_accumulate(acc[0][mb], a[0], b, acc[0][mb]);            \
                    simdgroup_multiply_accumulate(acc[1][mb], a[1], b, acc[1][mb]);            \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
    /* acc[rb][mb] element (e_row, e_col + h) = Y[m0 + 8mb + e_col + h][row_rb]. */            \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < 2; ++rb) {                                                          \
        const uint n = n0 + sg * 16 + rb * 8 + e_row;                                          \
        if (n < p.n_out) {                                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint mb = 0; mb < 8; ++mb) {                                                  \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    const uint mm = m0 + mb * 8 + e_col + h;                                   \
                    if (mm < m_lim) {                                                          \
                        Y[(ulong)mm * p.y_stride + n] = acc[rb][mb].thread_elements()[h];      \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
}

GEMM_REG_KERNEL(gemmr_q4_k, RgQ4K, Q4_K_BYTES)
GEMM_REG_KERNEL(gemmr_q6_k, RgQ6K, Q6_K_BYTES)
GEMM_REG_KERNEL(gemmr_q8_0, RgQ80, Q8_0_BYTES)
GEMM_REG_KERNEL(gemmr_f16, RgF16, 2)
GEMM_REG_KERNEL(gemmr_f32, RgF32, 4)
