// Per-quantization matvec row routines, shared by the single-matrix
// kernels (gemv_<kind>) and the fused multi-segment kernel (gemv_multi).
//
// Each routine computes, for one simdgroup, the per-lane partial dot
// products of R consecutive weight rows starting at
// `row0` against `x`, into `sumf[0..R)`; the caller
// reduces with simd_sum and writes y. `x` is a template parameter so
// the same code runs against device memory (plain matvec) or the
// threadgroup copy the fused kernel stages after an RMSNorm; the ld*
// overloads pick the address space.

// Input-row accessor: index in floats. (A norm-fusing accessor was
// tried here and dropped; see gemv_multi.metal.)
struct DevX {
    device const float* p;
    inline float4 ld4(uint i) const { return *reinterpret_cast<device const float4*>(p + i); }
    inline float2 ld2(uint i) const { return *reinterpret_cast<device const float2*>(p + i); }
};

// Q8_0: lanes cover 8 blocks per sweep, 4 lanes (8 quants each) per block.
template <uint R, typename X>
inline void gemv_rows_q8_0(device const uchar* W, X x, uint n_out, uint blocks_per_row,
                           uint row0, uint lane, thread float* sumf)
{
    const uint il = lane & 3;
    const uint ix = lane >> 2;
    const ulong row_stride = (ulong)blocks_per_row * Q8_0_BYTES;
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint b = ix; b < blocks_per_row; b += 8) {
        const float4 x0 = x.ld4(b * Q8_0_BLOCK + il * 8);
        const float4 x1 = x.ld4(b * Q8_0_BLOCK + il * 8 + 4);
        for (uint r = 0; r < R; ++r) {
            const uint row = row0 + r;
            if (row >= n_out) {
                break;
            }
            device const uchar* blk = W + row * row_stride + b * Q8_0_BYTES;
            const float d = float(*reinterpret_cast<device const half*>(blk));
            device const packed_char4* q = reinterpret_cast<device const packed_char4*>(blk + 2 + il * 8);
            const float4 s = float4(char4(q[0])) * x0 + float4(char4(q[1])) * x1;
            sumf[r] += d * (s.x + s.y + s.z + s.w);
        }
    }
}

// Q4_K / Q5_K share the lane layout: four blocks per sweep, eight lanes
// per block, 32 elements per lane across qs chunks iq and iq+2. With S > 1
// (the split-K kernels) this simdgroup takes sweeps split, split + S, ...
// of the row and another S - 1 simdgroups the rest; S = 1 is the plain
// routine, sweep for sweep.
template <uint R, typename X, uint S = 1>
inline void gemv_rows_q4_k(device const uchar* W, X x, uint n_out, uint blocks_per_row,
                           uint row0, uint lane, thread float* sumf, uint split = 0)
{
    const uint n_rows = min(uint(R), n_out - row0);
    const uint ix = lane >> 3;
    const uint iq = (lane >> 2) & 1;
    const uint ir = lane & 3;
    const uint shift16 = 16 * iq;
    const ulong row_stride = (ulong)blocks_per_row * Q4_K_BYTES;
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint it = 4 * split; it < blocks_per_row; it += 4 * S) {
        const uint b = it + ix;
        if (b >= blocks_per_row) {
            break;
        }
        const uint xb = b * QK_K + iq * 64 + ir * 8;
        const float4 yl0 = x.ld4(xb), yl1 = x.ld4(xb + 4);
        const float4 yl2 = x.ld4(xb + 32), yl3 = x.ld4(xb + 36);
        const float4 yh0 = x.ld4(xb + 128), yh1 = x.ld4(xb + 132);
        const float4 yh2 = x.ld4(xb + 160), yh3 = x.ld4(xb + 164);
        const float sl0 = hsum(yl0) + hsum(yl1);
        const float sl1 = hsum(yl2) + hsum(yl3);
        const float sh0 = hsum(yh0) + hsum(yh1);
        const float sh1 = hsum(yh2) + hsum(yh3);
        for (uint r = 0; r < n_rows; ++r) {
            device const uchar* blk = W + (row0 + r) * row_stride + b * Q4_K_BYTES;
            const uint4 h = *reinterpret_cast<device const uint4*>(blk);
            const half2 dd = as_type<half2>(h.x);
            const float d = float(dd.x);
            const float dmin = float(dd.y);
            const uint s0 = (h.y >> shift16) & 0xFFFFu;
            const uint s2 = (h.z >> shift16) & 0xFFFFu;
            const uint s4 = (h.w >> shift16) & 0xFFFFu;
            const uint sc_lo = s0 & 0x3F3Fu;
            const uint mn_lo = s2 & 0x3F3Fu;
            const uint sc_hi = (s4 & 0x0F0Fu) | ((s0 & 0xC0C0u) >> 2);
            const uint mn_hi = ((s4 >> 4) & 0x0F0Fu) | ((s2 & 0xC0C0u) >> 2);
            const uint2 q1 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + ir * 8);
            const uint2 q2 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + 64 + ir * 8);
            const uchar4 a0 = as_type<uchar4>(q1.x), a1 = as_type<uchar4>(q1.y);
            const uchar4 c0 = as_type<uchar4>(q2.x), c1 = as_type<uchar4>(q2.y);
            const float acc_l0 = dot(float4(a0 & 0xFu), yl0) + dot(float4(a1 & 0xFu), yl1);
            const float acc_l1 = dot(float4(a0 >> 4), yl2) + dot(float4(a1 >> 4), yl3);
            const float acc_h0 = dot(float4(c0 & 0xFu), yh0) + dot(float4(c1 & 0xFu), yh1);
            const float acc_h1 = dot(float4(c0 >> 4), yh2) + dot(float4(c1 >> 4), yh3);
            const float sc = acc_l0 * float(sc_lo & 0xFFu) + acc_l1 * float(sc_lo >> 8)
                           + acc_h0 * float(sc_hi & 0xFFu) + acc_h1 * float(sc_hi >> 8);
            const float mn = sl0 * float(mn_lo & 0xFFu) + sl1 * float(mn_lo >> 8)
                           + sh0 * float(mn_hi & 0xFFu) + sh1 * float(mn_hi >> 8);
            sumf[r] += d * sc - dmin * mn;
        }
    }
}

template <uint R, typename X>
inline void gemv_rows_q5_k(device const uchar* W, X x, uint n_out, uint blocks_per_row,
                           uint row0, uint lane, thread float* sumf)
{
    const uint n_rows = min(uint(R), n_out - row0);
    const uint ix = lane >> 3;
    const uint iq = (lane >> 2) & 1;
    const uint ir = lane & 3;
    const uint shift16 = 16 * iq;
    const uint bit0 = 2 * iq;
    const ulong row_stride = (ulong)blocks_per_row * Q5_K_BYTES;
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint it = 0; it < blocks_per_row; it += 4) {
        const uint b = it + ix;
        if (b >= blocks_per_row) {
            break;
        }
        const uint xb = b * QK_K + iq * 64 + ir * 8;
        const float4 yl0 = x.ld4(xb), yl1 = x.ld4(xb + 4);
        const float4 yl2 = x.ld4(xb + 32), yl3 = x.ld4(xb + 36);
        const float4 yh0 = x.ld4(xb + 128), yh1 = x.ld4(xb + 132);
        const float4 yh2 = x.ld4(xb + 160), yh3 = x.ld4(xb + 164);
        const float sl0 = hsum(yl0) + hsum(yl1);
        const float sl1 = hsum(yl2) + hsum(yl3);
        const float sh0 = hsum(yh0) + hsum(yh1);
        const float sh1 = hsum(yh2) + hsum(yh3);
        for (uint r = 0; r < n_rows; ++r) {
            device const uchar* blk = W + (row0 + r) * row_stride + b * Q5_K_BYTES;
            const uint4 h = *reinterpret_cast<device const uint4*>(blk);
            const half2 dd = as_type<half2>(h.x);
            const float d = float(dd.x);
            const float dmin = float(dd.y);
            const uint s0 = (h.y >> shift16) & 0xFFFFu;
            const uint s2 = (h.z >> shift16) & 0xFFFFu;
            const uint s4 = (h.w >> shift16) & 0xFFFFu;
            const uint sc_lo = s0 & 0x3F3Fu;
            const uint mn_lo = s2 & 0x3F3Fu;
            const uint sc_hi = (s4 & 0x0F0Fu) | ((s0 & 0xC0C0u) >> 2);
            const uint mn_hi = ((s4 >> 4) & 0x0F0Fu) | ((s2 & 0xC0C0u) >> 2);
            const uint2 hh = *reinterpret_cast<device const uint2*>(blk + 16 + ir * 8);
            const uchar4 h0 = as_type<uchar4>(hh.x), h1 = as_type<uchar4>(hh.y);
            const uint2 q1 = *reinterpret_cast<device const uint2*>(blk + 48 + iq * 32 + ir * 8);
            const uint2 q2 = *reinterpret_cast<device const uint2*>(blk + 48 + iq * 32 + 64 + ir * 8);
            const uchar4 a0 = as_type<uchar4>(q1.x), a1 = as_type<uchar4>(q1.y);
            const uchar4 c0 = as_type<uchar4>(q2.x), c1 = as_type<uchar4>(q2.y);
            const uchar4 e00 = ((h0 >> bit0) & 1u) << 4,       e01 = ((h1 >> bit0) & 1u) << 4;
            const uchar4 e10 = ((h0 >> (bit0 + 1)) & 1u) << 4, e11 = ((h1 >> (bit0 + 1)) & 1u) << 4;
            const uchar4 e40 = ((h0 >> (bit0 + 4)) & 1u) << 4, e41 = ((h1 >> (bit0 + 4)) & 1u) << 4;
            const uchar4 e50 = ((h0 >> (bit0 + 5)) & 1u) << 4, e51 = ((h1 >> (bit0 + 5)) & 1u) << 4;
            const float acc_l0 = dot(float4((a0 & 0xFu) | e00), yl0) + dot(float4((a1 & 0xFu) | e01), yl1);
            const float acc_l1 = dot(float4((a0 >> 4) | e10), yl2) + dot(float4((a1 >> 4) | e11), yl3);
            const float acc_h0 = dot(float4((c0 & 0xFu) | e40), yh0) + dot(float4((c1 & 0xFu) | e41), yh1);
            const float acc_h1 = dot(float4((c0 >> 4) | e50), yh2) + dot(float4((c1 >> 4) | e51), yh3);
            const float sc = acc_l0 * float(sc_lo & 0xFFu) + acc_l1 * float(sc_lo >> 8)
                           + acc_h0 * float(sc_hi & 0xFFu) + acc_h1 * float(sc_hi >> 8);
            const float mn = sl0 * float(mn_lo & 0xFFu) + sl1 * float(mn_lo >> 8)
                           + sh0 * float(mn_hi & 0xFFu) + sh1 * float(mn_hi >> 8);
            sumf[r] += d * sc - dmin * mn;
        }
    }
}

// Q6_K: one block per sweep; a lane owns 2 l values × 4 runs of one half.
// S / split as for Q4_K: blocks split, split + S, ... of the row.
template <uint R, typename X, uint S = 1>
inline void gemv_rows_q6_k(device const uchar* W, X x, uint n_out, uint blocks_per_row,
                           uint row0, uint lane, thread float* sumf, uint split = 0)
{
    const uint half_sel = lane >> 4;
    const uint l0 = (lane & 15) * 2;
    const uint is = l0 >> 4;
    const ulong row_stride = (ulong)blocks_per_row * Q6_K_BYTES;
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint b = split; b < blocks_per_row; b += S) {
        const uint xb = b * QK_K + half_sel * 128 + l0;
        const float2 x0 = x.ld2(xb);
        const float2 x1 = x.ld2(xb + 32);
        const float2 x2 = x.ld2(xb + 64);
        const float2 x3 = x.ld2(xb + 96);
        for (uint r = 0; r < R; ++r) {
            const uint row = row0 + r;
            if (row >= n_out) {
                continue;
            }
            device const uchar* blk = W + row * row_stride + b * Q6_K_BYTES;
            const uint ql_a = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0);
            const uint ql_b = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0 + 32);
            const uint qh_v = *reinterpret_cast<device const ushort*>(blk + 128 + half_sel * 32 + l0);
            device const uchar* scp = blk + 192 + half_sel * 8 + is;
            const float sc1 = float(char(scp[0]));
            const float sc2 = float(char(scp[2]));
            const float sc3 = float(char(scp[4]));
            const float sc4 = float(char(scp[6]));
            const float d = f16_at(blk + 208);
            float2 q1, q2, q3, q4;
            for (uint k = 0; k < 2; ++k) {
                const uint la = (ql_a >> (8 * k)) & 0xFFu;
                const uint lb = (ql_b >> (8 * k)) & 0xFFu;
                const uint h = (qh_v >> (8 * k)) & 0xFFu;
                q1[k] = float(int((la & 0xFu) | ((h & 3u) << 4)) - 32);
                q2[k] = float(int((lb & 0xFu) | (((h >> 2) & 3u) << 4)) - 32);
                q3[k] = float(int((la >> 4) | (((h >> 4) & 3u) << 4)) - 32);
                q4[k] = float(int((lb >> 4) | (((h >> 6) & 3u) << 4)) - 32);
            }
            const float acc = sc1 * dot(q1, x0) + sc2 * dot(q2, x1) + sc3 * dot(q3, x2) + sc4 * dot(q4, x3);
            sumf[r] += d * acc;
        }
    }
}

// Q3_K: two blocks per sweep, 16 lanes per block; scales unpacked one per
// lane and gathered with simd_shuffle, so every lane must stay in the loop.
template <uint R, typename X>
inline void gemv_rows_q3_k(device const uchar* W, X x, uint n_out, uint blocks_per_row,
                           uint row0, uint lane, thread float* sumf)
{
    const uint n_rows = min(uint(R), n_out - row0);
    const uint blk_sel = lane >> 4;
    const uint outer = (lane >> 3) & 1;
    const uint l0 = (lane & 7) * 4;
    const uint hsel = l0 >> 4;
    const uint hbit = 1u << (outer * 4);           // run j of this half uses hbit << j
    const uint my_scale = lane & 15;
    const uint src_base = blk_sel * 16 + outer * 8 + hsel;
    const ulong row_stride = (ulong)blocks_per_row * Q3_K_BYTES;
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint it = 0; it < blocks_per_row; it += 2) {
        const uint b = it + blk_sel;
        const bool active = b < blocks_per_row;
        const uint bb = active ? b : it;
        const uint xb = bb * QK_K + outer * 128 + l0;
        float4 xv[4];
        for (uint j = 0; j < 4; ++j) {
            xv[j] = active ? x.ld4(xb + j * 32) : float4(0.0f);
        }
        for (uint r = 0; r < n_rows; ++r) {
            device const uchar* blk = W + (row0 + r) * row_stride + bb * Q3_K_BYTES;
            device const ushort* hp = reinterpret_cast<device const ushort*>(blk + l0);
            const uint hm = uint(hp[0]) | (uint(hp[1]) << 16);
            device const ushort* qp = reinterpret_cast<device const ushort*>(blk + 32 + outer * 32 + l0);
            const uint qv = uint(qp[0]) | (uint(qp[1]) << 16);
            device const ushort* sp = reinterpret_cast<device const ushort*>(blk + 96);
            const uint3 s = uint3(uint(sp[0]) | (uint(sp[1]) << 16),
                                  uint(sp[2]) | (uint(sp[3]) << 16),
                                  uint(sp[4]) | (uint(sp[5]) << 16));
            const float d = f16_at(blk + 108);
            const uint lo_byte = k4_byte(s, my_scale & 7);
            const uint lo = (my_scale < 8) ? (lo_byte & 0xFu) : (lo_byte >> 4);
            const uint hi = (k4_byte(s, 8 + (my_scale & 3)) >> (2 * (my_scale >> 2))) & 3u;
            const float sc_mine = float(int(lo | (hi << 4)) - 32);
            const float sc0 = simd_shuffle(sc_mine, src_base);
            const float sc1 = simd_shuffle(sc_mine, src_base + 2);
            const float sc2 = simd_shuffle(sc_mine, src_base + 4);
            const float sc3 = simd_shuffle(sc_mine, src_base + 6);
            const uchar4 qb = as_type<uchar4>(qv);
            const uchar4 hb = as_type<uchar4>(hm);
            const float4 corr0 = float4(uchar4((hb & hbit) == 0) & 1u) * 4.0f;
            const float4 corr1 = float4(uchar4((hb & (hbit << 1)) == 0) & 1u) * 4.0f;
            const float4 corr2 = float4(uchar4((hb & (hbit << 2)) == 0) & 1u) * 4.0f;
            const float4 corr3 = float4(uchar4((hb & (hbit << 3)) == 0) & 1u) * 4.0f;
            const float4 q0 = float4(qb & 3u) - corr0;
            const float4 q1 = float4((qb >> 2) & 3u) - corr1;
            const float4 q2 = float4((qb >> 4) & 3u) - corr2;
            const float4 q3 = float4(qb >> 6) - corr3;
            const float acc = sc0 * dot(q0, xv[0]) + sc1 * dot(q1, xv[1]) + sc2 * dot(q2, xv[2]) + sc3 * dot(q3, xv[3]);
            sumf[r] += d * acc;
        }
    }
}

// F32 / F16: lanes stride the row in 4-wide chunks; blocks_per_row is n_in.
template <uint R, typename X>
inline void gemv_rows_f32(device const uchar* W, X x, uint n_out, uint n_in,
                          uint row0, uint lane, thread float* sumf)
{
    const uint n_rows = min(uint(R), n_out - row0);
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint c = lane * 4; c < n_in; c += 128) {
        const float4 xx = x.ld4(c);
        for (uint r = 0; r < n_rows; ++r) {
            device const float4* w = reinterpret_cast<device const float4*>(
                W + (ulong)(row0 + r) * n_in * 4);
            sumf[r] += dot(w[c >> 2], xx);
        }
    }
}

template <uint R, typename X>
inline void gemv_rows_f16(device const uchar* W, X x, uint n_out, uint n_in,
                          uint row0, uint lane, thread float* sumf)
{
    const uint n_rows = min(uint(R), n_out - row0);
    for (uint r = 0; r < R; ++r) {
        sumf[r] = 0.0f;
    }
    for (uint c = lane * 4; c < n_in; c += 128) {
        const float4 xx = x.ld4(c);
        for (uint r = 0; r < n_rows; ++r) {
            device const half4* w = reinterpret_cast<device const half4*>(
                W + (ulong)(row0 + r) * n_in * 2);
            sumf[r] += dot(float4(w[c >> 2]), xx);
        }
    }
}

// Quantization discriminants shared with `QuantKind` in gemv.rs.
constant constexpr uint GEMV_KIND_Q8_0 = 0;
constant constexpr uint GEMV_KIND_Q4_K = 1;
constant constexpr uint GEMV_KIND_Q5_K = 2;
constant constexpr uint GEMV_KIND_Q6_K = 3;
constant constexpr uint GEMV_KIND_Q3_K = 4;
constant constexpr uint GEMV_KIND_F32 = 5;
constant constexpr uint GEMV_KIND_F16 = 6;


// The single-matrix kernels: expert prologue, row routine, reduce, write.
// Instantiated per quantization and per rows-per-simdgroup R: at decode
// shapes a threadgroup's fixed cost is paid per 4·R rows, so wide
// matrices want R = 8 (more weight loads in flight per x load) while
// narrow ones (K/V, routers) want R = 1 or 2 so enough threadgroups
// exist to fill the GPU. `gemv.rs` picks R from n_out.
#define GEMV_KERNEL(NAME, ROWS, R)                                                             \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  x [[buffer(1)]],                                                      \
    device float*        y [[buffer(2)]],                                                      \
    constant GemvParams& p [[buffer(3)]],                                                      \
    device const uint*   sel [[buffer(4)]],                                                    \
    uint2 tg2 [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    GEMV_EXPERT_PROLOGUE()                                                                     \
    const uint row0 = (tg * GEMV_SG_PER_TG + sg) * R;                                          \
    if (row0 >= p.n_out) {                                                                     \
        return;                                                                                \
    }                                                                                          \
    float sumf[R];                                                                             \
    const DevX xa = { x };                                                                     \
    ROWS<R>(W, xa, p.n_out, p.blocks_per_row, row0, lane, sumf);                               \
    for (uint r = 0; r < R; ++r) {                                                             \
        const float total = simd_sum(sumf[r]);                                                 \
        const uint row = row0 + r;                                                             \
        if (lane == 0 && row < p.n_out) {                                                      \
            y[row] = total;                                                                    \
        }                                                                                      \
    }                                                                                          \
}

#define GEMV_KERNELS_FOR(R)                                                                    \
GEMV_KERNEL(gemv_q8_0_r##R, gemv_rows_q8_0, R)                                                 \
GEMV_KERNEL(gemv_q4_k_r##R, gemv_rows_q4_k, R)                                                 \
GEMV_KERNEL(gemv_q5_k_r##R, gemv_rows_q5_k, R)                                                 \
GEMV_KERNEL(gemv_q6_k_r##R, gemv_rows_q6_k, R)                                                 \
GEMV_KERNEL(gemv_q3_k_r##R, gemv_rows_q3_k, R)                                                 \
GEMV_KERNEL(gemv_f32_r##R, gemv_rows_f32, R)                                                   \
GEMV_KERNEL(gemv_f16_r##R, gemv_rows_f16, R)

GEMV_KERNELS_FOR(1)
GEMV_KERNELS_FOR(2)
GEMV_KERNELS_FOR(4)
GEMV_KERNELS_FOR(8)

// Split-K matvec for narrow, deep matrices (Gemma 4's o and down
// projections: 5376 rows of 8192-21504 inputs). The plain kernel gives
// each simdgroup R whole rows, so a threadgroup covers 4R rows and a
// narrow matrix needs small R to make enough threadgroups — and small R
// reloads x for every R rows. Here the threadgroup's four simdgroups
// share R rows and split the row's blocks four ways; the partial sums
// meet in threadgroup memory. A threadgroup covers R rows, so R can stay
// large (x loaded once per R rows) with as many threadgroups as the
// plain kernel at R / 4.
#define GEMV_SPLIT_KERNEL(NAME, ROWS, R)                                                       \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  x [[buffer(1)]],                                                      \
    device float*        y [[buffer(2)]],                                                      \
    constant GemvParams& p [[buffer(3)]],                                                      \
    device const uint*   sel [[buffer(4)]],                                                    \
    uint2 tg2 [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    threadgroup float part[GEMV_SG_PER_TG * R];                                                \
    GEMV_EXPERT_PROLOGUE()                                                                     \
    const uint row0 = tg * R;                                                                  \
    if (row0 >= p.n_out) {                                                                     \
        return;     /* the whole threadgroup: row0 is uniform */                               \
    }                                                                                          \
    float sumf[R];                                                                             \
    const DevX xa = { x };                                                                     \
    ROWS<R, DevX, GEMV_SG_PER_TG>(W, xa, p.n_out, p.blocks_per_row, row0, lane, sumf, sg);     \
    for (uint r = 0; r < R; ++r) {                                                             \
        const float v = simd_sum(sumf[r]);                                                     \
        if (lane == 0) {                                                                       \
            part[sg * R + r] = v;                                                              \
        }                                                                                      \
    }                                                                                          \
    threadgroup_barrier(mem_flags::mem_threadgroup);                                           \
    if (sg == 0 && lane < R && row0 + lane < p.n_out) {                                        \
        float total = 0.0f;                                                                    \
        for (uint s = 0; s < GEMV_SG_PER_TG; ++s) {                                            \
            total += part[s * R + lane];                                                       \
        }                                                                                      \
        y[row0 + lane] = total;                                                                \
    }                                                                                          \
}

GEMV_SPLIT_KERNEL(gemv_q4_k_s4_r2, gemv_rows_q4_k, 2)
GEMV_SPLIT_KERNEL(gemv_q4_k_s4_r4, gemv_rows_q4_k, 4)
GEMV_SPLIT_KERNEL(gemv_q4_k_s4_r8, gemv_rows_q4_k, 8)
GEMV_SPLIT_KERNEL(gemv_q6_k_s4_r2, gemv_rows_q6_k, 2)
GEMV_SPLIT_KERNEL(gemv_q6_k_s4_r4, gemv_rows_q6_k, 4)
GEMV_SPLIT_KERNEL(gemv_q6_k_s4_r8, gemv_rows_q6_k, 8)

// Multi-right-hand-side matvec for a decode step over a few sessions
// (2..=8 rows of x): the weights stream once and each block is dotted
// against all M input rows, so the step costs about what one row costs
// (decode is weight-bandwidth bound) instead of the fragment GEMM's
// dequantize-and-multiply. Same lane layouts as gemv_rows_q4_k /
// gemv_rows_q6_k at S = 1; x row j is at x + j * p.x_stride, y row j at
// y + j * p.y_stride. sumf[r * M + j] is lane-partial for weight row r,
// input row j.
template <uint R, uint M>
inline void gemv_mrhs_q4_k(device const uchar* W, device const float* x, uint x_stride,
                           uint n_out, uint blocks_per_row, uint row0, uint lane,
                           thread float* sumf)
{
    const uint n_rows = min(uint(R), n_out - row0);
    const uint ix = lane >> 3;
    const uint iq = (lane >> 2) & 1;
    const uint ir = lane & 3;
    const uint shift16 = 16 * iq;
    const ulong row_stride = (ulong)blocks_per_row * Q4_K_BYTES;
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < R * M; ++i) {
        sumf[i] = 0.0f;
    }
    for (uint it = 0; it < blocks_per_row; it += 4) {
        const uint b = it + ix;
        if (b >= blocks_per_row) {
            break;
        }
        const uint xb = b * QK_K + iq * 64 + ir * 8;
        // The block's weights for R rows, unpacked once; each input row
        // then costs loads and dots only.
        float4 wq[R][8];
        float4 sk[R];  // scales: (k0, k1, k2, k3)
        float4 sm[R];  // mins: (m0, m1, m2, m3)
        float2 dd[R];
        _Pragma("clang loop unroll(full)")
        for (uint r = 0; r < R; ++r) {
            // A row past n_out reads the last valid row; its sums are never written.
            const uint rr = min(r, n_rows - 1);
            device const uchar* blk = W + (row0 + rr) * row_stride + b * Q4_K_BYTES;
            const uint4 h = *reinterpret_cast<device const uint4*>(blk);
            const half2 hd = as_type<half2>(h.x);
            dd[r] = float2(float(hd.x), float(hd.y));
            const uint s0 = (h.y >> shift16) & 0xFFFFu;
            const uint s2 = (h.z >> shift16) & 0xFFFFu;
            const uint s4 = (h.w >> shift16) & 0xFFFFu;
            const uint sc_lo = s0 & 0x3F3Fu;
            const uint mn_lo = s2 & 0x3F3Fu;
            const uint sc_hi = (s4 & 0x0F0Fu) | ((s0 & 0xC0C0u) >> 2);
            const uint mn_hi = ((s4 >> 4) & 0x0F0Fu) | ((s2 & 0xC0C0u) >> 2);
            sk[r] = float4(float(sc_lo & 0xFFu), float(sc_lo >> 8), float(sc_hi & 0xFFu), float(sc_hi >> 8));
            sm[r] = float4(float(mn_lo & 0xFFu), float(mn_lo >> 8), float(mn_hi & 0xFFu), float(mn_hi >> 8));
            const uint2 q1 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + ir * 8);
            const uint2 q2 = *reinterpret_cast<device const uint2*>(blk + 16 + iq * 32 + 64 + ir * 8);
            const uchar4 a0 = as_type<uchar4>(q1.x), a1 = as_type<uchar4>(q1.y);
            const uchar4 c0 = as_type<uchar4>(q2.x), c1 = as_type<uchar4>(q2.y);
            wq[r][0] = float4(a0 & 0xFu); wq[r][1] = float4(a1 & 0xFu);
            wq[r][2] = float4(a0 >> 4);   wq[r][3] = float4(a1 >> 4);
            wq[r][4] = float4(c0 & 0xFu); wq[r][5] = float4(c1 & 0xFu);
            wq[r][6] = float4(c0 >> 4);   wq[r][7] = float4(c1 >> 4);
        }
        _Pragma("clang loop unroll(disable)")
        for (uint j = 0; j < M; ++j) {
            device const float* xr = x + (ulong)j * x_stride + xb;
            const float4 yl0 = *reinterpret_cast<device const float4*>(xr);
            const float4 yl1 = *reinterpret_cast<device const float4*>(xr + 4);
            const float4 yl2 = *reinterpret_cast<device const float4*>(xr + 32);
            const float4 yl3 = *reinterpret_cast<device const float4*>(xr + 36);
            const float4 yh0 = *reinterpret_cast<device const float4*>(xr + 128);
            const float4 yh1 = *reinterpret_cast<device const float4*>(xr + 132);
            const float4 yh2 = *reinterpret_cast<device const float4*>(xr + 160);
            const float4 yh3 = *reinterpret_cast<device const float4*>(xr + 164);
            const float4 ys = float4(hsum(yl0) + hsum(yl1), hsum(yl2) + hsum(yl3),
                                     hsum(yh0) + hsum(yh1), hsum(yh2) + hsum(yh3));
            _Pragma("clang loop unroll(full)")
            for (uint r = 0; r < R; ++r) {
                const float4 acc = float4(dot(wq[r][0], yl0) + dot(wq[r][1], yl1),
                                          dot(wq[r][2], yl2) + dot(wq[r][3], yl3),
                                          dot(wq[r][4], yh0) + dot(wq[r][5], yh1),
                                          dot(wq[r][6], yh2) + dot(wq[r][7], yh3));
                sumf[r * M + j] += dd[r].x * dot(acc, sk[r]) - dd[r].y * dot(ys, sm[r]);
            }
        }
    }
}
template <uint R, uint M>
inline void gemv_mrhs_q6_k(device const uchar* W, device const float* x, uint x_stride,
                           uint n_out, uint blocks_per_row, uint row0, uint lane,
                           thread float* sumf)
{
    const uint half_sel = lane >> 4;
    const uint l0 = (lane & 15) * 2;
    const uint is = l0 >> 4;
    const ulong row_stride = (ulong)blocks_per_row * Q6_K_BYTES;
    _Pragma("clang loop unroll(full)")
    for (uint i = 0; i < R * M; ++i) {
        sumf[i] = 0.0f;
    }
    for (uint b = 0; b < blocks_per_row; ++b) {
        const uint xb = b * QK_K + half_sel * 128 + l0;
        for (uint r = 0; r < R; ++r) {
            const uint row = row0 + r;
            if (row >= n_out) {
                continue;
            }
            device const uchar* blk = W + row * row_stride + b * Q6_K_BYTES;
            const uint ql_a = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0);
            const uint ql_b = *reinterpret_cast<device const ushort*>(blk + half_sel * 64 + l0 + 32);
            const uint qh_v = *reinterpret_cast<device const ushort*>(blk + 128 + half_sel * 32 + l0);
            device const uchar* scp = blk + 192 + half_sel * 8 + is;
            const float sc1 = float(char(scp[0]));
            const float sc2 = float(char(scp[2]));
            const float sc3 = float(char(scp[4]));
            const float sc4 = float(char(scp[6]));
            const float d = f16_at(blk + 208);
            float2 q1, q2, q3, q4;
            for (uint k = 0; k < 2; ++k) {
                const uint la = (ql_a >> (8 * k)) & 0xFFu;
                const uint lb = (ql_b >> (8 * k)) & 0xFFu;
                const uint h = (qh_v >> (8 * k)) & 0xFFu;
                q1[k] = float(int((la & 0xFu) | ((h & 3u) << 4)) - 32);
                q2[k] = float(int((lb & 0xFu) | (((h >> 2) & 3u) << 4)) - 32);
                q3[k] = float(int((la >> 4) | (((h >> 4) & 3u) << 4)) - 32);
                q4[k] = float(int((lb >> 4) | (((h >> 6) & 3u) << 4)) - 32);
            }
            _Pragma("clang loop unroll(full)")
            for (uint j = 0; j < M; ++j) {
                device const float* xr = x + (ulong)j * x_stride + xb;
                const float2 x0 = *reinterpret_cast<device const float2*>(xr);
                const float2 x1 = *reinterpret_cast<device const float2*>(xr + 32);
                const float2 x2 = *reinterpret_cast<device const float2*>(xr + 64);
                const float2 x3 = *reinterpret_cast<device const float2*>(xr + 96);
                const float acc = sc1 * dot(q1, x0) + sc2 * dot(q2, x1) + sc3 * dot(q3, x2) + sc4 * dot(q4, x3);
                sumf[r * M + j] += d * acc;
            }
        }
    }
}

#define GEMV_MRHS_KERNEL(NAME, ROWS, R, M)                                                     \
kernel void NAME(                                                                              \
    device const uchar*  W [[buffer(0)]],                                                      \
    device const float*  x [[buffer(1)]],                                                      \
    device float*        y [[buffer(2)]],                                                      \
    constant GemvParams& p [[buffer(3)]],                                                      \
    uint tg   [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]])                                                   \
{                                                                                              \
    const uint row0 = (tg * GEMV_SG_PER_TG + sg) * R;                                          \
    if (row0 >= p.n_out) {                                                                     \
        return;                                                                                \
    }                                                                                          \
    float sumf[R * M];                                                                         \
    ROWS<R, M>(W, x, p.x_stride, p.n_out, p.blocks_per_row, row0, lane, sumf);                 \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint i = 0; i < R * M; ++i) {                                                         \
        const float total = simd_sum(sumf[i]);                                                 \
        const uint r = i / M, j = i % M;                                                       \
        if (lane == 0 && row0 + r < p.n_out) {                                                 \
            y[(ulong)j * p.y_stride + row0 + r] = total;                                       \
        }                                                                                      \
    }                                                                                          \
}

// Q4_K keeps R <= 2: at R = 4 the unpacked weights (R x 8 float4) and the
// per-row inputs no longer fit the register file and the kernel runs
// 5-10x slower.
#define GEMV_MRHS_Q4_K_FOR_R(R)                                                                \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs2_r##R, gemv_mrhs_q4_k, R, 2)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs3_r##R, gemv_mrhs_q4_k, R, 3)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs4_r##R, gemv_mrhs_q4_k, R, 4)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs5_r##R, gemv_mrhs_q4_k, R, 5)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs6_r##R, gemv_mrhs_q4_k, R, 6)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs7_r##R, gemv_mrhs_q4_k, R, 7)                                   \
GEMV_MRHS_KERNEL(gemv_q4_k_mrhs8_r##R, gemv_mrhs_q4_k, R, 8)

#define GEMV_MRHS_Q6_K_FOR_R(R)                                                                \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs2_r##R, gemv_mrhs_q6_k, R, 2)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs3_r##R, gemv_mrhs_q6_k, R, 3)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs4_r##R, gemv_mrhs_q6_k, R, 4)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs5_r##R, gemv_mrhs_q6_k, R, 5)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs6_r##R, gemv_mrhs_q6_k, R, 6)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs7_r##R, gemv_mrhs_q6_k, R, 7)                                   \
GEMV_MRHS_KERNEL(gemv_q6_k_mrhs8_r##R, gemv_mrhs_q6_k, R, 8)

GEMV_MRHS_Q4_K_FOR_R(1)
GEMV_MRHS_Q4_K_FOR_R(2)
GEMV_MRHS_Q6_K_FOR_R(1)
GEMV_MRHS_Q6_K_FOR_R(2)
GEMV_MRHS_Q6_K_FOR_R(4)
