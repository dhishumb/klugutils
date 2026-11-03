// The fragment GEMM (gemm_frag.metal) specialised to m <= 8, with the
// two changes the floor measurements of docs/plans/four-row-decode.md
// found: a k split and more row blocks per simdgroup.
//
// The math and operand layout are the fragment GEMM's exactly (the same
// RawQ4K / RawQ6K dequant-light operands, the same transposed x), so the
// results agree with it up to float summation order; what differs is how
// the work is spread over the GPU:
//
//   RB  row blocks (of 8 rows) per simdgroup: the x fragments are loaded
//       once per sub-block and multiplied into RB accumulators.
//   KS  simdgroups that split k for one group of 8*RB rows (a threadgroup
//       is four simdgroups: 4/KS row groups of KS slices). The slices'
//       accumulators are summed once at the end, per lane, through
//       threadgroup memory (a plain store and load of the lane's own two
//       elements; the matrices themselves are only touched through
//       thread_elements()). One simdgroup per 8 rows over all of k was a
//       long dependent chain on narrow matrices and half the GPU idle.
//   EPI 0: Y = W x;  1: Y += W x (the residual add folded in).
//
// `gemmf8_<kind>_loads_rb<RB>` are the weight loads of the fragment
// GEMM's access pattern and nothing else (no x, no dequant, no MMA): the
// bandwidth floor of that pattern, benched by tests/gemm_frag8.rs.

#define F8_COMMON(RB, KS)                                                                      \
    constexpr uint RG = 4 / KS;                                                                \
    constexpr uint SCR = (KS > 1) ? ((KS - 1) * RG * RB * 64) : 1;                             \
    threadgroup float scr[SCR];                                                                \
    const uint rg = sg / KS;                                                                   \
    const uint ks = sg % KS;                                                                   \
    const uint r0 = tg.x * RG * 8 * RB + rg * 8 * RB;                                          \
    const bool active = r0 < p.n_out;                                                          \
    const uint m0 = 0;                                                                         \
    const uint m_lim = p.m;                                                                    \
    device const float* S0 = reinterpret_cast<device const float*>(XT + (ulong)p.n_in * p.xt_stride); \
    const uint e_row = ((lane >> 4) << 2) + ((lane & 7) >> 1);                                 \
    const uint e_col = ((lane >> 3) & 1) * 4 + (lane & 1) * 2;                                 \
    const uint q4 = 2 * e_col;                                                                 \
    const uint nblk = p.n_in / 256;                                                            \
    const uint b0 = ks * nblk / KS;                                                            \
    const uint b1 = (ks + 1) * nblk / KS;                                                      \
    simdgroup_float8x8 acc[RB];                                                                \
    _Pragma("clang loop unroll(full)")                                                         \
    for (uint rb = 0; rb < RB; ++rb) {                                                         \
        acc[rb] = simdgroup_float8x8(0.0f);                                                    \
    }

// Combine the k slices and store (one column block). Slice 0 owns the
// output. Every simdgroup reaches the barrier (rows past n_out are
// clamped and masked, never an early return).
#define F8_FINISH(RB, KS, EPI)                                                                 \
    if (KS > 1) {                                                                              \
        if (ks > 0) {                                                                          \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint rb = 0; rb < RB; ++rb) {                                                 \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    scr[((((ks - 1) * RG + rg) * RB + rb) * 32 + lane) * 2 + h] =              \
                        acc[rb].thread_elements()[h];                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
        threadgroup_barrier(mem_flags::mem_threadgroup);                                       \
        if (ks == 0) {                                                                         \
            _Pragma("clang loop unroll(full)")                                                 \
            for (uint s = 1; s < KS; ++s) {                                                    \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint rb = 0; rb < RB; ++rb) {                                             \
                    _Pragma("clang loop unroll(full)")                                         \
                    for (uint h = 0; h < 2; ++h) {                                             \
                        acc[rb].thread_elements()[h] +=                                        \
                            scr[((((s - 1) * RG + rg) * RB + rb) * 32 + lane) * 2 + h];        \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }                                                                                          \
    if (active && ks == 0) {                                                                   \
        _Pragma("clang loop unroll(full)")                                                     \
        for (uint rb = 0; rb < RB; ++rb) {                                                     \
            const uint n = r0 + rb * 8 + e_row;                                                \
            if (n < p.n_out) {                                                                 \
                _Pragma("clang loop unroll(full)")                                             \
                for (uint h = 0; h < 2; ++h) {                                                 \
                    const uint mm = e_col + h;                                                 \
                    if (mm < m_lim) {                                                          \
                        device float* yp = Y + (ulong)mm * p.y_stride + n;                     \
                        if (EPI == 1) {                                                        \
                            *yp += acc[rb].thread_elements()[h];                               \
                        } else {                                                               \
                            *yp = acc[rb].thread_elements()[h];                                \
                        }                                                                      \
                    }                                                                          \
                }                                                                              \
            }                                                                                  \
        }                                                                                      \
    }

// Loads-only epilogue: the folded words as the "result" so nothing is dead.
#define F8_SINK(SINK)                                                                          \
    if (active) {                                                                              \
        const uint n = min(r0 + e_row, p.n_out - 1);                                           \
        Y[n] = float(SINK[0] ^ SINK[1] ^ SINK[2] ^ SINK[3]);                                   \
    }

#define F8_ARGS                                                                                \
    device const uchar*  W  [[buffer(0)]],                                                     \
    device const half*   XT [[buffer(1)]],                                                     \
    device float*        Y  [[buffer(2)]],                                                     \
    constant GemmFragParams& p [[buffer(3)]],                                                  \
    uint2 tg  [[threadgroup_position_in_grid]],                                                \
    uint sg   [[simdgroup_index_in_threadgroup]],                                              \
    uint lane [[thread_index_in_simdgroup]]

template <uint RB, uint KS, uint EPI>
kernel void gemmf8_q4_k(F8_ARGS)
{
    F8_COMMON(RB, KS)
    const ulong row_stride = (ulong)p.blocks_per_row * Q4_K_BYTES;
    device const uchar* wrow[RB];
    _Pragma("clang loop unroll(full)")
    for (uint rb = 0; rb < RB; ++rb) {
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);
        wrow[rb] = W + row * row_stride;
    }
    RawQ4K dq[RB];
    for (uint bi = b0; bi < b1; ++bi) {
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            dq[rb].load_block(wrow[rb], bi, q4);
        }
        simdgroup_float8x8 bacc[RB];
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            bacc[rb] = simdgroup_float8x8(0.0f);
        }
        _Pragma("clang loop unroll(full)")
        for (uint sbi = 0; sbi < 8; ++sbi) {
            const uint kb = bi * 8 + sbi;
            GEMM_FRAG_LOAD_B(1)
            GEMM_FRAG_LOAD_S(1)
            _Pragma("clang loop unroll(full)")
            for (uint rb = 0; rb < RB; ++rb) {
                half2 wv[4];
                float cs;
                dq[rb].sub_j(sbi, wv, cs);
                simdgroup_half8x8 a[4];
                _Pragma("clang loop unroll(full)")
                for (uint f = 0; f < 4; ++f) {
                    a[f].thread_elements()[0] = wv[f].x;
                    a[f].thread_elements()[1] = wv[f].y;
                }
                _Pragma("clang loop unroll(full)")
                for (uint f = 0; f < 4; ++f) {
                    simdgroup_multiply_accumulate(bacc[rb], a[f], b[0][f], bacc[rb]);
                }
                _Pragma("clang loop unroll(full)")
                for (uint h = 0; h < 2; ++h) {
                    acc[rb].thread_elements()[h] = fma(cs, sv[0][h], acc[rb].thread_elements()[h]);
                }
            }
        }
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            _Pragma("clang loop unroll(full)")
            for (uint h = 0; h < 2; ++h) {
                acc[rb].thread_elements()[h] =
                    fma(dq[rb].d, bacc[rb].thread_elements()[h], acc[rb].thread_elements()[h]);
            }
        }
    }
    F8_FINISH(RB, KS, EPI)
}

template <uint RB, uint KS, uint EPI>
kernel void gemmf8_q6_k(F8_ARGS)
{
    F8_COMMON(RB, KS)
    const ulong row_stride = (ulong)p.blocks_per_row * Q6_K_BYTES;
    device const uchar* wrow[RB];
    RawQ6K dq[RB];
    _Pragma("clang loop unroll(full)")
    for (uint rb = 0; rb < RB; ++rb) {
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);
        wrow[rb] = W + row * row_stride;
    }
    const simdgroup_float8x8 zero = simdgroup_float8x8(0.0f);
    for (uint bi = b0; bi < b1; ++bi) {
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            dq[rb].load_block(wrow[rb], bi, q4);
        }
        _Pragma("clang loop unroll(full)")
        for (uint sbi = 0; sbi < 8; ++sbi) {
            const uint kb = bi * 8 + sbi;
            GEMM_FRAG_LOAD_B(1)
            _Pragma("clang loop unroll(full)")
            for (uint rb = 0; rb < RB; ++rb) {
                half2 wv[4];
                float c1[2];
                dq[rb].sub_j(sbi, wv, c1);
                simdgroup_half8x8 a[4];
                _Pragma("clang loop unroll(full)")
                for (uint f = 0; f < 4; ++f) {
                    a[f].thread_elements()[0] = wv[f].x;
                    a[f].thread_elements()[1] = wv[f].y;
                }
                _Pragma("clang loop unroll(full)")
                for (uint g = 0; g < 2; ++g) {
                    simdgroup_float8x8 P;
                    simdgroup_multiply_accumulate(P, a[2 * g], b[0][2 * g], zero);
                    simdgroup_multiply_accumulate(P, a[2 * g + 1], b[0][2 * g + 1], P);
                    _Pragma("clang loop unroll(full)")
                    for (uint h = 0; h < 2; ++h) {
                        acc[rb].thread_elements()[h] =
                            fma(c1[g], P.thread_elements()[h], acc[rb].thread_elements()[h]);
                    }
                }
            }
        }
    }
    F8_FINISH(RB, KS, EPI)
}

// Q8_0: the dequantized (half) weights straight into the A fragments, as
// the fragment GEMM's DQ body; k is split in 32-wide sub-blocks.
template <uint RB, uint KS, uint EPI>
kernel void gemmf8_q8_0(F8_ARGS)
{
    F8_COMMON(RB, KS)
    const ulong row_stride = (ulong)p.blocks_per_row * Q8_0_BYTES;
    device const uchar* wrow[RB];
    DqQ80 dq[RB];
    _Pragma("clang loop unroll(full)")
    for (uint rb = 0; rb < RB; ++rb) {
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);
        wrow[rb] = W + row * row_stride;
    }
    const uint nkb = p.n_in / 32;
    const uint k0 = ks * nkb / KS;
    const uint k1 = (ks + 1) * nkb / KS;
    for (uint kb = k0; kb < k1; ++kb) {
        GEMM_FRAG_LOAD_B(1)
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            half2 wv[4];
            dq[rb].span(wrow[rb], kb, q4, wv);
            simdgroup_half8x8 a[4];
            _Pragma("clang loop unroll(full)")
            for (uint f = 0; f < 4; ++f) {
                a[f].thread_elements()[0] = wv[f].x;
                a[f].thread_elements()[1] = wv[f].y;
            }
            _Pragma("clang loop unroll(full)")
            for (uint f = 0; f < 4; ++f) {
                simdgroup_multiply_accumulate(acc[rb], a[f], b[0][f], acc[rb]);
            }
        }
    }
    F8_FINISH(RB, KS, EPI)
}

// Weight loads only, the fragment GEMM's access pattern (KS 1).
template <uint RB>
kernel void gemmf8_q4_k_loads(F8_ARGS)
{
    F8_COMMON(RB, 1)
    const ulong row_stride = (ulong)p.blocks_per_row * Q4_K_BYTES;
    device const uchar* wrow[RB];
    _Pragma("clang loop unroll(full)")
    for (uint rb = 0; rb < RB; ++rb) {
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);
        wrow[rb] = W + row * row_stride;
    }
    uint sink[4] = {0, 0, 0, 0};
    for (uint bi = b0; bi < b1; ++bi) {
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            RawQ4K d;
            d.load_block(wrow[rb], bi, q4);
            sink[0] ^= d.w[0] ^ d.w[4];
            sink[1] ^= d.w[1] ^ d.w[5];
            sink[2] ^= d.w[2] ^ d.w[6];
            sink[3] ^= d.w[3] ^ d.w[7] ^ d.s.x ^ d.s.y ^ d.s.z;
        }
    }
    F8_SINK(sink)
}

template <uint RB>
kernel void gemmf8_q6_k_loads(F8_ARGS)
{
    F8_COMMON(RB, 1)
    const ulong row_stride = (ulong)p.blocks_per_row * Q6_K_BYTES;
    device const uchar* wrow[RB];
    RawQ6K dq[RB];
    _Pragma("clang loop unroll(full)")
    for (uint rb = 0; rb < RB; ++rb) {
        const uint row = min(r0 + rb * 8 + e_row, p.n_out - 1);
        wrow[rb] = W + row * row_stride;
    }
    uint sink[4] = {0, 0, 0, 0};
    for (uint bi = b0; bi < b1; ++bi) {
        _Pragma("clang loop unroll(full)")
        for (uint rb = 0; rb < RB; ++rb) {
            dq[rb].load_block(wrow[rb], bi, q4);
            sink[0] ^= dq[rb].ql[0] ^ dq[rb].ql[4] ^ dq[rb].qh[0];
            sink[1] ^= dq[rb].ql[1] ^ dq[rb].ql[5] ^ dq[rb].qh[1];
            sink[2] ^= dq[rb].ql[2] ^ dq[rb].ql[6] ^ dq[rb].qh[2];
            sink[3] ^= dq[rb].ql[3] ^ dq[rb].ql[7] ^ dq[rb].qh[3]
                ^ uint(dq[rb].scb[0] ^ dq[rb].scb[1] ^ dq[rb].scb[2] ^ dq[rb].scb[3]
                       ^ dq[rb].scb[4] ^ dq[rb].scb[5] ^ dq[rb].scb[6] ^ dq[rb].scb[7]);
        }
    }
    F8_SINK(sink)
}

#define F8_INST(KIND, RB, KS, EPI)                                                             \
    template [[host_name("gemmf8_" #KIND "_ks" #KS "_rb" #RB "_e" #EPI)]]                      \
    kernel void gemmf8_##KIND<RB, KS, EPI>(F8_ARGS);

#define F8_INST_EPI(KIND, RB, KS) F8_INST(KIND, RB, KS, 0) F8_INST(KIND, RB, KS, 1)

// Q4_K: every k split and row-block count; Q6_K: RB 4 spills (1000 us at
// 4096x14336), so up to 2.
#define F8_INST_Q4K(KS)                                                                        \
    F8_INST_EPI(q4_k, 1, KS) F8_INST_EPI(q4_k, 2, KS) F8_INST_EPI(q4_k, 4, KS)
#define F8_INST_Q6K(KS) F8_INST_EPI(q6_k, 1, KS) F8_INST_EPI(q6_k, 2, KS)

F8_INST_Q4K(1)
F8_INST_Q4K(2)
F8_INST_Q4K(4)
F8_INST_Q6K(1)
F8_INST_Q6K(2)
F8_INST_Q6K(4)
#define F8_INST_Q80(KS) F8_INST_EPI(q8_0, 1, KS) F8_INST_EPI(q8_0, 2, KS)
F8_INST_Q80(1)
F8_INST_Q80(2)
F8_INST_Q80(4)

#define F8_INST_LOADS(KIND, RB)                                                                \
    template [[host_name("gemmf8_" #KIND "_loads_rb" #RB)]]                                    \
    kernel void gemmf8_##KIND##_loads<RB>(F8_ARGS);

F8_INST_LOADS(q4_k, 1)
F8_INST_LOADS(q4_k, 2)
F8_INST_LOADS(q4_k, 4)
F8_INST_LOADS(q6_k, 1)
F8_INST_LOADS(q6_k, 2)
F8_INST_LOADS(q6_k, 4)
