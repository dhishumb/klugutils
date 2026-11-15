// Fused causal attention for one or many query rows, serving both decode
// (one row) and prefill (a chunk of rows). One threadgroup per (head,
// query row); its four simdgroups split the key positions round-robin and
// each keeps an online-softmax state (running max, running sum, partial
// output) in registers, with the 32 lanes of a simdgroup owning
// head_dim / 32 dimensions each. Per key position a simdgroup does one
// simd_sum for the dot product and one exp. The four partial states are
// merged through threadgroup memory at the end. No scores buffer, no
// second pass over K.
//
// Every fixed-trip loop over the per-lane arrays carries an explicit
// unroll pragma: without it the Metal compiler leaves `qv` / `o` in
// memory and the kernel runs an order of magnitude slower (the same
// effect that cost the GEMM 15x before its loops were unrolled).
//
// Query row r is at position pos0 + r and attends [start(r), pos0 + r],
// where start(r) = max(0, pos0 + r - window + 1) on sliding-window layers
// and 0 otherwise. The K and V rows for the whole chunk must already be in
// the cache when this runs.

struct AttnParams {
    uint n_heads;
    uint n_kv_heads;
    uint head_dim;
    uint kv_dim;          // n_kv_heads * head_dim, the row stride of K and V
    uint pos0;            // position of query row 0
    uint window;          // 0 = full causal; else sliding window length
    uint q_stride;        // elements between query rows
    uint out_stride;      // elements between output rows
    float scale;          // 1 / sqrt(head_dim)
    float softcap;        // 0 = off
    uint rows;            // query rows in this call (tiled kernel)
    uint n_splits;        // decode kernel: key splits per head block
    uint keys_per_split;  // decode kernel: keys each split covers
    uint n_keys;          // 0 = causal; else every row attends keys [0, n_keys)
    uint ring;            // 0 = a row per position; else the cache is a ring of
                          // `ring` rows and position t lives in row t % ring
};

// The position a query row is masked at: its own on a causal call, the
// last key on a bidirectional one (an encoder attends the whole sequence).
#define ATTN_POS(P, POS) ((P).n_keys ? (P).n_keys - 1u : (POS))

// The first key a query row attends: the start of its sliding window, or
// 0. Measured from the row's own position OWN even on a bidirectional
// call, so a span of rows that attend one another (an image's soft
// tokens inside a decoder) keeps each row's window. On a causal call OWN
// is ATTN_POS, and an encoder has no window, so neither changes.
#define ATTN_START(P, OWN) (((P).window > 0u && (OWN) + 1u > (P).window) ? (OWN) + 1u - (P).window : 0u)

// The cache row of key position T. RING is a compile-time 0/1 so the
// kernels without a ring compile exactly as before; the ring variants
// (sliding-window layers whose cache keeps only the last positions, the
// engine's `kv_cache::cache_row`) take the row modulo the ring.
#define ATTN_ROW(RING, P, T) ((RING) ? (T) % (P).ring : (T))

// Every kernel below is instantiated twice: over an f32 K/V cache (the
// encoders and the engine's comparison mode) and, with a `_kvh` suffix,
// over an f16 one (the engine's cache). Scores and accumulators are f32
// either way; only the stored K and V are rounded.
// Four consecutive K/V elements as half (the flash kernel's staging).
inline half4 attn_ld_half4(device const float* p) { return half4(*((device const float4*)p)); }
inline half4 attn_ld_half4(device const half* p) { return *((device const half4*)p); }

// Rows that block `blk` of `br` covers, given the call's row count.
inline uint p_rows_from_grid(constant AttnParams& p, uint blk, uint br) {
    const uint first = blk * br;
    return (first >= p.rows) ? 0 : (p.rows - first);
}

constant constexpr uint ATTN_SG = 4;
constant constexpr uint ATTN_THREADS = ATTN_SG * 32;
constant constexpr uint ATTN_MAX_DPL = 16;     // head_dim <= 512

constant constexpr uint ATTN_KB = 8;           // keys per simdgroup block

// The kernel is instantiated per head_dim so the per-lane arrays have a
// compile-time length; with a runtime `head_dim / 32` the compiler left
// them in memory and the kernel ran ~4x slower.

// Partial outputs per simdgroup in the merge scratch: 256 floats (the
// widest head up to 256), 32 * DPL above that (head_dim 512).
#define ATTN_OSTRIDE(DPL) ((DPL) > 8 ? 32u * (DPL) : 256u)

#define ATTN_KERNEL(NAME, DPL, RING, KVT)                                                      \
kernel void NAME(                                                                              \
    device const float*  q   [[buffer(0)]],                                                    \
    device const KVT*    k   [[buffer(1)]],                                                    \
    device const KVT*    v   [[buffer(2)]],                                                    \
    device float*        out [[buffer(3)]],                                                    \
    constant AttnParams& p   [[buffer(4)]],                                                    \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    threadgroup float m_sg[ATTN_SG];                                                           \
    threadgroup float l_sg[ATTN_SG];                                                           \
    threadgroup float o_sg[ATTN_SG * ATTN_OSTRIDE(DPL)];                                       \
                                                                                               \
    const uint h = tg.x;                                                                       \
    const uint row = tg.y;                                                                     \
    const uint pos = ATTN_POS(p, p.pos0 + row);                                                \
    const uint start = ATTN_START(p, p.pos0 + row);                                            \
    const uint heads_per_kv = p.n_heads / p.n_kv_heads;                                        \
    const uint kvh = h / heads_per_kv;                                                         \
    const uint dpl = DPL;                                                                      \
                                                                                               \
  /* This lane's slice of q, pre-scaled. */                                                    \
    device const float* qh = q + (ulong)row * p.q_stride + h * p.head_dim + lane * dpl;        \
    float qv[DPL];                                                                             \
    float o[DPL];                                                                              \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint d = 0; d < DPL; ++d) {                                                           \
        qv[d] = qh[d] * p.scale;                                                               \
        o[d] = 0.0f;                                                                           \
    }                                                                                          \
    device const KVT* kbase = k + kvh * p.head_dim + lane * dpl;                               \
    device const KVT* vbase = v + kvh * p.head_dim + lane * dpl;                               \
                                                                                               \
  /* Keys in blocks of ATTN_KB per simdgroup, simdgroups interleaved: */                       \
  /* block i of simdgroup sg covers t0 = start + (i * ATTN_SG + sg) * ATTN_KB. */              \
  /* Within a block every K load and dot product is independent, so the */                     \
  /* memory system sees ATTN_KB rows in flight instead of one, and the */                      \
  /* online-softmax state is updated once per block. */                                        \
    float m = -INFINITY;                                                                       \
    float l = 0.0f;                                                                            \
    for (uint t0 = start + sg * ATTN_KB; t0 <= pos; t0 += ATTN_SG * ATTN_KB) {                 \
        float s[ATTN_KB];                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint b = 0; b < ATTN_KB; ++b) {                                                   \
            const uint t = t0 + b;                                                             \
            float partial = 0.0f;                                                              \
            if (t <= pos) {                                                                    \
                device const KVT* kt = kbase + (ulong)ATTN_ROW(RING, p, t) * p.kv_dim;         \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                                            partial += qv[d] * float(kt[d]);                   \
                }                                                                              \
            }                                                                                  \
            float sc = simd_sum(partial);                                                      \
            if (p.softcap > 0.0f) {                                                            \
                sc = p.softcap * tanh(sc / p.softcap);                                         \
            }                                                                                  \
            s[b] = (t <= pos) ? sc : -INFINITY;                                                \
        }                                                                                      \
        float bm = s[0];                                                                       \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint b = 1; b < ATTN_KB; ++b) {                                                   \
            bm = max(bm, s[b]);                                                                \
        }                                                                                      \
        const float m_new = max(m, bm);                                                        \
        const float alpha = exp(m - m_new);                                                    \
        l *= alpha;                                                                            \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint d = 0; d < DPL; ++d) {                                                       \
            o[d] *= alpha;                                                                     \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint b = 0; b < ATTN_KB; ++b) {                                                   \
            const uint t = t0 + b;                                                             \
            const float pr = (t <= pos) ? exp(s[b] - m_new) : 0.0f;                            \
            l += pr;                                                                           \
            if (t <= pos) {                                                                    \
                device const KVT* vt = vbase + (ulong)ATTN_ROW(RING, p, t) * p.kv_dim;         \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                                            o[d] += pr * float(vt[d]);                         \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
        m = m_new;                                                                             \
    }                                                                                          \
                                                                                               \
  /* Merge the four simdgroups' (m, l, o). */                                                  \
    if (lane == 0) {                                                                           \
        m_sg[sg] = m;                                                                          \
        l_sg[sg] = l;                                                                          \
    }                                                                                          \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint d = 0; d < DPL; ++d) {                                                           \
                    o_sg[sg * ATTN_OSTRIDE(DPL) + lane * dpl + d] = o[d];                      \
    }                                                                                          \
    threadgroup_barrier(mem_flags::mem_threadgroup);                                           \
                                                                                               \
    float M = m_sg[0];                                                                         \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 1; i < ATTN_SG; ++i) {                                                       \
        M = max(M, m_sg[i]);                                                                   \
    }                                                                                          \
    float L = 0.0f;                                                                            \
    float w[ATTN_SG];                                                                          \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < ATTN_SG; ++i) {                                                       \
        w[i] = (m_sg[i] == -INFINITY) ? 0.0f : exp(m_sg[i] - M);                               \
        L += l_sg[i] * w[i];                                                                   \
    }                                                                                          \
    const float inv = 1.0f / L;                                                                \
    const uint tid = sg * 32 + lane;                                                           \
    for (uint d = tid; d < p.head_dim; d += ATTN_THREADS) {                                    \
        float acc = 0.0f;                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint i = 0; i < ATTN_SG; ++i) {                                                   \
            acc += o_sg[i * ATTN_OSTRIDE(DPL) + d] * w[i];                                     \
        }                                                                                      \
        out[(ulong)row * p.out_stride + h * p.head_dim + d] = acc * inv;                       \
    }                                                                                          \
}                                                                                              \

ATTN_KERNEL(attn_fused_hd32, 1, 0, float)
ATTN_KERNEL(attn_fused_hd32_kvh, 1, 0, half)
ATTN_KERNEL(attn_fused_hd64, 2, 0, float)
ATTN_KERNEL(attn_fused_hd64_kvh, 2, 0, half)
ATTN_KERNEL(attn_fused_hd96, 3, 0, float)
ATTN_KERNEL(attn_fused_hd96_kvh, 3, 0, half)
ATTN_KERNEL(attn_fused_hd128, 4, 0, float)
ATTN_KERNEL(attn_fused_hd128_kvh, 4, 0, half)
ATTN_KERNEL(attn_fused_hd256, 8, 0, float)
ATTN_KERNEL(attn_fused_hd256_kvh, 8, 0, half)
ATTN_KERNEL(attn_fused_hd512, 16, 0, float)
ATTN_KERNEL(attn_fused_hd512_kvh, 16, 0, half)
ATTN_KERNEL(attn_fused_ring_hd32, 1, 1, float)
ATTN_KERNEL(attn_fused_ring_hd32_kvh, 1, 1, half)
ATTN_KERNEL(attn_fused_ring_hd64, 2, 1, float)
ATTN_KERNEL(attn_fused_ring_hd64_kvh, 2, 1, half)
ATTN_KERNEL(attn_fused_ring_hd96, 3, 1, float)
ATTN_KERNEL(attn_fused_ring_hd96_kvh, 3, 1, half)
ATTN_KERNEL(attn_fused_ring_hd128, 4, 1, float)
ATTN_KERNEL(attn_fused_ring_hd128_kvh, 4, 1, half)
ATTN_KERNEL(attn_fused_ring_hd256, 8, 1, float)
ATTN_KERNEL(attn_fused_ring_hd256_kvh, 8, 1, half)
ATTN_KERNEL(attn_fused_ring_hd512, 16, 1, float)
ATTN_KERNEL(attn_fused_ring_hd512_kvh, 16, 1, half)

// ---------------------------------------------------------------------
// Tiled attention for prefill (rows >= 2).
//
// The per-(head, row) kernel above re-reads every K and V row once per
// query row and once per query head; with the GEMMs evicting the cache
// between layers that is DRAM traffic proportional to rows × heads ×
// context, and it dominated prefill. This kernel is one threadgroup per
// (KV head, block of query rows). It streams the KV cache in tiles of
// ATTN_TK keys through threadgroup memory, and every (query head sharing
// that KV head, row in the block) pair — 32 "items" per threadgroup, 8
// per simdgroup — consumes each tile from threadgroup memory. K/V rows
// are read from DRAM once per 32 items instead of once per item.
//
// Rows per block is 32 / heads_per_kv so the item count is always 32
// and the per-lane state arrays have a compile-time size. Items keep
// online-softmax state (m, l, o[DPL]) across tiles; keys outside an
// item's window are masked with -inf.
// ---------------------------------------------------------------------

constant constexpr uint ATTN_TK = 16;            // keys per tile
constant constexpr uint ATTN_ITEMS_PER_SG = 8;   // (head, row) pairs per simdgroup

// Instantiated with ATTN_TK keys per tile and ATTN_ITEMS_PER_SG items per
// simdgroup up to head_dim 256. Head_dim 512 halves both (TK 8, 4 items
// per simdgroup, 16 items per threadgroup = 16 / heads_per_kv rows per
// block): the K and V tiles stay at 32 KB of threadgroup memory together
// and the per-lane state at the 256-wide kernel's register count.
#define ATTN_TILED_KERNEL(NAME, DPL, KVT) ATTN_TILED_KERNEL_X(NAME, DPL, ATTN_TK, ATTN_ITEMS_PER_SG, 0, KVT)

#define ATTN_TILED_KERNEL_X(NAME, DPL, TK, IPS, RING, KVT)                                     \
kernel void NAME(                                                                              \
    device const float*  q   [[buffer(0)]],                                                    \
    device const KVT*    k   [[buffer(1)]],                                                    \
    device const KVT*    v   [[buffer(2)]],                                                    \
    device float*        out [[buffer(3)]],                                                    \
    constant AttnParams& p   [[buffer(4)]],                                                    \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    threadgroup float kt[TK * 32 * DPL];                                                       \
    threadgroup float vt[TK * 32 * DPL];                                                       \
    const uint hd = 32 * DPL;                                                                  \
    const uint kvh = tg.x;                                                                     \
    const uint hpk = p.n_heads / p.n_kv_heads;                                                 \
    const uint br = (ATTN_SG * IPS) / hpk;       /* rows per block */                          \
    const uint row0 = tg.y * br;                                                               \
    const uint rows_here = min(br, p_rows_from_grid(p, tg.y, br));                             \
                                                                                               \
    /* Per-item state. Item i of this simdgroup is global item g = sg + 4 i: */                \
    /* head-in-group g % hpk, row-in-block g / hpk. */                                         \
    float qv[IPS][DPL];                                                                        \
    float o[IPS][DPL];                                                                         \
    float m[IPS];                                                                              \
    float l[IPS];                                                                              \
    uint ipos[IPS];                                                                            \
    uint istart[IPS];                                                                          \
    bool live[IPS];                                                                            \
    uint max_pos = 0;                                                                          \
    uint min_start = 0xFFFFFFFFu;                                                              \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < IPS; ++i) {                                                           \
        const uint g = sg + ATTN_SG * i;                                                       \
        const uint hi = g % hpk;                                                               \
        const uint r = g / hpk;                                                                \
        live[i] = r < rows_here;                                                               \
        const uint row = row0 + min(r, rows_here - 1);                                         \
        const uint h = kvh * hpk + hi;                                                         \
        ipos[i] = ATTN_POS(p, p.pos0 + row);                                                   \
        istart[i] = ATTN_START(p, p.pos0 + row);                                               \
        if (live[i]) {                                                                         \
            max_pos = max(max_pos, ipos[i]);                                                   \
            min_start = min(min_start, istart[i]);                                             \
        }                                                                                      \
        device const float* qh = q + (ulong)row * p.q_stride + h * hd + lane * DPL;            \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint d = 0; d < DPL; ++d) {                                                       \
            qv[i][d] = qh[d] * p.scale;                                                        \
            o[i][d] = 0.0f;                                                                    \
        }                                                                                      \
        m[i] = -INFINITY;                                                                      \
        l[i] = 0.0f;                                                                           \
    }                                                                                          \
    /* The block's key range is the union over its rows: threadgroup-uniform. */               \
    const uint blk_end = ATTN_POS(p, p.pos0 + row0 + rows_here - 1);                           \
    const uint t_lo = ATTN_START(p, p.pos0 + row0);                                            \
    const uint t_hi = blk_end;                                                                 \
                                                                                               \
    for (uint t0 = t_lo; t0 <= t_hi; t0 += TK) {                                               \
        /* Cooperative tile load: 128 threads, TK*hd floats each of K and V. */                \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
        for (uint e = tid; e < TK * hd; e += ATTN_THREADS) {                                   \
            const uint key = e / hd;                                                           \
            const uint d = e % hd;                                                             \
            const uint t = t0 + key;                                                           \
            const bool ok = t <= t_hi;                                                         \
            const ulong off = (ulong)ATTN_ROW(RING, p, ok ? t : t_hi) * p.kv_dim + kvh * hd + d; \
            kt[e] = ok ? float(k[off]) : 0.0f;                                                 \
            vt[e] = ok ? float(v[off]) : 0.0f;                                                 \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
                                                                                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint i = 0; i < IPS; ++i) {                                                       \
            float s[TK];                                                                       \
            float bm = -INFINITY;                                                              \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint b = 0; b < TK; ++b) {                                                    \
                const uint t = t0 + b;                                                         \
                float partial = 0.0f;                                                          \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                    partial += qv[i][d] * kt[b * hd + lane * DPL + d];                         \
                }                                                                              \
                float sc = simd_sum(partial);                                                  \
                if (p.softcap > 0.0f) {                                                        \
                    sc = p.softcap * tanh(sc / p.softcap);                                     \
                }                                                                              \
                const bool in_win = (t >= istart[i]) && (t <= ipos[i]) && live[i];             \
                s[b] = in_win ? sc : -INFINITY;                                                \
                bm = max(bm, s[b]);                                                            \
            }                                                                                  \
            if (bm == -INFINITY) {                                                             \
                continue;   /* nothing from this tile for this item */                         \
            }                                                                                  \
            const float m_new = max(m[i], bm);                                                 \
            const float alpha = exp(m[i] - m_new);                                             \
            l[i] *= alpha;                                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint d = 0; d < DPL; ++d) {                                                   \
                o[i][d] *= alpha;                                                              \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint b = 0; b < TK; ++b) {                                                    \
                const float pr = (s[b] == -INFINITY) ? 0.0f : exp(s[b] - m_new);               \
                l[i] += pr;                                                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                    o[i][d] += pr * vt[b * hd + lane * DPL + d];                               \
                }                                                                              \
            }                                                                                  \
            m[i] = m_new;                                                                      \
        }                                                                                      \
    }                                                                                          \
                                                                                               \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < IPS; ++i) {                                                           \
        if (!live[i]) {                                                                        \
            continue;                                                                          \
        }                                                                                      \
        const uint g = sg + ATTN_SG * i;                                                       \
        const uint h = kvh * hpk + g % hpk;                                                    \
        const uint row = row0 + g / hpk;                                                       \
        const float inv = 1.0f / l[i];                                                         \
        device float* orow = out + (ulong)row * p.out_stride + h * hd + lane * DPL;            \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint d = 0; d < DPL; ++d) {                                                       \
            orow[d] = o[i][d] * inv;                                                           \
        }                                                                                      \
    }                                                                                          \
}

ATTN_TILED_KERNEL(attn_tiled_hd32, 1, float)
ATTN_TILED_KERNEL(attn_tiled_hd32_kvh, 1, half)
ATTN_TILED_KERNEL(attn_tiled_hd64, 2, float)
ATTN_TILED_KERNEL(attn_tiled_hd64_kvh, 2, half)
ATTN_TILED_KERNEL(attn_tiled_hd96, 3, float)
ATTN_TILED_KERNEL(attn_tiled_hd96_kvh, 3, half)
ATTN_TILED_KERNEL(attn_tiled_hd128, 4, float)
ATTN_TILED_KERNEL(attn_tiled_hd128_kvh, 4, half)
ATTN_TILED_KERNEL(attn_tiled_hd256, 8, float)
ATTN_TILED_KERNEL(attn_tiled_hd256_kvh, 8, half)
ATTN_TILED_KERNEL_X(attn_tiled_hd512, 16, 8, 4, 0, float)
ATTN_TILED_KERNEL_X(attn_tiled_hd512_kvh, 16, 8, 4, 0, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd32, 1, ATTN_TK, ATTN_ITEMS_PER_SG, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd32_kvh, 1, ATTN_TK, ATTN_ITEMS_PER_SG, 1, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd64, 2, ATTN_TK, ATTN_ITEMS_PER_SG, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd64_kvh, 2, ATTN_TK, ATTN_ITEMS_PER_SG, 1, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd96, 3, ATTN_TK, ATTN_ITEMS_PER_SG, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd96_kvh, 3, ATTN_TK, ATTN_ITEMS_PER_SG, 1, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd128, 4, ATTN_TK, ATTN_ITEMS_PER_SG, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd128_kvh, 4, ATTN_TK, ATTN_ITEMS_PER_SG, 1, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd256, 8, ATTN_TK, ATTN_ITEMS_PER_SG, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd256_kvh, 8, ATTN_TK, ATTN_ITEMS_PER_SG, 1, half)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd512, 16, 8, 4, 1, float)
ATTN_TILED_KERNEL_X(attn_tiled_ring_hd512_kvh, 16, 8, 4, 1, half)

// ---------------------------------------------------------------------
// Flash attention on the matrix units, for prefill with head_dim <= 128.
//
// Same threadgroup decomposition as the tiled kernel — one (KV head,
// block of rows) — with NSG simdgroups of 8 (row, head) items each, so
// 8 * NSG / heads_per_kv rows per block and every K/V tile read once per
// 64 items. Scores and the P·V product run as simdgroup matrix
// multiplies on half operands with f32 accumulation, which is where this
// GPU's throughput is. Keys stream in tiles of FA_TK through threadgroup
// memory (K and V, half); Q is loaded into matrix registers once, and its
// staging area is then reused for the K / V tiles.
//
// The scores never leave the matrix registers. A lane holds two elements
// of every 8x8 block, all in ONE item row — row (lane>>4)*4 + (lane&7)/2,
// columns ((lane>>3)&1)*4 + (lane&1)*2 and the next (the layout the ops
// tests pin, for accumulators and for a half operand written through
// thread_elements()) — so the row max and row sum are a local reduction
// plus two shuffles (the four lanes sharing a row differ in bits 0 and
// 3), and P is written into half matrices through thread_elements() and
// fed straight to P·V. Two barriers per tile, every lane busy in the
// softmax. (The first version handed S out to and P back from
// threadgroup memory: four barriers per 16 keys, half the lanes idle in
// the softmax, Q reloaded every tile — 1.6 TFLOPS at 12.9k keys on the
// 30B MoE, against ~5.5 for this one.)
//
// Softmax is online with a lazily moving reference max: each row keeps
// m (reference), l (sum) and O (accumulators in matrix registers). The
// reference only moves when a tile's row max exceeds it by more than
// FA_LAZY, so exp(s - m) stays below e^FA_LAZY — comfortably inside half
// range for the P operand — and O has to be rescaled only on those rare
// jumps (each lane scales its own elements by its own row's factor). l
// is kept per lane (the sum of the lane's own elements, all under the
// row's shared reference) and reduced across the row's four lanes at the
// end.
//
// Never round-trip an accumulator through threadgroup memory for a
// per-lane edit: a simdgroup_store followed by a simdgroup_barrier and
// scalar reads of the same block was seen to read stale values
// intermittently (NaNs / garbage in ~10% of runs at the 8B chunk shape).
//
// Every fixed-count loop is unrolled explicitly; the arrays of
// simdgroup matrices must stay in registers.
// ---------------------------------------------------------------------

constant constexpr uint FA_TK = 32;              // keys per tile
constant constexpr uint FA_KB = FA_TK / 8;       // 8-wide key blocks per tile
constant constexpr float FA_LAZY = 8.0f;         // reference-max slack, in log units

#define ATTN_FLASH_KERNEL(NAME, DPL, NSG, KVT)                                                 \
kernel void NAME(                                                                              \
    device const float*  q   [[buffer(0)]],                                                    \
    device const KVT*    k   [[buffer(1)]],                                                    \
    device const KVT*    v   [[buffer(2)]],                                                    \
    device float*        out [[buffer(3)]],                                                    \
    constant AttnParams& p   [[buffer(4)]],                                                    \
    device float*        part [[buffer(5)]],    /* key-split partials (n_splits > 1) */        \
    uint3 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    constexpr uint HD = 32 * DPL;                                                              \
    constexpr uint NB = HD / 8;                 /* 8-wide blocks along head_dim */             \
    constexpr uint ITEMS = 8 * NSG;                                                            \
    constexpr uint THREADS = 32 * NSG;                                                         \
    constexpr uint TILE = FA_TK * HD;                                                          \
    constexpr uint SH = (ITEMS * HD > 2 * TILE) ? ITEMS * HD : 2 * TILE;                       \
    threadgroup half sh[SH];                    /* Q [item][d], then K | V [key][d] */         \
    threadgroup half* ks = sh;                                                                 \
    threadgroup half* vs = sh + TILE;                                                          \
                                                                                               \
    const uint kvh = tg.x;                                                                     \
    const uint hpk = p.n_heads / p.n_kv_heads;                                                 \
    const uint br = ITEMS / hpk;                                                               \
    const uint row0 = tg.y * br;                                                               \
    const uint rows_here = min(br, p_rows_from_grid(p, tg.y, br));                             \
    const uint blk_end = ATTN_POS(p, p.pos0 + row0 + rows_here - 1);                           \
    uint t_lo = ATTN_START(p, p.pos0 + row0);                                                  \
    uint t_hi = blk_end;                                                                       \
    const uint split = tg.z;                                                                   \
    if (p.n_splits > 1) {                                                                      \
        const uint s0 = t_lo + split * p.keys_per_split;                                       \
        t_hi = min(t_hi, s0 + p.keys_per_split - 1);                                           \
        t_lo = s0;                                                                             \
    }                                                                                          \
                                                                                               \
    for (uint e = tid; e < ITEMS * HD; e += THREADS) {                                         \
        const uint g = e / HD;                                                                 \
        const uint d = e % HD;                                                                 \
        const uint r = min(g / hpk, rows_here - 1);                                            \
        const uint h = kvh * hpk + g % hpk;                                                    \
        sh[e] = half(q[(ulong)(row0 + r) * p.q_stride + h * HD + d] * p.scale);                \
    }                                                                                          \
    threadgroup_barrier(mem_flags::mem_threadgroup);                                           \
    simdgroup_half8x8 qa[NB];                                                                  \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint db = 0; db < NB; ++db) {                                                         \
        simdgroup_load(qa[db], sh + (sg * 8) * HD + db * 8, HD);                               \
    }                                                                                          \
                                                                                               \
    /* This lane's item row and its two columns in every 8x8 block. */                         \
    const uint e_row = ((lane >> 4) << 2) + ((lane & 7) >> 1);                                 \
    const uint e_col = ((lane >> 3) & 1) * 4 + (lane & 1) * 2;                                 \
    const uint g_me = sg * 8 + e_row;                                                          \
    const bool live = g_me / hpk < rows_here;                                                  \
    const uint r_me = min(g_me / hpk, rows_here - 1);                                          \
    const uint ipos = ATTN_POS(p, p.pos0 + row0 + r_me);                                       \
    const uint istart = ATTN_START(p, p.pos0 + row0 + r_me);                                   \
    float m = -INFINITY;                                                                       \
    float l = 0.0f;                                                                            \
    simdgroup_float8x8 o[NB];                                                                  \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint b = 0; b < NB; ++b) {                                                            \
        o[b] = simdgroup_float8x8(0.0f);                                                       \
    }                                                                                          \
                                                                                               \
    for (uint t0 = t_lo; t0 <= t_hi; t0 += FA_TK) {                                            \
        /* Every simdgroup is done reading the previous tile (or Q). */                        \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
        for (uint e = tid; e < TILE / 4; e += THREADS) {                                       \
            const uint key = e / (HD / 4);                                                     \
            const uint d = (e % (HD / 4)) * 4;                                                 \
            const uint t = t0 + key;                                                           \
            const bool ok = t <= t_hi;                                                         \
            const ulong off = (ulong)(ok ? t : t_hi) * p.kv_dim + kvh * HD + d;                \
            const half4 kf = attn_ld_half4(k + off);                                           \
            const half4 vf = attn_ld_half4(v + off);                                           \
            ((threadgroup half4*)ks)[e] = ok ? kf : half4(0.0h);                               \
            ((threadgroup half4*)vs)[e] = ok ? vf : half4(0.0h);                               \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
                                                                                               \
        /* S strip [8 items × FA_TK keys] = Q strip · Kᵀ tile. */                              \
        simdgroup_float8x8 sacc[FA_KB];                                                        \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < FA_KB; ++kb) {                                                  \
            sacc[kb] = simdgroup_float8x8(0.0f);                                               \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint db = 0; db < NB; ++db) {                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint kb = 0; kb < FA_KB; ++kb) {                                              \
                simdgroup_half8x8 b;                                                           \
                simdgroup_load(b, ks + (kb * 8) * HD + db * 8, HD, ulong2(0, 0), true);        \
                simdgroup_multiply_accumulate(sacc[kb], qa[db], b, sacc[kb]);                  \
            }                                                                                  \
        }                                                                                      \
                                                                                               \
        /* Masked scores of this lane's row, the row max over the tile. */                     \
        float sv[FA_KB][2];                                                                    \
        float rmax = -INFINITY;                                                                \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < FA_KB; ++kb) {                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < 2; ++j) {                                                     \
                const uint t = t0 + kb * 8 + e_col + j;                                        \
                float s = sacc[kb].thread_elements()[j];                                       \
                if (p.softcap > 0.0f) {                                                        \
                    s = p.softcap * tanh(s / p.softcap);                                       \
                }                                                                              \
                const bool valid = live && t >= istart && t <= ipos && t <= t_hi;              \
                sv[kb][j] = valid ? s : -INFINITY;                                             \
                rmax = max(rmax, sv[kb][j]);                                                   \
            }                                                                                  \
        }                                                                                      \
        rmax = max(rmax, simd_shuffle_xor(rmax, 1));                                           \
        rmax = max(rmax, simd_shuffle_xor(rmax, 8));                                           \
        /* Lazy reference: move only on a jump past FA_LAZY (rare). */                         \
        const bool moved = rmax > m + FA_LAZY;                                                 \
        float alpha = 1.0f;                                                                    \
        if (moved) {                                                                           \
            alpha = (m == -INFINITY) ? 0.0f : exp(m - rmax);                                   \
            m = rmax;                                                                          \
            l *= alpha;                                                                        \
        }                                                                                      \
        if (simd_any(moved)) {                                                                 \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint db = 0; db < NB; ++db) {                                                 \
                o[db].thread_elements()[0] *= alpha;                                           \
                o[db].thread_elements()[1] *= alpha;                                           \
            }                                                                                  \
        }                                                                                      \
        simdgroup_half8x8 pa[FA_KB];                                                           \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < FA_KB; ++kb) {                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint j = 0; j < 2; ++j) {                                                     \
                const float pr = (sv[kb][j] == -INFINITY) ? 0.0f : exp(sv[kb][j] - m);         \
                l += pr;                                                                       \
                pa[kb].thread_elements()[j] = half(pr);                                        \
            }                                                                                  \
        }                                                                                      \
        /* O strip [8 × hd] += P strip [8 × FA_TK] · V tile [FA_TK × hd]. */                   \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint kb = 0; kb < FA_KB; ++kb) {                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint db = 0; db < NB; ++db) {                                                 \
                simdgroup_half8x8 b;                                                           \
                simdgroup_load(b, vs + (kb * 8) * HD + db * 8, HD);                            \
                simdgroup_multiply_accumulate(o[db], pa[kb], b, o[db]);                        \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
                                                                                               \
    /* The row's sum over its four lanes; then this lane's two elements */                     \
    /* of every block, scaled by 1 / l (or, with key splits, the       */                      \
    /* unnormalised O plus (m, l) per item, as attn_merge_splits reads). */                    \
    l += simd_shuffle_xor(l, 1);                                                               \
    l += simd_shuffle_xor(l, 8);                                                               \
    if (live) {                                                                                \
        const uint h_r = kvh * hpk + g_me % hpk;                                               \
        const uint row_r = row0 + g_me / hpk;                                                  \
        if (p.n_splits > 1) {                                                                  \
            const ulong item = (ulong)row_r * p.n_heads + h_r;                                 \
            const ulong slot = item * p.n_splits + split;                                      \
            device float* po = part + (ulong)p.rows * p.n_heads * p.n_splits * 2               \
                             + slot * HD + e_col;                                              \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint db = 0; db < NB; ++db) {                                                 \
                po[db * 8] = o[db].thread_elements()[0];                                       \
                po[db * 8 + 1] = o[db].thread_elements()[1];                                   \
            }                                                                                  \
            if (e_col == 0) {                                                                  \
                part[slot * 2] = m;                                                            \
                part[slot * 2 + 1] = l;                                                        \
            }                                                                                  \
        } else {                                                                               \
            const float inv = 1.0f / l;                                                        \
            device float* orow = out + (ulong)row_r * p.out_stride + h_r * HD + e_col;         \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint db = 0; db < NB; ++db) {                                                 \
                orow[db * 8] = o[db].thread_elements()[0] * inv;                               \
                orow[db * 8 + 1] = o[db].thread_elements()[1] * inv;                           \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
}

ATTN_FLASH_KERNEL(attn_flash_hd32, 1, 8, float)
ATTN_FLASH_KERNEL(attn_flash_hd32_kvh, 1, 8, half)
ATTN_FLASH_KERNEL(attn_flash_hd64, 2, 8, float)
ATTN_FLASH_KERNEL(attn_flash_hd64_kvh, 2, 8, half)
ATTN_FLASH_KERNEL(attn_flash_hd96, 3, 8, float)
ATTN_FLASH_KERNEL(attn_flash_hd96_kvh, 3, 8, half)
ATTN_FLASH_KERNEL(attn_flash_hd128, 4, 8, float)
ATTN_FLASH_KERNEL(attn_flash_hd128_kvh, 4, 8, half)

// Self-check for the lane -> element map the flash kernel relies on:
// writes, per lane, the flat indices of the two 8x8 elements its
// thread_elements() holds after a simdgroup_load, after a matrix
// multiply-accumulate, and after a multiply-accumulate whose half
// operand was written through thread_elements() (all three must agree).
kernel void simd_element_layout(
    device uint* out [[buffer(0)]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup float idx[64];
    threadgroup half a_h[64];
    threadgroup half id_h[64];
    idx[lane] = float(lane);
    idx[lane + 32] = float(lane + 32);
    a_h[lane] = half(lane);
    a_h[lane + 32] = half(lane + 32);
    id_h[lane] = (lane % 9 == 0) ? 1.0h : 0.0h;
    id_h[lane + 32] = ((lane + 32) % 9 == 0) ? 1.0h : 0.0h;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    simdgroup_float8x8 loaded;
    simdgroup_load(loaded, idx, 8);
    simdgroup_half8x8 a, b;
    simdgroup_load(a, a_h, 8);
    simdgroup_load(b, id_h, 8);
    simdgroup_float8x8 c = simdgroup_float8x8(0.0f);
    simdgroup_multiply_accumulate(c, a, b, c);
    // A half operand written lane by lane through thread_elements() with
    // the closed-form map (how the register-softmax flash kernel builds
    // P), times the identity: reads back the flat index iff the map holds
    // for writes into a half matrix fed to the matrix units.
    const uint e_row = ((lane >> 4) << 2) + ((lane & 7) >> 1);
    const uint e_col = ((lane >> 3) & 1) * 4 + (lane & 1) * 2;
    simdgroup_half8x8 w;
    w.thread_elements()[0] = half(e_row * 8 + e_col);
    w.thread_elements()[1] = half(e_row * 8 + e_col + 1);
    simdgroup_float8x8 c2 = simdgroup_float8x8(0.0f);
    simdgroup_multiply_accumulate(c2, w, b, c2);
    out[lane * 6 + 0] = uint(loaded.thread_elements()[0]);
    out[lane * 6 + 1] = uint(loaded.thread_elements()[1]);
    out[lane * 6 + 2] = uint(c.thread_elements()[0]);
    out[lane * 6 + 3] = uint(c.thread_elements()[1]);
    out[lane * 6 + 4] = uint(c2.thread_elements()[0]);
    out[lane * 6 + 5] = uint(c2.thread_elements()[1]);
}

// ---------------------------------------------------------------------
// Split-key decode attention (one query row).
//
// The per-(head, row) kernel above re-reads K and V once per query head
// and walks the whole context with four simdgroups, so at a 1.5K
// context it was ~300 us per layer on an 8-per-KV-head model — latency
// bound and 8x the necessary traffic. This kernel is one threadgroup
// per (block of HB query heads sharing a KV head, split of the key
// range): each K / V row is loaded once per lane and dotted against all
// HB heads' queries, and the splits spread a long context over the
// whole GPU. Each split writes a partial (running max, sum, unnormalised
// output) per head to `part`; attn_merge_splits folds them. With one
// split the output is written directly.
//
// Layout of `part`: [n_heads][n_splits] pairs (m, l), then
// [n_heads][n_splits][head_dim] outputs.
// ---------------------------------------------------------------------

constant constexpr uint DEC_KB = 4;            // keys per simdgroup block

#define ATTN_DECODE_KERNEL(NAME, DPL, HB, RING, KVT)                                           \
kernel void NAME(                                                                              \
    device const float*  q    [[buffer(0)]],                                                   \
    device const KVT*    k    [[buffer(1)]],                                                   \
    device const KVT*    v    [[buffer(2)]],                                                   \
    device float*        out  [[buffer(3)]],                                                   \
    constant AttnParams& p    [[buffer(4)]],                                                   \
    device float*        part [[buffer(5)]],                                                   \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint tid  [[thread_index_in_threadgroup]],                                                 \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    constexpr uint HD = 32 * DPL;                                                              \
    threadgroup float m_sg[ATTN_SG * HB];                                                      \
    threadgroup float l_sg[ATTN_SG * HB];                                                      \
    threadgroup float o_sg[ATTN_SG * HB * HD];                                                 \
    const uint h0 = tg.x * HB;                                                                 \
    const uint hpk = p.n_heads / p.n_kv_heads;                                                 \
    const uint kvh = h0 / hpk;                                                                 \
    const uint pos = ATTN_POS(p, p.pos0);                                                      \
    const uint start = ATTN_START(p, p.pos0);                                                  \
    const uint s0 = start + tg.y * p.keys_per_split;                                           \
    const uint s1 = min(pos + 1, s0 + p.keys_per_split);      /* exclusive */                  \
                                                                                               \
    float qv[HB][DPL];                                                                         \
    float o[HB][DPL];                                                                          \
    float m[HB];                                                                               \
    float l[HB];                                                                               \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint h = 0; h < HB; ++h) {                                                            \
        device const float* qh = q + (h0 + h) * HD + lane * DPL;                               \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint d = 0; d < DPL; ++d) {                                                       \
            qv[h][d] = qh[d] * p.scale;                                                        \
            o[h][d] = 0.0f;                                                                    \
        }                                                                                      \
        m[h] = -INFINITY;                                                                      \
        l[h] = 0.0f;                                                                           \
    }                                                                                          \
    device const KVT* kbase = k + kvh * HD + lane * DPL;                                       \
    device const KVT* vbase = v + kvh * HD + lane * DPL;                                       \
                                                                                               \
    for (uint t0 = s0 + sg * DEC_KB; t0 < s1; t0 += ATTN_SG * DEC_KB) {                        \
        float sc[HB][DEC_KB];                                                                  \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint b = 0; b < DEC_KB; ++b) {                                                    \
            const uint t = t0 + b;                                                             \
            const bool ok = t < s1;                                                            \
            float kr[DPL];                                                                     \
            device const KVT* kt = kbase + (ulong)ATTN_ROW(RING, p, ok ? t : s0) * p.kv_dim;   \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint d = 0; d < DPL; ++d) {                                                   \
                kr[d] = float(kt[d]);                                                          \
            }                                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint h = 0; h < HB; ++h) {                                                    \
                float partial = 0.0f;                                                          \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                    partial += qv[h][d] * kr[d];                                               \
                }                                                                              \
                float x = simd_sum(partial);                                                   \
                if (p.softcap > 0.0f) {                                                        \
                    x = p.softcap * tanh(x / p.softcap);                                       \
                }                                                                              \
                sc[h][b] = ok ? x : -INFINITY;                                                 \
            }                                                                                  \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint h = 0; h < HB; ++h) {                                                        \
            float bm = sc[h][0];                                                               \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint b = 1; b < DEC_KB; ++b) {                                                \
                bm = max(bm, sc[h][b]);                                                        \
            }                                                                                  \
            const float m_new = max(m[h], bm);                                                 \
            const float alpha = (m[h] == -INFINITY) ? 0.0f : exp(m[h] - m_new);                \
            l[h] *= alpha;                                                                     \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint d = 0; d < DPL; ++d) {                                                   \
                o[h][d] *= alpha;                                                              \
            }                                                                                  \
            m[h] = m_new;                                                                      \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint b = 0; b < DEC_KB; ++b) {                                                    \
            const uint t = t0 + b;                                                             \
            if (t < s1) {                                                                      \
                float vr[DPL];                                                                 \
                device const KVT* vt = vbase + (ulong)ATTN_ROW(RING, p, t) * p.kv_dim;         \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint d = 0; d < DPL; ++d) {                                               \
                    vr[d] = float(vt[d]);                                                      \
                }                                                                              \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < HB; ++h) {                                                \
                    const float pr = exp(sc[h][b] - m[h]);                                     \
                    l[h] += pr;                                                                \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint d = 0; d < DPL; ++d) {                                           \
                        o[h][d] += pr * vr[d];                                                 \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
                                                                                               \
    /* Merge the four simdgroups per head. */                                                  \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint h = 0; h < HB; ++h) {                                                            \
        if (lane == 0) {                                                                       \
            m_sg[sg * HB + h] = m[h];                                                          \
            l_sg[sg * HB + h] = l[h];                                                          \
        }                                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint d = 0; d < DPL; ++d) {                                                       \
            o_sg[(sg * HB + h) * HD + lane * DPL + d] = o[h][d];                               \
        }                                                                                      \
    }                                                                                          \
    threadgroup_barrier(mem_flags::mem_threadgroup);                                           \
    const uint split = tg.y;                                                                   \
    device float* po = part + (ulong)p.n_heads * p.n_splits * 2;                               \
    for (uint h = 0; h < HB; ++h) {                                                            \
        float M = m_sg[h];                                                                     \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint i = 1; i < ATTN_SG; ++i) {                                                   \
            M = max(M, m_sg[i * HB + h]);                                                      \
        }                                                                                      \
        float L = 0.0f;                                                                        \
        float w[ATTN_SG];                                                                      \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint i = 0; i < ATTN_SG; ++i) {                                                   \
            w[i] = (m_sg[i * HB + h] == -INFINITY) ? 0.0f : exp(m_sg[i * HB + h] - M);         \
            L += l_sg[i * HB + h] * w[i];                                                      \
        }                                                                                      \
        const uint hh = h0 + h;                                                                \
        for (uint d = tid; d < HD; d += ATTN_THREADS) {                                        \
            float acc = 0.0f;                                                                  \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint i = 0; i < ATTN_SG; ++i) {                                               \
                acc += o_sg[(i * HB + h) * HD + d] * w[i];                                     \
            }                                                                                  \
            if (p.n_splits == 1) {                                                             \
                out[hh * HD + d] = acc / L;                                                    \
            } else {                                                                           \
                po[((ulong)hh * p.n_splits + split) * HD + d] = acc;                           \
            }                                                                                  \
        }                                                                                      \
        if (p.n_splits > 1 && tid == 0) {                                                      \
            part[(hh * p.n_splits + split) * 2] = M;                                           \
            part[(hh * p.n_splits + split) * 2 + 1] = L;                                       \
        }                                                                                      \
    }                                                                                          \
}

// Head blocks of 1, 2 or 4 heads; at head_dim 512 at most 2 (four heads'
// q and o arrays would be 128 floats per lane before the K row). The
// ring variants serve sliding-window layers whose cache keeps only the
// last positions (Gemma 4), as the per-(head, row) kernel's do.
ATTN_DECODE_KERNEL(attn_decode_hd64_h1, 2, 1, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd64_h1_kvh, 2, 1, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd64_h2, 2, 2, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd64_h2_kvh, 2, 2, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd64_h4, 2, 4, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd64_h4_kvh, 2, 4, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd128_h1, 4, 1, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd128_h1_kvh, 4, 1, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd128_h2, 4, 2, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd128_h2_kvh, 4, 2, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd128_h4, 4, 4, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd128_h4_kvh, 4, 4, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd256_h1, 8, 1, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd256_h1_kvh, 8, 1, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd256_h2, 8, 2, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd256_h2_kvh, 8, 2, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd256_h4, 8, 4, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd256_h4_kvh, 8, 4, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd512_h1, 16, 1, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd512_h1_kvh, 16, 1, 0, half)
ATTN_DECODE_KERNEL(attn_decode_hd512_h2, 16, 2, 0, float)
ATTN_DECODE_KERNEL(attn_decode_hd512_h2_kvh, 16, 2, 0, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h1, 2, 1, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h1_kvh, 2, 1, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h2, 2, 2, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h2_kvh, 2, 2, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h4, 2, 4, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd64_h4_kvh, 2, 4, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h1, 4, 1, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h1_kvh, 4, 1, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h2, 4, 2, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h2_kvh, 4, 2, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h4, 4, 4, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd128_h4_kvh, 4, 4, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h1, 8, 1, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h1_kvh, 8, 1, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h2, 8, 2, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h2_kvh, 8, 2, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h4, 8, 4, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd256_h4_kvh, 8, 4, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd512_h1, 16, 1, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd512_h1_kvh, 16, 1, 1, half)
ATTN_DECODE_KERNEL(attn_decode_ring_hd512_h2, 16, 2, 1, float)
ATTN_DECODE_KERNEL(attn_decode_ring_hd512_h2_kvh, 16, 2, 1, half)

// Fold the per-split partials of one head into the normalised output.
kernel void attn_merge_splits(
    device const float*  part [[buffer(0)]],
    device float*        out  [[buffer(1)]],
    constant AttnParams& p    [[buffer(2)]],
    uint2 tg [[threadgroup_position_in_grid]],
    uint tid [[thread_index_in_threadgroup]])
{
    const uint h = tg.x;
    const uint row = tg.y;
    const uint ns = p.n_splits;
    const ulong item = (ulong)row * p.n_heads + h;
    device const float* ml = part + item * ns * 2;
    device const float* po = part + (ulong)p.rows * p.n_heads * ns * 2 + item * ns * p.head_dim;
    float M = -INFINITY;
    for (uint s = 0; s < ns; ++s) {
        M = max(M, ml[s * 2]);
    }
    float L = 0.0f;
    for (uint s = 0; s < ns; ++s) {
        const float w = (ml[s * 2] == -INFINITY) ? 0.0f : exp(ml[s * 2] - M);
        L += w * ml[s * 2 + 1];
    }
    const float inv = 1.0f / L;
    for (uint d = tid; d < p.head_dim; d += ATTN_THREADS) {
        float acc = 0.0f;
        for (uint s = 0; s < ns; ++s) {
            const float w = (ml[s * 2] == -INFINITY) ? 0.0f : exp(ml[s * 2] - M);
            acc += w * po[s * p.head_dim + d];
        }
        out[(ulong)row * p.out_stride + h * p.head_dim + d] = acc * inv;
    }
}
