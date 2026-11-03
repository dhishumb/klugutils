//! In-place numerically-stable softmax.
//!
//! Three phases:
//! 1. Find the max (NEON 16-wide max-reduction on aarch64, AVX-512
//!    64-wide on x86-64 when the CPU has it).
//! 2. `x[i] = exp(x[i] - max)` and accumulate the sum.
//! 3. Multiply through by `1 / sum` (NEON 16-wide, AVX-512 64-wide).
//!
//! Phase 2 keeps `f32::exp` scalar inside the loop: vectorised `expf` requires
//! a polynomial approximation (e.g. Cephes-style range-reduce + Horner) that
//! we haven't shipped yet. The throughput win here comes from phases 1 and 3
//! plus the 4-wide NEON sum accumulator that hides the scalar exp's latency.
//! For the attention softmax windows we see (≤ 8192 elements) this is good
//! enough; llama.cpp uses the same shape.
//!
//! Numerical caveat: as with the matmul kernels, the multi-accumulator sum in
//! phase 2 and the max-reduction in phase 1 reduce in a different order than
//! the scalar reference, so results agree only up to floating-point
//! associativity (typically ≤ 1e-5 absolute error for the input ranges seen
//! in attention scores).

// Index loops are deliberate in kernel code so they match the scalar references line for line.
#![allow(clippy::needless_range_loop)]

/// In-place numerically-stable softmax over a single row. Empty `x` is a no-op,
/// matching the `aalpaca-tensor` reference.
#[inline]
pub fn softmax_inplace(x: &mut [f32]) {
    if x.is_empty() {
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is part of base ARMv8; compile-time arch gate means
        // we're only here when it's available.
        return unsafe { softmax_inplace_neon(x) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx512f") {
            // SAFETY: the runtime check covers `avx512f`, the one feature
            // the kernel enables.
            return unsafe { softmax_inplace_avx512(x) };
        }
    }
    #[allow(unreachable_code)]
    {
        softmax_inplace_scalar(x);
    }
}

/// Portable scalar fallback. Used directly on non-aarch64 targets; also kept
/// as the numerical reference for tests.
pub fn softmax_inplace_scalar(x: &mut [f32]) {
    if x.is_empty() {
        return;
    }
    let mut max = x[0];
    for &v in x.iter() {
        if v > max {
            max = v;
        }
    }
    let mut sum = 0.0_f32;
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        sum += *v;
    }
    let inv = sum.recip();
    for v in x.iter_mut() {
        *v *= inv;
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn softmax_inplace_neon(x: &mut [f32]) {
    use core::arch::aarch64::*;

    let n = x.len();
    let ptr = x.as_mut_ptr();

    // SAFETY: pointer arithmetic only references the slice's own bytes; the
    // `i + N <= n` guards keep every load/store in-bounds.
    unsafe {
        // -----------------------------------------------------------------
        // Phase 1: max-reduction.
        // -----------------------------------------------------------------
        // Seed the four running-max vectors from x[0] so an unaligned tail
        // (which we don't visit here) doesn't drag the result down.
        let seed = vdupq_n_f32(*ptr);
        let mut m0 = seed;
        let mut m1 = seed;
        let mut m2 = seed;
        let mut m3 = seed;

        let mut i = 0;
        while i + 16 <= n {
            let v0 = vld1q_f32(ptr.add(i));
            let v1 = vld1q_f32(ptr.add(i + 4));
            let v2 = vld1q_f32(ptr.add(i + 8));
            let v3 = vld1q_f32(ptr.add(i + 12));
            m0 = vmaxq_f32(m0, v0);
            m1 = vmaxq_f32(m1, v1);
            m2 = vmaxq_f32(m2, v2);
            m3 = vmaxq_f32(m3, v3);
            i += 16;
        }
        // 4-wide tail.
        while i + 4 <= n {
            let v = vld1q_f32(ptr.add(i));
            m0 = vmaxq_f32(m0, v);
            i += 4;
        }
        // Reduce the four lanes of each vector and across the four vectors.
        let mut max = vmaxvq_f32(vmaxq_f32(vmaxq_f32(m0, m1), vmaxq_f32(m2, m3)));
        // Scalar tail.
        while i < n {
            let v = *ptr.add(i);
            if v > max {
                max = v;
            }
            i += 1;
        }

        // -----------------------------------------------------------------
        // Phase 2: write back exp(x - max) and sum.
        // -----------------------------------------------------------------
        // f32::exp stays scalar — vectorised expf would need a polynomial
        // approximation we haven't shipped yet. The 4-wide running sum still
        // wins by hiding the exp's latency behind independent adds.
        let mut s0 = vdupq_n_f32(0.0);
        let mut s1 = vdupq_n_f32(0.0);
        let mut s2 = vdupq_n_f32(0.0);
        let mut s3 = vdupq_n_f32(0.0);

        let mut i = 0;
        while i + 16 <= n {
            let mut buf0 = [0.0_f32; 4];
            let mut buf1 = [0.0_f32; 4];
            let mut buf2 = [0.0_f32; 4];
            let mut buf3 = [0.0_f32; 4];
            for k in 0..4 {
                buf0[k] = (*ptr.add(i + k) - max).exp();
                buf1[k] = (*ptr.add(i + 4 + k) - max).exp();
                buf2[k] = (*ptr.add(i + 8 + k) - max).exp();
                buf3[k] = (*ptr.add(i + 12 + k) - max).exp();
            }
            let v0 = vld1q_f32(buf0.as_ptr());
            let v1 = vld1q_f32(buf1.as_ptr());
            let v2 = vld1q_f32(buf2.as_ptr());
            let v3 = vld1q_f32(buf3.as_ptr());
            vst1q_f32(ptr.add(i), v0);
            vst1q_f32(ptr.add(i + 4), v1);
            vst1q_f32(ptr.add(i + 8), v2);
            vst1q_f32(ptr.add(i + 12), v3);
            s0 = vaddq_f32(s0, v0);
            s1 = vaddq_f32(s1, v1);
            s2 = vaddq_f32(s2, v2);
            s3 = vaddq_f32(s3, v3);
            i += 16;
        }
        // 4-wide tail.
        while i + 4 <= n {
            let mut buf = [0.0_f32; 4];
            for k in 0..4 {
                buf[k] = (*ptr.add(i + k) - max).exp();
            }
            let v = vld1q_f32(buf.as_ptr());
            vst1q_f32(ptr.add(i), v);
            s0 = vaddq_f32(s0, v);
            i += 4;
        }
        let mut sum = vaddvq_f32(vaddq_f32(vaddq_f32(s0, s1), vaddq_f32(s2, s3)));
        // Scalar tail.
        while i < n {
            let e = (*ptr.add(i) - max).exp();
            *ptr.add(i) = e;
            sum += e;
            i += 1;
        }

        // -----------------------------------------------------------------
        // Phase 3: multiply by 1/sum.
        // -----------------------------------------------------------------
        let inv = sum.recip();
        let inv_vec = vdupq_n_f32(inv);
        let mut i = 0;
        while i + 16 <= n {
            let v0 = vld1q_f32(ptr.add(i));
            let v1 = vld1q_f32(ptr.add(i + 4));
            let v2 = vld1q_f32(ptr.add(i + 8));
            let v3 = vld1q_f32(ptr.add(i + 12));
            vst1q_f32(ptr.add(i), vmulq_f32(v0, inv_vec));
            vst1q_f32(ptr.add(i + 4), vmulq_f32(v1, inv_vec));
            vst1q_f32(ptr.add(i + 8), vmulq_f32(v2, inv_vec));
            vst1q_f32(ptr.add(i + 12), vmulq_f32(v3, inv_vec));
            i += 16;
        }
        while i + 4 <= n {
            let v = vld1q_f32(ptr.add(i));
            vst1q_f32(ptr.add(i), vmulq_f32(v, inv_vec));
            i += 4;
        }
        while i < n {
            *ptr.add(i) *= inv;
            i += 1;
        }
    }
}

/// The NEON kernel's three phases on 512-bit vectors: four running
/// max vectors, `f32::exp` per element with four running sum vectors,
/// and the scale pass. Tails are scalar.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
#[clippy::msrv = "1.89"]
unsafe fn softmax_inplace_avx512(x: &mut [f32]) {
    use core::arch::x86_64::*;

    let n = x.len();
    let ptr = x.as_mut_ptr();

    // SAFETY: every vector access is `ptr[i..i + 16]` with `i + 16 <= n`
    // and every scalar access is below `n`, inside the slice.
    unsafe {
        // Phase 1: max, seeded from x[0] as the NEON kernel.
        let seed = _mm512_set1_ps(*ptr);
        let mut m = [seed; 4];
        let mut i = 0;
        while i + 64 <= n {
            for k in 0..4 {
                m[k] = _mm512_max_ps(m[k], _mm512_loadu_ps(ptr.add(i + 16 * k)));
            }
            i += 64;
        }
        while i + 16 <= n {
            m[0] = _mm512_max_ps(m[0], _mm512_loadu_ps(ptr.add(i)));
            i += 16;
        }
        let mut max = _mm512_reduce_max_ps(_mm512_max_ps(
            _mm512_max_ps(m[0], m[1]),
            _mm512_max_ps(m[2], m[3]),
        ));
        while i < n {
            let v = *ptr.add(i);
            if v > max {
                max = v;
            }
            i += 1;
        }

        // Phase 2: exp(x - max) written back, four running sums.
        let mut s = [_mm512_setzero_ps(); 4];
        let mut i = 0;
        while i + 64 <= n {
            for k in 0..4 {
                let mut buf = [0.0_f32; 16];
                for (l, b) in buf.iter_mut().enumerate() {
                    *b = (*ptr.add(i + 16 * k + l) - max).exp();
                }
                let v = _mm512_loadu_ps(buf.as_ptr());
                _mm512_storeu_ps(ptr.add(i + 16 * k), v);
                s[k] = _mm512_add_ps(s[k], v);
            }
            i += 64;
        }
        while i + 16 <= n {
            let mut buf = [0.0_f32; 16];
            for (l, b) in buf.iter_mut().enumerate() {
                *b = (*ptr.add(i + l) - max).exp();
            }
            let v = _mm512_loadu_ps(buf.as_ptr());
            _mm512_storeu_ps(ptr.add(i), v);
            s[0] = _mm512_add_ps(s[0], v);
            i += 16;
        }
        let mut sum = _mm512_reduce_add_ps(_mm512_add_ps(
            _mm512_add_ps(s[0], s[1]),
            _mm512_add_ps(s[2], s[3]),
        ));
        while i < n {
            let e = (*ptr.add(i) - max).exp();
            *ptr.add(i) = e;
            sum += e;
            i += 1;
        }

        // Phase 3: multiply by 1/sum.
        let inv = sum.recip();
        let inv_vec = _mm512_set1_ps(inv);
        let mut i = 0;
        while i + 16 <= n {
            let p = ptr.add(i);
            _mm512_storeu_ps(p, _mm512_mul_ps(_mm512_loadu_ps(p), inv_vec));
            i += 16;
        }
        while i < n {
            *ptr.add(i) *= inv;
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_slice(a: &[f32], b: &[f32], tol: f32) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < tol)
    }

    fn build_pattern(n: usize, seed: f32) -> Vec<f32> {
        (0..n)
            .map(|i| ((i as f32) * 0.013 + seed).sin() * 4.0 - 1.5)
            .collect()
    }

    #[test]
    fn empty_is_noop() {
        let mut x: Vec<f32> = Vec::new();
        softmax_inplace(&mut x);
        assert!(x.is_empty());
    }

    #[test]
    fn matches_scalar_on_aligned_lengths() {
        for n in [16, 64, 128, 256, 512] {
            let mut neon = build_pattern(n, 0.3);
            let mut scalar = neon.clone();
            softmax_inplace(&mut neon);
            softmax_inplace_scalar(&mut scalar);
            assert!(
                approx_slice(&neon, &scalar, 1e-5),
                "n={n}: SIMD differs from scalar"
            );
        }
    }

    #[test]
    fn matches_scalar_on_unaligned_lengths() {
        for n in [1, 3, 4, 5, 15, 16, 17, 31, 32, 33, 65, 257, 2049, 8195] {
            let mut neon = build_pattern(n, 0.7);
            let mut scalar = neon.clone();
            softmax_inplace(&mut neon);
            softmax_inplace_scalar(&mut scalar);
            assert!(
                approx_slice(&neon, &scalar, 1e-5),
                "n={n}: SIMD differs from scalar"
            );
        }
    }

    #[test]
    fn shift_invariant() {
        // softmax(x) == softmax(x + c). Catches lost numerical stability if a
        // future refactor forgets the max-subtract.
        for n in [1, 7, 16, 33, 65, 128, 257] {
            let base = build_pattern(n, 0.1);
            let mut a = base.clone();
            let mut b: Vec<f32> = base.iter().map(|v| v + 1000.0).collect();
            softmax_inplace(&mut a);
            softmax_inplace(&mut b);
            assert!(approx_slice(&a, &b, 1e-5), "n={n}: not shift-invariant");
        }
    }

    #[test]
    fn sums_to_one() {
        for n in [1, 3, 16, 17, 64, 128, 257] {
            let mut x = build_pattern(n, 0.5);
            softmax_inplace(&mut x);
            let sum: f32 = x.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "n={n}: sum = {sum}, expected 1.0");
        }
    }

    #[test]
    fn constant_input_uniform_distribution() {
        // softmax([c; n]) == [1/n; n].
        let n = 32;
        let mut x = vec![3.5_f32; n];
        softmax_inplace(&mut x);
        let want = 1.0 / (n as f32);
        for (i, v) in x.iter().enumerate() {
            assert!((v - want).abs() < 1e-6, "i={i}: {v} vs {want}");
        }
    }
}
