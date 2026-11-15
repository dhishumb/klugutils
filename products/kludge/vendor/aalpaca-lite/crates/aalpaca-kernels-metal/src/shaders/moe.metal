// Token routing helpers for mixture-of-experts layers: top-k selection,
// row gathering for the prefill path, and the weighted combines that
// fold the chosen experts' outputs back per token.

struct RowsParams {
    uint n;        // elements per row
    uint rows;     // rows to move
};

// dst[i] = src[idx[i]] for rows of n floats.
kernel void gather_rows_f32(
    device const float* src [[buffer(0)]],
    device const uint*  idx [[buffer(1)]],
    device float*       dst [[buffer(2)]],
    constant RowsParams& p  [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= p.n || gid.y >= p.rows) {
        return;
    }
    dst[(ulong)gid.y * p.n + gid.x] = src[(ulong)idx[gid.y] * p.n + gid.x];
}

// dst[idx[r]] = src[r]: the inverse of gather_rows_f32. Batched decode
// projects K and V for its rows contiguously, then drops each row into
// its own session's cache slot and position.
kernel void scatter_rows_f32(
    device const float* src [[buffer(0)]],
    device const uint*  idx [[buffer(1)]],
    device float*       dst [[buffer(2)]],
    constant RowsParams& p  [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= p.n || gid.y >= p.rows) {
        return;
    }
    dst[(ulong)idx[gid.y] * p.n + gid.x] = src[(ulong)gid.y * p.n + gid.x];
}

// The K/V cache store: a chunk's staged K and V rows (f32, after the
// norms and RoPE) to their cache rows, both in one dispatch (grid z picks
// K or V), converted to the cache's element type. Row r goes to cache
// row idx[r]: its position, or its ring row on a sliding layer, inside
// its session's slot.
#define KV_SCATTER_KERNEL(NAME, T)                                                             \
kernel void NAME(                                                                              \
    device const float* k_src [[buffer(0)]],                                                   \
    device const float* v_src [[buffer(1)]],                                                   \
    device const uint*  idx   [[buffer(2)]],                                                   \
    device T*           k_dst [[buffer(3)]],                                                   \
    device T*           v_dst [[buffer(4)]],                                                   \
    constant RowsParams& p    [[buffer(5)]],                                                   \
    uint3 gid [[thread_position_in_grid]])                                                     \
{                                                                                              \
    if (gid.x >= p.n || gid.y >= p.rows) {                                                     \
        return;                                                                                \
    }                                                                                          \
    const ulong s = (ulong)gid.y * p.n + gid.x;                                                \
    const ulong d = (ulong)idx[gid.y] * p.n + gid.x;                                           \
    if (gid.z == 0) {                                                                          \
        k_dst[d] = T(k_src[s]);                                                                \
    } else {                                                                                   \
        v_dst[d] = T(v_src[s]);                                                                \
    }                                                                                          \
}

KV_SCATTER_KERNEL(kv_scatter_f32, float)
KV_SCATTER_KERNEL(kv_scatter_f16, half)

struct TopkParams {
    uint n_expert;
    uint n_used;
    uint rows;
};

// Per row: softmax over n_expert logits, the n_used largest, weights
// renormalised to sum to one. One simdgroup per row: each lane holds up
// to TOPK_PER_LANE logits in registers (n_expert <= 32 * TOPK_PER_LANE),
// the max and the softmax denominator are simd reductions, and each of
// the n_used rounds is a simd_max over the lanes' local bests with ties
// broken to the lowest expert index, matching the host's stable sort.
// (A single-thread version of this took ~340 us per call — every
// serial device load in its loops was a full memory round trip.)
constant constexpr uint TOPK_PER_LANE = 8;

kernel void moe_topk(
    device const float* logits [[buffer(0)]],
    device uint*        sel    [[buffer(1)]],
    device float*       wts    [[buffer(2)]],
    constant TopkParams& p     [[buffer(3)]],
    uint gid  [[thread_position_in_grid]],
    uint lane [[thread_index_in_simdgroup]])
{
    const uint row = gid / 32;
    if (row >= p.rows) {
        return;
    }
    device const float* l = logits + (ulong)row * p.n_expert;
    float v[TOPK_PER_LANE];
    float m = -INFINITY;
    _Pragma("clang loop unroll(full)")
    for (uint j = 0; j < TOPK_PER_LANE; ++j) {
        const uint e = lane + 32 * j;
        v[j] = (e < p.n_expert) ? l[e] : -INFINITY;
        m = max(m, v[j]);
    }
    m = simd_max(m);
    float part = 0.0f;
    _Pragma("clang loop unroll(full)")
    for (uint j = 0; j < TOPK_PER_LANE; ++j) {
        v[j] = (v[j] == -INFINITY) ? -1.0f : exp(v[j] - m);
        part += max(v[j], 0.0f);
    }
    const float inv_denom = 1.0f / simd_sum(part);
    _Pragma("clang loop unroll(full)")
    for (uint j = 0; j < TOPK_PER_LANE; ++j) {
        v[j] = (v[j] < 0.0f) ? -1.0f : v[j] * inv_denom;
    }
    float total = 0.0f;
    uint chosen[8];
    float prob[8];
    for (uint k = 0; k < p.n_used; ++k) {
        float bp = -1.0f;
        uint be = 0xFFFFFFFFu;
        _Pragma("clang loop unroll(full)")
        for (uint j = 0; j < TOPK_PER_LANE; ++j) {
            if (v[j] > bp) {
                bp = v[j];
                be = lane + 32 * j;
            }
        }
        const float gb = simd_max(bp);
        const uint ge = simd_min((bp == gb) ? be : 0xFFFFFFFFu);
        if (lane == (ge & 31)) {
            const uint j = ge >> 5;
            _Pragma("clang loop unroll(full)")
            for (uint jj = 0; jj < TOPK_PER_LANE; ++jj) {
                v[jj] = (jj == j) ? -1.0f : v[jj];
            }
        }
        chosen[k] = ge;
        prob[k] = gb;
        total += gb;
    }
    if (lane == 0) {
        for (uint k = 0; k < p.n_used; ++k) {
            sel[row * p.n_used + k] = chosen[k];
            wts[row * p.n_used + k] = prob[k] / total;
        }
    }
}

struct CombineParams {
    uint n;
    uint n_used;
    uint rows;
    uint accumulate;   // 1: out += result (fused residual add)
};

// out[row][i] = sum_j wts[row*n_used + j] * src[(row*n_used + j)][i]
kernel void moe_combine(
    device const float*    src [[buffer(0)]],
    device const float*    wts [[buffer(1)]],
    device float*          out [[buffer(2)]],
    constant CombineParams& p  [[buffer(3)]],
    uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= p.n || gid.y >= p.rows) {
        return;
    }
    float acc = 0.0f;
    for (uint j = 0; j < p.n_used; ++j) {
        const uint slot = gid.y * p.n_used + j;
        acc += wts[slot] * src[(ulong)slot * p.n + gid.x];
    }
    device float* o = out + (ulong)gid.y * p.n + gid.x;
    *o = p.accumulate ? (*o + acc) : acc;
}

// Prefill combine: the expert outputs sit in expert-major slots, so a
// token's k slots are scattered. slots[t * n_used + j] names them;
// out[t][i] = sum_j wts[slot] * src[slot][i]. One writer per output
// element, no zeroing pass, no atomics.
kernel void moe_combine_idx(
    device const float*    src   [[buffer(0)]],
    device const uint*     slots [[buffer(1)]],
    device const float*    wts   [[buffer(2)]],
    device float*          out   [[buffer(3)]],
    constant CombineParams& p    [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= p.n || gid.y >= p.rows) {
        return;
    }
    float acc = 0.0f;
    for (uint j = 0; j < p.n_used; ++j) {
        const uint slot = slots[gid.y * p.n_used + j];
        acc += wts[slot] * src[(ulong)slot * p.n + gid.x];
    }
    device float* o = out + (ulong)gid.y * p.n + gid.x;
    *o = p.accumulate ? (*o + acc) : acc;
}

// ---- MoE prefill routing plan, on the GPU ----------------------------
//
// From the per-token top-k (sel_tok / wts_tok, token-major) build what
// the grouped expert GEMMs and the combine read: the expert-major slot
// lists (idx = token per slot, wts = its weight, slot_of = each token's
// k slots), and the tile records for the up and down projections —
// pieces of `piece` rows per expert times the output-column tiles —
// followed by empty (rows = 0) records up to the buffer's capacity, so
// the host can dispatch the capacity and every kernel past the plan
// returns at once. One threadgroup of 256 threads: histogram by
// threadgroup atomics, three exclusive scans, scatter, tile writes.
// Replaces a host round trip per MoE layer.

struct MoePlanParams {
    uint m;
    uint k;
    uint n_expert;      // <= 256
    uint piece_up;
    uint cols_up;
    uint max_up;        // tile records the up buffer holds
    uint piece_down;
    uint cols_down;
    uint max_down;
};

// Exclusive prefix sum over the 256 threads of a threadgroup (8
// simdgroups); `total` gets the sum over all of them.
inline uint tg256_exclusive_scan(uint v, uint sg, uint lane, threadgroup uint* sg_tot,
                                 thread uint& total)
{
    const uint incl = simd_prefix_inclusive_sum(v);
    if (lane == 31) {
        sg_tot[sg] = incl;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    uint before = 0;
    uint all = 0;
    for (uint i = 0; i < 8; ++i) {
        const uint t = sg_tot[i];
        before += (i < sg) ? t : 0;
        all += t;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);   // sg_tot is reused by the next scan
    total = all;
    return before + incl - v;
}

kernel void moe_plan(
    device const uint*      sel_tok    [[buffer(0)]],
    device const float*     wts_tok    [[buffer(1)]],
    device uint*            idx        [[buffer(2)]],
    device float*           wts        [[buffer(3)]],
    device uint*            slot_of    [[buffer(4)]],
    device uint4*           tiles_up   [[buffer(5)]],
    device uint4*           tiles_down [[buffer(6)]],
    constant MoePlanParams& p          [[buffer(7)]],
    uint tid  [[thread_position_in_threadgroup]],
    uint tpg  [[threads_per_threadgroup]],
    uint sg   [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup atomic_uint count[256];
    threadgroup atomic_uint fill[256];
    threadgroup uint start[256];
    threadgroup uint tstart_up[256];
    threadgroup uint tstart_down[256];
    threadgroup uint sg_tot[8];
    const uint slots = p.m * p.k;

    atomic_store_explicit(&count[tid], 0u, memory_order_relaxed);
    atomic_store_explicit(&fill[tid], 0u, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint s = tid; s < slots; s += tpg) {
        atomic_fetch_add_explicit(&count[sel_tok[s]], 1u, memory_order_relaxed);
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);

    const uint e = tid;
    const uint c = (e < p.n_expert) ? atomic_load_explicit(&count[e], memory_order_relaxed) : 0u;
    const uint pu = (c + p.piece_up - 1) / p.piece_up;
    const uint pd = (c + p.piece_down - 1) / p.piece_down;
    uint total_slots, total_pu, total_pd;
    start[e] = tg256_exclusive_scan(c, sg, lane, sg_tot, total_slots);
    tstart_up[e] = tg256_exclusive_scan(pu, sg, lane, sg_tot, total_pu) * p.cols_up;
    tstart_down[e] = tg256_exclusive_scan(pd, sg, lane, sg_tot, total_pd) * p.cols_down;
    threadgroup_barrier(mem_flags::mem_threadgroup);

    // Scatter every (token, choice) to its expert's slot range.
    for (uint s = tid; s < slots; s += tpg) {
        const uint t = s / p.k;
        const uint j = s - t * p.k;
        const uint ex = sel_tok[s];
        const uint pos = start[ex] + atomic_fetch_add_explicit(&fill[ex], 1u, memory_order_relaxed);
        idx[pos] = t;
        wts[pos] = wts_tok[s];
        slot_of[t * p.k + j] = pos;
    }

    // Tile records: expert `e` writes its own pieces.
    if (e < p.n_expert) {
        for (uint i = 0; i < pu; ++i) {
            const uint rows = min(p.piece_up, c - i * p.piece_up);
            for (uint col = 0; col < p.cols_up; ++col) {
                tiles_up[tstart_up[e] + i * p.cols_up + col] =
                    uint4(e, start[e] + i * p.piece_up, rows, col);
            }
        }
        for (uint i = 0; i < pd; ++i) {
            const uint rows = min(p.piece_down, c - i * p.piece_down);
            for (uint col = 0; col < p.cols_down; ++col) {
                tiles_down[tstart_down[e] + i * p.cols_down + col] =
                    uint4(e, start[e] + i * p.piece_down, rows, col);
            }
        }
    }
    // Empty records past the plan, so a dispatch of the capacity is safe.
    for (uint t = total_pu * p.cols_up + tid; t < p.max_up; t += tpg) {
        tiles_up[t] = uint4(0u);
    }
    for (uint t = total_pd * p.cols_down + tid; t < p.max_down; t += tpg) {
        tiles_down[t] = uint4(0u);
    }
}
