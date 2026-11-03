// Small per-element and per-row kernels for the decode forward pass. Each
// mirrors a function in `aalpaca_tensor::ops`; the CPU version is the
// oracle in the tests.

struct RmsNormParams {
    uint n;
    float eps;
};

// out[r][i] = x[r][i] * rsqrt(mean(x[r]^2) + eps) * w[i]. One threadgroup
// per row; threads stride over the row for the sum of squares, reduce
// through simd_sum + threadgroup memory, then scale. Rows are a few
// thousand wide, so one threadgroup per row is enough.
kernel void rmsnorm_f32(
    device const float*     x   [[buffer(0)]],
    device const float*     w   [[buffer(1)]],
    device float*           out [[buffer(2)]],
    constant RmsNormParams& p   [[buffer(3)]],
    uint row  [[threadgroup_position_in_grid]],
    uint tid  [[thread_position_in_threadgroup]],
    uint tpg  [[threads_per_threadgroup]],
    uint sg   [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup float partial[32];
    device const float* xr = x + (ulong)row * p.n;
    device float* outr = out + (ulong)row * p.n;
    float ss = 0.0f;
    for (uint i = tid; i < p.n; i += tpg) {
        const float v = xr[i];
        ss += v * v;
    }
    ss = simd_sum(ss);
    if (lane == 0) {
        partial[sg] = ss;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    const uint n_sg = (tpg + 31) / 32;
    float total = 0.0f;
    for (uint i = 0; i < n_sg; ++i) {
        total += partial[i];
    }
    const float inv = rsqrt(total / float(p.n) + p.eps);
    for (uint i = tid; i < p.n; i += tpg) {
        outr[i] = xr[i] * inv * w[i];
    }
}

struct RopeParams {
    uint n_heads;
    uint head_dim;
    uint rope_dim;      // rotate the first rope_dim of each head; pairs = rope_dim / 2
    uint pos0;          // position of row 0; row r is at pos0 + r
    uint neox;          // 0: interleaved pairs (2k, 2k+1); 1: NeoX pairs (k, k + rope_dim/2)
};

// In-place rotation of adjacent pairs (the interleaved Llama variant):
// (a, b) -> (a c - b s, a s + b c) with (c, s) read from a table built on
// the CPU with the exact f32 expressions `ops::rope_inplace` uses, so the
// GPU never evaluates sin/cos itself. Grid is (head × pair, row); rows
// are `n_heads * head_dim` apart, which is also a KV-cache row when the
// K rows are rotated in place.
kernel void rope_f32(
    device float*        x     [[buffer(0)]],
    device const float2* table [[buffer(1)]],
    constant RopeParams& p     [[buffer(2)]],
    uint2 gid [[thread_position_in_grid]])
{
    const uint half_dim = p.rope_dim / 2;
    const uint n = p.n_heads * half_dim;
    if (gid.x >= n) {
        return;
    }
    const uint h = gid.x / half_dim;
    const uint k = gid.x % half_dim;
    const uint row = gid.y;
    const float2 cs = table[(p.pos0 + row) * half_dim + k];
    device float* xr = x + (ulong)row * p.n_heads * p.head_dim;
    const uint i0 = p.neox ? h * p.head_dim + k : h * p.head_dim + 2 * k;
    const uint i1 = p.neox ? i0 + half_dim : i0 + 1;
    const float a = xr[i0];
    const float b = xr[i1];
    xr[i0] = a * cs.x - b * cs.y;
    xr[i1] = a * cs.y + b * cs.x;
}

struct ActMulParams {
    uint n;
    uint act;           // 0 = SiLU, 1 = GELU (tanh approximation), 2 = GELU quick
};

// gate[i] = act(gate[i]) * up[i]
kernel void act_mul_f32(
    device float*          gate [[buffer(0)]],
    device const float*    up   [[buffer(1)]],
    constant ActMulParams& p    [[buffer(2)]],
    uint gid [[thread_position_in_grid]])
{
    if (gid >= p.n) {
        return;
    }
    const float v = gate[gid];
    float a;
    if (p.act == 0) {
        a = v / (1.0f + exp(-v));
    } else if (p.act == 2) {
        a = v * (1.0f / (1.0f + exp(-1.702f * v)));
    } else {
        const float c = clamp(v, -10.0f, 10.0f); // v^3 overflows first; tanh is saturated by then
        const float inner = 0.79788456f * (c + 0.044715f * c * c * c);
        a = 0.5f * v * (1.0f + tanh(inner));
    }
    gate[gid] = a * up[gid];
}

struct ElemParams {
    uint n;
    float scalar;
};

// x[i] += y[i]
kernel void add_f32(
    device float*        x [[buffer(0)]],
    device const float*  y [[buffer(1)]],
    constant ElemParams& p [[buffer(2)]],
    uint gid [[thread_position_in_grid]])
{
    if (gid < p.n) {
        x[gid] += y[gid];
    }
}

// x[i] *= s (Gemma 4's per-layer output scalar on the residual stream)
kernel void scale_f32(
    device float*        x [[buffer(0)]],
    constant ElemParams& p [[buffer(1)]],
    uint gid [[thread_position_in_grid]])
{
    if (gid < p.n) {
        x[gid] *= p.scalar;
    }
}

struct ResidualNormParams {
    uint n;
    float eps;
    float scale;        // multiplies the residual stream after the add
    uint norm_y;        // 1: y is RMS-normalised with wy before the add
    uint norm_next;     // 1: xn = RMSNorm(x) with wn after the update
};

// Sum of squares over a row, reduced across the threadgroup exactly as
// rmsnorm_f32 reduces it (same strided split, simd_sum, then the
// simdgroup partials in order), so the scale it yields is that kernel's.
inline float row_sumsq(device const float* xr, uint n, uint tid, uint tpg, uint sg,
                       uint lane, threadgroup float* partial)
{
    float ss = 0.0f;
    for (uint i = tid; i < n; i += tpg) {
        const float v = xr[i];
        ss += v * v;
    }
    ss = simd_sum(ss);
    if (lane == 0) {
        partial[sg] = ss;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    const uint n_sg = (tpg + 31) / 32;
    float total = 0.0f;
    for (uint i = 0; i < n_sg; ++i) {
        total += partial[i];
    }
    return total;
}

// The decode residual step of a layer with post-norms (Gemma 2/4), in one
// dispatch per row:
//   t  = norm_y ? y * rsqrt(mean(y^2) + eps) * wy : y
//   x  = (x + t) * scale
//   xn = x * rsqrt(mean(x^2) + eps) * wn            (when norm_next)
// replacing a norm, an add, a scale and the next norm (four dispatches).
// Each thread updates the elements it later normalises, so the second
// pass reads only its own writes.
kernel void residual_norm_f32(
    device float*               x   [[buffer(0)]],
    device const float*         y   [[buffer(1)]],
    device const float*         wy  [[buffer(2)]],
    device const float*         wn  [[buffer(3)]],
    device float*               xn  [[buffer(4)]],
    constant ResidualNormParams& p  [[buffer(5)]],
    uint row  [[threadgroup_position_in_grid]],
    uint tid  [[thread_position_in_threadgroup]],
    uint tpg  [[threads_per_threadgroup]],
    uint sg   [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup float partial[32];
    device float* xr = x + (ulong)row * p.n;
    device const float* yr = y + (ulong)row * p.n;
    float inv_y = 1.0f;
    if (p.norm_y != 0) {
        inv_y = rsqrt(row_sumsq(yr, p.n, tid, tpg, sg, lane, partial) / float(p.n) + p.eps);
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    for (uint i = tid; i < p.n; i += tpg) {
        // The unfused kernels' order: normalise y, add, then scale.
        const float t = (p.norm_y != 0) ? yr[i] * inv_y * wy[i] : yr[i];
        const float s = xr[i] + t;
        xr[i] = (p.scale == 1.0f) ? s : s * p.scale;
    }
    if (p.norm_next == 0) {
        return;
    }
    const float inv = rsqrt(row_sumsq(xr, p.n, tid, tpg, sg, lane, partial) / float(p.n) + p.eps);
    device float* xnr = xn + (ulong)row * p.n;
    for (uint i = tid; i < p.n; i += tpg) {
        xnr[i] = xr[i] * inv * wn[i];
    }
}

// x[i] = cap * tanh(x[i] / cap)
kernel void softcap_f32(
    device float*        x [[buffer(0)]],
    constant ElemParams& p [[buffer(1)]],
    uint gid [[thread_position_in_grid]])
{
    if (gid < p.n) {
        x[gid] = p.scalar * tanh(x[gid] / p.scalar);
    }
}

struct QkRopeParams {
    uint n_heads;       // query heads (rows of q)
    uint n_kv_heads;    // key heads (rows of k)
    uint head_dim;
    uint rope_dim;
    uint pos;           // position of this token
    uint neox;
    uint has_norm;      // 1: per-head RMSNorm before the rotation (Qwen 3)
    float eps;
    uint v_mode;        // Gemma 4's unweighted V norm: 0 none, 1 on the V
                        // row in place, 2 V = the K row before its norm
};

// Decode-time fusion of the per-head QK RMSNorm and RoPE for one token:
// one threadgroup per head — heads 0..n_heads are q's, the next
// n_kv_heads k's — normalises the head in place (when has_norm) and
// rotates it. Replaces two norm dispatches and two rope dispatches per
// layer. Gemma 4's unweighted V norm rides along: with v_mode 1 a third
// set of n_kv_heads threadgroups normalises the V row's heads in place;
// with v_mode 2 (a layer whose V is its raw K) each K threadgroup writes
// its head, scaled by the norm it computes anyway but without the
// weight, to V before normalising K.
kernel void qk_norm_rope_f32(
    device float*        q      [[buffer(0)]],
    device float*        k      [[buffer(1)]],
    device const float*  qw     [[buffer(2)]],
    device const float*  kw     [[buffer(3)]],
    device const float2* table  [[buffer(4)]],
    constant QkRopeParams& p    [[buffer(5)]],
    device float*        v      [[buffer(6)]],
    uint tg   [[threadgroup_position_in_grid]],
    uint tid  [[thread_position_in_threadgroup]],
    uint tpg  [[threads_per_threadgroup]],
    uint sg   [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup float partial[32];
    if (tg >= p.n_heads + p.n_kv_heads) {
        // v_mode 1: an unweighted RMSNorm of one V head, in place.
        device float* row = v + (ulong)(tg - p.n_heads - p.n_kv_heads) * p.head_dim;
        float ss = 0.0f;
        for (uint i = tid; i < p.head_dim; i += tpg) {
            const float x = row[i];
            ss += x * x;
        }
        ss = simd_sum(ss);
        if (lane == 0) {
            partial[sg] = ss;
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
        const uint n_sg = (tpg + 31) / 32;
        float total = 0.0f;
        for (uint i = 0; i < n_sg; ++i) {
            total += partial[i];
        }
        const float inv = rsqrt(total / float(p.head_dim) + p.eps);
        for (uint i = tid; i < p.head_dim; i += tpg) {
            row[i] = row[i] * inv;
        }
        return;
    }
    const bool is_q = tg < p.n_heads;
    const uint h = is_q ? tg : tg - p.n_heads;
    device float* row = (is_q ? q : k) + (ulong)h * p.head_dim;
    device const float* w = is_q ? qw : kw;
    if (p.has_norm != 0) {
        float ss = 0.0f;
        for (uint i = tid; i < p.head_dim; i += tpg) {
            const float v = row[i];
            ss += v * v;
        }
        ss = simd_sum(ss);
        if (lane == 0) {
            partial[sg] = ss;
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
        const uint n_sg = (tpg + 31) / 32;
        float total = 0.0f;
        for (uint i = 0; i < n_sg; ++i) {
            total += partial[i];
        }
        const float inv = rsqrt(total / float(p.head_dim) + p.eps);
        if (!is_q && p.v_mode == 2) {
            device float* vrow = v + (ulong)h * p.head_dim;
            for (uint i = tid; i < p.head_dim; i += tpg) {
                vrow[i] = row[i] * inv;
            }
        }
        for (uint i = tid; i < p.head_dim; i += tpg) {
            row[i] = row[i] * inv * w[i];
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    const uint half_dim = p.rope_dim / 2;
    for (uint kk = tid; kk < half_dim; kk += tpg) {
        const float2 cs = table[p.pos * half_dim + kk];
        const uint i0 = p.neox ? kk : 2 * kk;
        const uint i1 = p.neox ? kk + half_dim : i0 + 1;
        const float a = row[i0];
        const float b = row[i1];
        row[i0] = a * cs.x - b * cs.y;
        row[i1] = a * cs.y + b * cs.x;
    }
}

struct LayerNormParams {
    uint n;
    float eps;
    uint has_res;
};

// In-place post-LayerNorm with bias, the BERT-family residual step:
// x[r] = (x[r] + res[r] - mean) / sqrt(var + eps) * w + b. `res` is
// ignored when has_res == 0 (bind any buffer). One threadgroup per row;
// two reductions (mean, then variance about it) through simd_sum and
// threadgroup memory, then the affine map.
kernel void layernorm_f32(
    device float*           x   [[buffer(0)]],
    device const float*     res [[buffer(1)]],
    device const float*     w   [[buffer(2)]],
    device const float*     b   [[buffer(3)]],
    constant LayerNormParams& p [[buffer(4)]],
    uint row  [[threadgroup_position_in_grid]],
    uint tid  [[thread_position_in_threadgroup]],
    uint tpg  [[threads_per_threadgroup]],
    uint sg   [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]])
{
    threadgroup float partial[32];
    device float* xr = x + (ulong)row * p.n;
    device const float* rr = res + (ulong)row * p.n;
    const uint n_sg = (tpg + 31) / 32;

    float s = 0.0f;
    for (uint i = tid; i < p.n; i += tpg) {
        const float v = xr[i] + (p.has_res ? rr[i] : 0.0f);
        xr[i] = v;
        s += v;
    }
    s = simd_sum(s);
    if (lane == 0) {
        partial[sg] = s;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    float total = 0.0f;
    for (uint i = 0; i < n_sg; ++i) {
        total += partial[i];
    }
    const float mean = total / float(p.n);
    threadgroup_barrier(mem_flags::mem_threadgroup);

    float ss = 0.0f;
    for (uint i = tid; i < p.n; i += tpg) {
        const float d = xr[i] - mean;
        ss += d * d;
    }
    ss = simd_sum(ss);
    if (lane == 0) {
        partial[sg] = ss;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    float var = 0.0f;
    for (uint i = 0; i < n_sg; ++i) {
        var += partial[i];
    }
    const float inv = rsqrt(var / float(p.n) + p.eps);
    for (uint i = tid; i < p.n; i += tpg) {
        xr[i] = (xr[i] - mean) * inv * w[i] + b[i];
    }
}

struct GatherBiasParams {
    uint n;
    uint rows;
    uint has_bias;
};

// dst[r][i] = float(src[idx[r]][i]) + bias[i]: the token-embedding lookup
// straight from an f16 table, with the BERT token-type row folded in.
kernel void gather_rows_f16(
    device const half*      src  [[buffer(0)]],
    device const uint*      idx  [[buffer(1)]],
    device const float*     bias [[buffer(2)]],
    device float*           dst  [[buffer(3)]],
    constant GatherBiasParams& p [[buffer(4)]],
    uint2 gid [[thread_position_in_grid]])
{
    const uint i = gid.x;
    const uint r = gid.y;
    if (i >= p.n || r >= p.rows) {
        return;
    }
    dst[(ulong)r * p.n + i] = float(src[(ulong)idx[r] * p.n + i]) + (p.has_bias ? bias[i] : 0.0f);
}
