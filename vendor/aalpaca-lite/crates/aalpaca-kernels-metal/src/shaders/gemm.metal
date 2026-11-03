// Batched matmul for prefill and multi-token verification:
//
//   Y[m, n_out] = X[m, n_in] · W[n_out, n_in]^T
//
// with W dequantized on the fly. Each threadgroup owns a 64 (tokens) ×
// 64 (outputs) tile of Y and walks n_in in steps of 32. Per step it
// stages X[64 × 32] and a dequantized W[64 × 32] in threadgroup memory as
// **half**, then the four simdgroups each multiply-accumulate a 32 × 32
// quarter with simdgroup matrix ops into f32 accumulators.
//
// Half operands are not a shortcut but a hardware fact: on the M1 Max an
// f32 simdgroup_multiply_accumulate measured ~30x slower than the half
// form (0.2 vs 7 TFLOPS in an MMA-only probe) — f32 matrix ops are
// effectively emulated. Rounding activations and dequantized weights to
// f16 costs ~1e-3 relative per product, which is the precision every
// Metal runner's prefill has; the decode path stays f32 end to end.
//
// A 32-wide k step is exactly one Q8_0 block and exactly one sub-block
// of a 256-wide K-quant block, so every kind dequantizes its tile with
// one "16 elements of row r, chunk c, half h" helper; no partial blocks.

constant constexpr uint GEMM_BM = 64;              // tokens per tile
constant constexpr uint GEMM_BN = 64;              // outputs per tile
constant constexpr uint GEMM_BK = 32;              // k per step
constant constexpr uint GEMM_THREADS = 128;        // 4 simdgroups, each a 32 × 32 quarter
constant constexpr uint GEMM_KB = GEMM_BK / 8;     // 8x8 blocks along k per step

// Threadgroup tiles are stored as contiguous 8x8 blocks (64 halfs each,
// row stride 8) so every simdgroup_load reads 64 contiguous halfs. The X
// tile is stored *transposed* within each block (k-major) so it loads as
// the k × m operand without a transpose flag; the product computed is
// Yᵀ[n, m] = W[n, k] · Xᵀ[k, m] and the epilogue stores it transposed.
inline uint blk_off(uint row_blk, uint k_blk) {
    return (row_blk * GEMM_KB + k_blk) * 64;
}

struct GemmParams {
    uint m;               // rows of X / Y
    uint n_out;
    uint n_in;
    uint blocks_per_row;
    uint x_stride;        // elements between consecutive rows of X
    uint y_stride;        // elements between consecutive rows of Y
    uint expert_stride;   // bytes between stacked expert matrices; 0 = plain
};

// Grouped mode (expert_stride != 0): the grid is one threadgroup per
// GemmTile, each a 64-output tile of up to 64 consecutive rows of X / Y
// that all belong to one expert. The host builds the list after routing
// so a whole MoE prefill projection is one dispatch.
struct GemmTile {
    uint expert;
    uint row0;            // first row of X / Y
    uint rows;            // <= GEMM_BM
    uint n_tile;          // which 64-wide output tile
};

#define GEMM_GROUP_PROLOGUE(BM)                                                                \
    uint n0 = tg.x * GEMM_BN;                                                                  \
    uint m0 = tg.y * BM;                                                                       \
    uint m_lim = p.m;                                                                          \
    if (p.expert_stride != 0) {                                                                \
        const GemmTile t = tiles[tg.x];                                                        \
        if (t.rows == 0) {                                                                     \
            return;    /* past a GPU-built plan: nothing to do */                               \
        }                                                                                      \
        W += (ulong)t.expert * p.expert_stride;                                                \
        X += (ulong)t.row0 * p.x_stride;                                                       \
        Y += (ulong)t.row0 * p.y_stride;                                                       \
        n0 = t.n_tile * GEMM_BN;                                                               \
        m0 = 0;                                                                                \
        m_lim = t.rows;                                                                        \
    }

// Which two elements of an 8x8 simdgroup matrix a lane holds (pinned by
// a test in the ops suite): row (lane>>4)*4 + (lane&7)/2, columns
// ((lane>>3)&1)*4 + (lane&1)*2 and the next. The epilogues write edge
// blocks straight from these registers; a store to threadgroup scratch
// followed by scalar reads was seen to read stale values.
inline uint sg_elem_row(uint lane) { return ((lane >> 4) << 2) + ((lane & 7) >> 1); }
inline uint sg_elem_col(uint lane) { return ((lane >> 3) & 1) * 4 + (lane & 1) * 2; }

// ---- per-kind "dequantize 16 elements": row pointer, 32-wide chunk c,
// ---- half h (0: elements 0..16 of the chunk, 1: 16..32) -> dst[16] ----

inline void dq16_q8_0(device const uchar* row, uint c, uint h, thread float* dst) {
    device const uchar* blk = row + c * Q8_0_BYTES;
    const float d = f16_at(blk);
    device const char* q = reinterpret_cast<device const char*>(blk + 2 + h * 16);
    for (uint i = 0; i < 16; ++i) {
        dst[i] = d * float(q[i]);
    }
}

inline void dq16_q4_k(device const uchar* row, uint c, uint h, thread float* dst) {
    device const uchar* blk = row + (c >> 3) * Q4_K_BYTES;
    const uint j = c & 7;                          // sub-block 0..8
    const float d = f16_at(blk);
    const float dmin = f16_at(blk + 2);
    const uint3 s = uint3(*reinterpret_cast<device const packed_uint3*>(blk + 4));
    float sc, mn;
    scale_min_k4(j, s, sc, mn);
    const float dd = d * sc;
    const float mm = dmin * mn;
    device const uchar* qs = blk + 16 + (j >> 1) * 32 + h * 16;
    const uint shift = (j & 1) * 4;
    for (uint i = 0; i < 16; ++i) {
        dst[i] = dd * float((qs[i] >> shift) & 0xFu) - mm;
    }
}

inline void dq16_q5_k(device const uchar* row, uint c, uint h, thread float* dst) {
    device const uchar* blk = row + (c >> 3) * Q5_K_BYTES;
    const uint j = c & 7;
    const float d = f16_at(blk);
    const float dmin = f16_at(blk + 2);
    const uint3 s = uint3(*reinterpret_cast<device const packed_uint3*>(blk + 4));
    float sc, mn;
    scale_min_k4(j, s, sc, mn);
    const float dd = d * sc;
    const float mm = dmin * mn;
    device const uchar* qh = blk + 16 + h * 16;
    device const uchar* qs = blk + 48 + (j >> 1) * 32 + h * 16;
    const uint shift = (j & 1) * 4;
    for (uint i = 0; i < 16; ++i) {
        const uint q = ((qs[i] >> shift) & 0xFu) | (((qh[i] >> j) & 1u) << 4);
        dst[i] = dd * float(q) - mm;
    }
}

inline void dq16_q6_k(device const uchar* row, uint c, uint h, thread float* dst) {
    device const uchar* blk = row + (c >> 3) * Q6_K_BYTES;
    const uint sub = c & 7;                        // 32-element run within the block
    const uint hf = sub >> 2;                      // 128-element half
    const uint k = sub & 3;                        // run within the half
    const float d = f16_at(blk + 208);
    device const uchar* ql = blk + hf * 64 + (k & 1) * 32 + h * 16;
    device const uchar* qh = blk + 128 + hf * 32 + h * 16;
    // scale index: sc[hf*8 + l/16 + 2k]; l/16 == h for this half-chunk
    const float sc = float(char(blk[192 + hf * 8 + h + 2 * k]));
    const uint nib = (k < 2) ? 0 : 4;
    const uint hshift = 2 * k;
    for (uint i = 0; i < 16; ++i) {
        const int q = int(((ql[i] >> nib) & 0xFu) | (((qh[i] >> hshift) & 3u) << 4)) - 32;
        dst[i] = d * sc * float(q);
    }
}

inline void dq16_q3_k(device const uchar* row, uint c, uint h, thread float* dst) {
    device const uchar* blk = row + (c >> 3) * Q3_K_BYTES;
    const uint sub = c & 7;
    const uint outer = sub >> 2;                   // 128-element half
    const uint j = sub & 3;                        // 32-element run within the half
    const float d = f16_at(blk + 108);
    // 6-bit scale for sub-block outer*8 + 2j + h
    const uint i_sc = outer * 8 + 2 * j + h;
    device const ushort* sp = reinterpret_cast<device const ushort*>(blk + 96);
    const uint3 s = uint3(uint(sp[0]) | (uint(sp[1]) << 16),
                          uint(sp[2]) | (uint(sp[3]) << 16),
                          uint(sp[4]) | (uint(sp[5]) << 16));
    const uint lo_byte = k4_byte(s, i_sc & 7);
    const uint lo = (i_sc < 8) ? (lo_byte & 0xFu) : (lo_byte >> 4);
    const uint hi = (k4_byte(s, 8 + (i_sc & 3)) >> (2 * (i_sc >> 2))) & 3u;
    const float dsc = d * float(int(lo | (hi << 4)) - 32);
    device const uchar* qs = blk + 32 + outer * 32 + h * 16;
    device const uchar* hm = blk + h * 16;
    const uint hbit = 1u << sub;                   // one hmask bit per 32-element run
    for (uint i = 0; i < 16; ++i) {
        const int q = int((qs[i] >> (2 * j)) & 3u) - ((hm[i] & hbit) ? 0 : 4);
        dst[i] = dsc * float(q);
    }
}

inline void dq16_f32(device const uchar* row, uint c, uint h, thread float* dst) {
    device const float4* p = reinterpret_cast<device const float4*>(row + (c * 32 + h * 16) * 4);
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < 4; ++i) {
        const float4 v = p[i];
        dst[4 * i] = v.x; dst[4 * i + 1] = v.y; dst[4 * i + 2] = v.z; dst[4 * i + 3] = v.w;
    }
}

inline void dq16_f16(device const uchar* row, uint c, uint h, thread float* dst) {
    device const half4* p = reinterpret_cast<device const half4*>(row + (c * 32 + h * 16) * 2);
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < 4; ++i) {
        const float4 v = float4(p[i]);
        dst[4 * i] = v.x; dst[4 * i + 1] = v.y; dst[4 * i + 2] = v.z; dst[4 * i + 3] = v.w;
    }
}

// ---- the kernel body, instantiated per kind below ----
//
// Staging per step: threads 0..64 each dequantize one W output row's 32 k;
// threads 64..128 each copy one X token row's 32 k. Both write into the
// block layout as half.

#define GEMM_KERNEL(NAME, DQ16, BLOCK_BYTES)                                                   \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  X [[buffer(1)]],                                                      \
    device float*        Y [[buffer(2)]],                                                      \
    constant GemmParams& p [[buffer(3)]],                                                      \
    device const GemmTile* tiles [[buffer(4)]],                                                \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]])                                              \
{                                                                                              \
    threadgroup half xs[GEMM_BM * GEMM_BK];    /* k-major 8x8 blocks */                        \
    threadgroup half ws[GEMM_BN * GEMM_BK];    /* n-major 8x8 blocks */                        \
    GEMM_GROUP_PROLOGUE(GEMM_BM)                                                               \
    const uint sg_n = (sg >> 1) * 32;   /* this simdgroup's 32 outputs */                      \
    const uint sg_m = (sg & 1) * 32;    /* and 32 tokens */                                    \
    const ulong row_stride = (ulong)p.blocks_per_row * BLOCK_BYTES;                            \
                                                                                               \
    simdgroup_float8x8 acc[4][4];   /* [n-tile][m-tile] */                                     \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < 4; ++i) {                                                             \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < 4; ++j) {                                                         \
            acc[i][j] = simdgroup_float8x8(0.0f);                                              \
        }                                                                                      \
    }                                                                                          \
                                                                                               \
    const bool stage_w = tid < 64;                                                             \
    const uint lr = tid & 63;          /* row this thread stages: all 32 k of it */            \
    const uint rb = lr >> 3;           /* 8x8 block row */                                     \
    const uint ri = lr & 7;            /* row within the block */                              \
    const uint n_steps = p.n_in / GEMM_BK;                                                     \
    for (uint step = 0; step < n_steps; ++step) {                                              \
        const uint k0 = step * GEMM_BK;                                                        \
        if (stage_w) {                                                                         \
            float tmp[16];                                                                     \
            const uint wr = n0 + lr;                                                           \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint h = 0; h < 2; ++h) {                                                     \
                if (wr < p.n_out) {                                                            \
                    DQ16(W + (ulong)wr * row_stride, step, h, tmp);                            \
                } else {                                                                       \
                    for (uint i = 0; i < 16; ++i) {                                            \
                        tmp[i] = 0.0f;                                                         \
                    }                                                                          \
                }                                                                              \
                threadgroup half* d0 = ws + blk_off(rb, h * 2) + ri * 8;                       \
                threadgroup half* d1 = ws + blk_off(rb, h * 2 + 1) + ri * 8;                   \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint i = 0; i < 8; ++i) {                                                 \
                    d0[i] = half(tmp[i]);                                                      \
                    d1[i] = half(tmp[8 + i]);                                                  \
                }                                                                              \
            }                                                                                  \
        } else {                                                                               \
            const uint xr = m0 + lr;                                                           \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint h = 0; h < 2; ++h) {                                                     \
                float4 v0 = 0, v1 = 0, v2 = 0, v3 = 0;                                         \
                if (xr < m_lim) {                                                              \
                    device const float4* src = reinterpret_cast<device const float4*>(         \
                        X + (ulong)xr * p.x_stride + k0 + h * 16);                             \
                    v0 = src[0]; v1 = src[1]; v2 = src[2]; v3 = src[3];                        \
                }                                                                              \
                threadgroup half* d0 = xs + blk_off(rb, h * 2) + ri;                           \
                threadgroup half* d1 = xs + blk_off(rb, h * 2 + 1) + ri;                       \
                d0[0] = half(v0.x); d0[8] = half(v0.y); d0[16] = half(v0.z); d0[24] = half(v0.w); \
                d0[32] = half(v1.x); d0[40] = half(v1.y); d0[48] = half(v1.z); d0[56] = half(v1.w); \
                d1[0] = half(v2.x); d1[8] = half(v2.y); d1[16] = half(v2.z); d1[24] = half(v2.w); \
                d1[32] = half(v3.x); d1[40] = half(v3.y); d1[48] = half(v3.z); d1[56] = half(v3.w); \
            }                                                                                  \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
                                                                                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < GEMM_KB; ++kb) {                                                \
            simdgroup_half8x8 a[4];   /* W: n × k */                                           \
            simdgroup_half8x8 b[4];   /* Xᵀ: k × m */                                          \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint i = 0; i < 4; ++i) {                                                     \
                simdgroup_load(a[i], ws + blk_off((sg_n >> 3) + i, kb), 8);                    \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < 4; ++j) {                                                     \
                simdgroup_load(b[j], xs + blk_off((sg_m >> 3) + j, kb), 8);                    \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint i = 0; i < 4; ++i) {                                                     \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint j = 0; j < 4; ++j) {                                                 \
                    simdgroup_multiply_accumulate(acc[i][j], a[i], b[j], acc[i][j]);          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
        /* No pipeline drain here, unlike the flash attention kernel: this */                  \
        /* kernel's operand loads are contiguous 8x8 blocks and have never */                  \
        /* shown the corruption the strided attention loads did, and a */                      \
        /* per-step drain costs 3x (it serialises multiplies and staging). */                  \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
    }                                                                                          \
                                                                                               \
    /* Epilogue. Block (i, j) of this quarter holds Yᵀ for outputs */                          \
    /* n0+sg_n+8i.. and tokens m0+sg_m+8j..; a fully in-bounds block is */                     \
    /* stored straight to Y with a transposed simdgroup_store, an edge */                      \
    /* block element by element from this lane's two registers. */                             \
    const uint lane = tid & 31;                                                                \
    const uint e_n = sg_elem_row(lane);                                                        \
    const uint e_m = sg_elem_col(lane);                                                        \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < 4; ++i) {                                                             \
        const uint col0 = n0 + sg_n + i * 8;                                                   \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < 4; ++j) {                                                         \
            const uint row0 = m0 + sg_m + j * 8;                                               \
            if (row0 + 8 <= m_lim && col0 + 8 <= p.n_out) {                                    \
                simdgroup_store(acc[i][j], Y + (ulong)row0 * p.y_stride + col0, p.y_stride,    \
                                ulong2(0, 0), true);                                           \
            } else if (row0 < m_lim && col0 + e_n < p.n_out) {                                 \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    if (row0 + e_m + h < m_lim) {                                              \
                        Y[(ulong)(row0 + e_m + h) * p.y_stride + col0 + e_n] =                 \
                            acc[i][j].thread_elements()[h];                                    \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
}

GEMM_KERNEL(gemm_q8_0, dq16_q8_0, Q8_0_BYTES)
GEMM_KERNEL(gemm_q4_k, dq16_q4_k, Q4_K_BYTES)
GEMM_KERNEL(gemm_q5_k, dq16_q5_k, Q5_K_BYTES)
GEMM_KERNEL(gemm_q6_k, dq16_q6_k, Q6_K_BYTES)
GEMM_KERNEL(gemm_q3_k, dq16_q3_k, Q3_K_BYTES)
GEMM_KERNEL(gemm_f32, dq16_f32, 4)
GEMM_KERNEL(gemm_f16, dq16_f16, 2)

// ---------------------------------------------------------------------
// Narrow variants for 2..32 rows (speculative verification, small
// batches, the suffix after a prefix-cache hit). The 64-row kernel pays
// for a full 64 × 64 tile whether or not the rows exist, so at m = 11 it
// costs ~13 decode steps; here the tile is RB × 8 rows × 64 outputs
// (RB = 1, 2, 4), W is still dequantized once per step (the bandwidth-
// bound part), and each simdgroup does 2·RB multiplies per 8-wide k
// block instead of 16. Same operand layout and drain-free step structure
// as the wide kernel.
// ---------------------------------------------------------------------


#define GEMM_NARROW_KERNEL(NAME, DQ16, BLOCK_BYTES, RB)                                            \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  X [[buffer(1)]],                                                      \
    device float*        Y [[buffer(2)]],                                                      \
    constant GemmParams& p [[buffer(3)]],                                                      \
    device const GemmTile* tiles [[buffer(4)]],                                                \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]])                                              \
{                                                                                              \
    threadgroup half xs[RB * 8 * GEMM_BK];     /* k-major 8x8 blocks, RB row blocks */         \
    threadgroup half ws[GEMM_BN * GEMM_BK];    /* n-major 8x8 blocks */                        \
    GEMM_GROUP_PROLOGUE(RB * 8)                                                                \
    const uint sg_n = sg * 16;          /* this simdgroup's 16 outputs */                      \
    const ulong row_stride = (ulong)p.blocks_per_row * BLOCK_BYTES;                            \
                                                                                               \
    simdgroup_float8x8 acc[2][RB];                                                             \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < 2; ++i) {                                                             \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < RB; ++j) {                                                        \
            acc[i][j] = simdgroup_float8x8(0.0f);                                              \
        }                                                                                      \
    }                                                                                          \
                                                                                               \
    const bool stage_w = tid < 64;                                                             \
    const uint lr = tid & 63;                                                                  \
    const uint rb = lr >> 3;                                                                   \
    const uint ri = lr & 7;                                                                    \
    /* X staging: threads 64..128 -> row (tid-64)>>3, 4 k values at ((tid-64)&7)*4 */          \
    const uint xr_local = (tid - 64) >> 3;                                                     \
    const uint xk = ((tid - 64) & 7) * 4;                                                      \
    const uint n_steps = p.n_in / GEMM_BK;                                                     \
    for (uint step = 0; step < n_steps; ++step) {                                              \
        const uint k0 = step * GEMM_BK;                                                        \
        if (stage_w) {                                                                         \
            float tmp[16];                                                                     \
            const uint wr = n0 + lr;                                                           \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint h = 0; h < 2; ++h) {                                                     \
                if (wr < p.n_out) {                                                            \
                    DQ16(W + (ulong)wr * row_stride, step, h, tmp);                            \
                } else {                                                                       \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint i = 0; i < 16; ++i) {                                            \
                        tmp[i] = 0.0f;                                                         \
                    }                                                                          \
                }                                                                              \
                threadgroup half* d0 = ws + blk_off(rb, h * 2) + ri * 8;                       \
                threadgroup half* d1 = ws + blk_off(rb, h * 2 + 1) + ri * 8;                   \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint i = 0; i < 8; ++i) {                                                 \
                    d0[i] = half(tmp[i]);                                                      \
                    d1[i] = half(tmp[8 + i]);                                                  \
                }                                                                              \
            }                                                                                  \
        } else {                                                                               \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < RB; ++j) {                                                    \
                const uint xr = m0 + j * 8 + xr_local;                                         \
                float4 v = 0;                                                                  \
                if (xr < m_lim) {                                                              \
                    v = *reinterpret_cast<device const float4*>(X + (ulong)xr * p.x_stride + k0 + xk); \
                }                                                                              \
                /* k values xk..xk+4 -> block xk/8, rows (xk&7).. ; xs is k-major */           \
                threadgroup half* d = xs + blk_off(j, xk >> 3) + (xk & 7) * 8 + xr_local;     \
                d[0] = half(v.x); d[8] = half(v.y); d[16] = half(v.z); d[24] = half(v.w);      \
            }                                                                                  \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
                                                                                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < GEMM_KB; ++kb) {                                                \
            simdgroup_half8x8 b[RB];                                                           \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < RB; ++j) {                                                    \
                simdgroup_load(b[j], xs + blk_off(j, kb), 8);                                  \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint i = 0; i < 2; ++i) {                                                     \
                simdgroup_half8x8 a;                                                           \
                simdgroup_load(a, ws + blk_off((sg_n >> 3) + i, kb), 8);                       \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint j = 0; j < RB; ++j) {                                                \
                    simdgroup_multiply_accumulate(acc[i][j], a, b[j], acc[i][j]);              \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
    }                                                                                          \
                                                                                               \
    /* Epilogue: acc[i][j] is Yᵀ for outputs n0+sg_n+8i.. and rows m0+8j.. */                 \
    const uint lane = tid & 31;                                                                \
    const uint e_n = sg_elem_row(lane);                                                        \
    const uint e_m = sg_elem_col(lane);                                                        \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < 2; ++i) {                                                             \
        const uint col0 = n0 + sg_n + i * 8;                                                   \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint j = 0; j < RB; ++j) {                                                        \
            const uint row0 = m0 + j * 8;                                                      \
            if (row0 + 8 <= m_lim && col0 + 8 <= p.n_out) {                                    \
                simdgroup_store(acc[i][j], Y + (ulong)row0 * p.y_stride + col0, p.y_stride,    \
                                ulong2(0, 0), true);                                           \
            } else if (row0 < m_lim && col0 + e_n < p.n_out) {                                 \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    if (row0 + e_m + h < m_lim) {                                              \
                        Y[(ulong)(row0 + e_m + h) * p.y_stride + col0 + e_n] =                 \
                            acc[i][j].thread_elements()[h];                                    \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
}

#define GEMM_NARROW_KERNELS_FOR(RB, PREFIX)                                                    \
GEMM_NARROW_KERNEL(PREFIX##_q8_0, dq16_q8_0, Q8_0_BYTES, RB)                                   \
GEMM_NARROW_KERNEL(PREFIX##_q4_k, dq16_q4_k, Q4_K_BYTES, RB)                                   \
GEMM_NARROW_KERNEL(PREFIX##_q5_k, dq16_q5_k, Q5_K_BYTES, RB)                                   \
GEMM_NARROW_KERNEL(PREFIX##_q6_k, dq16_q6_k, Q6_K_BYTES, RB)                                   \
GEMM_NARROW_KERNEL(PREFIX##_q3_k, dq16_q3_k, Q3_K_BYTES, RB)                                   \
GEMM_NARROW_KERNEL(PREFIX##_f32, dq16_f32, 4, RB)                                              \
GEMM_NARROW_KERNEL(PREFIX##_f16, dq16_f16, 2, RB)

GEMM_NARROW_KERNELS_FOR(1, gemm8)
GEMM_NARROW_KERNELS_FOR(2, gemm16)
GEMM_NARROW_KERNELS_FOR(4, gemm32)
