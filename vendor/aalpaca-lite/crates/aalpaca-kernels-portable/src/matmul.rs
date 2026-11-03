//! Hand-rolled SIMD dot product for matmul inner loop.
//!
//! [`dot_f32`] is what every row of a Llama matmul boils down to: dot product
//! of length `n_in` between a weight row and the input vector. Speeding this
//! up is the single biggest perf lever for the scalar-baseline forward pass.
//!
//! Implementation strategy:
//! - On `aarch64` (Apple Silicon, ARM Linux) — NEON FMA with 4 parallel
//!   accumulators, 4-wide × 4 = 16 floats per inner iteration. NEON is part
//!   of the base ARMv8 ISA so no runtime feature detection needed.
//! - On `x86_64` with AVX-512 (detected at run time) — the kernels in
//!   `matmul_avx512`: four 16-wide accumulators for the f32 dot, and the
//!   int8 dots on `vpdpbusd` (AVX-512 VNNI).
//! - Elsewhere — scalar fallback that auto-vectorises with `opt-level=3` on
//!   most platforms.
//!
//! Numerical caveat: the multi-accumulator sum reduces in a different order
//! than scalar, so results agree only up to floating-point associativity
//! (typically ≤ 1e-4 relative error for the input magnitudes we see in
//! transformer activations).

// Index loops are deliberate in kernel code so they match the scalar references line for line.
#![allow(clippy::needless_range_loop)]

/// Inner product `Σ a[i] * b[i]`. `a.len()` must equal `b.len()`.
#[inline]
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is part of base ARMv8 ISA; compile-time arch gate
        // means we're only here when it's available.
        return unsafe { dot_f32_neon(a, b) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::f32_available() {
            // SAFETY: `f32_available` checks `avx512f`, the one feature
            // the kernel enables.
            return unsafe { crate::matmul_avx512::dot_f32(a, b) };
        }
    }
    #[allow(unreachable_code)]
    {
        dot_f32_scalar(a, b)
    }
}

/// Portable scalar fallback. Used directly on non-aarch64 targets; also
/// useful as a reference for tests.
pub fn dot_f32_scalar(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let n = a.len();
    let mut sum = 0.0_f32;
    for i in 0..n {
        sum += a[i] * b[i];
    }
    sum
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_f32_neon(a: &[f32], b: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    let n = a.len();
    let a_ptr = a.as_ptr();
    let b_ptr = b.as_ptr();

    // SAFETY: pointer arithmetic only references the slice's own bytes; bound
    // by the i + 16 <= n check.
    unsafe {
        let mut acc0 = vdupq_n_f32(0.0);
        let mut acc1 = vdupq_n_f32(0.0);
        let mut acc2 = vdupq_n_f32(0.0);
        let mut acc3 = vdupq_n_f32(0.0);

        let mut i = 0;
        while i + 16 <= n {
            let a0 = vld1q_f32(a_ptr.add(i));
            let a1 = vld1q_f32(a_ptr.add(i + 4));
            let a2 = vld1q_f32(a_ptr.add(i + 8));
            let a3 = vld1q_f32(a_ptr.add(i + 12));
            let b0 = vld1q_f32(b_ptr.add(i));
            let b1 = vld1q_f32(b_ptr.add(i + 4));
            let b2 = vld1q_f32(b_ptr.add(i + 8));
            let b3 = vld1q_f32(b_ptr.add(i + 12));
            acc0 = vfmaq_f32(acc0, a0, b0);
            acc1 = vfmaq_f32(acc1, a1, b1);
            acc2 = vfmaq_f32(acc2, a2, b2);
            acc3 = vfmaq_f32(acc3, a3, b3);
            i += 16;
        }

        let mut sum = vaddvq_f32(vaddq_f32(vaddq_f32(acc0, acc1), vaddq_f32(acc2, acc3)));

        // 4-wide tail.
        while i + 4 <= n {
            let av = vld1q_f32(a_ptr.add(i));
            let bv = vld1q_f32(b_ptr.add(i));
            sum += vaddvq_f32(vmulq_f32(av, bv));
            i += 4;
        }

        // Scalar tail.
        while i < n {
            sum += *a_ptr.add(i) * *b_ptr.add(i);
            i += 1;
        }

        sum
    }
}

// =========================================================================
// SAXPY: acc += alpha * x
// =========================================================================
//
// The shape that drives Llama attention's "weighted V sum" inner loop:
// for each cached token `t`, we add `scores[t] * v_row_t` into a single
// `head_dim`-wide accumulator. NEON: 4-wide FMA × 4 unrolled = 16 floats per
// iteration, no horizontal reduce needed.

/// `acc[i] += alpha * x[i]` for every element. `acc` and `x` must agree in
/// length.
#[inline]
pub fn saxpy_inplace(acc: &mut [f32], alpha: f32, x: &[f32]) {
    debug_assert_eq!(acc.len(), x.len());
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is base ARMv8.
        return unsafe { saxpy_inplace_neon(acc, alpha, x) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::f32_available() {
            // SAFETY: `f32_available` checks `avx512f`, the one feature
            // the kernel enables.
            return unsafe { crate::matmul_avx512::saxpy_inplace(acc, alpha, x) };
        }
    }
    #[allow(unreachable_code)]
    {
        saxpy_inplace_scalar(acc, alpha, x);
    }
}

pub fn saxpy_inplace_scalar(acc: &mut [f32], alpha: f32, x: &[f32]) {
    debug_assert_eq!(acc.len(), x.len());
    for i in 0..acc.len() {
        acc[i] += alpha * x[i];
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn saxpy_inplace_neon(acc: &mut [f32], alpha: f32, x: &[f32]) {
    use core::arch::aarch64::*;

    let n = acc.len();
    let acc_ptr = acc.as_mut_ptr();
    let x_ptr = x.as_ptr();

    // SAFETY: pointer arithmetic bounded by the loop conditions.
    unsafe {
        let alpha_vec = vdupq_n_f32(alpha);
        let mut i = 0;
        while i + 16 <= n {
            let a0 = vld1q_f32(acc_ptr.add(i));
            let a1 = vld1q_f32(acc_ptr.add(i + 4));
            let a2 = vld1q_f32(acc_ptr.add(i + 8));
            let a3 = vld1q_f32(acc_ptr.add(i + 12));
            let x0 = vld1q_f32(x_ptr.add(i));
            let x1 = vld1q_f32(x_ptr.add(i + 4));
            let x2 = vld1q_f32(x_ptr.add(i + 8));
            let x3 = vld1q_f32(x_ptr.add(i + 12));
            let r0 = vfmaq_f32(a0, alpha_vec, x0);
            let r1 = vfmaq_f32(a1, alpha_vec, x1);
            let r2 = vfmaq_f32(a2, alpha_vec, x2);
            let r3 = vfmaq_f32(a3, alpha_vec, x3);
            vst1q_f32(acc_ptr.add(i), r0);
            vst1q_f32(acc_ptr.add(i + 4), r1);
            vst1q_f32(acc_ptr.add(i + 8), r2);
            vst1q_f32(acc_ptr.add(i + 12), r3);
            i += 16;
        }
        while i + 4 <= n {
            let a = vld1q_f32(acc_ptr.add(i));
            let xv = vld1q_f32(x_ptr.add(i));
            let r = vfmaq_f32(a, alpha_vec, xv);
            vst1q_f32(acc_ptr.add(i), r);
            i += 4;
        }
        while i < n {
            *acc_ptr.add(i) += alpha * *x_ptr.add(i);
            i += 1;
        }
    }
}

// =========================================================================
// Q8_0 JIT dot product
// =========================================================================
//
// Q8_0 weight layout per 32-element block: `f16 d | 32 × i8 q`, 34 bytes.
// Per-row weight size for `n_in` elements: `(n_in / 32) * 34` bytes.
// Dequantized value: `q * d`.
//
// The dot product `Σ (d * q[i]) * x[i]` decomposes per block as
// `d * Σ q[i] * x[i]`. We accumulate the i8×f32 partial sums inside the
// block, multiply by `d` once, and sum across blocks.

/// Inner product of a Q8_0-quantized weight row and an f32 vector.
///
/// `weight_row` is `blocks_per_row * 34` bytes (the run of Q8_0 blocks for
/// one row). `x` has length `blocks_per_row * 32`.
#[inline]
pub fn dot_q8_0_x_f32(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 34);
    debug_assert_eq!(x.len(), blocks_per_row * 32);
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is always available on aarch64.
        return unsafe { dot_q8_0_x_f32_neon(weight_row, blocks_per_row, x) };
    }
    #[allow(unreachable_code)]
    {
        dot_q8_0_x_f32_scalar(weight_row, blocks_per_row, x)
    }
}

/// Portable scalar reference. Used directly on non-aarch64; also useful as the
/// numerical ground truth for tests.
pub fn dot_q8_0_x_f32_scalar(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 34);
    debug_assert_eq!(x.len(), blocks_per_row * 32);
    let mut total = 0.0_f32;
    for b in 0..blocks_per_row {
        let block = &weight_row[b * 34..(b + 1) * 34];
        let d_bits = u16::from_le_bytes([block[0], block[1]]);
        let d = half::f16::from_bits(d_bits).to_f32();
        let mut partial = 0.0_f32;
        for i in 0..32 {
            let q = block[2 + i] as i8 as f32;
            partial += q * x[b * 32 + i];
        }
        total += d * partial;
    }
    total
}

/// Batched Q8_0 dot: one weight row against B distinct x vectors.
///
/// `x` is `[batch * n_in]` row-major (sessions concatenated);
/// `out` is `[batch]`. Each block is decoded once and reused across
/// all `batch` accumulators — that's the amortization win versus
/// calling [`dot_q8_0_x_f32`] B times. For Q8_0, per-element dequant
/// (one `i8 -> f32`) is roughly the same cost as one multiply, so the
/// amortization saves close to `(B-1)/B × dequant_cost` per block.
///
/// NEON broadcast (one weight vector vs B accumulators in a single
/// FMA fan-out) is a follow-up; this scalar path is the correctness
/// reference. Callers go through [`dot_q8_0_x_f32_batched`].
pub fn dot_q8_0_x_f32_batched_scalar(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    let n_in = blocks_per_row * 32;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 34);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    for blk in 0..blocks_per_row {
        let block = &weight_row[blk * 34..(blk + 1) * 34];
        let d_bits = u16::from_le_bytes([block[0], block[1]]);
        let d = half::f16::from_bits(d_bits).to_f32();

        // Decode this block's 32 quants once.
        let mut quants = [0.0_f32; 32];
        for i in 0..32 {
            quants[i] = block[2 + i] as i8 as f32;
        }

        // Dot against each batch element's slice for this block.
        for b in 0..batch {
            let x_base = b * n_in + blk * 32;
            let mut partial = 0.0_f32;
            for i in 0..32 {
                partial += quants[i] * x[x_base + i];
            }
            out[b] += d * partial;
        }
    }
}

/// Public entry — dispatches to the NEON-broadcast path on aarch64
/// (one weight-block widen fanning out across `batch` accumulators)
/// and the scalar path elsewhere. Same signature.
#[inline]
pub fn dot_q8_0_x_f32_batched(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: pointer arithmetic stays within slice bounds (the
        // scalar reference's debug_asserts cover the same invariants).
        return unsafe { dot_q8_0_x_f32_batched_neon(weight_row, blocks_per_row, x, out, batch) };
    }
    #[allow(unreachable_code)]
    {
        dot_q8_0_x_f32_batched_scalar(weight_row, blocks_per_row, x, out, batch)
    }
}

/// NEON-broadcast batched Q8_0 dot.
///
/// Per block:
/// 1. Load the f16 scale once → `d_vec` broadcast.
/// 2. Load 32 i8 quants once. Sign-extend to 8 × f32x4. Scale by
///    `d_vec` once.
/// 3. For each batch element b: load 32 floats of `x[b]` and FMA
///    into 4 round-robin accumulators (8 FMAs per batch per block).
/// 4. Sum-reduce + store to `out[b]`.
///
/// Compared to the scalar batched kernel, the win comes from: (a)
/// the weight widening + scale-by-d is done once per block instead
/// of inside the per-batch loop (auto-vectorizer can't see the
/// reuse across B with the `[f32; 32]` intermediate); (b) FMA
/// instructions vs separate mul + add; (c) explicit 4-way accumulator
/// rotation to hide FMA latency.
#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q8_0_x_f32_batched_neon(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    use core::arch::aarch64::*;
    let n_in = blocks_per_row * 32;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 34);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    let w_ptr = weight_row.as_ptr();
    let x_base_ptr = x.as_ptr();

    // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
    // block) x offsets stay in `x`; per-block scale dispatch reads two
    // f16 bytes per block; output stays in `out`.
    unsafe {
        for blk in 0..blocks_per_row {
            let block_byte = blk * 34;
            let d_bits = u16::from_le_bytes([*w_ptr.add(block_byte), *w_ptr.add(block_byte + 1)]);
            let d = half::f16::from_bits(d_bits).to_f32();
            let d_vec = vdupq_n_f32(d);

            // Widen 32 i8 quants → 8 × f32x4 once per block.
            let q_lo16 = vld1q_s8(w_ptr.add(block_byte + 2) as *const i8);
            let q_hi16 = vld1q_s8(w_ptr.add(block_byte + 18) as *const i8);
            let q_a_lo = vmovl_s8(vget_low_s8(q_lo16));
            let q_a_hi = vmovl_high_s8(q_lo16);
            let q_b_lo = vmovl_s8(vget_low_s8(q_hi16));
            let q_b_hi = vmovl_high_s8(q_hi16);

            // Scale by d once per block. The 8 `s*` vectors are
            // the only state we need across the per-batch loop.
            let s0 = vmulq_f32(vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_a_lo))), d_vec);
            let s1 = vmulq_f32(vcvtq_f32_s32(vmovl_high_s16(q_a_lo)), d_vec);
            let s2 = vmulq_f32(vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_a_hi))), d_vec);
            let s3 = vmulq_f32(vcvtq_f32_s32(vmovl_high_s16(q_a_hi)), d_vec);
            let s4 = vmulq_f32(vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_b_lo))), d_vec);
            let s5 = vmulq_f32(vcvtq_f32_s32(vmovl_high_s16(q_b_lo)), d_vec);
            let s6 = vmulq_f32(vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_b_hi))), d_vec);
            let s7 = vmulq_f32(vcvtq_f32_s32(vmovl_high_s16(q_b_hi)), d_vec);

            for b in 0..batch {
                let x_off = b * n_in + blk * 32;
                let x_ptr = x_base_ptr.add(x_off);

                let x0 = vld1q_f32(x_ptr);
                let x1 = vld1q_f32(x_ptr.add(4));
                let x2 = vld1q_f32(x_ptr.add(8));
                let x3 = vld1q_f32(x_ptr.add(12));
                let x4 = vld1q_f32(x_ptr.add(16));
                let x5 = vld1q_f32(x_ptr.add(20));
                let x6 = vld1q_f32(x_ptr.add(24));
                let x7 = vld1q_f32(x_ptr.add(28));

                let mut acc0 = vmulq_f32(s0, x0);
                let mut acc1 = vmulq_f32(s1, x1);
                let mut acc2 = vmulq_f32(s2, x2);
                let mut acc3 = vmulq_f32(s3, x3);
                acc0 = vfmaq_f32(acc0, s4, x4);
                acc1 = vfmaq_f32(acc1, s5, x5);
                acc2 = vfmaq_f32(acc2, s6, x6);
                acc3 = vfmaq_f32(acc3, s7, x7);

                let acc01 = vaddq_f32(acc0, acc1);
                let acc23 = vaddq_f32(acc2, acc3);
                let acc = vaddq_f32(acc01, acc23);
                out[b] += vaddvq_f32(acc);
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q8_0_x_f32_neon(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    let w_ptr = weight_row.as_ptr();
    let x_ptr = x.as_ptr();

    // SAFETY: pointer arithmetic stays within the slice bounds asserted above.
    unsafe {
        let mut acc0 = vdupq_n_f32(0.0);
        let mut acc1 = vdupq_n_f32(0.0);
        let mut acc2 = vdupq_n_f32(0.0);
        let mut acc3 = vdupq_n_f32(0.0);

        let mut byte_off = 0usize;
        let mut x_off = 0usize;
        for _ in 0..blocks_per_row {
            // f16 scale.
            let d_bits = u16::from_le_bytes([*w_ptr.add(byte_off), *w_ptr.add(byte_off + 1)]);
            let d = half::f16::from_bits(d_bits).to_f32();
            let d_vec = vdupq_n_f32(d);

            // 32 i8 quants split into two 16-lane loads.
            let q_lo16 = vld1q_s8(w_ptr.add(byte_off + 2) as *const i8);
            let q_hi16 = vld1q_s8(w_ptr.add(byte_off + 18) as *const i8);

            // Sign-extend i8x16 → i16x8 (4 vectors of 8 lanes).
            let q_a_lo = vmovl_s8(vget_low_s8(q_lo16));
            let q_a_hi = vmovl_high_s8(q_lo16);
            let q_b_lo = vmovl_s8(vget_low_s8(q_hi16));
            let q_b_hi = vmovl_high_s8(q_hi16);

            // Sign-extend i16x8 → i32x4 (8 vectors of 4 lanes), then to f32x4.
            let f0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_a_lo)));
            let f1 = vcvtq_f32_s32(vmovl_high_s16(q_a_lo));
            let f2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_a_hi)));
            let f3 = vcvtq_f32_s32(vmovl_high_s16(q_a_hi));
            let f4 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_b_lo)));
            let f5 = vcvtq_f32_s32(vmovl_high_s16(q_b_lo));
            let f6 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_b_hi)));
            let f7 = vcvtq_f32_s32(vmovl_high_s16(q_b_hi));

            // Scale by d (one multiply per 4-lane group).
            let s0 = vmulq_f32(f0, d_vec);
            let s1 = vmulq_f32(f1, d_vec);
            let s2 = vmulq_f32(f2, d_vec);
            let s3 = vmulq_f32(f3, d_vec);
            let s4 = vmulq_f32(f4, d_vec);
            let s5 = vmulq_f32(f5, d_vec);
            let s6 = vmulq_f32(f6, d_vec);
            let s7 = vmulq_f32(f7, d_vec);

            // Load 32 x values.
            let x0 = vld1q_f32(x_ptr.add(x_off));
            let x1 = vld1q_f32(x_ptr.add(x_off + 4));
            let x2 = vld1q_f32(x_ptr.add(x_off + 8));
            let x3 = vld1q_f32(x_ptr.add(x_off + 12));
            let x4 = vld1q_f32(x_ptr.add(x_off + 16));
            let x5 = vld1q_f32(x_ptr.add(x_off + 20));
            let x6 = vld1q_f32(x_ptr.add(x_off + 24));
            let x7 = vld1q_f32(x_ptr.add(x_off + 28));

            // FMA into 4 round-robin accumulators (2 FMAs per accumulator
            // per block to hide latency without growing register pressure).
            acc0 = vfmaq_f32(acc0, s0, x0);
            acc1 = vfmaq_f32(acc1, s1, x1);
            acc2 = vfmaq_f32(acc2, s2, x2);
            acc3 = vfmaq_f32(acc3, s3, x3);
            acc0 = vfmaq_f32(acc0, s4, x4);
            acc1 = vfmaq_f32(acc1, s5, x5);
            acc2 = vfmaq_f32(acc2, s6, x6);
            acc3 = vfmaq_f32(acc3, s7, x7);

            byte_off += 34;
            x_off += 32;
        }

        vaddvq_f32(vaddq_f32(vaddq_f32(acc0, acc1), vaddq_f32(acc2, acc3)))
    }
}

// =========================================================================
// Q8_0 × Q8 activations: int8 dot products
// =========================================================================
//
// The f32 kernels above sign-extend every weight to f32 before the
// multiply: some 46 instructions per 32 products. With the activations
// quantized once per matmul to the same 32-wide blocks (a scale and 32
// signed bytes), a block's dot product is two `SDOT` instructions over
// raw bytes and one fused multiply-add for the scales: 32 products per
// ~8 instructions, and the weights stream through untouched. This is
// how the memory system's bandwidth becomes decode speed on a CPU.
//
// `SDOT` is ARMv8.2's `dotprod` feature, present on every Apple Silicon
// core and on Android arm64 cores since Cortex-A75 (2018); the caller
// asks [`dot_q8_0_q8_available`] and keeps the f32 path otherwise.
//
// The scalar reference mirrors the NEON path's arithmetic exactly (four
// round-robin f32 accumulators, one fused multiply-add per block, lanes
// summed in a fixed order), so the two agree to the bit.

/// Activations quantized to Q8: one scale per 32 values, the layout
/// the int8 dot kernels read. `sum` is `Σ q`, which the K-quant
/// kernels need for their per-sub-block min term (`dmin · m · Σ x`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Q8Act {
    pub d: f32,
    pub q: [i8; 32],
    pub sum: i32,
}

/// Quantize `x` (length a multiple of 32) to Q8 blocks into `out`:
/// per block `d = max|x| / 127` and `q = round(x / d)`, rounding half
/// away from zero. On x86-64 with AVX-512 the vector quantiser, which
/// produces the same bytes as [`quantize_q8_act_scalar`] (there
/// `f32::round` is a libm call per element); elsewhere the scalar loop,
/// which aarch64 compiles to `frinta` in line.
pub fn quantize_q8_act(x: &[f32], out: &mut Vec<Q8Act>) {
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::int8_available() {
            // SAFETY: `int8_available` checks every feature the
            // quantiser enables; it reads whole 32-element blocks of `x` only.
            return unsafe { crate::matmul_avx512::quantize_q8_act(x, out) };
        }
    }
    quantize_q8_act_scalar(x, out)
}

/// Portable reference for [`quantize_q8_act`], bit-identical to the
/// AVX-512 path.
pub fn quantize_q8_act_scalar(x: &[f32], out: &mut Vec<Q8Act>) {
    debug_assert_eq!(x.len() % 32, 0);
    out.clear();
    out.reserve(x.len() / 32);
    for chunk in x.chunks_exact(32) {
        let amax = chunk.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
        let d = amax / 127.0;
        let id = if d > 0.0 { 1.0 / d } else { 0.0 };
        let mut q = [0i8; 32];
        let mut sum = 0i32;
        for (qi, &v) in q.iter_mut().zip(chunk) {
            *qi = (v * id).round().clamp(-127.0, 127.0) as i8;
            sum += *qi as i32;
        }
        out.push(Q8Act { d, q, sum });
    }
}

/// Whether [`dot_q8_0_q8`], [`dot_q4_k_q8`] and [`dot_q6_k_q8`] run a
/// vector int8 path on this CPU: NEON `SDOT` on aarch64, AVX-512 VNNI on
/// x86-64. Elsewhere they would be scalar integer math, slower than the
/// f32 kernels, so callers keep those.
pub fn dot_q8_0_q8_available() -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        return std::arch::is_aarch64_feature_detected!("dotprod");
    }
    #[cfg(target_arch = "x86_64")]
    {
        return crate::matmul_avx512::int8_available();
    }
    #[allow(unreachable_code)]
    false
}

/// Inner product of a Q8_0 weight row (`xq.len() * 34` bytes) and Q8
/// activations.
#[inline]
pub fn dot_q8_0_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(weight_row.len(), xq.len() * 34);
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            // SAFETY: the feature check above is what the target_feature
            // attribute requires; lengths are asserted.
            return unsafe { dot_q8_0_q8_neon(weight_row, xq) };
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::int8_available() {
            // SAFETY: `int8_available` checks avx512f, avx512bw, avx512vl
            // and avx512vnni, every feature the kernel enables; the kernel
            // asserts the row length its loads rely on.
            return unsafe { crate::matmul_avx512::dot_q8_0_q8(weight_row, xq) };
        }
    }
    dot_q8_0_q8_scalar(weight_row, xq)
}

/// Portable reference for [`dot_q8_0_q8`], bit-identical to the NEON and AVX-512 paths.
pub fn dot_q8_0_q8_scalar(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(weight_row.len(), xq.len() * 34);
    let mut acc = [0.0f32; 4];
    for (b, xb) in xq.iter().enumerate() {
        let block = &weight_row[b * 34..(b + 1) * 34];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let mut s: i32 = 0;
        for i in 0..32 {
            s += (block[2 + i] as i8 as i32) * (xb.q[i] as i32);
        }
        acc[b % 4] = (d * xb.d).mul_add(s as f32, acc[b % 4]);
    }
    (acc[0] + acc[1]) + (acc[2] + acc[3])
}

/// Two `SDOT`s: four-lane i32 sums of 16 + 16 signed-byte products.
/// The `vdotq_s32` intrinsic is not stable yet (Rust 1.95), so the
/// instruction is written out; `sdot` reads only its registers.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
#[inline]
unsafe fn sdot2(
    a0: core::arch::aarch64::int8x16_t,
    b0: core::arch::aarch64::int8x16_t,
    a1: core::arch::aarch64::int8x16_t,
    b1: core::arch::aarch64::int8x16_t,
) -> core::arch::aarch64::int32x4_t {
    use core::arch::aarch64::*;
    let mut acc: int32x4_t = vdupq_n_s32(0);
    // SAFETY: pure register arithmetic on NEON vector operands; the
    // `dotprod` feature the mnemonic needs is enabled on this function
    // and checked at runtime by the caller.
    unsafe {
        core::arch::asm!(
            "sdot {acc:v}.4s, {a0:v}.16b, {b0:v}.16b",
            "sdot {acc:v}.4s, {a1:v}.16b, {b1:v}.16b",
            acc = inout(vreg) acc,
            a0 = in(vreg) a0,
            b0 = in(vreg) b0,
            a1 = in(vreg) a1,
            b1 = in(vreg) b1,
            options(pure, nomem, nostack),
        );
    }
    acc
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
unsafe fn dot_q8_0_q8_neon(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    use core::arch::aarch64::*;

    let w_ptr = weight_row.as_ptr();
    let n = xq.len();
    let groups = n / 4;

    // SAFETY: every read stays within `weight_row` (n * 34 bytes) and
    // `xq` (n blocks), which the caller asserts; the i8 loads are
    // unaligned-tolerant `vld1q`.
    unsafe {
        let mut acc = vdupq_n_f32(0.0);
        for g in 0..groups {
            let mut sums = [0i32; 4];
            let mut scales = [0f32; 4];
            for k in 0..4 {
                let b = g * 4 + k;
                let base = w_ptr.add(b * 34);
                let d_bits = u16::from_le_bytes([*base, *base.add(1)]);
                scales[k] = half::f16::from_bits(d_bits).to_f32() * xq[b].d;
                let w_lo = vld1q_s8(base.add(2) as *const i8);
                let w_hi = vld1q_s8(base.add(18) as *const i8);
                let x_lo = vld1q_s8(xq[b].q.as_ptr());
                let x_hi = vld1q_s8(xq[b].q.as_ptr().add(16));
                sums[k] = vaddvq_s32(sdot2(w_lo, x_lo, w_hi, x_hi));
            }
            let svec = vcvtq_f32_s32(vld1q_s32(sums.as_ptr()));
            let dvec = vld1q_f32(scales.as_ptr());
            acc = vfmaq_f32(acc, dvec, svec);
        }
        let mut lanes = [0f32; 4];
        vst1q_f32(lanes.as_mut_ptr(), acc);
        for b in groups * 4..n {
            let base = w_ptr.add(b * 34);
            let d_bits = u16::from_le_bytes([*base, *base.add(1)]);
            let d = half::f16::from_bits(d_bits).to_f32() * xq[b].d;
            let w_lo = vld1q_s8(base.add(2) as *const i8);
            let w_hi = vld1q_s8(base.add(18) as *const i8);
            let x_lo = vld1q_s8(xq[b].q.as_ptr());
            let x_hi = vld1q_s8(xq[b].q.as_ptr().add(16));
            let s = vaddvq_s32(sdot2(w_lo, x_lo, w_hi, x_hi));
            lanes[b % 4] = d.mul_add(s as f32, lanes[b % 4]);
        }
        (lanes[0] + lanes[1]) + (lanes[2] + lanes[3])
    }
}

// =========================================================================
// Q4_K JIT dot product
// =========================================================================
//
// Q4_K layout per 256-element block (144 bytes):
//     f16 d | f16 dmin | 12 B packed (8 × 6-bit scales + 8 × 6-bit mins)
//                     | 128 B qs (32 elements per sub-block, 2-per-byte)
//
// For sub-block `is` with packed 6-bit scale `sc` and 6-bit min `m`, the
// dequantized element is `y = d * sc * q - dmin * m`. The dot product
// against `x` per sub-block then decomposes as
//     d * sc * Σ q[l] * x[l]  -  dmin * m * Σ x[l]
// so we only need running sums `sum_qx` and `sum_x` per sub-block.
//
// Quants are 4-bit unsigned (0..15). Each 32-byte chunk of `qs` carries the
// low nibbles for sub-block `is` (32 elements) and the high nibbles for
// sub-block `is + 1` (32 elements). Eight sub-blocks per block × 32 elements
// = 256 elements per block ✓.

/// Inner product of a Q4_K-quantized weight row and an f32 vector.
///
/// `weight_row` is `blocks_per_row * 144` bytes. `x` has length
/// `blocks_per_row * 256`.
#[inline]
pub fn dot_q4_k_x_f32(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 144);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is always available on aarch64.
        return unsafe { dot_q4_k_x_f32_neon(weight_row, blocks_per_row, x) };
    }
    #[allow(unreachable_code)]
    {
        dot_q4_k_x_f32_scalar(weight_row, blocks_per_row, x)
    }
}

pub fn dot_q4_k_x_f32_scalar(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 144);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    let mut total = 0.0_f32;
    for b in 0..blocks_per_row {
        let block = &weight_row[b * 144..(b + 1) * 144];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let dmin = half::f16::from_bits(u16::from_le_bytes([block[2], block[3]])).to_f32();
        let scales = &block[4..16];
        let qs = &block[16..144];
        let x_base = b * 256;

        for outer in 0..4 {
            let is = outer * 2;
            let (sc1, m1) = scale_min_q4_k(is, scales);
            let (sc2, m2) = scale_min_q4_k(is + 1, scales);
            let qs_chunk = &qs[outer * 32..(outer + 1) * 32];

            // Sub-block is: low nibbles, against x[outer*64 + 0..32].
            let mut sum_qx_1 = 0.0f32;
            let mut sum_x_1 = 0.0f32;
            for l in 0..32 {
                let q = (qs_chunk[l] & 0x0F) as f32;
                let xv = x[x_base + outer * 64 + l];
                sum_qx_1 += q * xv;
                sum_x_1 += xv;
            }
            total += d * (sc1 as f32) * sum_qx_1 - dmin * (m1 as f32) * sum_x_1;

            // Sub-block is+1: high nibbles, against x[outer*64 + 32..64].
            let mut sum_qx_2 = 0.0f32;
            let mut sum_x_2 = 0.0f32;
            for l in 0..32 {
                let q = (qs_chunk[l] >> 4) as f32;
                let xv = x[x_base + outer * 64 + 32 + l];
                sum_qx_2 += q * xv;
                sum_x_2 += xv;
            }
            total += d * (sc2 as f32) * sum_qx_2 - dmin * (m2 as f32) * sum_x_2;
        }
    }
    total
}

/// Batched Q4_K dot: one weight row against B distinct x vectors.
///
/// `x` is `[batch * n_in]` row-major (sessions concatenated);
/// `out` is `[batch]`. Each Q4_K block (256 elements / 144 bytes)
/// gets its scale/min/quants decoded **once** and reused across all
/// `batch` accumulators. That's the amortization win: per-block
/// decode cost is `O(scale_decode + 64 nibble_extract)`, replicated
/// `1×` instead of `B×`.
pub fn dot_q4_k_x_f32_batched_scalar(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 144);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    for blk in 0..blocks_per_row {
        let block = &weight_row[blk * 144..(blk + 1) * 144];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let dmin = half::f16::from_bits(u16::from_le_bytes([block[2], block[3]])).to_f32();
        let scales = &block[4..16];
        let qs = &block[16..144];

        for outer in 0..4 {
            let is = outer * 2;
            let (sc1, m1) = scale_min_q4_k(is, scales);
            let (sc2, m2) = scale_min_q4_k(is + 1, scales);
            let qs_chunk = &qs[outer * 32..(outer + 1) * 32];

            // Decode this outer iteration's 64 quants once.
            let mut quants_lo = [0.0_f32; 32];
            let mut quants_hi = [0.0_f32; 32];
            for l in 0..32 {
                quants_lo[l] = (qs_chunk[l] & 0x0F) as f32;
                quants_hi[l] = (qs_chunk[l] >> 4) as f32;
            }

            let d1 = d * (sc1 as f32);
            let m1f = dmin * (m1 as f32);
            let d2 = d * (sc2 as f32);
            let m2f = dmin * (m2 as f32);

            for b in 0..batch {
                let x_base = b * n_in + blk * 256;

                // Sub-block `is`: low nibbles, x[outer*64 + 0..32].
                let mut sum_qx_1 = 0.0_f32;
                let mut sum_x_1 = 0.0_f32;
                for l in 0..32 {
                    let xv = x[x_base + outer * 64 + l];
                    sum_qx_1 += quants_lo[l] * xv;
                    sum_x_1 += xv;
                }
                out[b] += d1 * sum_qx_1 - m1f * sum_x_1;

                // Sub-block `is+1`: high nibbles, x[outer*64 + 32..64].
                let mut sum_qx_2 = 0.0_f32;
                let mut sum_x_2 = 0.0_f32;
                for l in 0..32 {
                    let xv = x[x_base + outer * 64 + 32 + l];
                    sum_qx_2 += quants_hi[l] * xv;
                    sum_x_2 += xv;
                }
                out[b] += d2 * sum_qx_2 - m2f * sum_x_2;
            }
        }
    }
}

/// Public entry — dispatches to the NEON-broadcast path on aarch64
/// and the scalar path elsewhere. Same signature as the scalar
/// reference.
#[inline]
pub fn dot_q4_k_x_f32_batched(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: pointer arithmetic stays within slice bounds (the
        // scalar reference's debug_asserts cover the same invariants).
        return unsafe { dot_q4_k_x_f32_batched_neon(weight_row, blocks_per_row, x, out, batch) };
    }
    #[allow(unreachable_code)]
    {
        dot_q4_k_x_f32_batched_scalar(weight_row, blocks_per_row, x, out, batch)
    }
}

/// NEON-broadcast batched Q4_K dot.
///
/// Per outer iteration of every block:
/// 1. Decode 64 quants once (32 low nibbles → sub-block `is`, 32
///    high nibbles → sub-block `is+1`); widen to 16 × f32x4.
/// 2. Pre-fold `d * scale_is` into the 8 low-nibble vectors and
///    `d * scale_{is+1}` into the 8 high-nibble vectors. The dmin
///    term is folded into two scalars (`dm_m1`, `dm_m2`) applied
///    after each sub-block's `sum_x` reduce.
/// 3. For each batch element b: load 64 floats of `x[b]`, FMA into
///    `qx1` and `qx2` accumulators, sum-reduce `sx1`/`sx2` for the
///    `sum_x` terms.
/// 4. `out[b] += sum_qx_1 - dm_m1 * sum_x_1 + sum_qx_2 - dm_m2 * sum_x_2`.
///
/// Compared to the scalar batched kernel, the win comes from: (a)
/// the per-block widen + scale folding is done once before the
/// per-batch loop instead of being decoded from a `[f32; 32]` stack
/// array each batch; (b) FMA instructions vs separate mul + add;
/// (c) the dmin term collapses to a single scalar per sub-block,
/// removing one chain of multiplies from the inner loop.
#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q4_k_x_f32_batched_neon(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    use core::arch::aarch64::*;
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 144);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    let w_ptr = weight_row.as_ptr();
    let x_base_ptr = x.as_ptr();

    // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
    // block) x offsets stay in `x`; per-block scale dispatch reads
    // bytes from the 12-byte scales region inside each block.
    unsafe {
        let low_mask = vdupq_n_u8(0x0F);

        for blk in 0..blocks_per_row {
            let block_ptr = w_ptr.add(blk * 144);
            let d =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr, *block_ptr.add(1)])).to_f32();
            let dmin =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr.add(2), *block_ptr.add(3)]))
                    .to_f32();
            let scales = core::slice::from_raw_parts(block_ptr.add(4), 12);
            let qs_ptr = block_ptr.add(16);

            for outer in 0..4 {
                let (sc1, m1) = scale_min_q4_k(outer * 2, scales);
                let (sc2, m2) = scale_min_q4_k(outer * 2 + 1, scales);

                let qs_off = outer * 32;
                let q_lo16 = vld1q_u8(qs_ptr.add(qs_off));
                let q_hi16 = vld1q_u8(qs_ptr.add(qs_off + 16));

                let low_a = vandq_u8(q_lo16, low_mask);
                let low_b = vandq_u8(q_hi16, low_mask);
                let high_a = vshrq_n_u8::<4>(q_lo16);
                let high_b = vshrq_n_u8::<4>(q_hi16);

                let l_a = widen_u8x16_to_f32x4_quad(low_a);
                let l_b = widen_u8x16_to_f32x4_quad(low_b);
                let h_a = widen_u8x16_to_f32x4_quad(high_a);
                let h_b = widen_u8x16_to_f32x4_quad(high_b);

                // Pre-fold d * scale_is into the 8 low-nibble vectors
                // and d * scale_{is+1} into the 8 high-nibble vectors.
                // After folding, the inner per-batch FMA chain directly
                // accumulates the d*sc*q*x contribution; the dmin*m*sum_x
                // correction collapses to one scalar multiply per
                // sub-block.
                let d_sc1 = vdupq_n_f32(d * sc1 as f32);
                let d_sc2 = vdupq_n_f32(d * sc2 as f32);
                let dm_m1 = dmin * m1 as f32;
                let dm_m2 = dmin * m2 as f32;

                let la0 = vmulq_f32(l_a[0], d_sc1);
                let la1 = vmulq_f32(l_a[1], d_sc1);
                let la2 = vmulq_f32(l_a[2], d_sc1);
                let la3 = vmulq_f32(l_a[3], d_sc1);
                let lb0 = vmulq_f32(l_b[0], d_sc1);
                let lb1 = vmulq_f32(l_b[1], d_sc1);
                let lb2 = vmulq_f32(l_b[2], d_sc1);
                let lb3 = vmulq_f32(l_b[3], d_sc1);

                let ha0 = vmulq_f32(h_a[0], d_sc2);
                let ha1 = vmulq_f32(h_a[1], d_sc2);
                let ha2 = vmulq_f32(h_a[2], d_sc2);
                let ha3 = vmulq_f32(h_a[3], d_sc2);
                let hb0 = vmulq_f32(h_b[0], d_sc2);
                let hb1 = vmulq_f32(h_b[1], d_sc2);
                let hb2 = vmulq_f32(h_b[2], d_sc2);
                let hb3 = vmulq_f32(h_b[3], d_sc2);

                let x_off_outer = outer * 64;

                for b in 0..batch {
                    let x_ptr = x_base_ptr.add(b * n_in + blk * 256 + x_off_outer);

                    let x0 = vld1q_f32(x_ptr.add(0));
                    let x1 = vld1q_f32(x_ptr.add(4));
                    let x2 = vld1q_f32(x_ptr.add(8));
                    let x3 = vld1q_f32(x_ptr.add(12));
                    let x4 = vld1q_f32(x_ptr.add(16));
                    let x5 = vld1q_f32(x_ptr.add(20));
                    let x6 = vld1q_f32(x_ptr.add(24));
                    let x7 = vld1q_f32(x_ptr.add(28));

                    // sum_qx_1 (already scaled by d*sc1) for sub-block `is`.
                    let mut qx1 = vmulq_f32(la0, x0);
                    qx1 = vfmaq_f32(qx1, la1, x1);
                    qx1 = vfmaq_f32(qx1, la2, x2);
                    qx1 = vfmaq_f32(qx1, la3, x3);
                    qx1 = vfmaq_f32(qx1, lb0, x4);
                    qx1 = vfmaq_f32(qx1, lb1, x5);
                    qx1 = vfmaq_f32(qx1, lb2, x6);
                    qx1 = vfmaq_f32(qx1, lb3, x7);
                    let sx1 = vaddq_f32(
                        vaddq_f32(vaddq_f32(x0, x1), vaddq_f32(x2, x3)),
                        vaddq_f32(vaddq_f32(x4, x5), vaddq_f32(x6, x7)),
                    );

                    let x8 = vld1q_f32(x_ptr.add(32));
                    let x9 = vld1q_f32(x_ptr.add(36));
                    let xa = vld1q_f32(x_ptr.add(40));
                    let xb = vld1q_f32(x_ptr.add(44));
                    let xc = vld1q_f32(x_ptr.add(48));
                    let xd = vld1q_f32(x_ptr.add(52));
                    let xe = vld1q_f32(x_ptr.add(56));
                    let xf = vld1q_f32(x_ptr.add(60));

                    // sum_qx_2 (already scaled by d*sc2) for sub-block `is+1`.
                    let mut qx2 = vmulq_f32(ha0, x8);
                    qx2 = vfmaq_f32(qx2, ha1, x9);
                    qx2 = vfmaq_f32(qx2, ha2, xa);
                    qx2 = vfmaq_f32(qx2, ha3, xb);
                    qx2 = vfmaq_f32(qx2, hb0, xc);
                    qx2 = vfmaq_f32(qx2, hb1, xd);
                    qx2 = vfmaq_f32(qx2, hb2, xe);
                    qx2 = vfmaq_f32(qx2, hb3, xf);
                    let sx2 = vaddq_f32(
                        vaddq_f32(vaddq_f32(x8, x9), vaddq_f32(xa, xb)),
                        vaddq_f32(vaddq_f32(xc, xd), vaddq_f32(xe, xf)),
                    );

                    let sum_qx_1 = vaddvq_f32(qx1);
                    let sum_x_1 = vaddvq_f32(sx1);
                    let sum_qx_2 = vaddvq_f32(qx2);
                    let sum_x_2 = vaddvq_f32(sx2);

                    out[b] += sum_qx_1 - dm_m1 * sum_x_1 + sum_qx_2 - dm_m2 * sum_x_2;
                }
            }
        }
    }
}

/// Mirrors ggml's `get_scale_min_k4`. See `aalpaca-quant::q4_k`.
pub(crate) fn scale_min_q4_k(j: usize, s: &[u8]) -> (u8, u8) {
    if j < 4 {
        (s[j] & 0x3F, s[j + 4] & 0x3F)
    } else {
        let scale = (s[j + 4] & 0x0F) | ((s[j - 4] >> 6) << 4);
        let mn = (s[j + 4] >> 4) | ((s[j] >> 6) << 4);
        (scale, mn)
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q4_k_x_f32_neon(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    // SAFETY: pointer arithmetic stays within the slice's bounds (asserted above).
    unsafe {
        let mut total = 0.0_f32;
        for b in 0..blocks_per_row {
            let block_ptr = weight_row.as_ptr().add(b * 144);
            let d =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr, *block_ptr.add(1)])).to_f32();
            let dmin =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr.add(2), *block_ptr.add(3)]))
                    .to_f32();
            let scales = core::slice::from_raw_parts(block_ptr.add(4), 12);
            let qs_ptr = block_ptr.add(16);
            let x_block = x.as_ptr().add(b * 256);

            let low_mask = vdupq_n_u8(0x0F);

            for outer in 0..4 {
                let (sc1, m1) = scale_min_q4_k(outer * 2, scales);
                let (sc2, m2) = scale_min_q4_k(outer * 2 + 1, scales);

                // 32 qs bytes for this outer iteration.
                let qs_off = outer * 32;
                let q_lo16 = vld1q_u8(qs_ptr.add(qs_off));
                let q_hi16 = vld1q_u8(qs_ptr.add(qs_off + 16));

                // Low nibbles → sub-block is elements 0..32.
                let low_a = vandq_u8(q_lo16, low_mask);
                let low_b = vandq_u8(q_hi16, low_mask);
                // High nibbles → sub-block is+1 elements 0..32.
                let high_a = vshrq_n_u8::<4>(q_lo16);
                let high_b = vshrq_n_u8::<4>(q_hi16);

                // Widen each u8x16 to four u32x4 then convert to f32x4.
                let l_a = widen_u8x16_to_f32x4_quad(low_a);
                let l_b = widen_u8x16_to_f32x4_quad(low_b);
                let h_a = widen_u8x16_to_f32x4_quad(high_a);
                let h_b = widen_u8x16_to_f32x4_quad(high_b);

                // Load 64 x values: 16 f32x4 vectors total.
                let x_off = outer * 64;
                let x0 = vld1q_f32(x_block.add(x_off));
                let x1 = vld1q_f32(x_block.add(x_off + 4));
                let x2 = vld1q_f32(x_block.add(x_off + 8));
                let x3 = vld1q_f32(x_block.add(x_off + 12));
                let x4 = vld1q_f32(x_block.add(x_off + 16));
                let x5 = vld1q_f32(x_block.add(x_off + 20));
                let x6 = vld1q_f32(x_block.add(x_off + 24));
                let x7 = vld1q_f32(x_block.add(x_off + 28));
                let x8 = vld1q_f32(x_block.add(x_off + 32));
                let x9 = vld1q_f32(x_block.add(x_off + 36));
                let xa = vld1q_f32(x_block.add(x_off + 40));
                let xb = vld1q_f32(x_block.add(x_off + 44));
                let xc = vld1q_f32(x_block.add(x_off + 48));
                let xd = vld1q_f32(x_block.add(x_off + 52));
                let xe = vld1q_f32(x_block.add(x_off + 56));
                let xf = vld1q_f32(x_block.add(x_off + 60));

                // sum_qx and sum_x for sub-block `is` (low nibbles, x[0..32]).
                let mut qx1 = vmulq_f32(l_a[0], x0);
                qx1 = vfmaq_f32(qx1, l_a[1], x1);
                qx1 = vfmaq_f32(qx1, l_a[2], x2);
                qx1 = vfmaq_f32(qx1, l_a[3], x3);
                qx1 = vfmaq_f32(qx1, l_b[0], x4);
                qx1 = vfmaq_f32(qx1, l_b[1], x5);
                qx1 = vfmaq_f32(qx1, l_b[2], x6);
                qx1 = vfmaq_f32(qx1, l_b[3], x7);
                let sx1 = vaddq_f32(
                    vaddq_f32(vaddq_f32(x0, x1), vaddq_f32(x2, x3)),
                    vaddq_f32(vaddq_f32(x4, x5), vaddq_f32(x6, x7)),
                );

                // sum_qx and sum_x for sub-block `is+1` (high nibbles, x[32..64]).
                let mut qx2 = vmulq_f32(h_a[0], x8);
                qx2 = vfmaq_f32(qx2, h_a[1], x9);
                qx2 = vfmaq_f32(qx2, h_a[2], xa);
                qx2 = vfmaq_f32(qx2, h_a[3], xb);
                qx2 = vfmaq_f32(qx2, h_b[0], xc);
                qx2 = vfmaq_f32(qx2, h_b[1], xd);
                qx2 = vfmaq_f32(qx2, h_b[2], xe);
                qx2 = vfmaq_f32(qx2, h_b[3], xf);
                let sx2 = vaddq_f32(
                    vaddq_f32(vaddq_f32(x8, x9), vaddq_f32(xa, xb)),
                    vaddq_f32(vaddq_f32(xc, xd), vaddq_f32(xe, xf)),
                );

                let sum_qx_1 = vaddvq_f32(qx1);
                let sum_x_1 = vaddvq_f32(sx1);
                let sum_qx_2 = vaddvq_f32(qx2);
                let sum_x_2 = vaddvq_f32(sx2);

                total += d * (sc1 as f32) * sum_qx_1 - dmin * (m1 as f32) * sum_x_1;
                total += d * (sc2 as f32) * sum_qx_2 - dmin * (m2 as f32) * sum_x_2;
            }
        }
        total
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn widen_u8x16_to_f32x4_quad(
    v: core::arch::aarch64::uint8x16_t,
) -> [core::arch::aarch64::float32x4_t; 4] {
    use core::arch::aarch64::*;
    // SAFETY: lane-level access only — all intrinsics are total functions
    // on their inputs.
    unsafe {
        let v_lo = vmovl_u8(vget_low_u8(v));
        let v_hi = vmovl_high_u8(v);
        let q0 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(v_lo)));
        let q1 = vcvtq_f32_u32(vmovl_high_u16(v_lo));
        let q2 = vcvtq_f32_u32(vmovl_u16(vget_low_u16(v_hi)));
        let q3 = vcvtq_f32_u32(vmovl_high_u16(v_hi));
        [q0, q1, q2, q3]
    }
}

// =========================================================================
// Q4_K × Q8 activations: int8 dot products
// =========================================================================
//
// The same decomposition as the f32 kernel, per 32-element sub-block:
//     d · sc · Σ q·x  −  dmin · m · Σ x
// with `x` a `Q8Act` block (a scale `xd`, 32 signed bytes, their sum):
//     d · (sc · Σ q·xq) · xd  −  dmin · (m · Σ xq) · xd
// The two integer sums are exact (`sc · Σ q·xq` ≤ 63 · 32 · 15 · 127,
// under 2^24, so its f32 conversion is exact too); only the three
// float steps round, and the scalar reference performs them in the
// same order as the NEON path: eight running accumulators, one per
// sub-block position, a fused multiply-add with `d` then a fused
// multiply-subtract with `dmin`, lanes summed pairwise at the end.
//
// Per sub-block pair the NEON path is 4 loads, an AND, a shift and 4
// `SDOT`s over raw nibbles — against 16 widening ops and 16 FMAs in
// the f32 kernel. The weights are never widened.

/// Inner product of a Q4_K weight row (`xq.len() / 8 * 144` bytes: eight
/// `Q8Act` blocks per Q4_K super-block) and Q8 activations.
#[inline]
pub fn dot_q4_k_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(xq.len() % 8, 0);
    debug_assert_eq!(weight_row.len(), xq.len() / 8 * 144);
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            // SAFETY: the feature check above is what the target_feature
            // attribute requires; lengths are asserted.
            return unsafe { dot_q4_k_q8_neon(weight_row, xq) };
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::int8_available() {
            // SAFETY: `int8_available` checks avx512f, avx512bw, avx512vl
            // and avx512vnni, every feature the kernel enables; the kernel
            // asserts the row length its loads rely on.
            return unsafe { crate::matmul_avx512::dot_q4_k_q8(weight_row, xq) };
        }
    }
    dot_q4_k_q8_scalar(weight_row, xq)
}

/// Portable reference for [`dot_q4_k_q8`], bit-identical to the NEON and AVX-512 paths.
pub fn dot_q4_k_q8_scalar(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(xq.len() % 8, 0);
    debug_assert_eq!(weight_row.len(), xq.len() / 8 * 144);
    // Two accumulator sets by super-block parity, as the NEON path.
    let mut sets = [[0.0f32; 8]; 2];
    for (b, xblk) in xq.chunks_exact(8).enumerate() {
        let acc = &mut sets[b % 2];
        let block = &weight_row[b * 144..(b + 1) * 144];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let dmin = half::f16::from_bits(u16::from_le_bytes([block[2], block[3]])).to_f32();
        let scales = &block[4..16];
        let qs = &block[16..144];
        for outer in 0..4 {
            let chunk = &qs[outer * 32..(outer + 1) * 32];
            let xa = &xblk[outer * 2];
            let xb = &xblk[outer * 2 + 1];
            let mut dot_lo: i32 = 0;
            let mut dot_hi: i32 = 0;
            for l in 0..32 {
                dot_lo += ((chunk[l] & 0x0F) as i32) * (xa.q[l] as i32);
                dot_hi += ((chunk[l] >> 4) as i32) * (xb.q[l] as i32);
            }
            for (k, (x, dot)) in [(xa, dot_lo), (xb, dot_hi)].into_iter().enumerate() {
                let i = outer * 2 + k;
                let (sc, m) = scale_min_q4_k(i, scales);
                let p = ((sc as i32) * dot) as f32 * x.d;
                let pm = ((m as i32) * x.sum) as f32 * x.d;
                acc[i] = d.mul_add(p, acc[i]);
                acc[i] = (-dmin).mul_add(pm, acc[i]);
            }
        }
    }
    let acc: [f32; 8] = std::array::from_fn(|i| sets[0][i] + sets[1][i]);
    ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]))
}

/// The eight scales and mins of a Q4_K super-block as two pairs of
/// i32 vectors (sub-blocks 0..4 and 4..8), unpacked with 32-bit mask
/// arithmetic on the 12 packed bytes rather than a byte-wise loop: a
/// dozen integer ops in place of fifty, and the values land in vector
/// registers, so a sub-block's scale is a lane broadcast rather than a
/// general-register-to-vector move.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(crate) unsafe fn scales_mins_q4_k_neon(
    scales: *const u8,
) -> (
    [core::arch::aarch64::int32x4_t; 2],
    [core::arch::aarch64::int32x4_t; 2],
) {
    use core::arch::aarch64::*;
    const KMASK1: u32 = 0x3f3f3f3f;
    const KMASK2: u32 = 0x0f0f0f0f;
    const KMASK3: u32 = 0x03030303;
    // SAFETY: the caller points at 12 readable bytes; the rest is
    // register arithmetic.
    unsafe {
        let u0 = (scales as *const u32).read_unaligned();
        let u1 = (scales.add(4) as *const u32).read_unaligned();
        let u2 = (scales.add(8) as *const u32).read_unaligned();
        // Bytes 0..8: scales; bytes 8..16: mins — the layout ggml's
        // `get_scale_min_k4` reads element by element.
        let w3 = ((u2 >> 4) & KMASK2) | (((u1 >> 6) & KMASK3) << 4);
        let w1 = (u2 & KMASK2) | (((u0 >> 6) & KMASK3) << 4);
        let w2 = u1 & KMASK1;
        let w0 = u0 & KMASK1;
        let packed: [u32; 4] = [w0, w1, w2, w3];
        let bytes = vld1q_u8(packed.as_ptr() as *const u8);
        let sc16 = vmovl_u8(vget_low_u8(bytes));
        let mn16 = vmovl_high_u8(bytes);
        (
            [
                vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(sc16))),
                vreinterpretq_s32_u32(vmovl_high_u16(sc16)),
            ],
            [
                vreinterpretq_s32_u32(vmovl_u16(vget_low_u16(mn16))),
                vreinterpretq_s32_u32(vmovl_high_u16(mn16)),
            ],
        )
    }
}

/// The sixteen i8 scales of a Q6_K super-block as four i32 vectors.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(crate) unsafe fn q6_k_scales_neon(sc: *const i8) -> [core::arch::aarch64::int32x4_t; 4] {
    use core::arch::aarch64::*;
    // SAFETY: the caller points at 16 readable bytes.
    unsafe {
        let v = vld1q_s8(sc);
        let lo = vmovl_s8(vget_low_s8(v));
        let hi = vmovl_high_s8(v);
        [
            vmovl_s16(vget_low_s16(lo)),
            vmovl_high_s16(lo),
            vmovl_s16(vget_low_s16(hi)),
            vmovl_high_s16(hi),
        ]
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
unsafe fn dot_q4_k_q8_neon(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    use core::arch::aarch64::*;

    let w_ptr = weight_row.as_ptr();
    let blocks = xq.len() / 8;

    // SAFETY: every read stays within `weight_row` (blocks * 144 bytes)
    // and `xq` (8 blocks per super-block), which the caller asserts; the
    // byte loads are unaligned-tolerant `vld1q`.
    unsafe {
        let mask = vdupq_n_u8(0x0F);
        // Two accumulator sets, by super-block parity, so consecutive
        // super-blocks' fused multiply-adds overlap instead of
        // serialising on one register.
        let mut acc_lo = [vdupq_n_f32(0.0); 2];
        let mut acc_hi = [vdupq_n_f32(0.0); 2];
        macro_rules! super_block {
            ($b:expr, $set:literal) => {{
                let b = $b;
                let bp = w_ptr.add(b * 144);
                let d = half::f16::from_bits(u16::from_le_bytes([*bp, *bp.add(1)])).to_f32();
                let dmin =
                    half::f16::from_bits(u16::from_le_bytes([*bp.add(2), *bp.add(3)])).to_f32();
                let (sc, mn) = scales_mins_q4_k_neon(bp.add(4));
                let qs = bp.add(16);
                let xblk = &xq[b * 8..(b + 1) * 8];

                // Integer dots per sub-block, four lanes of partial sums each.
                let mut dots = [vdupq_n_s32(0); 8];
                for outer in 0..4 {
                    let q0 = vld1q_u8(qs.add(outer * 32));
                    let q1 = vld1q_u8(qs.add(outer * 32 + 16));
                    let lo0 = vreinterpretq_s8_u8(vandq_u8(q0, mask));
                    let lo1 = vreinterpretq_s8_u8(vandq_u8(q1, mask));
                    let hi0 = vreinterpretq_s8_u8(vshrq_n_u8::<4>(q0));
                    let hi1 = vreinterpretq_s8_u8(vshrq_n_u8::<4>(q1));
                    let xa = xblk[outer * 2].q.as_ptr();
                    let xb = xblk[outer * 2 + 1].q.as_ptr();
                    dots[outer * 2] = sdot2(lo0, vld1q_s8(xa), lo1, vld1q_s8(xa.add(16)));
                    dots[outer * 2 + 1] = sdot2(hi0, vld1q_s8(xb), hi1, vld1q_s8(xb.add(16)));
                }
                // Pairwise adds fold the four lanes of each sub-block's sum
                // into one lane: [Σd0, Σd1, Σd2, Σd3] and [Σd4 .. Σd7].
                let dots_lo =
                    vpaddq_s32(vpaddq_s32(dots[0], dots[1]), vpaddq_s32(dots[2], dots[3]));
                let dots_hi =
                    vpaddq_s32(vpaddq_s32(dots[4], dots[5]), vpaddq_s32(dots[6], dots[7]));

                let mut xd = [0f32; 8];
                let mut xs = [0i32; 8];
                for i in 0..8 {
                    xd[i] = xblk[i].d;
                    xs[i] = xblk[i].sum;
                }
                let xd_lo = vld1q_f32(xd.as_ptr());
                let xd_hi = vld1q_f32(xd.as_ptr().add(4));

                let p_lo = vmulq_f32(vcvtq_f32_s32(vmulq_s32(sc[0], dots_lo)), xd_lo);
                let p_hi = vmulq_f32(vcvtq_f32_s32(vmulq_s32(sc[1], dots_hi)), xd_hi);
                acc_lo[$set] = vfmaq_n_f32(acc_lo[$set], p_lo, d);
                acc_hi[$set] = vfmaq_n_f32(acc_hi[$set], p_hi, d);

                let pm_lo = vmulq_f32(
                    vcvtq_f32_s32(vmulq_s32(mn[0], vld1q_s32(xs.as_ptr()))),
                    xd_lo,
                );
                let pm_hi = vmulq_f32(
                    vcvtq_f32_s32(vmulq_s32(mn[1], vld1q_s32(xs.as_ptr().add(4)))),
                    xd_hi,
                );
                acc_lo[$set] = vfmsq_n_f32(acc_lo[$set], pm_lo, dmin);
                acc_hi[$set] = vfmsq_n_f32(acc_hi[$set], pm_hi, dmin);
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
        let acc_lo = vaddq_f32(acc_lo[0], acc_lo[1]);
        let acc_hi = vaddq_f32(acc_hi[0], acc_hi[1]);
        let mut lanes = [0f32; 8];
        vst1q_f32(lanes.as_mut_ptr(), acc_lo);
        vst1q_f32(lanes.as_mut_ptr().add(4), acc_hi);
        ((lanes[0] + lanes[1]) + (lanes[2] + lanes[3]))
            + ((lanes[4] + lanes[5]) + (lanes[6] + lanes[7]))
    }
}

// =========================================================================
// Q6_K × Q8 activations: int8 dot products
// =========================================================================
//
// Per 16-element sub-block `sb` with signed scale `sc` and quants
// `q = (ql | qh << 4) - 32` (see the Q6_K layout notes below):
//     d · sc · Σ q·x   →   d · (sc · Σ q·xq) · xd
// with `xq`, `xd` the `Q8Act` block holding the sub-block (two
// sub-blocks per activation block). `sc · Σ q·xq` is exact and under
// 2^24 (127 · 16 · 32 · 127), so its conversion is exact too; the one
// rounding step per sub-block is the fused multiply-add into one of
// sixteen running accumulators, the scalar reference does the same,
// and the lanes are summed in a fixed tree at the end.
//
// The quants are decoded exactly as the f32 kernel decodes them, four
// sub-blocks per pair of `ql` loads (low and high nibbles of the same
// bytes, with the four 2-bit slices of one `qh` load), then each
// sub-block is a single `SDOT` instead of six widening converts and
// four FMAs.

/// Inner product of a Q6_K weight row (`xq.len() / 8 * 210` bytes: eight
/// `Q8Act` blocks per Q6_K super-block) and Q8 activations.
#[inline]
pub fn dot_q6_k_q8(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(xq.len() % 8, 0);
    debug_assert_eq!(weight_row.len(), xq.len() / 8 * 210);
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            // SAFETY: the feature check above is what the target_feature
            // attribute requires; lengths are asserted.
            return unsafe { dot_q6_k_q8_neon(weight_row, xq) };
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::int8_available() {
            // SAFETY: `int8_available` checks avx512f, avx512bw, avx512vl
            // and avx512vnni, every feature the kernel enables; the kernel
            // asserts the row length its loads rely on.
            return unsafe { crate::matmul_avx512::dot_q6_k_q8(weight_row, xq) };
        }
    }
    dot_q6_k_q8_scalar(weight_row, xq)
}

/// Sum of sixteen lanes in the fixed tree every Q6_K int8 path uses.
#[inline]
pub(crate) fn sum16(a: &[f32; 16]) -> f32 {
    (((a[0] + a[1]) + (a[2] + a[3])) + ((a[4] + a[5]) + (a[6] + a[7])))
        + (((a[8] + a[9]) + (a[10] + a[11])) + ((a[12] + a[13]) + (a[14] + a[15])))
}

/// Portable reference for [`dot_q6_k_q8`], bit-identical to the NEON and AVX-512 paths.
pub fn dot_q6_k_q8_scalar(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    debug_assert_eq!(xq.len() % 8, 0);
    debug_assert_eq!(weight_row.len(), xq.len() / 8 * 210);
    let mut acc = [0.0f32; 16];
    for (b, xblk) in xq.chunks_exact(8).enumerate() {
        let block = &weight_row[b * 210..(b + 1) * 210];
        let ql = &block[0..128];
        let qh = &block[128..192];
        let sc = &block[192..208];
        let d = half::f16::from_bits(u16::from_le_bytes([block[208], block[209]])).to_f32();
        for half_n in 0..2 {
            let ql_off = half_n * 64;
            let qh_off = half_n * 32;
            for sb in 0..8 {
                let qidx = sb / 2;
                let l_start = (sb & 1) * 16;
                let ql_extra = (qidx & 1) * 32;
                let high_nibble = qidx >= 2;
                let qh_shift = (qidx * 2) as u32;
                // Sub-block `sb` of this half is elements
                // `half_n * 128 + sb * 16 ..+16`: activation block
                // `half_n * 4 + sb / 2`, at offset `l_start` within it.
                let x = &xblk[half_n * 4 + sb / 2];
                let mut dot: i32 = 0;
                for i in 0..16 {
                    let l = l_start + i;
                    let ql_byte = ql[ql_off + l + ql_extra];
                    let low_or_high = if high_nibble {
                        ql_byte >> 4
                    } else {
                        ql_byte & 0x0F
                    };
                    let high2 = (qh[qh_off + l] >> qh_shift) & 0x03;
                    let q = ((low_or_high | (high2 << 4)) as i32) - 32;
                    dot += q * (x.q[l_start + i] as i32);
                }
                let i = half_n * 8 + sb;
                let p = ((sc[i] as i8 as i32) * dot) as f32 * x.d;
                acc[i] = d.mul_add(p, acc[i]);
            }
        }
    }
    sum16(&acc)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
unsafe fn dot_q6_k_q8_neon(weight_row: &[u8], xq: &[Q8Act]) -> f32 {
    use core::arch::aarch64::*;

    let w_ptr = weight_row.as_ptr();
    let blocks = xq.len() / 8;

    // SAFETY: every read stays within `weight_row` (blocks * 210 bytes)
    // and `xq` (8 blocks per super-block), which the caller asserts; the
    // byte loads are unaligned-tolerant `vld1q`.
    unsafe {
        let low_mask = vdupq_n_u8(0x0F);
        let two_mask = vdupq_n_u8(0x03);
        let bias = vdupq_n_s8(32);
        let mut acc = [vdupq_n_f32(0.0); 4];
        for b in 0..blocks {
            let bp = w_ptr.add(b * 210);
            let ql_ptr = bp;
            let qh_ptr = bp.add(128);
            let sc_ptr = bp.add(192) as *const i8;
            let d = half::f16::from_bits(u16::from_le_bytes([*bp.add(208), *bp.add(209)])).to_f32();
            let xblk = &xq[b * 8..(b + 1) * 8];

            // Integer dots per sub-block (four lanes of partial sums).
            let mut dots = [vdupq_n_s32(0); 16];
            for half_n in 0..2 {
                let ql_off = half_n * 64;
                let qh_off = half_n * 32;
                for j in 0..2 {
                    let l_start = j * 16;
                    let ql_a = vld1q_u8(ql_ptr.add(ql_off + l_start));
                    let ql_b = vld1q_u8(ql_ptr.add(ql_off + l_start + 32));
                    let qh_v = vld1q_u8(qh_ptr.add(qh_off + l_start));
                    // qidx 0..4 → sub-blocks 2·qidx + j, quants:
                    //   0: ql_a low  | qh bits 0-1     1: ql_b low  | qh bits 2-3
                    //   2: ql_a high | qh bits 4-5     3: ql_b high | qh bits 6-7
                    let nib = [
                        vandq_u8(ql_a, low_mask),
                        vandq_u8(ql_b, low_mask),
                        vshrq_n_u8::<4>(ql_a),
                        vshrq_n_u8::<4>(ql_b),
                    ];
                    let hi = [
                        vandq_u8(qh_v, two_mask),
                        vandq_u8(vshrq_n_u8::<2>(qh_v), two_mask),
                        vandq_u8(vshrq_n_u8::<4>(qh_v), two_mask),
                        vshrq_n_u8::<6>(qh_v),
                    ];
                    for qidx in 0..4 {
                        let sb = qidx * 2 + j;
                        let combined = vorrq_u8(nib[qidx], vshlq_n_u8::<4>(hi[qidx]));
                        let signed = vsubq_s8(vreinterpretq_s8_u8(combined), bias);
                        let x = xblk[half_n * 4 + sb / 2].q.as_ptr().add(l_start);
                        dots[half_n * 8 + sb] = sdot1(signed, vld1q_s8(x));
                    }
                }
            }

            let mut xd = [0f32; 16];
            for (i, v) in xd.iter_mut().enumerate() {
                *v = xblk[i / 2].d;
            }
            let sc_lo = vmovl_s8(vld1_s8(sc_ptr));
            let sc_hi = vmovl_s8(vld1_s8(sc_ptr.add(8)));
            let sc = [
                vmovl_s16(vget_low_s16(sc_lo)),
                vmovl_high_s16(sc_lo),
                vmovl_s16(vget_low_s16(sc_hi)),
                vmovl_high_s16(sc_hi),
            ];
            for k in 0..4 {
                // Pairwise adds fold each sub-block's four lanes into one:
                // lanes [Σ dots[4k], .., Σ dots[4k+3]].
                let dv = vpaddq_s32(
                    vpaddq_s32(dots[k * 4], dots[k * 4 + 1]),
                    vpaddq_s32(dots[k * 4 + 2], dots[k * 4 + 3]),
                );
                let p = vmulq_f32(
                    vcvtq_f32_s32(vmulq_s32(sc[k], dv)),
                    vld1q_f32(xd.as_ptr().add(k * 4)),
                );
                acc[k] = vfmaq_n_f32(acc[k], p, d);
            }
        }
        let mut lanes = [0f32; 16];
        for k in 0..4 {
            vst1q_f32(lanes.as_mut_ptr().add(k * 4), acc[k]);
        }
        sum16(&lanes)
    }
}

/// One `SDOT`: four-lane i32 sums of 16 signed-byte products.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
#[inline]
unsafe fn sdot1(
    a: core::arch::aarch64::int8x16_t,
    b: core::arch::aarch64::int8x16_t,
) -> core::arch::aarch64::int32x4_t {
    use core::arch::aarch64::*;
    let mut acc: int32x4_t = vdupq_n_s32(0);
    // SAFETY: pure register arithmetic on NEON vector operands; the
    // `dotprod` feature the mnemonic needs is enabled on this function
    // and checked at runtime by the caller.
    unsafe {
        core::arch::asm!(
            "sdot {acc:v}.4s, {a:v}.16b, {b:v}.16b",
            acc = inout(vreg) acc,
            a = in(vreg) a,
            b = in(vreg) b,
            options(pure, nomem, nostack),
        );
    }
    acc
}

// =========================================================================
// Q3_K JIT dot product
// =========================================================================
//
// Q3_K layout per 256-element block (110 bytes):
//     hmask (32B)   high bit of each 3-bit signed quant
//   | qs    (64B)   low 2 bits of each quant, 4-per-byte (shifts 0/2/4/6)
//   | scales(12B)   16 6-bit signed scales (offset by -32)
//   | d    (f16)    super-block scale
//
// Per element:
//     correction = (hmask_bit ? 0 : 4)
//     q = ((qs[l] >> shift) & 0b11) - correction       // signed [-4, 3]
//     y = d * (scale_sb - 32) * q
//
// Each 128-element half `outer` reads qs[outer*32 .. outer*32 + 32] in four
// `j` runs of 32 elements (shifts 0, 2, 4, 6). The high bit of run `j` in
// half `outer` is bit `outer * 4 + j` of hmask[0..32] — one bit per 32-element
// run across the whole block, as in ggml's `dequantize_row_q3_K` (`m <<= 1`
// after every run).

/// Inner product of a Q3_K-quantized weight row and an f32 vector.
///
/// `weight_row` is `blocks_per_row * 110` bytes; `x` has length
/// `blocks_per_row * 256`.
#[inline]
pub fn dot_q3_k_x_f32(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 110);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is always available on aarch64.
        return unsafe { dot_q3_k_x_f32_neon(weight_row, blocks_per_row, x) };
    }
    #[allow(unreachable_code)]
    {
        dot_q3_k_x_f32_scalar(weight_row, blocks_per_row, x)
    }
}

pub fn dot_q3_k_x_f32_scalar(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 110);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    let mut total = 0.0_f32;
    for b in 0..blocks_per_row {
        let block = &weight_row[b * 110..(b + 1) * 110];
        let hmask = &block[0..32];
        let qs = &block[32..96];
        let scales_packed = &block[96..108];
        let d = half::f16::from_bits(u16::from_le_bytes([block[108], block[109]])).to_f32();
        let scales = aalpaca_quant_scales_q3_k(scales_packed);
        let x_base = b * 256;

        let mut out_pos = 0;
        let mut is = 0usize;
        for outer in 0..2 {
            let qs_off = outer * 32;

            for j in 0..4 {
                let shift = j * 2;
                // hmask bit for run `j` of half `outer`: one bit per run.
                let bit_mask: u8 = 1u8 << (outer * 4 + j);
                let sc_a = scales[is] as i32 - 32;
                let sc_b = scales[is + 1] as i32 - 32;
                is += 2;
                let d_a = d * sc_a as f32;
                let d_b = d * sc_b as f32;

                let mut sum_a = 0.0f32;
                for l in 0..16 {
                    let lo = ((qs[qs_off + l] >> shift) & 0x03) as i32;
                    let q = lo - if (hmask[l] & bit_mask) != 0 { 0 } else { 4 };
                    sum_a += q as f32 * x[x_base + out_pos + l];
                }
                total += d_a * sum_a;

                let mut sum_b = 0.0f32;
                for l in 0..16 {
                    let lo = ((qs[qs_off + 16 + l] >> shift) & 0x03) as i32;
                    let q = lo
                        - if (hmask[16 + l] & bit_mask) != 0 {
                            0
                        } else {
                            4
                        };
                    sum_b += q as f32 * x[x_base + out_pos + 16 + l];
                }
                total += d_b * sum_b;

                out_pos += 32;
            }
        }
    }
    total
}

/// Batched Q3_K dot: per-block scale unpacking happens 1× across all
/// `batch` accumulators. The hmask + qs + scales decode is the
/// expensive bit; the inner B loop just does 16 multiplies per
/// sub-block. Public entry [`dot_q3_k_x_f32_batched`] delegates here.
pub fn dot_q3_k_x_f32_batched_scalar(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 110);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    for blk in 0..blocks_per_row {
        let block = &weight_row[blk * 110..(blk + 1) * 110];
        let hmask = &block[0..32];
        let qs = &block[32..96];
        let scales_packed = &block[96..108];
        let d = half::f16::from_bits(u16::from_le_bytes([block[108], block[109]])).to_f32();
        let scales = aalpaca_quant_scales_q3_k(scales_packed);

        let mut is = 0usize;
        let mut out_pos = 0;
        for outer in 0..2 {
            let qs_off = outer * 32;

            for j in 0..4 {
                let shift = j * 2;
                // hmask bit for run `j` of half `outer`: one bit per run.
                let bit_mask: u8 = 1u8 << (outer * 4 + j);
                let sc_a = scales[is] as i32 - 32;
                let sc_b = scales[is + 1] as i32 - 32;
                is += 2;
                let d_a = d * sc_a as f32;
                let d_b = d * sc_b as f32;

                // Pre-extract sub-block A's 16 quants once.
                let mut q_a = [0.0_f32; 16];
                for l in 0..16 {
                    let lo = ((qs[qs_off + l] >> shift) & 0x03) as i32;
                    let qv = lo - if (hmask[l] & bit_mask) != 0 { 0 } else { 4 };
                    q_a[l] = qv as f32;
                }
                // Pre-extract sub-block B's 16 quants once.
                let mut q_b = [0.0_f32; 16];
                for l in 0..16 {
                    let lo = ((qs[qs_off + 16 + l] >> shift) & 0x03) as i32;
                    let qv = lo
                        - if (hmask[16 + l] & bit_mask) != 0 {
                            0
                        } else {
                            4
                        };
                    q_b[l] = qv as f32;
                }

                for b in 0..batch {
                    let x_base = b * n_in + blk * 256 + out_pos;
                    let mut sum_a = 0.0_f32;
                    for l in 0..16 {
                        sum_a += q_a[l] * x[x_base + l];
                    }
                    out[b] += d_a * sum_a;
                    let mut sum_b = 0.0_f32;
                    for l in 0..16 {
                        sum_b += q_b[l] * x[x_base + 16 + l];
                    }
                    out[b] += d_b * sum_b;
                }
                out_pos += 32;
            }
        }
    }
}

/// Public entry — dispatches to the NEON-broadcast path on aarch64
/// and the scalar path elsewhere.
#[inline]
pub fn dot_q3_k_x_f32_batched(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
        // block) x offsets stay in `x` (debug_asserts mirror the scalar
        // reference's invariants).
        return unsafe { dot_q3_k_x_f32_batched_neon(weight_row, blocks_per_row, x, out, batch) };
    }
    #[allow(unreachable_code)]
    {
        dot_q3_k_x_f32_batched_scalar(weight_row, blocks_per_row, x, out, batch)
    }
}

/// NEON-broadcast batched Q3_K dot.
///
/// Per (outer, j) iteration of every block:
/// 1. Decode 32 quants once: `(qs >> shift) & 0x03` → 0..3 lane
///    values; subtract a per-lane `4` correction where the
///    corresponding hmask bit is clear, leaving signed quants in
///    [-4, 3]. Widen to 8 × f32x4.
/// 2. Pre-fold `d * sc_a` into the 4 vectors for the lower half
///    and `d * sc_b` into the 4 for the upper half.
/// 3. For each batch element b: load 32 floats at out_pos, FMA into
///    sum_a / sum_b accumulators, reduce + add to `out[b]`.
#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q3_k_x_f32_batched_neon(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    use core::arch::aarch64::*;
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 110);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    let w_ptr = weight_row.as_ptr();
    let x_base_ptr = x.as_ptr();

    // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
    // block) x offsets stay in `x`; per-block scales come from the
    // packed 12-byte region via the same helper as the scalar
    // reference.
    unsafe {
        let two_bit_mask = vdupq_n_u8(0x03);
        let four = vdupq_n_s8(4);
        let zero_i8 = vdupq_n_s8(0);

        for blk in 0..blocks_per_row {
            let block_ptr = w_ptr.add(blk * 110);
            let hmask_ptr = block_ptr;
            let qs_ptr = block_ptr.add(32);
            let scales_packed = core::slice::from_raw_parts(block_ptr.add(96), 12);
            let d = half::f16::from_bits(u16::from_le_bytes([
                *block_ptr.add(108),
                *block_ptr.add(109),
            ]))
            .to_f32();
            let scales = aalpaca_quant_scales_q3_k(scales_packed);

            let hm_lo16 = vld1q_u8(hmask_ptr);
            let hm_hi16 = vld1q_u8(hmask_ptr.add(16));

            let mut out_pos = 0;
            let mut is = 0usize;
            for outer in 0..2 {
                let qs_off = outer * 32;
                let qs_a = vld1q_u8(qs_ptr.add(qs_off));
                let qs_b = vld1q_u8(qs_ptr.add(qs_off + 16));

                for j in 0..4 {
                    // hmask bit for run `j` of half `outer`: one bit per run.
                    let bit_mask = vdupq_n_u8(1u8 << (outer * 4 + j));
                    let hm_set_lo = vtstq_u8(hm_lo16, bit_mask);
                    let hm_set_hi = vtstq_u8(hm_hi16, bit_mask);
                    let corr_lo = vbslq_s8(hm_set_lo, zero_i8, four);
                    let corr_hi = vbslq_s8(hm_set_hi, zero_i8, four);

                    let sc_a = scales[is] as i32 - 32;
                    let sc_b = scales[is + 1] as i32 - 32;
                    is += 2;

                    let shifted_a = match j {
                        0 => qs_a,
                        1 => vshrq_n_u8::<2>(qs_a),
                        2 => vshrq_n_u8::<4>(qs_a),
                        3 => vshrq_n_u8::<6>(qs_a),
                        _ => unreachable!(),
                    };
                    let shifted_b = match j {
                        0 => qs_b,
                        1 => vshrq_n_u8::<2>(qs_b),
                        2 => vshrq_n_u8::<4>(qs_b),
                        3 => vshrq_n_u8::<6>(qs_b),
                        _ => unreachable!(),
                    };

                    let q_lo_u8 = vandq_u8(shifted_a, two_bit_mask);
                    let q_hi_u8 = vandq_u8(shifted_b, two_bit_mask);
                    let q_lo = vsubq_s8(vreinterpretq_s8_u8(q_lo_u8), corr_lo);
                    let q_hi = vsubq_s8(vreinterpretq_s8_u8(q_hi_u8), corr_hi);

                    let q_lo_i16_low = vmovl_s8(vget_low_s8(q_lo));
                    let q_lo_i16_high = vmovl_high_s8(q_lo);
                    let q_hi_i16_low = vmovl_s8(vget_low_s8(q_hi));
                    let q_hi_i16_high = vmovl_high_s8(q_hi);

                    let f_lo_0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_lo_i16_low)));
                    let f_lo_1 = vcvtq_f32_s32(vmovl_high_s16(q_lo_i16_low));
                    let f_lo_2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_lo_i16_high)));
                    let f_lo_3 = vcvtq_f32_s32(vmovl_high_s16(q_lo_i16_high));
                    let f_hi_0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_hi_i16_low)));
                    let f_hi_1 = vcvtq_f32_s32(vmovl_high_s16(q_hi_i16_low));
                    let f_hi_2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_hi_i16_high)));
                    let f_hi_3 = vcvtq_f32_s32(vmovl_high_s16(q_hi_i16_high));

                    // Pre-fold d * sc_a (lower 16) and d * sc_b (upper 16).
                    let d_sca = vdupq_n_f32(d * sc_a as f32);
                    let d_scb = vdupq_n_f32(d * sc_b as f32);
                    let fl0 = vmulq_f32(f_lo_0, d_sca);
                    let fl1 = vmulq_f32(f_lo_1, d_sca);
                    let fl2 = vmulq_f32(f_lo_2, d_sca);
                    let fl3 = vmulq_f32(f_lo_3, d_sca);
                    let fh0 = vmulq_f32(f_hi_0, d_scb);
                    let fh1 = vmulq_f32(f_hi_1, d_scb);
                    let fh2 = vmulq_f32(f_hi_2, d_scb);
                    let fh3 = vmulq_f32(f_hi_3, d_scb);

                    for b in 0..batch {
                        let x_ptr = x_base_ptr.add(b * n_in + blk * 256 + out_pos);

                        let x0 = vld1q_f32(x_ptr.add(0));
                        let x1 = vld1q_f32(x_ptr.add(4));
                        let x2 = vld1q_f32(x_ptr.add(8));
                        let x3 = vld1q_f32(x_ptr.add(12));
                        let x4 = vld1q_f32(x_ptr.add(16));
                        let x5 = vld1q_f32(x_ptr.add(20));
                        let x6 = vld1q_f32(x_ptr.add(24));
                        let x7 = vld1q_f32(x_ptr.add(28));

                        let mut sum_a = vmulq_f32(fl0, x0);
                        sum_a = vfmaq_f32(sum_a, fl1, x1);
                        sum_a = vfmaq_f32(sum_a, fl2, x2);
                        sum_a = vfmaq_f32(sum_a, fl3, x3);

                        let mut sum_b = vmulq_f32(fh0, x4);
                        sum_b = vfmaq_f32(sum_b, fh1, x5);
                        sum_b = vfmaq_f32(sum_b, fh2, x6);
                        sum_b = vfmaq_f32(sum_b, fh3, x7);

                        out[b] += vaddvq_f32(sum_a) + vaddvq_f32(sum_b);
                    }

                    out_pos += 32;
                }
            }
        }
    }
}

/// Local copy of `aalpaca-quant::q3_k::unpack_scales`, duplicated here to
/// keep the kernels crate free of an `aalpaca-quant` dep.
fn aalpaca_quant_scales_q3_k(packed: &[u8]) -> [u8; 16] {
    let mut s = [0u8; 16];
    for i in 0..16 {
        let low_byte_idx = i % 8;
        let low_nibble = if i < 8 {
            packed[low_byte_idx] & 0x0F
        } else {
            (packed[low_byte_idx] >> 4) & 0x0F
        };
        let high_byte_idx = 8 + (i % 4);
        let high_shift = (i / 4) * 2;
        let high_2 = (packed[high_byte_idx] >> high_shift) & 0x03;
        s[i] = low_nibble | (high_2 << 4);
    }
    s
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q3_k_x_f32_neon(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    // SAFETY: pointer arithmetic stays within the slice's bounds (asserted above).
    unsafe {
        let mut total = 0.0_f32;
        for b in 0..blocks_per_row {
            let block_ptr = weight_row.as_ptr().add(b * 110);
            let hmask_ptr = block_ptr;
            let qs_ptr = block_ptr.add(32);
            let scales_packed = core::slice::from_raw_parts(block_ptr.add(96), 12);
            let d = half::f16::from_bits(u16::from_le_bytes([
                *block_ptr.add(108),
                *block_ptr.add(109),
            ]))
            .to_f32();
            let scales = aalpaca_quant_scales_q3_k(scales_packed);
            let x_block = x.as_ptr().add(b * 256);

            // Load hmask once per block.
            let hm_lo16 = vld1q_u8(hmask_ptr);
            let hm_hi16 = vld1q_u8(hmask_ptr.add(16));

            let two_bit_mask = vdupq_n_u8(0x03);
            let four = vdupq_n_s8(4);
            let zero_i8 = vdupq_n_s8(0);

            let mut out_pos = 0;
            let mut is = 0usize;
            for outer in 0..2 {
                let qs_off = outer * 32;
                let qs_a = vld1q_u8(qs_ptr.add(qs_off));
                let qs_b = vld1q_u8(qs_ptr.add(qs_off + 16));

                for j in 0..4 {
                    // hmask bit for run `j` of half `outer`: one bit per run.
                    let bit_mask = vdupq_n_u8(1u8 << (outer * 4 + j));
                    // 0xFF where hmask bit is set, else 0x00.
                    let hm_set_lo = vtstq_u8(hm_lo16, bit_mask);
                    let hm_set_hi = vtstq_u8(hm_hi16, bit_mask);

                    // Per-element correction: 4 if bit is *clear*, 0 if set.
                    let corr_lo = vbslq_s8(hm_set_lo, zero_i8, four);
                    let corr_hi = vbslq_s8(hm_set_hi, zero_i8, four);

                    let sc_a = scales[is] as i32 - 32;
                    let sc_b = scales[is + 1] as i32 - 32;
                    is += 2;

                    // 4 shift positions: 0, 2, 4, 6. j is the compile-time
                    // unrollable constant for the const-generic vshrq_n_u8.
                    let shifted_a = match j {
                        0 => qs_a,
                        1 => vshrq_n_u8::<2>(qs_a),
                        2 => vshrq_n_u8::<4>(qs_a),
                        3 => vshrq_n_u8::<6>(qs_a),
                        _ => unreachable!(),
                    };
                    let shifted_b = match j {
                        0 => qs_b,
                        1 => vshrq_n_u8::<2>(qs_b),
                        2 => vshrq_n_u8::<4>(qs_b),
                        3 => vshrq_n_u8::<6>(qs_b),
                        _ => unreachable!(),
                    };

                    // q = (qs_bits & 0b11) as i8 - corr   (each lane in [-4, 3]).
                    let q_lo_u8 = vandq_u8(shifted_a, two_bit_mask);
                    let q_hi_u8 = vandq_u8(shifted_b, two_bit_mask);
                    let q_lo = vsubq_s8(vreinterpretq_s8_u8(q_lo_u8), corr_lo);
                    let q_hi = vsubq_s8(vreinterpretq_s8_u8(q_hi_u8), corr_hi);

                    // Widen i8x16 → i16x8 → i32x4 → f32x4. Each side splits
                    // into two f32x4 vectors over 16 lanes; lane 0..7 then 8..15.
                    let q_lo_i16_low = vmovl_s8(vget_low_s8(q_lo));
                    let q_lo_i16_high = vmovl_high_s8(q_lo);
                    let q_hi_i16_low = vmovl_s8(vget_low_s8(q_hi));
                    let q_hi_i16_high = vmovl_high_s8(q_hi);

                    let f_lo_0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_lo_i16_low)));
                    let f_lo_1 = vcvtq_f32_s32(vmovl_high_s16(q_lo_i16_low));
                    let f_lo_2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_lo_i16_high)));
                    let f_lo_3 = vcvtq_f32_s32(vmovl_high_s16(q_lo_i16_high));
                    let f_hi_0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_hi_i16_low)));
                    let f_hi_1 = vcvtq_f32_s32(vmovl_high_s16(q_hi_i16_low));
                    let f_hi_2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(q_hi_i16_high)));
                    let f_hi_3 = vcvtq_f32_s32(vmovl_high_s16(q_hi_i16_high));

                    // x for the 32 elements at out_pos..out_pos+32.
                    let x_off = out_pos;
                    let x0 = vld1q_f32(x_block.add(x_off));
                    let x1 = vld1q_f32(x_block.add(x_off + 4));
                    let x2 = vld1q_f32(x_block.add(x_off + 8));
                    let x3 = vld1q_f32(x_block.add(x_off + 12));
                    let x4 = vld1q_f32(x_block.add(x_off + 16));
                    let x5 = vld1q_f32(x_block.add(x_off + 20));
                    let x6 = vld1q_f32(x_block.add(x_off + 24));
                    let x7 = vld1q_f32(x_block.add(x_off + 28));

                    // First 16 elements use sc_a; second 16 use sc_b.
                    let mut sum_a = vmulq_f32(f_lo_0, x0);
                    sum_a = vfmaq_f32(sum_a, f_lo_1, x1);
                    sum_a = vfmaq_f32(sum_a, f_lo_2, x2);
                    sum_a = vfmaq_f32(sum_a, f_lo_3, x3);

                    let mut sum_b = vmulq_f32(f_hi_0, x4);
                    sum_b = vfmaq_f32(sum_b, f_hi_1, x5);
                    sum_b = vfmaq_f32(sum_b, f_hi_2, x6);
                    sum_b = vfmaq_f32(sum_b, f_hi_3, x7);

                    total += d * sc_a as f32 * vaddvq_f32(sum_a);
                    total += d * sc_b as f32 * vaddvq_f32(sum_b);

                    out_pos += 32;
                }
            }
        }
        total
    }
}

// =========================================================================
// Q5_K JIT dot product
// =========================================================================
//
// Q5_K layout per 256-element block (176 bytes):
//     d (f16), dmin (f16)
//   | scales (12B, same packing as Q4_K)
//   | qh (32B, high bit of each 5-bit quant; element e uses bit `e/32` of `qh[e%32]`)
//   | qs (128B, low 4 bits of each quant, 2-per-byte)
//
// Per element: y = d * sc[is] * q - dmin * mn[is]
//   where q = (low_nibble | (qh_bit << 4)) ∈ [0, 31].
//
// Outer iterates 4 times, each pass covering two sub-blocks `is, is+1`
// (so 64 elements). Sub-block `is` uses the low nibble of `qs[outer*32..]`
// and qh bit `is`; sub-block `is+1` uses the high nibble and qh bit `is+1`.

/// Inner product of a Q5_K-quantized weight row and an f32 vector.
///
/// `weight_row` is `blocks_per_row * 176` bytes; `x` has length
/// `blocks_per_row * 256`.
#[inline]
pub fn dot_q5_k_x_f32(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 176);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is always available on aarch64.
        return unsafe { dot_q5_k_x_f32_neon(weight_row, blocks_per_row, x) };
    }
    #[allow(unreachable_code)]
    {
        dot_q5_k_x_f32_scalar(weight_row, blocks_per_row, x)
    }
}

/// Batched Q5_K dot: per-block scale/min unpacking + qh+qs nibble
/// extraction happens 1× across `batch`. Pattern identical to the
/// Q4_K batched variant but with the 5-bit quant reconstruction
/// (qh low/high bit + qs low/high nibble).
pub fn dot_q5_k_x_f32_batched_scalar(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 176);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    for blk in 0..blocks_per_row {
        let block = &weight_row[blk * 176..(blk + 1) * 176];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let dmin = half::f16::from_bits(u16::from_le_bytes([block[2], block[3]])).to_f32();
        let scales = &block[4..16];
        let qh = &block[16..48];
        let qs = &block[48..176];

        for outer in 0..4 {
            let is = outer * 2;
            let (sc1, m1) = scale_min_q4_k(is, scales);
            let (sc2, m2) = scale_min_q4_k(is + 1, scales);
            let qs_chunk = &qs[outer * 32..(outer + 1) * 32];
            let bit_lo = is as u32;
            let bit_hi = (is + 1) as u32;

            // Decode sub-block-1's 32 quants once: low nibble + qh bit.
            let mut q_lo = [0.0_f32; 32];
            for l in 0..32 {
                let lo = (qs_chunk[l] & 0x0F) as u32;
                let hi = ((qh[l] as u32) >> bit_lo) & 1;
                q_lo[l] = (lo | (hi << 4)) as f32;
            }
            // Decode sub-block-2's 32 quants once: high nibble + qh bit.
            let mut q_hi = [0.0_f32; 32];
            for l in 0..32 {
                let lo = ((qs_chunk[l] >> 4) & 0x0F) as u32;
                let hi = ((qh[l] as u32) >> bit_hi) & 1;
                q_hi[l] = (lo | (hi << 4)) as f32;
            }

            let d1 = d * (sc1 as f32);
            let m1f = dmin * (m1 as f32);
            let d2 = d * (sc2 as f32);
            let m2f = dmin * (m2 as f32);

            for b in 0..batch {
                let x_base = b * n_in + blk * 256;

                let mut sum_qx_1 = 0.0_f32;
                let mut sum_x_1 = 0.0_f32;
                for l in 0..32 {
                    let xv = x[x_base + outer * 64 + l];
                    sum_qx_1 += q_lo[l] * xv;
                    sum_x_1 += xv;
                }
                out[b] += d1 * sum_qx_1 - m1f * sum_x_1;

                let mut sum_qx_2 = 0.0_f32;
                let mut sum_x_2 = 0.0_f32;
                for l in 0..32 {
                    let xv = x[x_base + outer * 64 + 32 + l];
                    sum_qx_2 += q_hi[l] * xv;
                    sum_x_2 += xv;
                }
                out[b] += d2 * sum_qx_2 - m2f * sum_x_2;
            }
        }
    }
}

/// Public entry — dispatches to the NEON-broadcast path on aarch64
/// and the scalar path elsewhere.
#[inline]
pub fn dot_q5_k_x_f32_batched(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
        // block) x offsets stay in `x` (debug_asserts mirror the scalar
        // reference's invariants).
        return unsafe { dot_q5_k_x_f32_batched_neon(weight_row, blocks_per_row, x, out, batch) };
    }
    #[allow(unreachable_code)]
    {
        dot_q5_k_x_f32_batched_scalar(weight_row, blocks_per_row, x, out, batch)
    }
}

/// NEON-broadcast batched Q5_K dot.
///
/// Layout matches the Q4_K NEON-broadcast kernel; the only
/// difference is the 5-bit quant reconstruction (low/high qs
/// nibble + qh bit `is` / `is+1` contributing the 5th bit).
///
/// Per outer iteration of every block:
/// 1. Build the low- and high-sub-block 5-bit quants via
///    `vorrq_u8(nibble, vandq_u8(vtstq_u8(qh, m_bit), hbit_mask))`.
/// 2. Widen to 16 × f32x4 and pre-fold `d * scale_is` into 8 vectors
///    for sub-block `is`; `d * scale_{is+1}` into 8 vectors for
///    sub-block `is+1`. dmin contributions collapse to two scalars
///    (`dm_m1`, `dm_m2`).
/// 3. For each batch element b: same per-batch loop as Q4_K — load
///    64 floats, FMA into qx1/qx2, sum-reduce sx1/sx2,
///    `out[b] += sum_qx_1 - dm_m1 * sum_x_1 + sum_qx_2 - dm_m2 * sum_x_2`.
#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q5_k_x_f32_batched_neon(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    use core::arch::aarch64::*;
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 176);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    let w_ptr = weight_row.as_ptr();
    let x_base_ptr = x.as_ptr();

    // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
    // block) x offsets stay in `x`; per-block scale dispatch reads
    // bytes from the 12-byte scales region inside each block.
    unsafe {
        let low_mask = vdupq_n_u8(0x0F);
        let hbit_mask = vdupq_n_u8(0x10);

        for blk in 0..blocks_per_row {
            let block_ptr = w_ptr.add(blk * 176);
            let d =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr, *block_ptr.add(1)])).to_f32();
            let dmin =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr.add(2), *block_ptr.add(3)]))
                    .to_f32();
            let scales = core::slice::from_raw_parts(block_ptr.add(4), 12);
            let qh_ptr = block_ptr.add(16);
            let qs_ptr = block_ptr.add(48);

            // qh stays constant across the 4 outer iterations; each
            // outer picks bits `is` and `is+1` from it.
            let qh_lo16 = vld1q_u8(qh_ptr);
            let qh_hi16 = vld1q_u8(qh_ptr.add(16));

            for outer in 0..4 {
                let is = outer * 2;
                let (sc1, m1) = scale_min_q4_k(is, scales);
                let (sc2, m2) = scale_min_q4_k(is + 1, scales);

                let m_bit_lo = vdupq_n_u8(1u8 << is);
                let m_bit_hi = vdupq_n_u8(1u8 << (is + 1));

                let qs_off = outer * 32;
                let q_lo16 = vld1q_u8(qs_ptr.add(qs_off));
                let q_hi16 = vld1q_u8(qs_ptr.add(qs_off + 16));

                let nibble_low_a = vandq_u8(q_lo16, low_mask);
                let nibble_low_b = vandq_u8(q_hi16, low_mask);
                let nibble_high_a = vshrq_n_u8::<4>(q_lo16);
                let nibble_high_b = vshrq_n_u8::<4>(q_hi16);

                let hb_low_a = vandq_u8(vtstq_u8(qh_lo16, m_bit_lo), hbit_mask);
                let hb_low_b = vandq_u8(vtstq_u8(qh_hi16, m_bit_lo), hbit_mask);
                let hb_high_a = vandq_u8(vtstq_u8(qh_lo16, m_bit_hi), hbit_mask);
                let hb_high_b = vandq_u8(vtstq_u8(qh_hi16, m_bit_hi), hbit_mask);

                let q_low_a = vorrq_u8(nibble_low_a, hb_low_a);
                let q_low_b = vorrq_u8(nibble_low_b, hb_low_b);
                let q_high_a = vorrq_u8(nibble_high_a, hb_high_a);
                let q_high_b = vorrq_u8(nibble_high_b, hb_high_b);

                let l_a = widen_u8x16_to_f32x4_quad(q_low_a);
                let l_b = widen_u8x16_to_f32x4_quad(q_low_b);
                let h_a = widen_u8x16_to_f32x4_quad(q_high_a);
                let h_b = widen_u8x16_to_f32x4_quad(q_high_b);

                // Pre-fold d * scale into the 8 + 8 widened vectors.
                let d_sc1 = vdupq_n_f32(d * sc1 as f32);
                let d_sc2 = vdupq_n_f32(d * sc2 as f32);
                let dm_m1 = dmin * m1 as f32;
                let dm_m2 = dmin * m2 as f32;

                let la0 = vmulq_f32(l_a[0], d_sc1);
                let la1 = vmulq_f32(l_a[1], d_sc1);
                let la2 = vmulq_f32(l_a[2], d_sc1);
                let la3 = vmulq_f32(l_a[3], d_sc1);
                let lb0 = vmulq_f32(l_b[0], d_sc1);
                let lb1 = vmulq_f32(l_b[1], d_sc1);
                let lb2 = vmulq_f32(l_b[2], d_sc1);
                let lb3 = vmulq_f32(l_b[3], d_sc1);

                let ha0 = vmulq_f32(h_a[0], d_sc2);
                let ha1 = vmulq_f32(h_a[1], d_sc2);
                let ha2 = vmulq_f32(h_a[2], d_sc2);
                let ha3 = vmulq_f32(h_a[3], d_sc2);
                let hb0 = vmulq_f32(h_b[0], d_sc2);
                let hb1 = vmulq_f32(h_b[1], d_sc2);
                let hb2 = vmulq_f32(h_b[2], d_sc2);
                let hb3 = vmulq_f32(h_b[3], d_sc2);

                let x_off_outer = outer * 64;

                for b in 0..batch {
                    let x_ptr = x_base_ptr.add(b * n_in + blk * 256 + x_off_outer);

                    let x0 = vld1q_f32(x_ptr.add(0));
                    let x1 = vld1q_f32(x_ptr.add(4));
                    let x2 = vld1q_f32(x_ptr.add(8));
                    let x3 = vld1q_f32(x_ptr.add(12));
                    let x4 = vld1q_f32(x_ptr.add(16));
                    let x5 = vld1q_f32(x_ptr.add(20));
                    let x6 = vld1q_f32(x_ptr.add(24));
                    let x7 = vld1q_f32(x_ptr.add(28));

                    let mut qx1 = vmulq_f32(la0, x0);
                    qx1 = vfmaq_f32(qx1, la1, x1);
                    qx1 = vfmaq_f32(qx1, la2, x2);
                    qx1 = vfmaq_f32(qx1, la3, x3);
                    qx1 = vfmaq_f32(qx1, lb0, x4);
                    qx1 = vfmaq_f32(qx1, lb1, x5);
                    qx1 = vfmaq_f32(qx1, lb2, x6);
                    qx1 = vfmaq_f32(qx1, lb3, x7);
                    let sx1 = vaddq_f32(
                        vaddq_f32(vaddq_f32(x0, x1), vaddq_f32(x2, x3)),
                        vaddq_f32(vaddq_f32(x4, x5), vaddq_f32(x6, x7)),
                    );

                    let x8 = vld1q_f32(x_ptr.add(32));
                    let x9 = vld1q_f32(x_ptr.add(36));
                    let xa = vld1q_f32(x_ptr.add(40));
                    let xb = vld1q_f32(x_ptr.add(44));
                    let xc = vld1q_f32(x_ptr.add(48));
                    let xd = vld1q_f32(x_ptr.add(52));
                    let xe = vld1q_f32(x_ptr.add(56));
                    let xf = vld1q_f32(x_ptr.add(60));

                    let mut qx2 = vmulq_f32(ha0, x8);
                    qx2 = vfmaq_f32(qx2, ha1, x9);
                    qx2 = vfmaq_f32(qx2, ha2, xa);
                    qx2 = vfmaq_f32(qx2, ha3, xb);
                    qx2 = vfmaq_f32(qx2, hb0, xc);
                    qx2 = vfmaq_f32(qx2, hb1, xd);
                    qx2 = vfmaq_f32(qx2, hb2, xe);
                    qx2 = vfmaq_f32(qx2, hb3, xf);
                    let sx2 = vaddq_f32(
                        vaddq_f32(vaddq_f32(x8, x9), vaddq_f32(xa, xb)),
                        vaddq_f32(vaddq_f32(xc, xd), vaddq_f32(xe, xf)),
                    );

                    let sum_qx_1 = vaddvq_f32(qx1);
                    let sum_x_1 = vaddvq_f32(sx1);
                    let sum_qx_2 = vaddvq_f32(qx2);
                    let sum_x_2 = vaddvq_f32(sx2);

                    out[b] += sum_qx_1 - dm_m1 * sum_x_1 + sum_qx_2 - dm_m2 * sum_x_2;
                }
            }
        }
    }
}

pub fn dot_q5_k_x_f32_scalar(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 176);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    let mut total = 0.0_f32;
    for b in 0..blocks_per_row {
        let block = &weight_row[b * 176..(b + 1) * 176];
        let d = half::f16::from_bits(u16::from_le_bytes([block[0], block[1]])).to_f32();
        let dmin = half::f16::from_bits(u16::from_le_bytes([block[2], block[3]])).to_f32();
        let scales = &block[4..16];
        let qh = &block[16..48];
        let qs = &block[48..176];
        let x_base = b * 256;

        for outer in 0..4 {
            let is = outer * 2;
            let (sc1, m1) = scale_min_q4_k(is, scales);
            let (sc2, m2) = scale_min_q4_k(is + 1, scales);
            let qs_chunk = &qs[outer * 32..(outer + 1) * 32];
            let bit_lo = is as u32;
            let bit_hi = (is + 1) as u32;

            let mut sum_qx_1 = 0.0f32;
            let mut sum_x_1 = 0.0f32;
            for l in 0..32 {
                let lo = (qs_chunk[l] & 0x0F) as u32;
                let hi = ((qh[l] as u32) >> bit_lo) & 1;
                let q = (lo | (hi << 4)) as f32;
                let xv = x[x_base + outer * 64 + l];
                sum_qx_1 += q * xv;
                sum_x_1 += xv;
            }
            total += d * (sc1 as f32) * sum_qx_1 - dmin * (m1 as f32) * sum_x_1;

            let mut sum_qx_2 = 0.0f32;
            let mut sum_x_2 = 0.0f32;
            for l in 0..32 {
                let lo = ((qs_chunk[l] >> 4) & 0x0F) as u32;
                let hi = ((qh[l] as u32) >> bit_hi) & 1;
                let q = (lo | (hi << 4)) as f32;
                let xv = x[x_base + outer * 64 + 32 + l];
                sum_qx_2 += q * xv;
                sum_x_2 += xv;
            }
            total += d * (sc2 as f32) * sum_qx_2 - dmin * (m2 as f32) * sum_x_2;
        }
    }
    total
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q5_k_x_f32_neon(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    // SAFETY: pointer arithmetic stays within the slice's bounds (asserted above).
    unsafe {
        let mut total = 0.0_f32;
        for b in 0..blocks_per_row {
            let block_ptr = weight_row.as_ptr().add(b * 176);
            let d =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr, *block_ptr.add(1)])).to_f32();
            let dmin =
                half::f16::from_bits(u16::from_le_bytes([*block_ptr.add(2), *block_ptr.add(3)]))
                    .to_f32();
            let scales = core::slice::from_raw_parts(block_ptr.add(4), 12);
            let qh_ptr = block_ptr.add(16);
            let qs_ptr = block_ptr.add(48);
            let x_block = x.as_ptr().add(b * 256);

            // Load both halves of qh once per block; the same 32 bytes are
            // consulted in every outer iteration with a different bit mask.
            let qh_lo16 = vld1q_u8(qh_ptr);
            let qh_hi16 = vld1q_u8(qh_ptr.add(16));

            let low_mask = vdupq_n_u8(0x0F);
            let hbit_mask = vdupq_n_u8(0x10);

            for outer in 0..4 {
                let is = outer * 2;
                let (sc1, m1) = scale_min_q4_k(is, scales);
                let (sc2, m2) = scale_min_q4_k(is + 1, scales);

                // qh bit selectors: bit `is` for sub-block `is`,
                // bit `is+1` for sub-block `is+1`.
                let m_bit_lo = vdupq_n_u8(1u8 << is);
                let m_bit_hi = vdupq_n_u8(1u8 << (is + 1));

                // 32 qs bytes for this outer iteration.
                let qs_off = outer * 32;
                let q_lo16 = vld1q_u8(qs_ptr.add(qs_off));
                let q_hi16 = vld1q_u8(qs_ptr.add(qs_off + 16));

                // Low nibbles → sub-block `is` elements 0..32.
                // High nibbles → sub-block `is+1` elements 0..32.
                let nibble_low_a = vandq_u8(q_lo16, low_mask);
                let nibble_low_b = vandq_u8(q_hi16, low_mask);
                let nibble_high_a = vshrq_n_u8::<4>(q_lo16);
                let nibble_high_b = vshrq_n_u8::<4>(q_hi16);

                // For each lane: 0xFF where bit is set in qh, else 0x00.
                // Then mask to 0x10 / 0x00, the 5th-bit contribution.
                let hb_low_a = vandq_u8(vtstq_u8(qh_lo16, m_bit_lo), hbit_mask);
                let hb_low_b = vandq_u8(vtstq_u8(qh_hi16, m_bit_lo), hbit_mask);
                let hb_high_a = vandq_u8(vtstq_u8(qh_lo16, m_bit_hi), hbit_mask);
                let hb_high_b = vandq_u8(vtstq_u8(qh_hi16, m_bit_hi), hbit_mask);

                // Final 5-bit quants in [0, 31].
                let q_low_a = vorrq_u8(nibble_low_a, hb_low_a);
                let q_low_b = vorrq_u8(nibble_low_b, hb_low_b);
                let q_high_a = vorrq_u8(nibble_high_a, hb_high_a);
                let q_high_b = vorrq_u8(nibble_high_b, hb_high_b);

                // Widen each u8x16 to four f32x4.
                let l_a = widen_u8x16_to_f32x4_quad(q_low_a);
                let l_b = widen_u8x16_to_f32x4_quad(q_low_b);
                let h_a = widen_u8x16_to_f32x4_quad(q_high_a);
                let h_b = widen_u8x16_to_f32x4_quad(q_high_b);

                // Load 64 x values: 16 f32x4 vectors total.
                let x_off = outer * 64;
                let x0 = vld1q_f32(x_block.add(x_off));
                let x1 = vld1q_f32(x_block.add(x_off + 4));
                let x2 = vld1q_f32(x_block.add(x_off + 8));
                let x3 = vld1q_f32(x_block.add(x_off + 12));
                let x4 = vld1q_f32(x_block.add(x_off + 16));
                let x5 = vld1q_f32(x_block.add(x_off + 20));
                let x6 = vld1q_f32(x_block.add(x_off + 24));
                let x7 = vld1q_f32(x_block.add(x_off + 28));
                let x8 = vld1q_f32(x_block.add(x_off + 32));
                let x9 = vld1q_f32(x_block.add(x_off + 36));
                let xa = vld1q_f32(x_block.add(x_off + 40));
                let xb = vld1q_f32(x_block.add(x_off + 44));
                let xc = vld1q_f32(x_block.add(x_off + 48));
                let xd = vld1q_f32(x_block.add(x_off + 52));
                let xe = vld1q_f32(x_block.add(x_off + 56));
                let xf = vld1q_f32(x_block.add(x_off + 60));

                // sum_qx and sum_x for sub-block `is` (low nibbles + qh bit `is`).
                let mut qx1 = vmulq_f32(l_a[0], x0);
                qx1 = vfmaq_f32(qx1, l_a[1], x1);
                qx1 = vfmaq_f32(qx1, l_a[2], x2);
                qx1 = vfmaq_f32(qx1, l_a[3], x3);
                qx1 = vfmaq_f32(qx1, l_b[0], x4);
                qx1 = vfmaq_f32(qx1, l_b[1], x5);
                qx1 = vfmaq_f32(qx1, l_b[2], x6);
                qx1 = vfmaq_f32(qx1, l_b[3], x7);
                let sx1 = vaddq_f32(
                    vaddq_f32(vaddq_f32(x0, x1), vaddq_f32(x2, x3)),
                    vaddq_f32(vaddq_f32(x4, x5), vaddq_f32(x6, x7)),
                );

                // sum_qx and sum_x for sub-block `is+1` (high nibbles + qh bit `is+1`).
                let mut qx2 = vmulq_f32(h_a[0], x8);
                qx2 = vfmaq_f32(qx2, h_a[1], x9);
                qx2 = vfmaq_f32(qx2, h_a[2], xa);
                qx2 = vfmaq_f32(qx2, h_a[3], xb);
                qx2 = vfmaq_f32(qx2, h_b[0], xc);
                qx2 = vfmaq_f32(qx2, h_b[1], xd);
                qx2 = vfmaq_f32(qx2, h_b[2], xe);
                qx2 = vfmaq_f32(qx2, h_b[3], xf);
                let sx2 = vaddq_f32(
                    vaddq_f32(vaddq_f32(x8, x9), vaddq_f32(xa, xb)),
                    vaddq_f32(vaddq_f32(xc, xd), vaddq_f32(xe, xf)),
                );

                let sum_qx_1 = vaddvq_f32(qx1);
                let sum_x_1 = vaddvq_f32(sx1);
                let sum_qx_2 = vaddvq_f32(qx2);
                let sum_x_2 = vaddvq_f32(sx2);

                total += d * (sc1 as f32) * sum_qx_1 - dmin * (m1 as f32) * sum_x_1;
                total += d * (sc2 as f32) * sum_qx_2 - dmin * (m2 as f32) * sum_x_2;
            }
        }
        total
    }
}

// =========================================================================
// Q6_K JIT dot product
// =========================================================================
//
// Q6_K layout per 256-element block (210 bytes):
//     ql (128B, low 4 bits of each quant, 2-per-byte)
//   | qh (64B, high 2 bits of each quant, 4-per-byte)
//   | sc (16B, signed-i8 scale per 16-element sub-block)
//   | d (f16, super-block scale)
//
// The dequantized element is `y = d * sc[sb] * q` where
//   q = (ql_nibble | (qh_pair << 4)) - 32  // signed range [-32, 31]
//
// Sub-blocks are 16 elements each (16 sub-blocks per block). Within a half
// of 128 elements, sub-blocks land contiguously in y:
//   sb 0 ↔ y[0..16],  sb 1 ↔ y[16..32],  …,  sb 7 ↔ y[112..128]
// but each sub-block reads its 16 quants from interleaved positions of `ql`
// and from one specific 2-bit slot in `qh`. See the per-sub-block index
// derivations inside the loop.

/// Inner product of a Q6_K-quantized weight row and an f32 vector.
///
/// `weight_row` is `blocks_per_row * 210` bytes; `x` has length
/// `blocks_per_row * 256`.
#[inline]
pub fn dot_q6_k_x_f32(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 210);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is base ARMv8; lengths are asserted.
        return unsafe { dot_q6_k_x_f32_neon(weight_row, blocks_per_row, x) };
    }
    #[allow(unreachable_code)]
    {
        dot_q6_k_x_f32_scalar(weight_row, blocks_per_row, x)
    }
}

/// Batched Q6_K dot: per-block ql/qh/scale read + per-sub-block
/// 16-quant decode happens 1× across `batch`. Q6_K's quant layout
/// (2×128 element halves, each split into 8 sub-blocks of 16
/// elements with its own scale) is the heaviest of the K-quants to
/// decode, so the amortization gain per block is the largest in the
/// family.
pub fn dot_q6_k_x_f32_batched_scalar(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 210);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    for blk in 0..blocks_per_row {
        let block = &weight_row[blk * 210..(blk + 1) * 210];
        let ql = &block[0..128];
        let qh = &block[128..192];
        let sc = &block[192..208]; // i8 scales
        let d = half::f16::from_bits(u16::from_le_bytes([block[208], block[209]])).to_f32();

        for half_n in 0..2 {
            let ql_off = half_n * 64;
            let qh_off = half_n * 32;
            let sc_off = half_n * 8;
            let y_off = half_n * 128;

            for sb in 0..8 {
                let qidx = sb / 2;
                let l_start = (sb & 1) * 16;
                let ql_extra = (qidx & 1) * 32;
                let high_nibble = qidx >= 2;
                let qh_shift = (qidx * 2) as u32;
                let sb_y_start = y_off + sb * 16;
                let scale = sc[sc_off + sb] as i8 as f32;

                // Pre-decode this sub-block's 16 quants once.
                let mut q = [0.0_f32; 16];
                for i in 0..16 {
                    let l = l_start + i;
                    let ql_byte = ql[ql_off + l + ql_extra];
                    let qh_byte = qh[qh_off + l];
                    let low_or_high = if high_nibble {
                        ql_byte >> 4
                    } else {
                        ql_byte & 0x0F
                    };
                    let high2 = (qh_byte >> qh_shift) & 0x03;
                    q[i] = (((low_or_high | (high2 << 4)) as i32) - 32) as f32;
                }

                let d_scale = d * scale;
                for b in 0..batch {
                    let x_base = b * n_in + blk * 256 + sb_y_start;
                    let mut sum_qx = 0.0_f32;
                    for i in 0..16 {
                        sum_qx += q[i] * x[x_base + i];
                    }
                    out[b] += d_scale * sum_qx;
                }
            }
        }
    }
}

/// Public entry — dispatches to the NEON-broadcast path on aarch64
/// and the scalar path elsewhere.
#[inline]
pub fn dot_q6_k_x_f32_batched(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
        // block) x offsets stay in `x` (debug_asserts mirror the scalar
        // reference's invariants).
        return unsafe { dot_q6_k_x_f32_batched_neon(weight_row, blocks_per_row, x, out, batch) };
    }
    #[allow(unreachable_code)]
    {
        dot_q6_k_x_f32_batched_scalar(weight_row, blocks_per_row, x, out, batch)
    }
}

/// NEON-broadcast batched Q6_K dot.
///
/// Per (block, half, sub-block) iteration:
/// 1. Load 16 ql bytes and 16 qh bytes for the sub-block once.
/// 2. Select the right nibble (low/high) from ql and the right
///    2-bit slice of qh based on `qidx`. Combine into 6-bit quants;
///    subtract the 32 centring bias.
/// 3. Widen i8x16 → 4 × f32x4; pre-fold `d * scale` into all four.
/// 4. For each batch element b: load 16 floats of `x[b]`, FMA into
///    one accumulator, reduce + add to `out[b]`.
///
/// Q6_K's per-sub-block decode is the heaviest of the K-quants
/// (nibble + 2-bit combine + centring), so the per-batch
/// amortization is the largest in the family — only 4 FMAs + 1
/// reduce per batch per sub-block, with the full decode happening
/// once.
#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q6_k_x_f32_batched_neon(
    weight_row: &[u8],
    blocks_per_row: usize,
    x: &[f32],
    out: &mut [f32],
    batch: usize,
) {
    use core::arch::aarch64::*;
    let n_in = blocks_per_row * 256;
    debug_assert_eq!(weight_row.len(), blocks_per_row * 210);
    debug_assert_eq!(x.len(), batch * n_in);
    debug_assert_eq!(out.len(), batch);

    for o in out.iter_mut() {
        *o = 0.0;
    }

    let w_ptr = weight_row.as_ptr();
    let x_base_ptr = x.as_ptr();

    // SAFETY: per-block byte offsets stay in `weight_row`; per-(batch,
    // block) x offsets stay in `x`; per-sub-block scale reads one i8
    // from the 16-byte scales region inside each block.
    unsafe {
        let low_mask = vdupq_n_u8(0x0F);
        let two_mask = vdupq_n_u8(0x03);
        let bias = vdupq_n_s8(32);

        for blk in 0..blocks_per_row {
            let block_ptr = w_ptr.add(blk * 210);
            let ql_ptr = block_ptr;
            let qh_ptr = block_ptr.add(128);
            let sc_ptr = block_ptr.add(192) as *const i8;
            let d = half::f16::from_bits(u16::from_le_bytes([
                *block_ptr.add(208),
                *block_ptr.add(209),
            ]))
            .to_f32();

            for half_n in 0..2 {
                let ql_off = half_n * 64;
                let qh_off = half_n * 32;
                let sc_off = half_n * 8;
                let y_off = half_n * 128;

                for sb in 0..8 {
                    let qidx = sb / 2;
                    let l_start = (sb & 1) * 16;
                    let ql_extra = (qidx & 1) * 32;
                    let high_nibble = qidx >= 2;
                    let qh_shift = (qidx * 2) as i32;
                    let sb_y_start = y_off + sb * 16;
                    let scale = *sc_ptr.add(sc_off + sb) as f32;

                    let ql_vec = vld1q_u8(ql_ptr.add(ql_off + l_start + ql_extra));
                    let qh_vec = vld1q_u8(qh_ptr.add(qh_off + l_start));

                    let nibbles = if high_nibble {
                        vshrq_n_u8::<4>(ql_vec)
                    } else {
                        vandq_u8(ql_vec, low_mask)
                    };
                    let qh_shifted = vshlq_u8(qh_vec, vdupq_n_s8(-qh_shift as i8));
                    let qh_bits = vandq_u8(qh_shifted, two_mask);
                    let combined = vorrq_u8(nibbles, vshlq_n_u8::<4>(qh_bits));
                    let signed = vsubq_s8(vreinterpretq_s8_u8(combined), bias);

                    let s_lo16 = vmovl_s8(vget_low_s8(signed));
                    let s_hi16 = vmovl_high_s8(signed);
                    let f0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(s_lo16)));
                    let f1 = vcvtq_f32_s32(vmovl_high_s16(s_lo16));
                    let f2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(s_hi16)));
                    let f3 = vcvtq_f32_s32(vmovl_high_s16(s_hi16));

                    // Pre-fold d * scale into the 4 quant vectors so
                    // the inner per-batch loop is purely vfma + reduce.
                    let d_scale = vdupq_n_f32(d * scale);
                    let q0s = vmulq_f32(f0, d_scale);
                    let q1s = vmulq_f32(f1, d_scale);
                    let q2s = vmulq_f32(f2, d_scale);
                    let q3s = vmulq_f32(f3, d_scale);

                    for b in 0..batch {
                        let x_ptr = x_base_ptr.add(b * n_in + blk * 256 + sb_y_start);
                        let x0 = vld1q_f32(x_ptr.add(0));
                        let x1 = vld1q_f32(x_ptr.add(4));
                        let x2 = vld1q_f32(x_ptr.add(8));
                        let x3 = vld1q_f32(x_ptr.add(12));
                        let mut acc = vmulq_f32(q0s, x0);
                        acc = vfmaq_f32(acc, q1s, x1);
                        acc = vfmaq_f32(acc, q2s, x2);
                        acc = vfmaq_f32(acc, q3s, x3);
                        out[b] += vaddvq_f32(acc);
                    }
                }
            }
        }
    }
}

pub fn dot_q6_k_x_f32_scalar(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    debug_assert_eq!(weight_row.len(), blocks_per_row * 210);
    debug_assert_eq!(x.len(), blocks_per_row * 256);
    let mut total = 0.0_f32;
    for b in 0..blocks_per_row {
        let block = &weight_row[b * 210..(b + 1) * 210];
        let ql = &block[0..128];
        let qh = &block[128..192];
        let sc = &block[192..208]; // i8 scales
        let d = half::f16::from_bits(u16::from_le_bytes([block[208], block[209]])).to_f32();
        let x_block = &x[b * 256..(b + 1) * 256];

        for half_n in 0..2 {
            let ql_off = half_n * 64;
            let qh_off = half_n * 32;
            let sc_off = half_n * 8;
            let y_off = half_n * 128;

            for sb in 0..8 {
                let qidx = sb / 2; // 0..4 → which of the 4 quants this half emits
                let l_start = (sb & 1) * 16; // 0 or 16
                let ql_extra = (qidx & 1) * 32; // q2,q4 read from ql[l+32]
                let high_nibble = qidx >= 2; // q3,q4 use ql high nibble
                let qh_shift = (qidx * 2) as u32; // 0, 2, 4, 6
                let sb_y_start = y_off + sb * 16;
                let scale = sc[sc_off + sb] as i8 as f32;

                let mut sum_qx = 0.0_f32;
                for i in 0..16 {
                    let l = l_start + i;
                    let ql_byte = ql[ql_off + l + ql_extra];
                    let qh_byte = qh[qh_off + l];
                    let low_or_high = if high_nibble {
                        ql_byte >> 4
                    } else {
                        ql_byte & 0x0F
                    };
                    let high2 = (qh_byte >> qh_shift) & 0x03;
                    let q = ((low_or_high | (high2 << 4)) as i32) - 32;
                    sum_qx += (q as f32) * x_block[sb_y_start + i];
                }
                total += d * scale * sum_qx;
            }
        }
    }
    total
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn dot_q6_k_x_f32_neon(weight_row: &[u8], blocks_per_row: usize, x: &[f32]) -> f32 {
    use core::arch::aarch64::*;

    // SAFETY: pointer arithmetic stays within the slice's asserted bounds.
    unsafe {
        let mut total = 0.0_f32;
        for b in 0..blocks_per_row {
            let block_ptr = weight_row.as_ptr().add(b * 210);
            let ql_ptr = block_ptr;
            let qh_ptr = block_ptr.add(128);
            let sc_ptr = block_ptr.add(192) as *const i8;
            let d = half::f16::from_bits(u16::from_le_bytes([
                *block_ptr.add(208),
                *block_ptr.add(209),
            ]))
            .to_f32();
            let x_block = x.as_ptr().add(b * 256);

            let low_mask = vdupq_n_u8(0x0F);
            let two_mask = vdupq_n_u8(0x03);
            let bias = vdupq_n_s8(32);

            for half_n in 0..2 {
                let ql_off = half_n * 64;
                let qh_off = half_n * 32;
                let sc_off = half_n * 8;
                let y_off = half_n * 128;

                for sb in 0..8 {
                    let qidx = sb / 2;
                    let l_start = (sb & 1) * 16;
                    let ql_extra = (qidx & 1) * 32;
                    let high_nibble = qidx >= 2;
                    let qh_shift = (qidx * 2) as i32;
                    let sb_y_start = y_off + sb * 16;
                    let scale = *sc_ptr.add(sc_off + sb) as f32;

                    // Load 16 ql bytes and 16 qh bytes.
                    let ql_vec = vld1q_u8(ql_ptr.add(ql_off + l_start + ql_extra));
                    let qh_vec = vld1q_u8(qh_ptr.add(qh_off + l_start));

                    // Extract the nibble half we care about.
                    let nibbles = if high_nibble {
                        vshrq_n_u8::<4>(ql_vec)
                    } else {
                        vandq_u8(ql_vec, low_mask)
                    };
                    // Extract the 2-bit slice of qh.
                    let qh_shifted = vshlq_u8(qh_vec, vdupq_n_s8(-qh_shift as i8));
                    let qh_bits = vandq_u8(qh_shifted, two_mask);
                    // Combine: nibbles | (qh_bits << 4), then subtract 32 to centre.
                    let combined = vorrq_u8(nibbles, vshlq_n_u8::<4>(qh_bits));
                    let signed = vsubq_s8(vreinterpretq_s8_u8(combined), bias);

                    // i8x16 → i16x8 × 2 → i32x4 × 4 → f32x4 × 4
                    let s_lo16 = vmovl_s8(vget_low_s8(signed));
                    let s_hi16 = vmovl_high_s8(signed);
                    let f0 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(s_lo16)));
                    let f1 = vcvtq_f32_s32(vmovl_high_s16(s_lo16));
                    let f2 = vcvtq_f32_s32(vmovl_s16(vget_low_s16(s_hi16)));
                    let f3 = vcvtq_f32_s32(vmovl_high_s16(s_hi16));

                    let x0 = vld1q_f32(x_block.add(sb_y_start));
                    let x1 = vld1q_f32(x_block.add(sb_y_start + 4));
                    let x2 = vld1q_f32(x_block.add(sb_y_start + 8));
                    let x3 = vld1q_f32(x_block.add(sb_y_start + 12));

                    let mut acc = vmulq_f32(f0, x0);
                    acc = vfmaq_f32(acc, f1, x1);
                    acc = vfmaq_f32(acc, f2, x2);
                    acc = vfmaq_f32(acc, f3, x3);
                    let sum_qx = vaddvq_f32(acc);

                    total += d * scale * sum_qx;
                }
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        let denom = a.abs().max(b.abs()).max(1.0);
        ((a - b).abs() / denom) < tol
    }

    #[test]
    fn matches_scalar_on_aligned_lengths() {
        // 2048 = 16 × 128; the SIMD path hits no tail.
        let a: Vec<f32> = (0..2048).map(|i| (i as f32) * 0.001 - 0.5).collect();
        let b: Vec<f32> = (0..2048).map(|i| ((i as f32) * 0.0007).sin()).collect();
        let expect = dot_f32_scalar(&a, &b);
        let actual = dot_f32(&a, &b);
        assert!(
            approx(actual, expect, 1e-4),
            "simd {actual} vs scalar {expect}"
        );
    }

    #[test]
    fn matches_scalar_on_unaligned_tails() {
        // Lengths that exercise the 4-wide tail (4..16) and the scalar tail (1..4).
        for n in [1, 3, 4, 5, 15, 16, 17, 31, 32, 33, 2049, 8195] {
            let a: Vec<f32> = (0..n).map(|i| (i as f32) * 0.01).collect();
            let b: Vec<f32> = (0..n).map(|i| (i as f32) * 0.02 + 0.1).collect();
            let expect = dot_f32_scalar(&a, &b);
            let actual = dot_f32(&a, &b);
            assert!(
                approx(actual, expect, 1e-4),
                "n={n}: simd {actual} vs scalar {expect}"
            );
        }
    }

    #[test]
    fn zero_inputs_give_zero() {
        let a = vec![0.0; 32];
        let b = vec![1.0; 32];
        assert_eq!(dot_f32(&a, &b), 0.0);
    }

    #[test]
    fn saxpy_matches_scalar_on_aligned() {
        let n = 128; // head_dim case
        let mut a_neon: Vec<f32> = (0..n).map(|i| i as f32 * 0.1).collect();
        let mut a_scalar = a_neon.clone();
        let x: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.003).sin()).collect();
        let alpha = 0.37;
        saxpy_inplace(&mut a_neon, alpha, &x);
        saxpy_inplace_scalar(&mut a_scalar, alpha, &x);
        for i in 0..n {
            assert!(
                (a_neon[i] - a_scalar[i]).abs() < 1e-5,
                "i={i}: neon {} vs scalar {}",
                a_neon[i],
                a_scalar[i]
            );
        }
    }

    #[test]
    fn saxpy_handles_unaligned_lengths() {
        for n in [
            1, 3, 4, 5, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 129, 2049, 8195,
        ] {
            let mut a: Vec<f32> = (0..n).map(|i| i as f32).collect();
            let x: Vec<f32> = (0..n).map(|i| (i as f32) * 0.5).collect();
            let mut want = a.clone();
            saxpy_inplace_scalar(&mut want, 1.5, &x);
            saxpy_inplace(&mut a, 1.5, &x);
            for i in 0..n {
                assert!(
                    (a[i] - want[i]).abs() < 1e-5,
                    "n={n} i={i}: {} vs {}",
                    a[i],
                    want[i]
                );
            }
        }
    }

    /// The CPU attention's two inner loops at every head width the engine
    /// runs (Gemma 4's global layers are 512 wide) and the standard
    /// lengths: `dot_f32` for Q·K and `saxpy_inplace` for the V sum, NEON
    /// or AVX-512 against scalar. The vector dot sums in a different order,
    /// so agreement is to the tolerance the tests above use, not bit for bit.
    #[test]
    fn attention_loops_match_scalar_at_every_head_width() {
        for n in [
            1, 3, 4, 5, 15, 16, 17, 31, 32, 33, 64, 96, 128, 256, 512, 2049, 8195,
        ] {
            let q: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.37).sin()).collect();
            let k: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.11).cos() * 0.5).collect();
            let (got, want) = (dot_f32(&q, &k), dot_f32_scalar(&q, &k));
            assert!(
                approx(got, want, 1e-4),
                "dot n={n}: simd {got} vs scalar {want}"
            );
            let mut acc: Vec<f32> = (0..n).map(|i| (i as f32) * 0.01 - 1.0).collect();
            let mut acc_s = acc.clone();
            saxpy_inplace(&mut acc, 0.173, &k);
            saxpy_inplace_scalar(&mut acc_s, 0.173, &k);
            for i in 0..n {
                assert!(
                    (acc[i] - acc_s[i]).abs() <= 1e-5 * acc_s[i].abs().max(1.0),
                    "saxpy n={n} i={i}: {} vs {}",
                    acc[i],
                    acc_s[i]
                );
            }
        }
    }

    #[test]
    fn saxpy_zero_alpha_is_noop() {
        let mut a = vec![1.5_f32; 32];
        let x = vec![100.0_f32; 32];
        saxpy_inplace(&mut a, 0.0, &x);
        assert!(a.iter().all(|&v| v == 1.5));
    }

    #[test]
    fn identity_picks_one() {
        let mut a = vec![0.0; 64];
        let b: Vec<f32> = (0..64).map(|i| i as f32).collect();
        a[37] = 1.0;
        assert_eq!(dot_f32(&a, &b), 37.0);
    }

    // ----- Q8_0 dot product -----

    /// Build a single Q8_0 block (34 bytes) from a scale and 32 i8 quants.
    fn q8_0_block(d: f32, q: [i8; 32]) -> [u8; 34] {
        let mut out = [0u8; 34];
        out[0..2].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        for i in 0..32 {
            out[2 + i] = q[i] as u8;
        }
        out
    }

    fn q8_0_zero_block(d: f32) -> [u8; 34] {
        q8_0_block(d, [0; 32])
    }

    #[test]
    fn q8_0_zero_block_dot_is_zero() {
        let block = q8_0_zero_block(1.5);
        let x = vec![1.0; 32];
        assert_eq!(dot_q8_0_x_f32(&block, 1, &x), 0.0);
        assert_eq!(dot_q8_0_x_f32_scalar(&block, 1, &x), 0.0);
    }

    #[test]
    fn q8_0_single_block_known_value() {
        // d = 1.0, all quants = 1, x = ones → dot = 1 * Σ (1*1) = 32.
        let block = q8_0_block(1.0, [1; 32]);
        let x = vec![1.0; 32];
        assert!((dot_q8_0_x_f32(&block, 1, &x) - 32.0).abs() < 1e-3);
    }

    #[test]
    fn q8_0_neon_matches_scalar_random() {
        // Build a multi-block row with pseudo-random values; verify NEON
        // path agrees with the scalar reference within float associativity.
        let blocks = 64; // 2048 elements
        let mut bytes = Vec::with_capacity(blocks * 34);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0).recip();
            let mut q = [0i8; 32];
            for (i, qi) in q.iter_mut().enumerate() {
                let v = ((b * 32 + i) as i32 * 7 + 13) % 251 - 125;
                *qi = v as i8;
            }
            bytes.extend(q8_0_block(d, q));
        }
        let x: Vec<f32> = (0..blocks * 32)
            .map(|i| ((i as f32) * 0.0003).sin())
            .collect();

        let scalar = dot_q8_0_x_f32_scalar(&bytes, blocks, &x);
        let actual = dot_q8_0_x_f32(&bytes, blocks, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(
            rel < 1e-4,
            "rel error {rel} (scalar {scalar} vs actual {actual})"
        );
    }

    // ----- Q4_K dot product -----

    /// Build one Q4_K block (144 bytes) from explicit super-block scales,
    /// per-sub-block 6-bit scales/mins, and a flat 128-byte qs array. Mirrors
    /// the helper in the `aalpaca-quant` integration tests.
    fn q4_k_block(
        d: f32,
        dmin: f32,
        scales_sb: [u8; 8],
        mins_sb: [u8; 8],
        qs: [u8; 128],
    ) -> [u8; 144] {
        let mut out = [0u8; 144];
        out[0..2].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out[2..4].copy_from_slice(&half::f16::from_f32(dmin).to_bits().to_le_bytes());
        let s = &mut out[4..16];
        for j in 0..4 {
            s[j] = scales_sb[j] & 0x3F;
            s[j + 4] = mins_sb[j] & 0x3F;
        }
        for j in 4..8 {
            let scale_lo4 = scales_sb[j] & 0x0F;
            let scale_hi2 = (scales_sb[j] >> 4) & 0x03;
            let min_lo4 = mins_sb[j] & 0x0F;
            let min_hi2 = (mins_sb[j] >> 4) & 0x03;
            s[j + 4] = scale_lo4 | (min_lo4 << 4);
            s[j - 4] |= scale_hi2 << 6;
            s[j] |= min_hi2 << 6;
        }
        out[16..144].copy_from_slice(&qs);
        out
    }

    #[test]
    fn q4_k_zero_block_dot_is_zero() {
        let block = q4_k_block(0.0, 0.0, [0; 8], [0; 8], [0; 128]);
        let x = vec![1.0; 256];
        assert_eq!(dot_q4_k_x_f32(&block, 1, &x), 0.0);
        assert_eq!(dot_q4_k_x_f32_scalar(&block, 1, &x), 0.0);
    }

    #[test]
    fn q4_k_known_dot_value() {
        // d=1, dmin=0, every scale=1, every min=0, every qs byte 0x10
        //   → low nibble 0 (sub-blocks 0,2,4,6), high nibble 1 (sub-blocks 1,3,5,7).
        // Each odd sub-block dequant = 1; even = 0. So with x = ones (256 of them):
        //   Σ y[i] * x[i] = 4 sub-blocks × 32 × 1 = 128.
        let block = q4_k_block(1.0, 0.0, [1; 8], [0; 8], [0x10; 128]);
        let x = vec![1.0; 256];
        let got = dot_q4_k_x_f32(&block, 1, &x);
        assert!((got - 128.0).abs() < 1e-2, "got {got}");
    }

    #[test]
    fn q4_k_neon_matches_scalar_random() {
        // Build a multi-block row with pseudo-random nibbles/scales/mins.
        let blocks = 8; // 2048 elements
        let mut bytes = Vec::with_capacity(blocks * 144);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0);
            let dmin = 0.005 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 13 + j * 5) % 63) + 1) as u8;
                mins_sb[j] = ((b * 7 + j * 11) % 32) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q4_k_block(d, dmin, scales_sb, mins_sb, qs));
        }
        let x: Vec<f32> = (0..blocks * 256)
            .map(|i| ((i as f32) * 0.0011 + 0.3).sin())
            .collect();

        let scalar = dot_q4_k_x_f32_scalar(&bytes, blocks, &x);
        let actual = dot_q4_k_x_f32(&bytes, blocks, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    /// Batched Q4_K dot must equal B independent unbatched calls
    /// within numerical noise. The batched kernel decodes each block
    /// once and reuses across B; the unbatched calls decode B times.
    /// Both should converge on the same number (within ~1e-4 f32
    /// reassociation slop).
    #[test]
    fn q4_k_batched_dot_matches_sequential_for_b_eq_four() {
        let blocks = 4;
        let mut bytes = Vec::with_capacity(blocks * 144);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0);
            let dmin = 0.005 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 13 + j * 5) % 63) + 1) as u8;
                mins_sb[j] = ((b * 7 + j * 11) % 32) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q4_k_block(d, dmin, scales_sb, mins_sb, qs));
        }
        let n_in = blocks * 256;
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0011 + 0.3).sin())
            .collect();

        // Reference: B independent calls.
        let mut expected = vec![0.0_f32; batch];
        for b in 0..batch {
            let slice = &x[b * n_in..(b + 1) * n_in];
            expected[b] = dot_q4_k_x_f32_scalar(&bytes, blocks, slice);
        }
        // Batched: one call.
        let mut got = vec![0.0_f32; batch];
        dot_q4_k_x_f32_batched(&bytes, blocks, &x, &mut got, batch);

        for b in 0..batch {
            let denom = expected[b].abs().max(got[b].abs()).max(1.0);
            let rel = (got[b] - expected[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: got {} vs expected {}",
                got[b],
                expected[b]
            );
        }
    }

    /// Q3_K batched dot must equal B independent unbatched calls
    /// within numerical noise. The dequant-once kernel reuses the
    /// unpacked scales + decoded 16-element sub-block quants across
    /// all B accumulators per (outer, j) iteration.
    #[test]
    fn q3_k_batched_dot_matches_sequential_for_b_eq_four() {
        let blocks = 2;
        let mut bytes = Vec::with_capacity(blocks * 110);
        for b in 0..blocks {
            let d = 0.005 * (b as f32 + 1.0 + 0.5);
            let mut hmask = [0u8; 32];
            for (i, h) in hmask.iter_mut().enumerate() {
                *h = ((b * 19 + i * 37) % 256) as u8;
            }
            let mut qs = [0u8; 64];
            for (i, q) in qs.iter_mut().enumerate() {
                *q = ((b * 31 + i * 13) % 256) as u8;
            }
            let mut scales = [0u8; 16];
            for (i, s) in scales.iter_mut().enumerate() {
                *s = ((b * 7 + i * 17) % 64) as u8;
            }
            bytes.extend(q3_k_block(d, hmask, qs, scales));
        }
        let n_in = blocks * 256;
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| (i as f32 * 0.0007).sin())
            .collect();

        let mut expected = vec![0.0_f32; batch];
        for b in 0..batch {
            let slice = &x[b * n_in..(b + 1) * n_in];
            expected[b] = dot_q3_k_x_f32_scalar(&bytes, blocks, slice);
        }
        let mut got = vec![0.0_f32; batch];
        dot_q3_k_x_f32_batched(&bytes, blocks, &x, &mut got, batch);

        for b in 0..batch {
            let denom = expected[b].abs().max(got[b].abs()).max(1.0);
            let rel = (got[b] - expected[b]).abs() / denom;
            assert!(rel < 1e-4, "batch {b}: got {} vs {}", got[b], expected[b]);
        }
    }

    /// NEON-vs-scalar agreement on the public Q3_K batched entry.
    /// The entry dispatches to the NEON-broadcast path on aarch64;
    /// the scalar reference is what we compare it against. Q3_K's
    /// decode also exercises the `vbslq_s8`-based per-lane subtract
    /// of 4 where the hmask bit is clear, so the test covers both
    /// the qs shift+mask broadcast and the hmask centring broadcast.
    #[test]
    fn q3_k_batched_neon_matches_scalar_random() {
        let blocks = 3;
        let mut bytes = Vec::with_capacity(blocks * 110);
        for b in 0..blocks {
            let d = 0.004 * (b as f32 + 1.5);
            let mut hmask = [0u8; 32];
            for (i, h) in hmask.iter_mut().enumerate() {
                *h = ((b * 23 + i * 41) % 256) as u8;
            }
            let mut qs = [0u8; 64];
            for (i, q) in qs.iter_mut().enumerate() {
                *q = ((b * 37 + i * 17) % 256) as u8;
            }
            let mut scales = [0u8; 16];
            for (i, s) in scales.iter_mut().enumerate() {
                *s = ((b * 11 + i * 19) % 64) as u8;
            }
            bytes.extend(q3_k_block(d, hmask, qs, scales));
        }
        let n_in = blocks * 256;
        let batch = 5;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0013 + 0.4).cos())
            .collect();

        let mut scalar = vec![0.0_f32; batch];
        dot_q3_k_x_f32_batched_scalar(&bytes, blocks, &x, &mut scalar, batch);
        let mut neon = vec![0.0_f32; batch];
        dot_q3_k_x_f32_batched(&bytes, blocks, &x, &mut neon, batch);

        for b in 0..batch {
            let denom = scalar[b].abs().max(neon[b].abs()).max(1.0);
            let rel = (scalar[b] - neon[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: scalar {} vs neon {}",
                scalar[b],
                neon[b]
            );
        }
    }

    /// NEON-vs-scalar agreement for the Q8_0 batched dot. The public
    /// `dot_q8_0_x_f32_batched` dispatches to the NEON-broadcast path
    /// on aarch64; the scalar reference here is what we compare it
    /// against. Same vocabulary as the earlier per-quant
    /// NEON-vs-scalar agreement tests on the unbatched kernels.
    #[test]
    fn q8_0_batched_neon_matches_scalar_random() {
        let blocks = 8;
        let mut bytes = Vec::with_capacity(blocks * 34);
        for b in 0..blocks {
            let d = half::f16::from_f32(0.005 * (b as f32 + 1.0));
            bytes.extend_from_slice(&d.to_bits().to_le_bytes());
            for i in 0..32 {
                let v = ((b * 17 + i * 11) as i32 * 7 + 5) % 251 - 125;
                bytes.push(v as i8 as u8);
            }
        }
        let n_in = blocks * 32;
        let batch = 6;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0023 + 0.1).sin())
            .collect();

        let mut scalar = vec![0.0_f32; batch];
        dot_q8_0_x_f32_batched_scalar(&bytes, blocks, &x, &mut scalar, batch);
        let mut neon = vec![0.0_f32; batch];
        dot_q8_0_x_f32_batched(&bytes, blocks, &x, &mut neon, batch);

        for b in 0..batch {
            let denom = scalar[b].abs().max(neon[b].abs()).max(1.0);
            let rel = (scalar[b] - neon[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: scalar {} vs neon {}",
                scalar[b],
                neon[b]
            );
        }
    }

    /// NEON-vs-scalar agreement on the public `dot_q4_k_x_f32_batched`
    /// entry. On aarch64 the entry dispatches to the NEON-broadcast
    /// path; the scalar reference here is what we compare it against.
    ///
    /// Q4_K's per-block decode is heavier than Q8_0's (nibble split,
    /// scale/min unpacking, d/dmin), so the test motivates the
    /// dequant-once pre-fold more strongly: the per-batch loop
    /// becomes purely vfma + tree reduce.
    #[test]
    fn q4_k_batched_neon_matches_scalar_random() {
        let blocks = 6;
        let mut bytes = Vec::with_capacity(blocks * 144);
        for b in 0..blocks {
            let d = 0.007 * (b as f32 + 1.0);
            let dmin = 0.003 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 11 + j * 7) % 63) + 1) as u8;
                mins_sb[j] = ((b * 5 + j * 13) % 32) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 29 + i * 5) % 16) as u8;
                let hi = ((b * 19 + i * 11) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q4_k_block(d, dmin, scales_sb, mins_sb, qs));
        }
        let n_in = blocks * 256;
        let batch = 5;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0017 + 0.2).sin())
            .collect();

        let mut scalar = vec![0.0_f32; batch];
        dot_q4_k_x_f32_batched_scalar(&bytes, blocks, &x, &mut scalar, batch);
        let mut neon = vec![0.0_f32; batch];
        dot_q4_k_x_f32_batched(&bytes, blocks, &x, &mut neon, batch);

        for b in 0..batch {
            let denom = scalar[b].abs().max(neon[b].abs()).max(1.0);
            let rel = (scalar[b] - neon[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: scalar {} vs neon {}",
                scalar[b],
                neon[b]
            );
        }
    }

    /// Same for Q8_0 — the amortization here is larger (dequant is
    /// just `i8 -> f32`, roughly the same cost as one multiply), so
    /// the agreement test is the same shape but with a bigger
    /// motivating gap.
    #[test]
    fn q8_0_batched_dot_matches_sequential_for_b_eq_four() {
        let blocks = 4;
        // Build N blocks of synthesized Q8_0 bytes.
        let mut bytes = Vec::with_capacity(blocks * 34);
        for b in 0..blocks {
            let d = half::f16::from_f32(0.01 * (b as f32 + 1.0));
            bytes.extend_from_slice(&d.to_bits().to_le_bytes());
            for i in 0..32 {
                let v = ((b * 31 + i * 13) as i32 % 251 - 125) as i8;
                bytes.push(v as u8);
            }
        }
        let n_in = blocks * 32;
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.001 + 0.2).cos())
            .collect();

        let mut expected = vec![0.0_f32; batch];
        for b in 0..batch {
            let slice = &x[b * n_in..(b + 1) * n_in];
            expected[b] = dot_q8_0_x_f32_scalar(&bytes, blocks, slice);
        }
        let mut got = vec![0.0_f32; batch];
        dot_q8_0_x_f32_batched(&bytes, blocks, &x, &mut got, batch);

        for b in 0..batch {
            let denom = expected[b].abs().max(got[b].abs()).max(1.0);
            let rel = (got[b] - expected[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: got {} vs expected {}",
                got[b],
                expected[b]
            );
        }
    }

    // ----- Q3_K dot product -----

    fn q3_k_block(d: f32, hmask: [u8; 32], qs: [u8; 64], scales: [u8; 16]) -> [u8; 110] {
        let mut block = [0u8; 110];
        block[0..32].copy_from_slice(&hmask);
        block[32..96].copy_from_slice(&qs);
        let packed = &mut block[96..108];
        for i in 0..16 {
            let low_nibble = scales[i] & 0x0F;
            let high_2 = (scales[i] >> 4) & 0x03;
            let low_byte_idx = i % 8;
            if i < 8 {
                packed[low_byte_idx] |= low_nibble;
            } else {
                packed[low_byte_idx] |= low_nibble << 4;
            }
            let high_byte_idx = 8 + (i % 4);
            let high_shift = (i / 4) * 2;
            packed[high_byte_idx] |= high_2 << high_shift;
        }
        block[108..110].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        block
    }

    #[test]
    fn q3_k_zero_block_dot_is_zero() {
        let block = q3_k_block(0.0, [0; 32], [0; 64], [0; 16]);
        let x = vec![1.0; 256];
        assert_eq!(dot_q3_k_x_f32(&block, 1, &x), 0.0);
        assert_eq!(dot_q3_k_x_f32_scalar(&block, 1, &x), 0.0);
    }

    #[test]
    fn q3_k_neon_matches_scalar_random() {
        let blocks = 8;
        let mut bytes = Vec::with_capacity(blocks * 110);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0);
            let mut hmask = [0u8; 32];
            for (i, h) in hmask.iter_mut().enumerate() {
                *h = ((b * 19 + i * 37) % 256) as u8;
            }
            let mut qs = [0u8; 64];
            for (i, q) in qs.iter_mut().enumerate() {
                *q = ((b * 31 + i * 13) % 256) as u8;
            }
            let mut scales = [0u8; 16];
            for (i, s) in scales.iter_mut().enumerate() {
                *s = ((b * 7 + i * 17) % 64) as u8;
            }
            bytes.extend(q3_k_block(d, hmask, qs, scales));
        }
        let x: Vec<f32> = (0..blocks * 256)
            .map(|i| ((i as f32) * 0.0011 + 0.3).sin())
            .collect();

        let scalar = dot_q3_k_x_f32_scalar(&bytes, blocks, &x);
        let actual = dot_q3_k_x_f32(&bytes, blocks, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    /// Each hmask bit covers one 32-element run (bit `k` → elements
    /// `32k..32k+32`), as in ggml's `dequantize_row_q3_K`. With qs = 0 and
    /// scale +1, run `k` decodes to 0 and every other run to -4; weighting
    /// run `r` of `x` by `r + 1` makes the dot name the run that was lifted.
    #[test]
    fn q3_k_hmask_bit_per_32_element_run() {
        let x: Vec<f32> = (0..256).map(|i| (i / 32 + 1) as f32).collect();
        let x2: Vec<f32> = x.iter().chain(x.iter()).copied().collect();
        for k in 0..8 {
            let block = q3_k_block(1.0, [1u8 << k; 32], [0; 64], [33; 16]);
            let want: f32 = (0..8)
                .filter(|&r| r != k)
                .map(|r| -4.0 * 32.0 * (r + 1) as f32)
                .sum();
            assert_eq!(
                dot_q3_k_x_f32_scalar(&block, 1, &x),
                want,
                "scalar, bit {k}"
            );
            assert_eq!(dot_q3_k_x_f32(&block, 1, &x), want, "dispatch, bit {k}");
            let mut got = [0.0_f32; 2];
            dot_q3_k_x_f32_batched_scalar(&block, 1, &x2, &mut got, 2);
            assert_eq!(got, [want; 2], "batched scalar, bit {k}");
            dot_q3_k_x_f32_batched(&block, 1, &x2, &mut got, 2);
            assert_eq!(got, [want; 2], "batched dispatch, bit {k}");
        }
    }

    /// hmask cleared everywhere → correction = 4 everywhere; this exercises
    /// the `vbslq_s8` select-broadcast that picks `four` per lane.
    #[test]
    fn q3_k_neon_hmask_all_clear() {
        let hmask = [0u8; 32];
        let mut qs = [0u8; 64];
        for (i, q) in qs.iter_mut().enumerate() {
            *q = ((i * 11) % 256) as u8;
        }
        let scales = [33u8; 16]; // signed 33 - 32 = 1.
        let block = q3_k_block(1.0, hmask, qs, scales);
        let x: Vec<f32> = (0..256).map(|i| 1.0 + (i as f32) * 0.002).collect();

        let scalar = dot_q3_k_x_f32_scalar(&block, 1, &x);
        let actual = dot_q3_k_x_f32(&block, 1, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    // ----- Q5_K dot product -----

    /// Build one Q5_K block (176 bytes) from explicit super-block scales,
    /// per-sub-block 6-bit scales/mins, a 32-byte qh, and a 128-byte qs.
    fn q5_k_block(
        d: f32,
        dmin: f32,
        scales_sb: [u8; 8],
        mins_sb: [u8; 8],
        qh: [u8; 32],
        qs: [u8; 128],
    ) -> [u8; 176] {
        let mut out = [0u8; 176];
        out[0..2].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out[2..4].copy_from_slice(&half::f16::from_f32(dmin).to_bits().to_le_bytes());
        let s = &mut out[4..16];
        for j in 0..4 {
            s[j] = scales_sb[j] & 0x3F;
            s[j + 4] = mins_sb[j] & 0x3F;
        }
        for j in 4..8 {
            let scale_lo4 = scales_sb[j] & 0x0F;
            let scale_hi2 = (scales_sb[j] >> 4) & 0x03;
            let min_lo4 = mins_sb[j] & 0x0F;
            let min_hi2 = (mins_sb[j] >> 4) & 0x03;
            s[j + 4] = scale_lo4 | (min_lo4 << 4);
            s[j - 4] |= scale_hi2 << 6;
            s[j] |= min_hi2 << 6;
        }
        out[16..48].copy_from_slice(&qh);
        out[48..176].copy_from_slice(&qs);
        out
    }

    #[test]
    fn q5_k_zero_block_dot_is_zero() {
        let block = q5_k_block(0.0, 0.0, [0; 8], [0; 8], [0; 32], [0; 128]);
        let x = vec![1.0; 256];
        assert_eq!(dot_q5_k_x_f32(&block, 1, &x), 0.0);
        assert_eq!(dot_q5_k_x_f32_scalar(&block, 1, &x), 0.0);
    }

    #[test]
    fn q5_k_known_dot_value() {
        // qh = 0x01 everywhere (bit 0 set), qs = 0 → sub-block 0 quants = 16.
        // d=1, dmin=0, scales[0]=1 → out[0..32] = 16; rest = 0.
        // dot with x = ones (256): 16 * 32 = 512.
        let block = q5_k_block(1.0, 0.0, [1; 8], [0; 8], [0x01; 32], [0; 128]);
        let x = vec![1.0; 256];
        let got = dot_q5_k_x_f32(&block, 1, &x);
        assert!((got - 512.0).abs() < 1e-2, "got {got}");
    }

    #[test]
    fn q5_k_neon_matches_scalar_random() {
        let blocks = 8; // 2048 elements
        let mut bytes = Vec::with_capacity(blocks * 176);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0);
            let dmin = 0.005 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 13 + j * 5) % 63) + 1) as u8;
                mins_sb[j] = ((b * 7 + j * 11) % 32) as u8;
            }
            let mut qh = [0u8; 32];
            for (i, h) in qh.iter_mut().enumerate() {
                *h = ((b * 19 + i * 37) % 256) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q5_k_block(d, dmin, scales_sb, mins_sb, qh, qs));
        }
        let x: Vec<f32> = (0..blocks * 256)
            .map(|i| ((i as f32) * 0.0011 + 0.3).sin())
            .collect();

        let scalar = dot_q5_k_x_f32_scalar(&bytes, blocks, &x);
        let actual = dot_q5_k_x_f32(&bytes, blocks, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    /// Hammer every qh bit position to make sure the bit selector logic
    /// (the runtime `1 << is` mask) extracts the right bit for every
    /// sub-block index `is ∈ 0..8`.
    #[test]
    fn q5_k_neon_each_qh_bit_position() {
        // Build one block whose qh has every bit set, every nibble = 0.
        // With scales = 1, mins = 0, d = 1, dmin = 0, every quant = 16.
        let qh = [0xFFu8; 32];
        let qs = [0u8; 128];
        let block = q5_k_block(1.0, 0.0, [1; 8], [0; 8], qh, qs);
        let x: Vec<f32> = (0..256).map(|i| (i as f32) * 0.001 + 1.0).collect();

        let scalar = dot_q5_k_x_f32_scalar(&block, 1, &x);
        let actual = dot_q5_k_x_f32(&block, 1, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    // ----- Q6_K dot product -----

    /// Build one Q6_K block (210 bytes) from explicit ql, qh, 16 i8 scales,
    /// and an f16 d.
    fn q6_k_block(ql: [u8; 128], qh: [u8; 64], sc: [i8; 16], d: f32) -> [u8; 210] {
        let mut out = [0u8; 210];
        out[0..128].copy_from_slice(&ql);
        out[128..192].copy_from_slice(&qh);
        for i in 0..16 {
            out[192 + i] = sc[i] as u8;
        }
        out[208..210].copy_from_slice(&half::f16::from_f32(d).to_bits().to_le_bytes());
        out
    }

    #[test]
    fn q5_k_batched_dot_matches_sequential_for_b_eq_four() {
        let blocks = 2;
        let mut bytes = Vec::with_capacity(blocks * 176);
        for b in 0..blocks {
            let d = 0.01 * (b as f32 + 1.0);
            let dmin = 0.005 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 13 + j * 5) % 63) + 1) as u8;
                mins_sb[j] = ((b * 7 + j * 11) % 32) as u8;
            }
            let mut qh = [0u8; 32];
            for (i, h) in qh.iter_mut().enumerate() {
                *h = ((b * 19 + i * 37) % 256) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q5_k_block(d, dmin, scales_sb, mins_sb, qh, qs));
        }
        let n_in = blocks * 256;
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| (i as f32 * 0.001).cos())
            .collect();

        let mut expected = vec![0.0_f32; batch];
        for b in 0..batch {
            expected[b] = dot_q5_k_x_f32_scalar(&bytes, blocks, &x[b * n_in..(b + 1) * n_in]);
        }
        let mut got = vec![0.0_f32; batch];
        dot_q5_k_x_f32_batched(&bytes, blocks, &x, &mut got, batch);
        for b in 0..batch {
            let denom = expected[b].abs().max(got[b].abs()).max(1.0);
            let rel = (got[b] - expected[b]).abs() / denom;
            assert!(rel < 1e-4, "batch {b}: got {} vs {}", got[b], expected[b]);
        }
    }

    /// NEON-vs-scalar agreement on the public Q5_K batched entry.
    /// Same shape as the other batched NEON-vs-scalar tests: the
    /// entry dispatches to the NEON-broadcast path on aarch64, and
    /// the scalar reference is what we compare against. Q5_K's
    /// per-block decode adds a qh-bit OR on top of Q4_K's nibble
    /// extraction, so the amortization win is slightly larger here
    /// than in Q4_K.
    #[test]
    fn q5_k_batched_neon_matches_scalar_random() {
        let blocks = 4;
        let mut bytes = Vec::with_capacity(blocks * 176);
        for b in 0..blocks {
            let d = 0.006 * (b as f32 + 1.0);
            let dmin = 0.003 * (b as f32 + 1.0);
            let mut scales_sb = [0u8; 8];
            let mut mins_sb = [0u8; 8];
            for j in 0..8 {
                scales_sb[j] = (((b * 19 + j * 11) % 63) + 1) as u8;
                mins_sb[j] = ((b * 13 + j * 7) % 32) as u8;
            }
            let mut qh = [0u8; 32];
            for (i, h) in qh.iter_mut().enumerate() {
                *h = ((b * 23 + i * 41) % 256) as u8;
            }
            let mut qs = [0u8; 128];
            for (i, q) in qs.iter_mut().enumerate() {
                let lo = ((b * 37 + i * 5) % 16) as u8;
                let hi = ((b * 29 + i * 13) % 16) as u8;
                *q = lo | (hi << 4);
            }
            bytes.extend(q5_k_block(d, dmin, scales_sb, mins_sb, qh, qs));
        }
        let n_in = blocks * 256;
        let batch = 5;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0021 + 0.3).sin())
            .collect();

        let mut scalar = vec![0.0_f32; batch];
        dot_q5_k_x_f32_batched_scalar(&bytes, blocks, &x, &mut scalar, batch);
        let mut neon = vec![0.0_f32; batch];
        dot_q5_k_x_f32_batched(&bytes, blocks, &x, &mut neon, batch);

        for b in 0..batch {
            let denom = scalar[b].abs().max(neon[b].abs()).max(1.0);
            let rel = (scalar[b] - neon[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: scalar {} vs neon {}",
                scalar[b],
                neon[b]
            );
        }
    }

    #[test]
    fn q6_k_batched_dot_matches_sequential_for_b_eq_four() {
        let blocks = 2;
        let mut bytes = Vec::with_capacity(blocks * 210);
        for b in 0..blocks {
            let mut ql = [0u8; 128];
            for (i, byte) in ql.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *byte = lo | (hi << 4);
            }
            let mut qh = [0u8; 64];
            for (i, byte) in qh.iter_mut().enumerate() {
                *byte = ((b * 13 + i * 29) % 256) as u8;
            }
            let mut sc = [0i8; 16];
            for (i, s) in sc.iter_mut().enumerate() {
                *s = ((b * 5 + i * 11) as i32 % 127 - 63) as i8;
            }
            let d = 0.005 * (b as f32 + 1.0);
            bytes.extend(q6_k_block(ql, qh, sc, d));
        }
        let n_in = blocks * 256;
        let batch = 4;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| (i as f32 * 0.0013).sin())
            .collect();

        let mut expected = vec![0.0_f32; batch];
        for b in 0..batch {
            expected[b] = dot_q6_k_x_f32_scalar(&bytes, blocks, &x[b * n_in..(b + 1) * n_in]);
        }
        let mut got = vec![0.0_f32; batch];
        dot_q6_k_x_f32_batched(&bytes, blocks, &x, &mut got, batch);
        for b in 0..batch {
            let denom = expected[b].abs().max(got[b].abs()).max(1.0);
            let rel = (got[b] - expected[b]).abs() / denom;
            assert!(rel < 1e-4, "batch {b}: got {} vs {}", got[b], expected[b]);
        }
    }

    /// NEON-vs-scalar agreement on the public Q6_K batched entry.
    /// The entry dispatches to the NEON-broadcast path on aarch64;
    /// the scalar reference here is what we compare it against.
    /// Q6_K's per-sub-block decode is the heaviest of the K-quants,
    /// so the per-batch amortization is the largest in the family.
    #[test]
    fn q6_k_batched_neon_matches_scalar_random() {
        let blocks = 3;
        let mut bytes = Vec::with_capacity(blocks * 210);
        for b in 0..blocks {
            let mut ql = [0u8; 128];
            for (i, byte) in ql.iter_mut().enumerate() {
                let lo = ((b * 41 + i * 7) % 16) as u8;
                let hi = ((b * 23 + i * 11) % 16) as u8;
                *byte = lo | (hi << 4);
            }
            let mut qh = [0u8; 64];
            for (i, byte) in qh.iter_mut().enumerate() {
                *byte = ((b * 31 + i * 19) % 256) as u8;
            }
            let mut sc = [0i8; 16];
            for (i, s) in sc.iter_mut().enumerate() {
                *s = ((b * 13 + i * 17) as i32 % 127 - 63) as i8;
            }
            let d = 0.004 * (b as f32 + 1.0);
            bytes.extend(q6_k_block(ql, qh, sc, d));
        }
        let n_in = blocks * 256;
        let batch = 5;
        let x: Vec<f32> = (0..batch * n_in)
            .map(|i| ((i as f32) * 0.0019 + 0.1).sin())
            .collect();

        let mut scalar = vec![0.0_f32; batch];
        dot_q6_k_x_f32_batched_scalar(&bytes, blocks, &x, &mut scalar, batch);
        let mut neon = vec![0.0_f32; batch];
        dot_q6_k_x_f32_batched(&bytes, blocks, &x, &mut neon, batch);

        for b in 0..batch {
            let denom = scalar[b].abs().max(neon[b].abs()).max(1.0);
            let rel = (scalar[b] - neon[b]).abs() / denom;
            assert!(
                rel < 1e-4,
                "batch {b}: scalar {} vs neon {}",
                scalar[b],
                neon[b]
            );
        }
    }

    #[test]
    fn q6_k_zero_block_with_d_zero_gives_zero() {
        let block = q6_k_block([0; 128], [0; 64], [0; 16], 0.0);
        let x = vec![1.0; 256];
        assert_eq!(dot_q6_k_x_f32(&block, 1, &x), 0.0);
        assert_eq!(dot_q6_k_x_f32_scalar(&block, 1, &x), 0.0);
    }

    #[test]
    fn q6_k_minus_thirty_two_baseline() {
        // ql=0, qh=0 → reconstructed q = (0 | 0) - 32 = -32 everywhere.
        // d=1, sc=1 → y = -32 per element, dot with x=ones = -32*256 = -8192.
        let block = q6_k_block([0; 128], [0; 64], [1; 16], 1.0);
        let x = vec![1.0; 256];
        let got = dot_q6_k_x_f32(&block, 1, &x);
        assert!((got - (-8192.0)).abs() < 1.0, "got {got}");
    }

    #[test]
    fn q6_k_neon_matches_scalar_random() {
        let blocks = 8; // 2048 elements
        let mut bytes = Vec::with_capacity(blocks * 210);
        for b in 0..blocks {
            let mut ql = [0u8; 128];
            for (i, q) in ql.iter_mut().enumerate() {
                let lo = ((b * 31 + i * 3) % 16) as u8;
                let hi = ((b * 17 + i * 7) % 16) as u8;
                *q = lo | (hi << 4);
            }
            let mut qh = [0u8; 64];
            for (i, q) in qh.iter_mut().enumerate() {
                *q = ((b * 13 + i * 5) % 256) as u8;
            }
            let mut sc = [0i8; 16];
            for (i, s) in sc.iter_mut().enumerate() {
                *s = (((b * 7 + i * 11) % 127) as i32 - 64) as i8;
            }
            let d = 0.005 * (b as f32 + 1.0);
            bytes.extend(q6_k_block(ql, qh, sc, d));
        }
        let x: Vec<f32> = (0..blocks * 256)
            .map(|i| ((i as f32) * 0.0013 + 0.2).sin())
            .collect();

        let scalar = dot_q6_k_x_f32_scalar(&bytes, blocks, &x);
        let actual = dot_q6_k_x_f32(&bytes, blocks, &x);
        let denom = scalar.abs().max(actual.abs()).max(1.0);
        let rel = (scalar - actual).abs() / denom;
        assert!(rel < 1e-4, "rel {rel} (scalar {scalar} actual {actual})");
    }

    /// The activations the int8 kernels actually multiply, as f32.
    fn dequantize_q8_act(xq: &[Q8Act]) -> Vec<f32> {
        xq.iter()
            .flat_map(|b| b.q.iter().map(move |&q| q as f32 * b.d))
            .collect()
    }

    #[test]
    fn q8_act_quantizes_within_half_a_step() {
        let x: Vec<f32> = (0..96).map(|i| ((i as f32) * 0.37).sin() * 3.0).collect();
        let mut xq = Vec::new();
        quantize_q8_act(&x, &mut xq);
        assert_eq!(xq.len(), 3);
        for (b, blk) in xq.iter().enumerate() {
            for i in 0..32 {
                let back = blk.q[i] as f32 * blk.d;
                assert!((back - x[b * 32 + i]).abs() <= blk.d * 0.5 + 1e-6);
            }
        }
        let mut z = Vec::new();
        quantize_q8_act(&[0.0; 32], &mut z);
        assert_eq!(z[0], Q8Act::default());
    }

    /// The dispatched quantiser (AVX-512 on x86-64) against the scalar
    /// reference, byte for byte: exact ties after scaling (`k + 0.5`,
    /// both signs, where `f32::round` goes away from zero and
    /// round-to-even would not), zeros, a block of equal values, ±max,
    /// ordinary values, and the non-finite inputs.
    #[test]
    fn quantize_q8_act_matches_scalar_exactly() {
        let block = |b: usize| -> [f32; 32] {
            match b % 8 {
                // amax 127: d = 1, so `k + 0.5` is an exact tie.
                0 => std::array::from_fn(|i| match i {
                    0 => 127.0,
                    1 => -127.0,
                    _ => {
                        let k = (i * 37 + b) % 127;
                        let v = k as f32 + 0.5;
                        if i % 2 == 0 { v } else { -v }
                    }
                }),
                // amax 63.5: d = 0.5, id = 2: quarters become ties.
                1 => std::array::from_fn(|i| match i {
                    0 => -63.5,
                    _ => {
                        let v = ((i * 11 + b) % 127) as f32 * 0.5 + 0.25;
                        if i % 3 == 0 { -v } else { v }
                    }
                }),
                2 => [0.0; 32],
                3 => [-0.0; 32],
                4 => [3.25; 32],
                5 => std::array::from_fn(|i| if i % 2 == 0 { f32::MAX } else { -f32::MAX }),
                // With the infinity, d is infinite and every lane 0;
                // without it, d is subnormal, 1 / d infinite, and the
                // lanes ±127 or (0 · inf) NaN.
                6 => std::array::from_fn(|i| match i {
                    3 => f32::NAN,
                    7 if b % 16 == 6 => f32::INFINITY,
                    9 => -1e-42,
                    12 => 0.0,
                    _ => ((b * 32 + i) as f32 * 0.37).sin() * 1e-43,
                }),
                _ => std::array::from_fn(|i| ((b * 32 + i) as f32 * 0.0137).sin() * 4.0),
            }
        };
        let (mut got, mut want) = (Vec::new(), Vec::new());
        for &n in &[32usize, 64, 96, 4096, 14336] {
            let x: Vec<f32> = (0..n / 32).flat_map(block).collect();
            quantize_q8_act(&x, &mut got);
            quantize_q8_act_scalar(&x, &mut want);
            assert_eq!(got.len(), n / 32);
            for (b, (g, w)) in got.iter().zip(&want).enumerate() {
                assert_eq!(g.d.to_bits(), w.d.to_bits(), "n {n} block {b}: d");
                assert_eq!(g.q, w.q, "n {n} block {b}: q");
                assert_eq!(g.sum, w.sum, "n {n} block {b}: sum");
            }
        }
        // The ties really are ties, and go away from zero.
        let mut t = Vec::new();
        let mut x = [0.0f32; 32];
        x[0] = 127.0;
        x[1] = 2.5;
        x[2] = -2.5;
        x[3] = 0.5;
        x[4] = -0.5;
        quantize_q8_act(&x, &mut t);
        assert_eq!(&t[0].q[..5], &[127, 3, -3, 1, -1]);
        assert_eq!(t[0].sum, 127);
    }

    /// `quantize_q8_act` at the 8B's widths, dispatched against scalar.
    ///
    ///   cargo test -p aalpaca-kernels-portable --release --lib -- --ignored --nocapture quantize_q8_act_speed
    #[test]
    #[ignore]
    fn quantize_q8_act_speed() {
        use std::time::Instant;
        for n in [4096usize, 14336] {
            let x: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.01).sin()).collect();
            let mut out = Vec::new();
            let time = |f: &dyn Fn(&mut Vec<Q8Act>), out: &mut Vec<Q8Act>| {
                let mut best = f64::MAX;
                for _ in 0..50 {
                    let t0 = Instant::now();
                    for _ in 0..20 {
                        f(out);
                    }
                    best = best.min(t0.elapsed().as_secs_f64() / 20.0 * 1e6);
                }
                best
            };
            let scalar = time(&|o| quantize_q8_act_scalar(&x, o), &mut out);
            let vector = time(&|o| quantize_q8_act(&x, o), &mut out);
            eprintln!(
                "quantize_q8_act {n:6}: scalar {scalar:6.2} µs, dispatched {vector:6.2} µs ({:.1}x)",
                scalar / vector
            );
        }
    }

    #[test]
    fn q8_0_int8_matches_scalar_exactly() {
        // 67 blocks: sixteen groups of four plus a three-block tail.
        for &blocks in &[1usize, 4, 5, 67] {
            let mut bytes = Vec::with_capacity(blocks * 34);
            for b in 0..blocks {
                let d = 0.02 * (b as f32 + 1.0).recip();
                let mut q = [0i8; 32];
                for (i, qi) in q.iter_mut().enumerate() {
                    *qi = (((b * 32 + i) as i32 * 7 + 13) % 251 - 125) as i8;
                }
                bytes.extend(q8_0_block(d, q));
            }
            let x: Vec<f32> = (0..blocks * 32)
                .map(|i| ((i as f32) * 0.0003).sin())
                .collect();
            let mut xq = Vec::new();
            quantize_q8_act(&x, &mut xq);
            let scalar = dot_q8_0_q8_scalar(&bytes, &xq);
            let actual = dot_q8_0_q8(&bytes, &xq);
            assert_eq!(scalar.to_bits(), actual.to_bits(), "blocks {blocks}");
            // And close to the f32 kernel: activation quantization only.
            let f32_dot = dot_q8_0_x_f32_scalar(&bytes, blocks, &x);
            let denom = f32_dot.abs().max(1.0);
            assert!(
                (f32_dot - scalar).abs() / denom < 5e-3,
                "blocks {blocks}: int8 {scalar} vs f32 {f32_dot}"
            );
            // On the dequantized activations, the same products: float
            // rounding only.
            let same = dot_q8_0_x_f32_scalar(&bytes, blocks, &dequantize_q8_act(&xq));
            assert!(
                (same - scalar).abs() / same.abs().max(1.0) < 1e-4,
                "{scalar} vs {same}"
            );
        }
    }

    #[test]
    fn q4_k_int8_matches_scalar_exactly() {
        for &blocks in &[1usize, 2, 3, 7, 16, 33] {
            let mut bytes = Vec::with_capacity(blocks * 144);
            for b in 0..blocks {
                let d = 0.01 * (b as f32 + 1.0);
                let dmin = 0.005 * (b as f32 + 1.0);
                let mut scales_sb = [0u8; 8];
                let mut mins_sb = [0u8; 8];
                for j in 0..8 {
                    scales_sb[j] = (((b * 13 + j * 5) % 63) + 1) as u8;
                    mins_sb[j] = ((b * 7 + j * 11) % 64) as u8;
                }
                let mut qs = [0u8; 128];
                for (i, q) in qs.iter_mut().enumerate() {
                    let lo = ((b * 31 + i * 3) % 16) as u8;
                    let hi = ((b * 17 + i * 7) % 16) as u8;
                    *q = lo | (hi << 4);
                }
                bytes.extend(q4_k_block(d, dmin, scales_sb, mins_sb, qs));
            }
            let x: Vec<f32> = (0..blocks * 256)
                .map(|i| ((i as f32) * 0.0011 + 0.3).sin())
                .collect();
            let mut xq = Vec::new();
            quantize_q8_act(&x, &mut xq);
            let scalar = dot_q4_k_q8_scalar(&bytes, &xq);
            let actual = dot_q4_k_q8(&bytes, &xq);
            assert_eq!(scalar.to_bits(), actual.to_bits(), "blocks {blocks}");
            // And close to the f32 kernel: activation quantization only.
            let f32_dot = dot_q4_k_x_f32_scalar(&bytes, blocks, &x);
            let denom = f32_dot.abs().max(1.0);
            assert!(
                (f32_dot - scalar).abs() / denom < 5e-3,
                "blocks {blocks}: int8 {scalar} vs f32 {f32_dot}"
            );
            // On the dequantized activations, the same products: float
            // rounding only.
            let same = dot_q4_k_x_f32_scalar(&bytes, blocks, &dequantize_q8_act(&xq));
            assert!(
                (same - scalar).abs() / same.abs().max(1.0) < 1e-4,
                "{scalar} vs {same}"
            );
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn q4_k_vector_scale_unpack_matches_scalar() {
        use core::arch::aarch64::*;
        for seed in 0..64u32 {
            let scales: [u8; 12] = std::array::from_fn(|i| {
                (seed.wrapping_mul(2654435761).wrapping_add(i as u32 * 40503) >> 13) as u8
            });
            let mut sc = [0i32; 8];
            let mut mn = [0i32; 8];
            for s in 0..8 {
                let (a, b) = scale_min_q4_k(s, &scales);
                sc[s] = a as i32;
                mn[s] = b as i32;
            }
            // SAFETY: 12 readable bytes; register arithmetic.
            let (scv, mnv) = unsafe { scales_mins_q4_k_neon(scales.as_ptr()) };
            let mut got_sc = [0i32; 8];
            let mut got_mn = [0i32; 8];
            // SAFETY: 8-lane stores into 8-element arrays.
            unsafe {
                vst1q_s32(got_sc.as_mut_ptr(), scv[0]);
                vst1q_s32(got_sc.as_mut_ptr().add(4), scv[1]);
                vst1q_s32(got_mn.as_mut_ptr(), mnv[0]);
                vst1q_s32(got_mn.as_mut_ptr().add(4), mnv[1]);
            }
            assert_eq!(got_sc, sc, "scales, seed {seed}");
            assert_eq!(got_mn, mn, "mins, seed {seed}");
        }
    }

    /// The min term matters: a block whose quants are all zero
    /// contributes `-dmin · m · Σ x` per sub-block and nothing else.
    #[test]
    fn q4_k_int8_min_term_alone() {
        let mins_sb = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let block = q4_k_block(1.0, 0.5, [0u8; 8], mins_sb, [0u8; 128]);
        let x = vec![0.25f32; 256];
        let mut xq = Vec::new();
        quantize_q8_act(&x, &mut xq);
        let got = dot_q4_k_q8_scalar(&block, &xq);
        let expect: f32 = -0.5 * 0.25 * 32.0 * mins_sb.iter().map(|&m| m as f32).sum::<f32>();
        assert!((got - expect).abs() < 1e-3, "{got} vs {expect}");
    }

    #[test]
    fn q6_k_int8_matches_scalar_exactly() {
        for &blocks in &[1usize, 2, 3, 7, 16, 33] {
            let mut bytes = Vec::with_capacity(blocks * 210);
            for b in 0..blocks {
                let mut ql = [0u8; 128];
                let mut qh = [0u8; 64];
                let mut sc = [0i8; 16];
                for (i, v) in ql.iter_mut().enumerate() {
                    *v = ((b * 37 + i * 11) % 256) as u8;
                }
                for (i, v) in qh.iter_mut().enumerate() {
                    *v = ((b * 53 + i * 29 + 7) % 256) as u8;
                }
                for (i, v) in sc.iter_mut().enumerate() {
                    *v = (((b * 17 + i * 23) % 200) as i32 - 100) as i8;
                }
                bytes.extend(q6_k_block(ql, qh, sc, 0.01 * (b as f32 + 1.0)));
            }
            let x: Vec<f32> = (0..blocks * 256)
                .map(|i| ((i as f32) * 0.0017 - 0.4).cos())
                .collect();
            let mut xq = Vec::new();
            quantize_q8_act(&x, &mut xq);
            let scalar = dot_q6_k_q8_scalar(&bytes, &xq);
            let actual = dot_q6_k_q8(&bytes, &xq);
            assert_eq!(scalar.to_bits(), actual.to_bits(), "blocks {blocks}");
            // Against the f32 kernel fed the dequantized activations: the
            // same products, so only float rounding separates them.
            let xr = dequantize_q8_act(&xq);
            let f32_dot = dot_q6_k_x_f32_scalar(&bytes, blocks, &xr);
            let denom = f32_dot.abs().max(1.0);
            assert!(
                (f32_dot - scalar).abs() / denom < 1e-4,
                "blocks {blocks}: int8 {scalar} vs f32 on the same activations {f32_dot}"
            );
        }
    }

    // ----- int8 dots on random blocks: the dispatcher (NEON SDOT,
    // AVX-512 VNNI, or scalar) against the scalar reference, to the bit -----

    fn lcg(seed: &mut u64) -> u8 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 33) as u8
    }

    /// Q8 activation blocks: random bytes and scales, with every fifth
    /// block all zero (zero scale, zero sum) and every seventh full scale
    /// (±127 throughout).
    fn random_q8_acts(n: usize, seed: &mut u64) -> Vec<Q8Act> {
        (0..n)
            .map(|b| {
                if b % 5 == 4 {
                    return Q8Act::default();
                }
                let q: [i8; 32] = std::array::from_fn(|_| {
                    let v = lcg(seed);
                    if b % 7 == 6 {
                        if v & 1 == 0 { 127 } else { -127 }
                    } else {
                        (v as i8).max(-127)
                    }
                });
                let sum = q.iter().map(|&v| v as i32).sum();
                let d = 0.001 + lcg(seed) as f32 / 3000.0;
                Q8Act { d, q, sum }
            })
            .collect()
    }

    fn f16_bytes(v: f32) -> [u8; 2] {
        half::f16::from_f32(v).to_bits().to_le_bytes()
    }

    /// Weight blocks of `bytes` each, every byte random except the f16
    /// scales at `scale_offsets`; every fourth block is saturated (all
    /// quant bytes 0xFF, the largest unsigned quant of every kind and
    /// -1 for Q8_0) and every sixth is the most negative Q8_0 (0x80).
    fn random_rows(
        blocks: usize,
        bytes: usize,
        quant: std::ops::Range<usize>,
        scale_offsets: &[usize],
        seed: &mut u64,
    ) -> Vec<u8> {
        let mut v = Vec::with_capacity(blocks * bytes);
        for b in 0..blocks {
            let mut blk: Vec<u8> = (0..bytes).map(|_| lcg(seed)).collect();
            if b % 4 == 3 {
                blk[quant.clone()].fill(0xFF);
            } else if b % 6 == 5 {
                blk[quant.clone()].fill(0x80);
            }
            for &o in scale_offsets {
                let s = f16_bytes(0.0005 + lcg(seed) as f32 / 30000.0);
                blk[o..o + 2].copy_from_slice(&s);
            }
            v.extend(blk);
        }
        v
    }

    fn report_int8_path() {
        if !dot_q8_0_q8_available() {
            eprintln!("no vector int8 path on this CPU: the dispatcher is the scalar reference");
        }
    }

    #[test]
    fn q8_0_int8_random_blocks_match_scalar_exactly() {
        report_int8_path();
        let mut seed = 11;
        for &blocks in &[1usize, 4, 5, 67] {
            let w = random_rows(blocks, 34, 2..34, &[0], &mut seed);
            let xq = random_q8_acts(blocks, &mut seed);
            let (got, want) = (dot_q8_0_q8(&w, &xq), dot_q8_0_q8_scalar(&w, &xq));
            assert_eq!(
                got.to_bits(),
                want.to_bits(),
                "blocks {blocks}: {got} vs {want}"
            );
        }
    }

    #[test]
    fn q4_k_int8_random_blocks_match_scalar_exactly() {
        report_int8_path();
        let mut seed = 12;
        for &blocks in &[1usize, 2, 3, 7, 16, 33] {
            let w = random_rows(blocks, 144, 16..144, &[0, 2], &mut seed);
            let xq = random_q8_acts(blocks * 8, &mut seed);
            let (got, want) = (dot_q4_k_q8(&w, &xq), dot_q4_k_q8_scalar(&w, &xq));
            assert_eq!(
                got.to_bits(),
                want.to_bits(),
                "blocks {blocks}: {got} vs {want}"
            );
        }
    }

    #[test]
    fn q6_k_int8_random_blocks_match_scalar_exactly() {
        report_int8_path();
        let mut seed = 13;
        for &blocks in &[1usize, 2, 3, 7, 16, 33] {
            let w = random_rows(blocks, 210, 0..192, &[208], &mut seed);
            let xq = random_q8_acts(blocks * 8, &mut seed);
            let (got, want) = (dot_q6_k_q8(&w, &xq), dot_q6_k_q8_scalar(&w, &xq));
            assert_eq!(
                got.to_bits(),
                want.to_bits(),
                "blocks {blocks}: {got} vs {want}"
            );
        }
    }

    /// The x86 Q4_K scale unpack (word arithmetic) against the
    /// element-wise reference.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn q4_k_scale_words_match_scalar() {
        for seed in 0..64u32 {
            let scales: [u8; 12] = std::array::from_fn(|i| {
                (seed.wrapping_mul(2654435761).wrapping_add(i as u32 * 40503) >> 13) as u8
            });
            let words = crate::matmul_avx512::q4_k_scale_words(&scales);
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            for s in 0..8 {
                let (sc, mn) = scale_min_q4_k(s, &scales);
                assert_eq!(bytes[s], sc, "scale {s}, seed {seed}");
                assert_eq!(bytes[8 + s], mn, "min {s}, seed {seed}");
            }
        }
    }

    #[test]
    fn q8_0_scaling_is_applied() {
        // Block A: scale 0.5, quants of 2 → dequant 1.0; dot with ones = 32.
        // Block B: scale 2.0, quants of 1 → dequant 2.0; dot with ones = 64.
        let mut bytes = Vec::new();
        bytes.extend(q8_0_block(0.5, [2; 32]));
        bytes.extend(q8_0_block(2.0, [1; 32]));
        let x = vec![1.0; 64];
        let got = dot_q8_0_x_f32(&bytes, 2, &x);
        assert!((got - 96.0).abs() < 1e-2, "got {got}");
    }
}
