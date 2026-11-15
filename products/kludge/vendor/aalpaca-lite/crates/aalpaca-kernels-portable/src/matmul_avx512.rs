//! AVX-512 kernels for x86-64: the int8 dots (`vpdpbusd`, AVX-512 VNNI)
//! and the f32 dot product and saxpy.
//!
//! The dispatchers in [`crate::matmul`] call these after a runtime
//! feature check ([`int8_available`], [`f32_available`]); everything
//! else on x86-64 stays on the scalar references.
//!
//! The int8 dots are bit-identical to their scalar references, as the
//! NEON `SDOT` kernels are: the integer dot of every sub-block is exact,
//! then the same f32 operations run in the same order into the same
//! accumulator slots, and the slots are summed in the same tree.
//!
//! `vpdpbusd` multiplies unsigned bytes by signed bytes and adds groups
//! of four products into i32 lanes (no saturation). The weights are
//! made the unsigned operand:
//!
//! - Q4_K: nibbles are 0..15 as they lie.
//! - Q8_0: bytes XOR 0x80 are `q + 128`; the block's `128 · Σx` (from
//!   `Q8Act::sum`) is subtracted after the dot.
//! - Q6_K: the unsigned 6-bit value `q + 32`; `32 · Σx` over the
//!   16-wide sub-block comes from one more `vpdpbusd` of the activation
//!   bytes against a vector of 32s and is subtracted lane by lane.
//!
//! No sum can overflow an i32: the largest is 16 · 63 · 127 per lane
//! group, far under 2^31, and every product of a sub-block's integer
//! dot with its 6-bit or 8-bit scale stays under 2^24, so its
//! conversion to f32 is exact.

// Index loops are deliberate in kernel code so they match the scalar
// references line for line.
#![allow(clippy::needless_range_loop)]

use core::arch::x86_64::*;
use core::mem::{offset_of, size_of};

use crate::matmul::Q8Act;

/// Whether this CPU has every feature the int8 kernels (and the GEMM
/// tiles in `gemm_avx512`) enable.
#[inline]
pub(crate) fn int8_available() -> bool {
    std::arch::is_x86_feature_detected!("avx512f")
        && std::arch::is_x86_feature_detected!("avx512bw")
        && std::arch::is_x86_feature_detected!("avx512vl")
        && std::arch::is_x86_feature_detected!("avx512vnni")
}

/// Whether this CPU has the feature the f32 kernels enable.
#[inline]
pub(crate) fn f32_available() -> bool {
    std::arch::is_x86_feature_detected!("avx512f")
}

// `Q8Act` field positions in 32-bit words, for the gathers that pull
// eight scales or sums out of eight consecutive blocks.
const _: () = assert!(size_of::<Q8Act>() == 40);
const Q8ACT_WORDS: i32 = (size_of::<Q8Act>() / 4) as i32;
const Q8ACT_D_WORD: i32 = (offset_of!(Q8Act, d) / 4) as i32;
const Q8ACT_SUM_WORD: i32 = (offset_of!(Q8Act, sum) / 4) as i32;

/// The eight 6-bit scales and eight 6-bit mins of a Q4_K super-block's
/// 12 packed bytes, as four little-endian words: bytes 0..8 are the
/// scales of sub-blocks 0..8, bytes 8..16 the mins. The same 32-bit mask
/// arithmetic as the NEON unpack; `scale_min_q4_k` element by element.
#[inline(always)]
pub(crate) fn q4_k_scale_words(s: &[u8]) -> [u32; 4] {
    const KMASK1: u32 = 0x3f3f3f3f;
    const KMASK2: u32 = 0x0f0f0f0f;
    const KMASK3: u32 = 0x03030303;
    let u0 = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
    let u1 = u32::from_le_bytes([s[4], s[5], s[6], s[7]]);
    let u2 = u32::from_le_bytes([s[8], s[9], s[10], s[11]]);
    [
        u0 & KMASK1,
        (u2 & KMASK2) | (((u0 >> 6) & KMASK3) << 4),
        u1 & KMASK1,
        ((u2 >> 4) & KMASK2) | (((u1 >> 6) & KMASK3) << 4),
    ]
}

/// [`q4_k_scale_words`] in a vector register (scales in bytes 0..8,
/// mins in 8..16), built from general registers rather than through
/// memory, which would stall on store forwarding.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
pub(crate) fn q4_k_scales_vec(s: &[u8]) -> __m128i {
    let w = q4_k_scale_words(s);
    _mm_set_epi64x(
        ((w[3] as u64) << 32 | w[2] as u64) as i64,
        ((w[1] as u64) << 32 | w[0] as u64) as i64,
    )
}

/// f16 bits at `p` (little-endian) to f32, through F16C (exact, as the
/// `half` conversion the scalar references use).
#[target_feature(enable = "avx512f")]
#[inline]
unsafe fn f16_at(p: *const u8) -> f32 {
    // SAFETY: the caller points at two readable bytes.
    let bits = unsafe { (p as *const u16).read_unaligned() };
    _mm_cvtss_f32(_mm_cvtph_ps(_mm_cvtsi32_si128(bits as i32)))
}

// =========================================================================
// f32 dot product and saxpy
// =========================================================================

/// `Σ a[i] · b[i]` over `min(a.len(), b.len())` elements: four 16-wide
/// fused multiply-add accumulators, a 16-wide tail, a scalar tail.
#[target_feature(enable = "avx512f")]
pub(crate) unsafe fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (pa, pb) = (a.as_ptr(), b.as_ptr());
    // SAFETY: every load reads `pa[i..i + 16]` / `pb[i..i + 16]` with
    // `i + 16 <= n`, inside both slices.
    unsafe {
        let mut acc = [_mm512_setzero_ps(); 4];
        let mut i = 0;
        while i + 64 <= n {
            for k in 0..4 {
                let av = _mm512_loadu_ps(pa.add(i + 16 * k));
                let bv = _mm512_loadu_ps(pb.add(i + 16 * k));
                acc[k] = _mm512_fmadd_ps(av, bv, acc[k]);
            }
            i += 64;
        }
        while i + 16 <= n {
            let av = _mm512_loadu_ps(pa.add(i));
            let bv = _mm512_loadu_ps(pb.add(i));
            acc[0] = _mm512_fmadd_ps(av, bv, acc[0]);
            i += 16;
        }
        let s = _mm512_add_ps(_mm512_add_ps(acc[0], acc[1]), _mm512_add_ps(acc[2], acc[3]));
        let mut sum = _mm512_reduce_add_ps(s);
        while i < n {
            sum += *pa.add(i) * *pb.add(i);
            i += 1;
        }
        sum
    }
}

/// `acc[i] += alpha · x[i]` over `min(acc.len(), x.len())` elements.
#[target_feature(enable = "avx512f")]
pub(crate) unsafe fn saxpy_inplace(acc: &mut [f32], alpha: f32, x: &[f32]) {
    let n = acc.len().min(x.len());
    let (pa, px) = (acc.as_mut_ptr(), x.as_ptr());
    // SAFETY: every access is `[i..i + 16]` with `i + 16 <= n`, or a
    // single element below `n`, inside both slices; `acc` and `x` cannot
    // alias (one is borrowed mutably).
    unsafe {
        let av = _mm512_set1_ps(alpha);
        let mut i = 0;
        while i + 64 <= n {
            for k in 0..4 {
                let p = pa.add(i + 16 * k);
                let r =
                    _mm512_fmadd_ps(av, _mm512_loadu_ps(px.add(i + 16 * k)), _mm512_loadu_ps(p));
                _mm512_storeu_ps(p, r);
            }
            i += 64;
        }
        while i + 16 <= n {
            let p = pa.add(i);
            let r = _mm512_fmadd_ps(av, _mm512_loadu_ps(px.add(i)), _mm512_loadu_ps(p));
            _mm512_storeu_ps(p, r);
            i += 16;
        }
        while i < n {
            *pa.add(i) += alpha * *px.add(i);
            i += 1;
        }
    }
}

// =========================================================================
// Int8 dots
// =========================================================================

/// `[Σ r0, Σ r1, Σ r2, Σ r3]` over the eight lanes of each vector.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn hsum4_256(r: [__m256i; 4]) -> __m128i {
    // Per 128-bit half: [r0 a, r1 a, r0 b, r1 b], then [r0, r1, r2, r3].
    let u = _mm256_add_epi32(
        _mm256_unpacklo_epi32(r[0], r[1]),
        _mm256_unpackhi_epi32(r[0], r[1]),
    );
    let v = _mm256_add_epi32(
        _mm256_unpacklo_epi32(r[2], r[3]),
        _mm256_unpackhi_epi32(r[2], r[3]),
    );
    let w = _mm256_add_epi32(_mm256_unpacklo_epi64(u, v), _mm256_unpackhi_epi64(u, v));
    _mm_add_epi32(_mm256_castsi256_si128(w), _mm256_extracti128_si256::<1>(w))
}

/// Integer dot of one Q8_0 block's 32 weight bytes with one activation
/// block, as eight i32 lanes of partial sums (biased by `128 · Σx`).
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn q8_0_block_lanes(wq: *const u8, x: &Q8Act) -> __m256i {
    // SAFETY: `wq` points at 32 readable weight bytes; `x.q` is 32 bytes.
    unsafe {
        let w = _mm256_xor_si256(
            _mm256_loadu_si256(wq as *const __m256i),
            _mm256_set1_epi8(0x80u8 as i8),
        );
        let xv = _mm256_loadu_si256(x.q.as_ptr() as *const __m256i);
        _mm256_dpbusd_epi32(_mm256_setzero_si256(), w, xv)
    }
}

/// Q8_0 row × Q8 activations; bit-identical to `dot_q8_0_q8_scalar`
/// (four round-robin accumulators, one fused multiply-add per block).
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn dot_q8_0_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    let n = xq.len();
    assert!(weight_row.len() >= n * 34, "Q8_0 row length");
    let w_ptr = weight_row.as_ptr();
    let groups = n / 4;
    // SAFETY: every weight read is inside block `b < n` of `weight_row`
    // (asserted above); activation reads are `xq[b]`, bounds-checked.
    unsafe {
        let mut acc = _mm_setzero_ps();
        for g in 0..groups {
            let b = g * 4;
            let xb = &xq[b..b + 4];
            let base: [*const u8; 4] = core::array::from_fn(|k| w_ptr.add((b + k) * 34));
            let lanes: [__m256i; 4] =
                core::array::from_fn(|k| q8_0_block_lanes(base[k].add(2), &xb[k]));
            let scale = |k: usize| f16_at(base[k]) * xb[k].d;
            let bias = _mm_setr_epi32(xb[0].sum, xb[1].sum, xb[2].sum, xb[3].sum);
            let sums = _mm_sub_epi32(hsum4_256(lanes), _mm_slli_epi32::<7>(bias));
            acc = _mm_fmadd_ps(
                _mm_setr_ps(scale(0), scale(1), scale(2), scale(3)),
                _mm_cvtepi32_ps(sums),
                acc,
            );
        }
        let mut out = [0f32; 4];
        _mm_storeu_ps(out.as_mut_ptr(), acc);
        for b in groups * 4..n {
            let base = w_ptr.add(b * 34);
            let d = f16_at(base) * xq[b].d;
            let z = _mm256_setzero_si256();
            let s4 = hsum4_256([q8_0_block_lanes(base.add(2), &xq[b]), z, z, z]);
            let s = _mm_cvtsi128_si32(s4) - (xq[b].sum << 7);
            out[b % 4] = d.mul_add(s as f32, out[b % 4]);
        }
        (out[0] + out[1]) + (out[2] + out[3])
    }
}

/// 32 activation bytes of `a` and 32 of `b` as one 64-byte vector.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn x_pair(a: &Q8Act, b: &Q8Act) -> __m512i {
    // SAFETY: each `q` is 32 readable bytes.
    unsafe {
        _mm512_inserti64x4::<1>(
            _mm512_castsi256_si512(_mm256_loadu_si256(a.q.as_ptr() as *const __m256i)),
            _mm256_loadu_si256(b.q.as_ptr() as *const __m256i),
        )
    }
}

/// Fold four vectors of two 8-lane groups each — `[s0 | s2]`,
/// `[s1 | s3]`, `[s4 | s6]`, `[s5 | s7]` — into `[Σs0, .., Σs7]`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn fold_q4_k(d02: __m512i, d13: __m512i, d46: __m512i, d57: __m512i) -> __m256i {
    let u = _mm512_add_epi32(
        _mm512_unpacklo_epi32(d02, d13),
        _mm512_unpackhi_epi32(d02, d13),
    );
    let v = _mm512_add_epi32(
        _mm512_unpacklo_epi32(d46, d57),
        _mm512_unpackhi_epi32(d46, d57),
    );
    // 128-bit chunk c: [Σ d02_c, Σ d13_c, Σ d46_c, Σ d57_c], i.e.
    // chunks 0, 1 hold halves of (s0, s1, s4, s5), chunks 2, 3 of
    // (s2, s3, s6, s7).
    let w = _mm512_add_epi32(_mm512_unpacklo_epi64(u, v), _mm512_unpackhi_epi64(u, v));
    let e = _mm512_shuffle_i64x2::<0xD8>(w, w); // chunks [0, 2, 1, 3]
    let y = _mm256_add_epi32(_mm512_castsi512_si256(e), _mm512_extracti64x4_epi64::<1>(e));
    // [s0 s1 s4 s5 s2 s3 s6 s7] → [s0 .. s7]
    _mm256_permute4x64_epi64::<0xD8>(y)
}

/// Q4_K row × Q8 activations; bit-identical to `dot_q4_k_q8_scalar`
/// (eight slots by sub-block, two sets by super-block parity).
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn dot_q4_k_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    let blocks = xq.len() / 8;
    assert!(weight_row.len() >= blocks * 144, "Q4_K row length");
    let w_ptr = weight_row.as_ptr();
    let x_ptr = xq.as_ptr();
    // SAFETY: weight reads stay inside super-block `b < blocks` of
    // `weight_row` (asserted); activation reads (the `q` loads and the
    // gathers of `d` and `sum`) stay inside `xq[b * 8..b * 8 + 8]`.
    unsafe {
        let m4 = _mm512_set1_epi8(0x0F);
        let step = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
        let d_idx = _mm256_add_epi32(
            _mm256_mullo_epi32(step, _mm256_set1_epi32(Q8ACT_WORDS)),
            _mm256_set1_epi32(Q8ACT_D_WORD),
        );
        let s_idx = _mm256_add_epi32(
            _mm256_mullo_epi32(step, _mm256_set1_epi32(Q8ACT_WORDS)),
            _mm256_set1_epi32(Q8ACT_SUM_WORD),
        );
        let mut acc = [_mm256_setzero_ps(); 2];
        macro_rules! super_block {
            ($b:expr, $set:literal) => {{
                let b = $b;
                let bp = w_ptr.add(b * 144);
                let d = _mm256_set1_ps(f16_at(bp));
                let dmin = _mm256_set1_ps(f16_at(bp.add(2)));
                let packed = q4_k_scales_vec(&weight_row[b * 144 + 4..b * 144 + 16]);
                let sc = _mm256_cvtepu8_epi32(packed);
                let mn = _mm256_cvtepu8_epi32(_mm_srli_si128::<8>(packed));

                let qs = bp.add(16);
                let q0 = _mm512_loadu_si512(qs as *const __m512i);
                let q1 = _mm512_loadu_si512(qs.add(64) as *const __m512i);
                // Low nibbles: sub-blocks [0 | 2] and [4 | 6]; high: [1 | 3], [5 | 7].
                let l0 = _mm512_and_si512(q0, m4);
                let h0 = _mm512_and_si512(_mm512_srli_epi16::<4>(q0), m4);
                let l1 = _mm512_and_si512(q1, m4);
                let h1 = _mm512_and_si512(_mm512_srli_epi16::<4>(q1), m4);
                let xb = &xq[b * 8..b * 8 + 8];
                let z = _mm512_setzero_si512();
                let d02 = _mm512_dpbusd_epi32(z, l0, x_pair(&xb[0], &xb[2]));
                let d13 = _mm512_dpbusd_epi32(z, h0, x_pair(&xb[1], &xb[3]));
                let d46 = _mm512_dpbusd_epi32(z, l1, x_pair(&xb[4], &xb[6]));
                let d57 = _mm512_dpbusd_epi32(z, h1, x_pair(&xb[5], &xb[7]));
                let dots = fold_q4_k(d02, d13, d46, d57);

                let base = x_ptr.add(b * 8);
                let xd = _mm256_i32gather_ps::<4>(base as *const f32, d_idx);
                let xs = _mm256_i32gather_epi32::<4>(base as *const i32, s_idx);
                let p = _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_mullo_epi32(sc, dots)), xd);
                acc[$set] = _mm256_fmadd_ps(p, d, acc[$set]);
                let pm = _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_mullo_epi32(mn, xs)), xd);
                acc[$set] = _mm256_fnmadd_ps(pm, dmin, acc[$set]);
            }};
        }
        let mut b = 0;
        while b + 2 <= blocks {
            super_block!(b, 0);
            super_block!(b + 1, 1);
            b += 2;
        }
        if b < blocks {
            super_block!(b, 0);
        }
        let mut l = [0f32; 8];
        _mm256_storeu_ps(l.as_mut_ptr(), _mm256_add_ps(acc[0], acc[1]));
        ((l[0] + l[1]) + (l[2] + l[3])) + ((l[4] + l[5]) + (l[6] + l[7]))
    }
}

/// Q6_K row × Q8 activations; bit-identical to `dot_q6_k_q8_scalar`
/// (sixteen slots by sub-block, the `sum16` tree).
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn dot_q6_k_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    let blocks = xq.len() / 8;
    assert!(weight_row.len() >= blocks * 210, "Q6_K row length");
    let w_ptr = weight_row.as_ptr();
    let x_ptr = xq.as_ptr();
    // SAFETY: weight reads stay inside super-block `b < blocks` of
    // `weight_row` (asserted); activation reads stay inside
    // `xq[b * 8..b * 8 + 8]`.
    unsafe {
        let m4 = _mm512_set1_epi8(0x0F);
        let m30 = _mm512_set1_epi8(0x30);
        let c32 = _mm512_set1_epi8(32);
        let z = _mm512_setzero_si512();
        // Slot i (sub-block) ← lane 4·(i % 4) + i / 4 of the folded vector.
        let to_slots = _mm512_setr_epi32(0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15);
        // Slot i's activation scale is block i / 2's.
        let d_idx = _mm512_add_epi32(
            _mm512_mullo_epi32(
                _mm512_setr_epi32(0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7),
                _mm512_set1_epi32(Q8ACT_WORDS),
            ),
            _mm512_set1_epi32(Q8ACT_D_WORD),
        );
        let mut acc = _mm512_setzero_ps();
        for b in 0..blocks {
            let bp = w_ptr.add(b * 210);
            let d = _mm512_set1_ps(f16_at(bp.add(208)));
            let xb = &xq[b * 8..b * 8 + 8];
            let mut dots = [z; 4];
            for half in 0..2 {
                let ql = _mm512_loadu_si512(bp.add(half * 64) as *const __m512i);
                let qh = _mm256_loadu_si256(bp.add(128 + half * 32) as *const __m256i);
                // High two bits of quant group qidx, at bits 4..6:
                // qidx 0: qh << 4, 1: qh << 2, 2: qh, 3: qh >> 2 (masked 0x30).
                let h01 = _mm512_inserti64x4::<1>(
                    _mm512_castsi256_si512(_mm256_slli_epi16::<4>(qh)),
                    _mm256_slli_epi16::<2>(qh),
                );
                let h23 =
                    _mm512_inserti64x4::<1>(_mm512_castsi256_si512(qh), _mm256_srli_epi16::<2>(qh));
                // [qidx 0 | qidx 1] and [qidx 2 | qidx 3], 32 quants each.
                let u01 = _mm512_or_si512(_mm512_and_si512(ql, m4), _mm512_and_si512(h01, m30));
                let u23 = _mm512_or_si512(
                    _mm512_and_si512(_mm512_srli_epi16::<4>(ql), m4),
                    _mm512_and_si512(h23, m30),
                );
                let x01 = x_pair(&xb[half * 4], &xb[half * 4 + 1]);
                let x23 = x_pair(&xb[half * 4 + 2], &xb[half * 4 + 3]);
                dots[half * 2] = _mm512_sub_epi32(
                    _mm512_dpbusd_epi32(z, u01, x01),
                    _mm512_dpbusd_epi32(z, c32, x01),
                );
                dots[half * 2 + 1] = _mm512_sub_epi32(
                    _mm512_dpbusd_epi32(z, u23, x23),
                    _mm512_dpbusd_epi32(z, c32, x23),
                );
            }
            // Each 128-bit chunk of dots[k] is one sub-block's four
            // partial sums: chunk c of dots[k] is slot 4k + c.
            let u = _mm512_add_epi32(
                _mm512_unpacklo_epi32(dots[0], dots[1]),
                _mm512_unpackhi_epi32(dots[0], dots[1]),
            );
            let v = _mm512_add_epi32(
                _mm512_unpacklo_epi32(dots[2], dots[3]),
                _mm512_unpackhi_epi32(dots[2], dots[3]),
            );
            let w = _mm512_add_epi32(_mm512_unpacklo_epi64(u, v), _mm512_unpackhi_epi64(u, v));
            let dv = _mm512_permutexvar_epi32(to_slots, w);
            let sc = _mm512_cvtepi8_epi32(_mm_loadu_si128(bp.add(192) as *const __m128i));
            let xd = _mm512_i32gather_ps::<4>(d_idx, x_ptr.add(b * 8) as *const f32);
            let p = _mm512_mul_ps(_mm512_cvtepi32_ps(_mm512_mullo_epi32(sc, dv)), xd);
            acc = _mm512_fmadd_ps(p, d, acc);
        }
        let mut l = [0f32; 16];
        _mm512_storeu_ps(l.as_mut_ptr(), acc);
        crate::matmul::sum16(&l)
    }
}

// =========================================================================
// Activation quantisation
// =========================================================================

/// [`crate::matmul::quantize_q8_act_scalar`], sixteen lanes at a time,
/// to the same bytes: the same max-abs scan (a NaN lane is skipped, as
/// `f32::max` skips it), the same `d` and `1 / d` in scalar f32, the
/// same product, `f32::round`'s half-away-from-zero rounding (truncate,
/// then step away from zero when the exact remainder is at least one
/// half), the same clamp, NaN to 0 as `as i8` does, and the same
/// integer sum.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn quantize_q8_act(x: &[f32], out: &mut Vec<Q8Act>) {
    debug_assert_eq!(x.len() % 32, 0);
    out.clear();
    out.reserve(x.len() / 32);
    for chunk in x.as_chunks::<32>().0 {
        out.push(quantize_q8_block(chunk));
    }
}

/// One 32-element block of [`quantize_q8_act`].
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn quantize_q8_block(chunk: &[f32; 32]) -> Q8Act {
    // SAFETY: `chunk` holds 32 f32, so both 16-lane loads are in bounds.
    let (a, b) = unsafe {
        (
            _mm512_loadu_ps(chunk.as_ptr()),
            _mm512_loadu_ps(chunk.as_ptr().add(16)),
        )
    };
    let (aa, ab) = (_mm512_abs_ps(a), _mm512_abs_ps(b));
    // The scalar fold starts at 0 and `f32::max` ignores a NaN operand:
    // a NaN lane counts as 0.
    let aa = _mm512_maskz_mov_ps(_mm512_cmp_ps_mask::<_CMP_ORD_Q>(aa, aa), aa);
    let ab = _mm512_maskz_mov_ps(_mm512_cmp_ps_mask::<_CMP_ORD_Q>(ab, ab), ab);
    let amax = _mm512_reduce_max_ps(_mm512_max_ps(aa, ab));
    let d = amax / 127.0;
    let id = if d > 0.0 { 1.0 / d } else { 0.0 };
    let idv = _mm512_set1_ps(id);
    let sign = _mm512_set1_epi32(i32::MIN);
    let one = _mm512_castps_si512(_mm512_set1_ps(1.0));
    let half = _mm512_set1_ps(0.5);
    let (lo, hi) = (_mm512_set1_ps(-127.0), _mm512_set1_ps(127.0));
    let quant = |v: __m512| -> __m512i {
        let y = _mm512_mul_ps(v, idv);
        let t = _mm512_roundscale_ps::<{ _MM_FROUND_TO_ZERO | _MM_FROUND_NO_EXC }>(y);
        // `y - t` is exact; at least one half rounds away from zero.
        let away = _mm512_cmp_ps_mask::<_CMP_GE_OQ>(_mm512_abs_ps(_mm512_sub_ps(y, t)), half);
        let step = _mm512_castsi512_ps(_mm512_or_si512(
            _mm512_and_si512(_mm512_castps_si512(y), sign),
            one,
        ));
        let r = _mm512_mask_add_ps(t, away, t, step);
        let c = _mm512_min_ps(_mm512_max_ps(r, lo), hi);
        // `NaN as i8` is 0; every other lane is an integer in range.
        let c = _mm512_maskz_mov_ps(_mm512_cmp_ps_mask::<_CMP_ORD_Q>(r, r), c);
        _mm512_cvttps_epi32(c)
    };
    let (qa, qb) = (quant(a), quant(b));
    let mut q = [0i8; 32];
    // SAFETY: `q` is 32 bytes; each store writes 16 of them.
    unsafe {
        _mm_storeu_si128(q.as_mut_ptr() as *mut __m128i, _mm512_cvtepi32_epi8(qa));
        _mm_storeu_si128(
            q.as_mut_ptr().add(16) as *mut __m128i,
            _mm512_cvtepi32_epi8(qb),
        );
    }
    let sum = _mm512_reduce_add_epi32(_mm512_add_epi32(qa, qb));
    Q8Act { d, q, sum }
}
