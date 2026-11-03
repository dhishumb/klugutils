//! Int8 GEMM tiles for the batched CPU path (prompt prefill and
//! multi-session decode): one weight-row pair against four activation
//! vectors per register tile, so a row's nibble decode and scale work
//! are paid once per four activations instead of once per activation,
//! and every activation load feeds two rows.
//!
//! Two inner products, chosen at run time:
//!
//! - `SDOT` (ARMv8.2 `dotprod`: every Apple Silicon core, Android
//!   arm64 since Cortex-A75): four 4-element dots per instruction, one
//!   row against one activation.
//! - `SMMLA` (ARMv8.6 `i8mm`: Apple M2 / A15 and later, Cortex-A710 /
//!   X2 and later): a 2 × 2 tile of 8-element dots per instruction, two
//!   rows against two activations — twice the multiply-accumulates per
//!   instruction, with the operands read once for both.
//!
//! The M1 this was written on has `dotprod` but not `i8mm`, so the
//! `SMMLA` tile is instantiated twice from one macro: over the
//! instruction, and over an exact NEON emulation of it. The emulated
//! instantiation runs here and is held bit-identical to the scalar
//! reference and to the `SDOT` tile, so the only code that cannot
//! execute on this machine is the one-instruction wrapper. On an
//! `i8mm` machine the same tests also run the instruction.
//!
//! On x86-64 with AVX-512 VNNI (detected at run time) the tile is
//! `gemm_avx512`'s: four rows × four activations per tile on
//! `vpdpbusd`, under the same rules.
//!
//! Every variant of a kind performs the same floating-point steps in
//! the same order per (row, activation) — the integer sums are exact,
//! then per sub-block one multiply by the activation scale and one
//! fused multiply-add with the weight scale (and one fused
//! multiply-subtract for the K-quant min term) into a running
//! accumulator — so scalar, `SDOT` and `SMMLA` agree to the bit.

// The tiles are written against the block layouts line for line.
#![allow(clippy::needless_range_loop)]

use crate::matmul::{Q8Act, quantize_q8_act, scale_min_q4_k};
#[cfg(target_arch = "aarch64")]
use crate::matmul::{q6_k_scales_neon, scales_mins_q4_k_neon};

/// Activations quantized once per matmul, in the layouts the tiles
/// read. Slots are padded to a multiple of four; padding slots have
/// zero scale, zero sum and zero bytes, so they add nothing.
pub struct Q8ActPanel {
    /// Activation vectors present.
    pub n_act: usize,
    /// `n_act` rounded up to a multiple of four.
    pub n_slots: usize,
    /// 32-wide blocks per activation (`n_in / 32`).
    pub blocks: usize,
    /// Block scale: `[block][slot]`.
    pub d: Vec<f32>,
    /// Block byte sum: `[block][slot]`.
    pub sum: Vec<i32>,
    /// Bytes for the `SDOT` tile: `[block][slot][32]`.
    pub q: Vec<i8>,
    /// Bytes for the `SMMLA` tile, pair-interleaved by 8-byte segment:
    /// `[block][pair][segment 0..4][half 0..2][8]`, so one 16-byte load
    /// holds the same 8 elements of two activations.
    pub q_pairs: Vec<i8>,
}

impl Q8ActPanel {
    /// Quantize `n_act` activation vectors of `n_in` elements (`x` is
    /// `[n_act][n_in]`, `n_in` a multiple of 32) exactly as
    /// [`quantize_q8_act`] would each of them.
    pub fn pack(x: &[f32], n_in: usize, n_act: usize) -> Self {
        let mut panel = Self::zeroed(n_in, n_act);
        let Self {
            d, sum, q, q_pairs, ..
        } = &mut panel;
        Self::pack_blocks(x, n_in, n_act, 0, d, sum, q, q_pairs);
        panel
    }

    /// A panel for `n_act` activations of `n_in` elements with every
    /// slot zero, for [`Q8ActPanel::pack_blocks`] to fill.
    pub fn zeroed(n_in: usize, n_act: usize) -> Self {
        assert_eq!(n_in % 32, 0);
        let blocks = n_in / 32;
        let n_slots = n_act.div_ceil(4) * 4;
        Self {
            n_act,
            n_slots,
            blocks,
            d: vec![0.0f32; blocks * n_slots],
            sum: vec![0i32; blocks * n_slots],
            q: vec![0i8; blocks * n_slots * 32],
            q_pairs: vec![0i8; blocks * n_slots * 32],
        }
    }

    /// Quantize blocks `first..first + d.len() / n_slots` of every
    /// activation in `x` (`[n_act][n_in]`) into those blocks' part of
    /// a panel: `d` and `sum` are their `n_slots` entries each, `q` and
    /// `q_pairs` their `n_slots * 32` bytes each, cut from a
    /// [`Q8ActPanel::zeroed`] panel's fields at block boundaries. The
    /// blocks are independent ([`quantize_q8_act`] works block by
    /// block), so disjoint block ranges can be filled concurrently and
    /// the panel is the one [`Q8ActPanel::pack`] builds.
    #[allow(clippy::too_many_arguments)]
    pub fn pack_blocks(
        x: &[f32],
        n_in: usize,
        n_act: usize,
        first: usize,
        d: &mut [f32],
        sum: &mut [i32],
        q: &mut [i8],
        q_pairs: &mut [i8],
    ) {
        assert_eq!(n_in % 32, 0);
        assert_eq!(x.len(), n_act * n_in);
        let n_slots = n_act.div_ceil(4) * 4;
        let n_blocks = d.len() / n_slots;
        assert!(first + n_blocks <= n_in / 32);
        assert_eq!(d.len(), n_blocks * n_slots);
        assert_eq!(sum.len(), d.len());
        assert_eq!(q.len(), d.len() * 32);
        assert_eq!(q_pairs.len(), d.len() * 32);
        let mut xq: Vec<Q8Act> = Vec::with_capacity(1);
        for j in 0..n_blocks {
            let b = first + j;
            for a in 0..n_act {
                let off = a * n_in + b * 32;
                quantize_q8_act(&x[off..off + 32], &mut xq);
                let blk = &xq[0];
                let slot = j * n_slots + a;
                d[slot] = blk.d;
                sum[slot] = blk.sum;
                q[slot * 32..(slot + 1) * 32].copy_from_slice(&blk.q);
                let pair_base = (j * n_slots + (a & !1)) * 32;
                let half = a & 1;
                for seg in 0..4 {
                    let dst = pair_base + seg * 16 + half * 8;
                    q_pairs[dst..dst + 8].copy_from_slice(&blk.q[seg * 8..seg * 8 + 8]);
                }
            }
        }
    }
}

/// Whether [`gemm_q4_k_q8`] and friends run an int8 tile on this CPU
/// (`dotprod` or `i8mm` on aarch64, AVX-512 VNNI on x86-64); elsewhere
/// they are scalar and the caller should keep the f32 kernels.
pub fn gemm_q8_available() -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        return std::arch::is_aarch64_feature_detected!("dotprod")
            || std::arch::is_aarch64_feature_detected!("i8mm");
    }
    #[cfg(target_arch = "x86_64")]
    {
        return crate::matmul_avx512::int8_available();
    }
    #[allow(unreachable_code)]
    false
}

/// Which tile [`gemm_q4_k_q8`] and friends pick on this CPU, for logs.
pub fn gemm_q8_tile_name() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("i8mm") {
            return "smmla";
        }
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            return "sdot";
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if crate::matmul_avx512::int8_available() {
            return "avx512-vnni";
        }
    }
    "scalar"
}

// Each architecture resolves only its own tile names; elsewhere only
// the scalar reference exists.
#[cfg(target_arch = "aarch64")]
macro_rules! dispatch {
    ($scalar:ident, $sdot:ident, $smmla:ident, $avx512:path, $rows:expr, $n_rows:expr, $panel:expr, $out:expr) => {{
        if std::arch::is_aarch64_feature_detected!("i8mm") {
            // SAFETY: the feature check is what the target_feature
            // attribute requires; the tile asserts its lengths.
            return unsafe { $smmla($rows, $n_rows, $panel, $out) };
        }
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            // SAFETY: as above.
            return unsafe { $sdot($rows, $n_rows, $panel, $out) };
        }
        $scalar($rows, $n_rows, $panel, $out)
    }};
}
#[cfg(target_arch = "x86_64")]
macro_rules! dispatch {
    ($scalar:ident, $sdot:ident, $smmla:ident, $avx512:path, $rows:expr, $n_rows:expr, $panel:expr, $out:expr) => {{
        if crate::matmul_avx512::int8_available() {
            // SAFETY: `int8_available` checks avx512f, avx512bw, avx512vl
            // and avx512vnni, every feature the tile enables; the tile
            // asserts its lengths.
            return unsafe { $avx512($rows, $n_rows, $panel, $out) };
        }
        $scalar($rows, $n_rows, $panel, $out)
    }};
}
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
macro_rules! dispatch {
    ($scalar:ident, $sdot:ident, $smmla:ident, $avx512:path, $rows:expr, $n_rows:expr, $panel:expr, $out:expr) => {{ $scalar($rows, $n_rows, $panel, $out) }};
}

/// `out[r * panel.n_act + a] = row_r · x_a` for `n_rows` Q4_K rows
/// (`rows` is `n_rows * blocks / 8 * 144` bytes) and the panel's
/// activations.
pub fn gemm_q4_k_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    dispatch!(
        gemm_q4_k_q8_scalar,
        gemm_q4_k_q8_sdot,
        gemm_q4_k_q8_smmla,
        crate::gemm_avx512::gemm_q4_k_q8,
        rows,
        n_rows,
        panel,
        out
    )
}

/// Q6_K rows (`n_rows * blocks / 8 * 210` bytes).
pub fn gemm_q6_k_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    dispatch!(
        gemm_q6_k_q8_scalar,
        gemm_q6_k_q8_sdot,
        gemm_q6_k_q8_smmla,
        crate::gemm_avx512::gemm_q6_k_q8,
        rows,
        n_rows,
        panel,
        out
    )
}

/// Q8_0 rows (`n_rows * blocks * 34` bytes).
pub fn gemm_q8_0_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    dispatch!(
        gemm_q8_0_q8_scalar,
        gemm_q8_0_q8_sdot,
        gemm_q8_0_q8_smmla,
        crate::gemm_avx512::gemm_q8_0_q8,
        rows,
        n_rows,
        panel,
        out
    )
}

fn check(rows: &[u8], n_rows: usize, bytes_per_row: usize, panel: &Q8ActPanel, out: &[f32]) {
    assert_eq!(rows.len(), n_rows * bytes_per_row, "weight rows length");
    assert_eq!(out.len(), n_rows * panel.n_act, "output length");
}

fn f16(lo: u8, hi: u8) -> f32 {
    half::f16::from_bits(u16::from_le_bytes([lo, hi])).to_f32()
}

// ---------------------------------------------------------------------
// Scalar references
// ---------------------------------------------------------------------

/// Portable reference for [`gemm_q4_k_q8`]; the tiles match it to the bit.
pub fn gemm_q4_k_q8_scalar(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks / 8 * 144;
    check(rows, n_rows, bytes_per_row, panel, out);
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    for r in 0..n_rows {
        let row = &rows[r * bytes_per_row..(r + 1) * bytes_per_row];
        for a in 0..n_act {
            // Two accumulator sets by sub-block parity, as the tiles.
            let mut sets = [0.0f32; 2];
            for sb in 0..panel.blocks / 8 {
                let block = &row[sb * 144..(sb + 1) * 144];
                let d = f16(block[0], block[1]);
                let dmin = f16(block[2], block[3]);
                let scales = &block[4..16];
                let qs = &block[16..144];
                for s in 0..8 {
                    let acc = &mut sets[s % 2];
                    let blk = sb * 8 + s;
                    let slot = blk * n_slots + a;
                    let xq = &panel.q[slot * 32..(slot + 1) * 32];
                    let chunk = &qs[(s / 2) * 32..(s / 2 + 1) * 32];
                    let mut dot = 0i32;
                    for l in 0..32 {
                        let w = if s % 2 == 0 {
                            chunk[l] & 0x0F
                        } else {
                            chunk[l] >> 4
                        };
                        dot += (w as i32) * (xq[l] as i32);
                    }
                    let (sc, m) = scale_min_q4_k(s, scales);
                    let xd = panel.d[slot];
                    let p = ((sc as i32) * dot) as f32 * xd;
                    *acc = d.mul_add(p, *acc);
                    let pm = ((m as i32) * panel.sum[slot]) as f32 * xd;
                    *acc = (-dmin).mul_add(pm, *acc);
                }
            }
            out[r * n_act + a] = sets[0] + sets[1];
        }
    }
}

/// The 16 sub-blocks of a Q6_K super-block in the order the tiles
/// decode them: `(half, j, qidx)` → sub-block `half * 8 + qidx * 2 + j`.
fn q6_k_order() -> [(usize, usize, usize); 16] {
    let mut v = [(0usize, 0usize, 0usize); 16];
    let mut i = 0;
    for half in 0..2 {
        for j in 0..2 {
            for qidx in 0..4 {
                v[i] = (half, j, qidx);
                i += 1;
            }
        }
    }
    v
}

/// One Q6_K sub-block's 16 signed quants.
fn q6_k_subblock(block: &[u8], half: usize, j: usize, qidx: usize) -> [i8; 16] {
    let ql = &block[0..128];
    let qh = &block[128..192];
    let (ql_off, qh_off, l_start) = (half * 64, half * 32, j * 16);
    let ql_extra = (qidx & 1) * 32;
    let high_nibble = qidx >= 2;
    let qh_shift = (qidx * 2) as u32;
    let mut q = [0i8; 16];
    for i in 0..16 {
        let l = l_start + i;
        let ql_byte = ql[ql_off + l + ql_extra];
        let low_or_high = if high_nibble {
            ql_byte >> 4
        } else {
            ql_byte & 0x0F
        };
        let high2 = (qh[qh_off + l] >> qh_shift) & 0x03;
        q[i] = (((low_or_high | (high2 << 4)) as i32) - 32) as i8;
    }
    q
}

/// Portable reference for [`gemm_q6_k_q8`].
pub fn gemm_q6_k_q8_scalar(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks / 8 * 210;
    check(rows, n_rows, bytes_per_row, panel, out);
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    let order = q6_k_order();
    for r in 0..n_rows {
        let row = &rows[r * bytes_per_row..(r + 1) * bytes_per_row];
        for a in 0..n_act {
            // Two accumulator sets by sub-block parity, as the tiles.
            let mut sets = [0.0f32; 2];
            for sb in 0..panel.blocks / 8 {
                let block = &row[sb * 210..(sb + 1) * 210];
                let sc = &block[192..208];
                let d = f16(block[208], block[209]);
                for &(half, j, qidx) in &order {
                    let s = half * 8 + qidx * 2 + j;
                    let acc = &mut sets[s % 2];
                    let q = q6_k_subblock(block, half, j, qidx);
                    // Sub-block `s` is elements `half*128 + s'*16` with
                    // s' = qidx*2 + j: activation block `half*4 + s'/2`,
                    // half `s' & 1` = j.
                    let blk = sb * 8 + half * 4 + qidx;
                    let slot = blk * n_slots + a;
                    let xq = &panel.q[slot * 32 + j * 16..slot * 32 + j * 16 + 16];
                    let mut dot = 0i32;
                    for i in 0..16 {
                        dot += (q[i] as i32) * (xq[i] as i32);
                    }
                    let p = ((sc[s] as i8 as i32) * dot) as f32 * panel.d[slot];
                    *acc = d.mul_add(p, *acc);
                }
            }
            out[r * n_act + a] = sets[0] + sets[1];
        }
    }
}

/// Portable reference for [`gemm_q8_0_q8`].
pub fn gemm_q8_0_q8_scalar(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks * 34;
    check(rows, n_rows, bytes_per_row, panel, out);
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    for r in 0..n_rows {
        let row = &rows[r * bytes_per_row..(r + 1) * bytes_per_row];
        for a in 0..n_act {
            // Two accumulator sets by block parity, as the tiles.
            let mut sets = [0.0f32; 2];
            for b in 0..panel.blocks {
                let block = &row[b * 34..(b + 1) * 34];
                let d = f16(block[0], block[1]);
                let slot = b * n_slots + a;
                let xq = &panel.q[slot * 32..(slot + 1) * 32];
                let mut dot = 0i32;
                for l in 0..32 {
                    dot += (block[2 + l] as i8 as i32) * (xq[l] as i32);
                }
                sets[b % 2] = (d * panel.d[slot]).mul_add(dot as f32, sets[b % 2]);
            }
            out[r * n_act + a] = sets[0] + sets[1];
        }
    }
}

// ---------------------------------------------------------------------
// NEON tiles
// ---------------------------------------------------------------------

#[cfg(target_arch = "aarch64")]
mod neon {
    use super::*;
    use core::arch::aarch64::*;

    /// One `SDOT`: four-lane i32 sums of 16 signed-byte products.
    #[target_feature(enable = "dotprod")]
    #[inline]
    unsafe fn sdot(acc: int32x4_t, a: int8x16_t, b: int8x16_t) -> int32x4_t {
        let mut acc = acc;
        // SAFETY: register arithmetic; `dotprod` is enabled on this
        // function and checked at run time by the dispatcher.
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

    /// One `SMMLA`: `a` holds two rows of 8 bytes, `b` two columns of
    /// 8 bytes; the lanes accumulate `[a0·b0, a0·b1, a1·b0, a1·b1]`.
    #[target_feature(enable = "i8mm")]
    #[inline]
    unsafe fn smmla_hw(acc: int32x4_t, a: int8x16_t, b: int8x16_t) -> int32x4_t {
        let mut acc = acc;
        // SAFETY: register arithmetic; `i8mm` is enabled on this
        // function and checked at run time by the dispatcher.
        unsafe {
            core::arch::asm!(
                "smmla {acc:v}.4s, {a:v}.16b, {b:v}.16b",
                acc = inout(vreg) acc,
                a = in(vreg) a,
                b = in(vreg) b,
                options(pure, nomem, nostack),
            );
        }
        acc
    }

    /// `SMMLA` by definition, on baseline NEON: the instantiation the
    /// tests run on a CPU without `i8mm`, and the tile's proof of layout.
    #[inline(always)]
    unsafe fn smmla_emulated(acc: int32x4_t, a: int8x16_t, b: int8x16_t) -> int32x4_t {
        // SAFETY: lane-level arithmetic only.
        unsafe {
            let (a0, a1) = (vget_low_s8(a), vget_high_s8(a));
            let (b0, b1) = (vget_low_s8(b), vget_high_s8(b));
            let dot = |x: int8x8_t, y: int8x8_t| vaddvq_s32(vpaddlq_s16(vmull_s8(x, y)));
            let lanes = [dot(a0, b0), dot(a0, b1), dot(a1, b0), dot(a1, b1)];
            vaddq_s32(acc, vld1q_s32(lanes.as_ptr()))
        }
    }

    /// `[r0[0..8], r1[0..8]]` and `[r0[8..16], r1[8..16]]` from two rows'
    /// 16-byte vectors: the `SMMLA` left operands.
    #[inline(always)]
    unsafe fn zip_rows(r0: int8x16_t, r1: int8x16_t) -> (int8x16_t, int8x16_t) {
        // SAFETY: register shuffles.
        unsafe {
            let (a, b) = (vreinterpretq_u64_s8(r0), vreinterpretq_u64_s8(r1));
            (
                vreinterpretq_s8_u64(vzip1q_u64(a, b)),
                vreinterpretq_s8_u64(vzip2q_u64(a, b)),
            )
        }
    }

    /// Fold four `SDOT` accumulators (one per activation) into one
    /// vector of sums: `[Σa0, Σa1, Σa2, Σa3]`.
    #[inline(always)]
    unsafe fn fold4(a: [int32x4_t; 4]) -> int32x4_t {
        // SAFETY: register arithmetic.
        unsafe { vpaddq_s32(vpaddq_s32(a[0], a[1]), vpaddq_s32(a[2], a[3])) }
    }

    /// `[v0, v1, v0, v1]` and `[v2, v3, v2, v3]`: an activation-side
    /// vector spread over the two `SMMLA` tiles' lane order.
    #[inline(always)]
    unsafe fn spread_f32(v: float32x4_t) -> (float32x4_t, float32x4_t) {
        // SAFETY: register shuffles.
        unsafe {
            (
                vcombine_f32(vget_low_f32(v), vget_low_f32(v)),
                vcombine_f32(vget_high_f32(v), vget_high_f32(v)),
            )
        }
    }
    #[inline(always)]
    unsafe fn spread_s32(v: int32x4_t) -> (int32x4_t, int32x4_t) {
        // SAFETY: register shuffles.
        unsafe {
            (
                vcombine_s32(vget_low_s32(v), vget_low_s32(v)),
                vcombine_s32(vget_high_s32(v), vget_high_s32(v)),
            )
        }
    }

    /// The float step shared by every variant, per (row, activation)
    /// lane: `acc = d · (cvt(sc · dot) · xd) + acc`, then the min term
    /// `acc = acc − dmin · (cvt(m · xsum) · xd)` when `mins` is given.
    #[inline(always)]
    unsafe fn scale_step(
        acc: float32x4_t,
        dots: int32x4_t,
        sc: int32x4_t,
        xd: float32x4_t,
        d: float32x4_t,
        mins: Option<(int32x4_t, int32x4_t, float32x4_t)>,
    ) -> float32x4_t {
        // SAFETY: register arithmetic.
        unsafe {
            let p = vmulq_f32(vcvtq_f32_s32(vmulq_s32(sc, dots)), xd);
            let mut acc = vfmaq_f32(acc, p, d);
            if let Some((m, xsum, dmin)) = mins {
                let pm = vmulq_f32(vcvtq_f32_s32(vmulq_s32(m, xsum)), xd);
                acc = vfmsq_f32(acc, pm, dmin);
            }
            acc
        }
    }

    /// Row pointers for pair `rp`; an odd tail row is paired with itself
    /// and its duplicate outputs are dropped.
    #[inline(always)]
    fn row_pair(
        rows: &[u8],
        n_rows: usize,
        bytes_per_row: usize,
        rp: usize,
    ) -> (*const u8, *const u8) {
        let r0 = rp * 2;
        let r1 = (r0 + 1).min(n_rows - 1);
        (
            rows[r0 * bytes_per_row..].as_ptr(),
            rows[r1 * bytes_per_row..].as_ptr(),
        )
    }

    /// Store a 2 × 4 tile in `SDOT` lane order (`[r0a0..r0a3]`,
    /// `[r1a0..r1a3]`) to `out`, dropping padding slots and a duplicated
    /// tail row.
    #[inline(always)]
    unsafe fn store_rows(
        out: &mut [f32],
        n_rows: usize,
        n_act: usize,
        rp: usize,
        g: usize,
        acc0: float32x4_t,
        acc1: float32x4_t,
    ) {
        let mut lanes = [0f32; 8];
        // SAFETY: `lanes` is 8 floats.
        unsafe {
            vst1q_f32(lanes.as_mut_ptr(), acc0);
            vst1q_f32(lanes.as_mut_ptr().add(4), acc1);
        }
        for r in 0..2 {
            let row = rp * 2 + r;
            if row >= n_rows {
                break;
            }
            for a in 0..4 {
                let act = g * 4 + a;
                if act < n_act {
                    out[row * n_act + act] = lanes[r * 4 + a];
                }
            }
        }
    }

    /// Store the two `SMMLA` tiles (`[r0a0, r0a1, r1a0, r1a1]`,
    /// `[r0a2, r0a3, r1a2, r1a3]`).
    #[inline(always)]
    unsafe fn store_tiles(
        out: &mut [f32],
        n_rows: usize,
        n_act: usize,
        rp: usize,
        g: usize,
        t01: float32x4_t,
        t23: float32x4_t,
    ) {
        let mut lanes = [0f32; 8];
        // SAFETY: `lanes` is 8 floats.
        unsafe {
            vst1q_f32(lanes.as_mut_ptr(), t01);
            vst1q_f32(lanes.as_mut_ptr().add(4), t23);
        }
        // lanes: [r0a0, r0a1, r1a0, r1a1, r0a2, r0a3, r1a2, r1a3]
        let idx = |r: usize, a: usize| (a / 2) * 4 + r * 2 + (a % 2);
        for r in 0..2 {
            let row = rp * 2 + r;
            if row >= n_rows {
                break;
            }
            for a in 0..4 {
                let act = g * 4 + a;
                if act < n_act {
                    out[row * n_act + act] = lanes[idx(r, a)];
                }
            }
        }
    }

    // ----- SDOT tiles ---------------------------------------------------

    /// One 32-element sub-block for the `SDOT` tile: the two rows'
    /// 16-byte halves against four activations' plain bytes.
    #[target_feature(enable = "dotprod")]
    #[inline]
    unsafe fn sdot_subblock32(
        w0: (int8x16_t, int8x16_t),
        w1: (int8x16_t, int8x16_t),
        x: *const i8,
    ) -> (int32x4_t, int32x4_t) {
        // SAFETY: `x` points at four consecutive 32-byte slots.
        unsafe {
            let z = vdupq_n_s32(0);
            let mut a0 = [z; 4];
            let mut a1 = [z; 4];
            for a in 0..4 {
                let xa = vld1q_s8(x.add(a * 32));
                let xb = vld1q_s8(x.add(a * 32 + 16));
                a0[a] = sdot(sdot(z, w0.0, xa), w0.1, xb);
                a1[a] = sdot(sdot(z, w1.0, xa), w1.1, xb);
            }
            (fold4(a0), fold4(a1))
        }
    }

    /// Sum of the two accumulator sets, in the scalar references' order.
    #[inline(always)]
    unsafe fn sum_sets(sets: [float32x4_t; 2]) -> float32x4_t {
        // SAFETY: register arithmetic.
        unsafe { vaddq_f32(sets[0], sets[1]) }
    }

    /// The two rows' low and high nibble halves for one 64-element
    /// chunk of a Q4_K super-block: `(lo0, lo1, hi0, hi1)`, each a pair of
    /// 16-byte vectors covering 32 elements.
    #[inline(always)]
    unsafe fn q4_k_nibbles(
        b0: *const u8,
        b1: *const u8,
        outer: usize,
        mask: uint8x16_t,
    ) -> [((int8x16_t, int8x16_t), (int8x16_t, int8x16_t)); 2] {
        // SAFETY: reads stay within the 144-byte blocks.
        unsafe {
            let q0a = vld1q_u8(b0.add(16 + outer * 32));
            let q0b = vld1q_u8(b0.add(16 + outer * 32 + 16));
            let q1a = vld1q_u8(b1.add(16 + outer * 32));
            let q1b = vld1q_u8(b1.add(16 + outer * 32 + 16));
            let lo0 = (
                vreinterpretq_s8_u8(vandq_u8(q0a, mask)),
                vreinterpretq_s8_u8(vandq_u8(q0b, mask)),
            );
            let lo1 = (
                vreinterpretq_s8_u8(vandq_u8(q1a, mask)),
                vreinterpretq_s8_u8(vandq_u8(q1b, mask)),
            );
            let hi0 = (
                vreinterpretq_s8_u8(vshrq_n_u8::<4>(q0a)),
                vreinterpretq_s8_u8(vshrq_n_u8::<4>(q0b)),
            );
            let hi1 = (
                vreinterpretq_s8_u8(vshrq_n_u8::<4>(q1a)),
                vreinterpretq_s8_u8(vshrq_n_u8::<4>(q1b)),
            );
            [(lo0, lo1), (hi0, hi1)]
        }
    }

    #[target_feature(enable = "dotprod")]
    pub(super) unsafe fn gemm_q4_k_q8_sdot(
        rows: &[u8],
        n_rows: usize,
        panel: &Q8ActPanel,
        out: &mut [f32],
    ) {
        let bytes_per_row = panel.blocks / 8 * 144;
        check(rows, n_rows, bytes_per_row, panel, out);
        let (n_act, n_slots) = (panel.n_act, panel.n_slots);
        // SAFETY: every read stays within the rows (asserted) and the
        // panel's vectors (sized `blocks * n_slots`).
        unsafe {
            let mask = vdupq_n_u8(0x0F);
            // Activation group outermost: its panel slice stays in L1
            // while the weight rows stream past; the other order streams
            // the whole panel from L2 once per row pair.
            for g in 0..n_slots / 4 {
                for rp in 0..n_rows.div_ceil(2) {
                    let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                    // Two accumulator sets per row, by sub-block parity, so
                    // consecutive sub-blocks' fused multiply-adds overlap
                    // instead of serialising on one register.
                    let z = vdupq_n_f32(0.0);
                    let mut acc0 = [z; 2];
                    let mut acc1 = [z; 2];
                    for sb in 0..panel.blocks / 8 {
                        let b0 = p0.add(sb * 144);
                        let b1 = p1.add(sb * 144);
                        let d0v = vdupq_n_f32(f16(*b0, *b0.add(1)));
                        let d1v = vdupq_n_f32(f16(*b1, *b1.add(1)));
                        let dm0v = vdupq_n_f32(f16(*b0.add(2), *b0.add(3)));
                        let dm1v = vdupq_n_f32(f16(*b1.add(2), *b1.add(3)));
                        let (sc0, mn0) = scales_mins_q4_k_neon(b0.add(4));
                        let (sc1, mn1) = scales_mins_q4_k_neon(b1.add(4));
                        // Sub-block `s` = 2·outer + k, scale lane `$lane` of
                        // vector `$v`, accumulator set `s % 4`.
                        macro_rules! sub {
                            ($outer:literal, $k:literal, $v:literal, $lane:literal, $set:literal, $nib:expr) => {{
                                let s = $outer * 2 + $k;
                                let (w0, w1) = $nib[$k];
                                let blk = sb * 8 + s;
                                let slot = blk * n_slots + g * 4;
                                let (dots0, dots1) =
                                    sdot_subblock32(w0, w1, panel.q.as_ptr().add(slot * 32));
                                let xd = vld1q_f32(panel.d.as_ptr().add(slot));
                                let xs = vld1q_s32(panel.sum.as_ptr().add(slot));
                                acc0[$set] = scale_step(
                                    acc0[$set],
                                    dots0,
                                    vdupq_laneq_s32::<$lane>(sc0[$v]),
                                    xd,
                                    d0v,
                                    Some((vdupq_laneq_s32::<$lane>(mn0[$v]), xs, dm0v)),
                                );
                                acc1[$set] = scale_step(
                                    acc1[$set],
                                    dots1,
                                    vdupq_laneq_s32::<$lane>(sc1[$v]),
                                    xd,
                                    d1v,
                                    Some((vdupq_laneq_s32::<$lane>(mn1[$v]), xs, dm1v)),
                                );
                            }};
                        }
                        let nib = q4_k_nibbles(b0, b1, 0, mask);
                        sub!(0, 0, 0, 0, 0, nib);
                        sub!(0, 1, 0, 1, 1, nib);
                        let nib = q4_k_nibbles(b0, b1, 1, mask);
                        sub!(1, 0, 0, 2, 0, nib);
                        sub!(1, 1, 0, 3, 1, nib);
                        let nib = q4_k_nibbles(b0, b1, 2, mask);
                        sub!(2, 0, 1, 0, 0, nib);
                        sub!(2, 1, 1, 1, 1, nib);
                        let nib = q4_k_nibbles(b0, b1, 3, mask);
                        sub!(3, 0, 1, 2, 0, nib);
                        sub!(3, 1, 1, 3, 1, nib);
                    }
                    store_rows(out, n_rows, n_act, rp, g, sum_sets(acc0), sum_sets(acc1));
                }
            }
        }
    }

    /// Decode the four Q6_K sub-blocks that share one `(half, j)` of a
    /// row: `qidx` 0..4 → sub-block `qidx * 2 + j` of that half.
    #[inline(always)]
    unsafe fn q6_k_decode4(block: *const u8, half: usize, j: usize) -> [int8x16_t; 4] {
        // SAFETY: reads stay within the 210-byte block.
        unsafe {
            let low_mask = vdupq_n_u8(0x0F);
            let two_mask = vdupq_n_u8(0x03);
            let bias = vdupq_n_s8(32);
            let (ql_off, qh_off, l_start) = (half * 64, half * 32, j * 16);
            let ql_a = vld1q_u8(block.add(ql_off + l_start));
            let ql_b = vld1q_u8(block.add(ql_off + l_start + 32));
            let qh_v = vld1q_u8(block.add(128 + qh_off + l_start));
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
            let mut q = [vdupq_n_s8(0); 4];
            for qidx in 0..4 {
                let combined = vorrq_u8(nib[qidx], vshlq_n_u8::<4>(hi[qidx]));
                q[qidx] = vsubq_s8(vreinterpretq_s8_u8(combined), bias);
            }
            q
        }
    }

    #[target_feature(enable = "dotprod")]
    pub(super) unsafe fn gemm_q6_k_q8_sdot(
        rows: &[u8],
        n_rows: usize,
        panel: &Q8ActPanel,
        out: &mut [f32],
    ) {
        let bytes_per_row = panel.blocks / 8 * 210;
        check(rows, n_rows, bytes_per_row, panel, out);
        let (n_act, n_slots) = (panel.n_act, panel.n_slots);
        // SAFETY: as in the Q4_K tile.
        unsafe {
            for g in 0..n_slots / 4 {
                for rp in 0..n_rows.div_ceil(2) {
                    let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                    let z = vdupq_n_f32(0.0);
                    let mut acc0 = [z; 2];
                    let mut acc1 = [z; 2];
                    for sb in 0..panel.blocks / 8 {
                        let b0 = p0.add(sb * 210);
                        let b1 = p1.add(sb * 210);
                        let d0v = vdupq_n_f32(f16(*b0.add(208), *b0.add(209)));
                        let d1v = vdupq_n_f32(f16(*b1.add(208), *b1.add(209)));
                        let sc0 = q6_k_scales_neon(b0.add(192) as *const i8);
                        let sc1 = q6_k_scales_neon(b1.add(192) as *const i8);
                        // Sub-block `half*8 + qidx*2 + j` of the decoded
                        // quartet: scale vector `$v` lane `$lane`; its
                        // accumulator set is the sub-block's parity, `j`.
                        macro_rules! sub {
                            ($half:literal, $j:literal, $qidx:literal, $v:literal, $lane:literal, $w0:expr, $w1:expr) => {{
                                let blk = sb * 8 + $half * 4 + $qidx;
                                let slot = blk * n_slots + g * 4;
                                let x = panel.q.as_ptr().add(slot * 32 + $j * 16);
                                let zi = vdupq_n_s32(0);
                                let mut a0 = [zi; 4];
                                let mut a1 = [zi; 4];
                                for a in 0..4 {
                                    let xa = vld1q_s8(x.add(a * 32));
                                    a0[a] = sdot(zi, $w0[$qidx], xa);
                                    a1[a] = sdot(zi, $w1[$qidx], xa);
                                }
                                let xd = vld1q_f32(panel.d.as_ptr().add(slot));
                                acc0[$j] = scale_step(
                                    acc0[$j],
                                    fold4(a0),
                                    vdupq_laneq_s32::<$lane>(sc0[$v]),
                                    xd,
                                    d0v,
                                    None,
                                );
                                acc1[$j] = scale_step(
                                    acc1[$j],
                                    fold4(a1),
                                    vdupq_laneq_s32::<$lane>(sc1[$v]),
                                    xd,
                                    d1v,
                                    None,
                                );
                            }};
                        }
                        // (half, j): sub-blocks half*8 + {j, 2+j, 4+j, 6+j}
                        // → vectors half*2 + {0, 0, 1, 1}, lanes {j, 2+j, j, 2+j}.
                        macro_rules! quartet {
                            ($half:literal, $j:literal, $vlo:literal, $vhi:literal, $la:literal, $lb:literal) => {{
                                let w0 = q6_k_decode4(b0, $half, $j);
                                let w1 = q6_k_decode4(b1, $half, $j);
                                sub!($half, $j, 0, $vlo, $la, w0, w1);
                                sub!($half, $j, 1, $vlo, $lb, w0, w1);
                                sub!($half, $j, 2, $vhi, $la, w0, w1);
                                sub!($half, $j, 3, $vhi, $lb, w0, w1);
                            }};
                        }
                        quartet!(0, 0, 0, 1, 0, 2);
                        quartet!(0, 1, 0, 1, 1, 3);
                        quartet!(1, 0, 2, 3, 0, 2);
                        quartet!(1, 1, 2, 3, 1, 3);
                    }
                    store_rows(out, n_rows, n_act, rp, g, sum_sets(acc0), sum_sets(acc1));
                }
            }
        }
    }

    #[target_feature(enable = "dotprod")]
    pub(super) unsafe fn gemm_q8_0_q8_sdot(
        rows: &[u8],
        n_rows: usize,
        panel: &Q8ActPanel,
        out: &mut [f32],
    ) {
        let bytes_per_row = panel.blocks * 34;
        check(rows, n_rows, bytes_per_row, panel, out);
        let (n_act, n_slots) = (panel.n_act, panel.n_slots);
        // SAFETY: as in the Q4_K tile.
        unsafe {
            for g in 0..n_slots / 4 {
                for rp in 0..n_rows.div_ceil(2) {
                    let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                    // Four accumulator sets per row, by block index mod 4.
                    let z = vdupq_n_f32(0.0);
                    let mut acc0 = [z; 2];
                    let mut acc1 = [z; 2];
                    macro_rules! block {
                        ($b:expr, $set:literal) => {{
                            let b = $b;
                            let b0 = p0.add(b * 34);
                            let b1 = p1.add(b * 34);
                            let d0 = f16(*b0, *b0.add(1));
                            let d1 = f16(*b1, *b1.add(1));
                            let w0 = (
                                vld1q_s8(b0.add(2) as *const i8),
                                vld1q_s8(b0.add(18) as *const i8),
                            );
                            let w1 = (
                                vld1q_s8(b1.add(2) as *const i8),
                                vld1q_s8(b1.add(18) as *const i8),
                            );
                            let slot = b * n_slots + g * 4;
                            let (dots0, dots1) =
                                sdot_subblock32(w0, w1, panel.q.as_ptr().add(slot * 32));
                            let xd = vld1q_f32(panel.d.as_ptr().add(slot));
                            acc0[$set] =
                                vfmaq_f32(acc0[$set], vcvtq_f32_s32(dots0), vmulq_n_f32(xd, d0));
                            acc1[$set] =
                                vfmaq_f32(acc1[$set], vcvtq_f32_s32(dots1), vmulq_n_f32(xd, d1));
                        }};
                    }
                    let mut b = 0;
                    while b + 2 <= panel.blocks {
                        block!(b, 0);
                        block!(b + 1, 1);
                        b += 2;
                    }
                    if b < panel.blocks {
                        block!(b, 0);
                    }
                    store_rows(out, n_rows, n_act, rp, g, sum_sets(acc0), sum_sets(acc1));
                }
            }
        }
    }

    // ----- SMMLA tiles --------------------------------------------------

    /// The three `SMMLA` tiles, instantiated over an inner product `$mmla`
    /// and the attribute the instantiation needs.
    macro_rules! smmla_tiles {
        ($mmla:ident, $sub:ident, $q4:ident, $q6:ident, $q8:ident $(, #[$attr:meta])*) => {
            /// One 32-element sub-block: rows zipped into `SMMLA` left
            /// operands against two activation pairs' interleaved bytes.
            /// Returns the `[r0a0, r0a1, r1a0, r1a1]` and
            /// `[r0a2, r0a3, r1a2, r1a3]` sums.
            $(#[$attr])*
            #[inline]
            unsafe fn $sub(
                w0: (int8x16_t, int8x16_t),
                w1: (int8x16_t, int8x16_t),
                x: *const i8,
            ) -> (int32x4_t, int32x4_t) {
                // SAFETY: `x` points at two consecutive 64-byte pair slots.
                unsafe {
                    let (a0, a1) = zip_rows(w0.0, w1.0);
                    let (a2, a3) = zip_rows(w0.1, w1.1);
                    let z = vdupq_n_s32(0);
                    let mut t = [z; 2];
                    for p in 0..2 {
                        let xp = x.add(p * 64);
                        let mut acc = $mmla(z, a0, vld1q_s8(xp));
                        acc = $mmla(acc, a1, vld1q_s8(xp.add(16)));
                        acc = $mmla(acc, a2, vld1q_s8(xp.add(32)));
                        acc = $mmla(acc, a3, vld1q_s8(xp.add(48)));
                        t[p] = acc;
                    }
                    (t[0], t[1])
                }
            }

            $(#[$attr])*
            pub(super) unsafe fn $q4(
                rows: &[u8],
                n_rows: usize,
                panel: &Q8ActPanel,
                out: &mut [f32],
            ) {
                let bytes_per_row = panel.blocks / 8 * 144;
                check(rows, n_rows, bytes_per_row, panel, out);
                let (n_act, n_slots) = (panel.n_act, panel.n_slots);
                // SAFETY: every read stays within the rows (asserted) and
                // the panel's vectors (sized `blocks * n_slots`).
                unsafe {
                    let mask = vdupq_n_u8(0x0F);
                    for g in 0..n_slots / 4 {
                        for rp in 0..n_rows.div_ceil(2) {
                            let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                            // Two accumulator sets per tile, by sub-block parity.
                            let z = vdupq_n_f32(0.0);
                            let mut t01 = [z; 2];
                            let mut t23 = [z; 2];
                            for sb in 0..panel.blocks / 8 {
                                let b0 = p0.add(sb * 144);
                                let b1 = p1.add(sb * 144);
                                let dv = vcombine_f32(
                                    vdup_n_f32(f16(*b0, *b0.add(1))),
                                    vdup_n_f32(f16(*b1, *b1.add(1))),
                                );
                                let dminv = vcombine_f32(
                                    vdup_n_f32(f16(*b0.add(2), *b0.add(3))),
                                    vdup_n_f32(f16(*b1.add(2), *b1.add(3))),
                                );
                                let (sc0, mn0) = scales_mins_q4_k_neon(b0.add(4));
                                let (sc1, mn1) = scales_mins_q4_k_neon(b1.add(4));
                                macro_rules! sub {
                                    ($outer:literal, $k:literal, $v:literal, $lane:literal, $set:literal, $nib:expr) => {{
                                        let s = $outer * 2 + $k;
                                        let (w0, w1) = $nib[$k];
                                        let blk = sb * 8 + s;
                                        let slot = blk * n_slots + g * 4;
                                        let (dots01, dots23) =
                                            $sub(w0, w1, panel.q_pairs.as_ptr().add(slot * 32));
                                        let (xd01, xd23) =
                                            spread_f32(vld1q_f32(panel.d.as_ptr().add(slot)));
                                        let (xs01, xs23) =
                                            spread_s32(vld1q_s32(panel.sum.as_ptr().add(slot)));
                                        let scv = vcombine_s32(
                                            vdup_laneq_s32::<$lane>(sc0[$v]),
                                            vdup_laneq_s32::<$lane>(sc1[$v]),
                                        );
                                        let mv = vcombine_s32(
                                            vdup_laneq_s32::<$lane>(mn0[$v]),
                                            vdup_laneq_s32::<$lane>(mn1[$v]),
                                        );
                                        t01[$set] = scale_step(
                                            t01[$set],
                                            dots01,
                                            scv,
                                            xd01,
                                            dv,
                                            Some((mv, xs01, dminv)),
                                        );
                                        t23[$set] = scale_step(
                                            t23[$set],
                                            dots23,
                                            scv,
                                            xd23,
                                            dv,
                                            Some((mv, xs23, dminv)),
                                        );
                                    }};
                                }
                                let nib = q4_k_nibbles(b0, b1, 0, mask);
                                sub!(0, 0, 0, 0, 0, nib);
                                sub!(0, 1, 0, 1, 1, nib);
                                let nib = q4_k_nibbles(b0, b1, 1, mask);
                                sub!(1, 0, 0, 2, 0, nib);
                                sub!(1, 1, 0, 3, 1, nib);
                                let nib = q4_k_nibbles(b0, b1, 2, mask);
                                sub!(2, 0, 1, 0, 0, nib);
                                sub!(2, 1, 1, 1, 1, nib);
                                let nib = q4_k_nibbles(b0, b1, 3, mask);
                                sub!(3, 0, 1, 2, 0, nib);
                                sub!(3, 1, 1, 3, 1, nib);
                            }
                            store_tiles(out, n_rows, n_act, rp, g, sum_sets(t01), sum_sets(t23));
                        }
                    }
                }
            }

            $(#[$attr])*
            pub(super) unsafe fn $q6(
                rows: &[u8],
                n_rows: usize,
                panel: &Q8ActPanel,
                out: &mut [f32],
            ) {
                let bytes_per_row = panel.blocks / 8 * 210;
                check(rows, n_rows, bytes_per_row, panel, out);
                let (n_act, n_slots) = (panel.n_act, panel.n_slots);
                // SAFETY: as in the Q4_K tile.
                unsafe {
                    for g in 0..n_slots / 4 {
                        for rp in 0..n_rows.div_ceil(2) {
                            let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                            let z = vdupq_n_f32(0.0);
                            let mut t01 = [z; 2];
                            let mut t23 = [z; 2];
                            for sb in 0..panel.blocks / 8 {
                                let b0 = p0.add(sb * 210);
                                let b1 = p1.add(sb * 210);
                                let dv = vcombine_f32(
                                    vdup_n_f32(f16(*b0.add(208), *b0.add(209))),
                                    vdup_n_f32(f16(*b1.add(208), *b1.add(209))),
                                );
                                let sc0 = q6_k_scales_neon(b0.add(192) as *const i8);
                                let sc1 = q6_k_scales_neon(b1.add(192) as *const i8);
                                macro_rules! sub {
                                    ($half:literal, $j:literal, $qidx:literal, $v:literal, $lane:literal, $w0:expr, $w1:expr) => {{
                                        let blk = sb * 8 + $half * 4 + $qidx;
                                        let slot = blk * n_slots + g * 4;
                                        // Pair-interleaved bytes: this
                                        // 16-element half is segments
                                        // `2j` and `2j + 1`.
                                        let x = panel.q_pairs.as_ptr().add(slot * 32 + $j * 32);
                                        let (a0, a1) = zip_rows($w0[$qidx], $w1[$qidx]);
                                        let zi = vdupq_n_s32(0);
                                        let dots01 = $mmla(
                                            $mmla(zi, a0, vld1q_s8(x)),
                                            a1,
                                            vld1q_s8(x.add(16)),
                                        );
                                        let dots23 = $mmla(
                                            $mmla(zi, a0, vld1q_s8(x.add(64))),
                                            a1,
                                            vld1q_s8(x.add(80)),
                                        );
                                        let (xd01, xd23) =
                                            spread_f32(vld1q_f32(panel.d.as_ptr().add(slot)));
                                        let scv = vcombine_s32(
                                            vdup_laneq_s32::<$lane>(sc0[$v]),
                                            vdup_laneq_s32::<$lane>(sc1[$v]),
                                        );
                                        t01[$j] = scale_step(t01[$j], dots01, scv, xd01, dv, None);
                                        t23[$j] = scale_step(t23[$j], dots23, scv, xd23, dv, None);
                                    }};
                                }
                                macro_rules! quartet {
                                    ($half:literal, $j:literal, $vlo:literal, $vhi:literal, $la:literal, $lb:literal) => {{
                                        let w0 = q6_k_decode4(b0, $half, $j);
                                        let w1 = q6_k_decode4(b1, $half, $j);
                                        sub!($half, $j, 0, $vlo, $la, w0, w1);
                                        sub!($half, $j, 1, $vlo, $lb, w0, w1);
                                        sub!($half, $j, 2, $vhi, $la, w0, w1);
                                        sub!($half, $j, 3, $vhi, $lb, w0, w1);
                                    }};
                                }
                                quartet!(0, 0, 0, 1, 0, 2);
                                quartet!(0, 1, 0, 1, 1, 3);
                                quartet!(1, 0, 2, 3, 0, 2);
                                quartet!(1, 1, 2, 3, 1, 3);
                            }
                            store_tiles(out, n_rows, n_act, rp, g, sum_sets(t01), sum_sets(t23));
                        }
                    }
                }
            }

            $(#[$attr])*
            pub(super) unsafe fn $q8(
                rows: &[u8],
                n_rows: usize,
                panel: &Q8ActPanel,
                out: &mut [f32],
            ) {
                let bytes_per_row = panel.blocks * 34;
                check(rows, n_rows, bytes_per_row, panel, out);
                let (n_act, n_slots) = (panel.n_act, panel.n_slots);
                // SAFETY: as in the Q4_K tile.
                unsafe {
                    for g in 0..n_slots / 4 {
                        for rp in 0..n_rows.div_ceil(2) {
                            let (p0, p1) = row_pair(rows, n_rows, bytes_per_row, rp);
                            let z = vdupq_n_f32(0.0);
                            let mut t01 = [z; 2];
                            let mut t23 = [z; 2];
                            macro_rules! block {
                                ($b:expr, $set:literal) => {{
                                    let b = $b;
                                    let b0 = p0.add(b * 34);
                                    let b1 = p1.add(b * 34);
                                    let dv = vcombine_f32(
                                        vdup_n_f32(f16(*b0, *b0.add(1))),
                                        vdup_n_f32(f16(*b1, *b1.add(1))),
                                    );
                                    let w0 = (
                                        vld1q_s8(b0.add(2) as *const i8),
                                        vld1q_s8(b0.add(18) as *const i8),
                                    );
                                    let w1 = (
                                        vld1q_s8(b1.add(2) as *const i8),
                                        vld1q_s8(b1.add(18) as *const i8),
                                    );
                                    let slot = b * n_slots + g * 4;
                                    let (dots01, dots23) =
                                        $sub(w0, w1, panel.q_pairs.as_ptr().add(slot * 32));
                                    let (xd01, xd23) =
                                        spread_f32(vld1q_f32(panel.d.as_ptr().add(slot)));
                                    t01[$set] = vfmaq_f32(
                                        t01[$set],
                                        vcvtq_f32_s32(dots01),
                                        vmulq_f32(xd01, dv),
                                    );
                                    t23[$set] = vfmaq_f32(
                                        t23[$set],
                                        vcvtq_f32_s32(dots23),
                                        vmulq_f32(xd23, dv),
                                    );
                                }};
                            }
                            let mut b = 0;
                            while b + 2 <= panel.blocks {
                                block!(b, 0);
                                block!(b + 1, 1);
                                b += 2;
                            }
                            if b < panel.blocks {
                                block!(b, 0);
                            }
                            store_tiles(out, n_rows, n_act, rp, g, sum_sets(t01), sum_sets(t23));
                        }
                    }
                }
            }
        };
    }

    smmla_tiles!(
        smmla_hw,
        smmla_hw_subblock32,
        gemm_q4_k_q8_smmla,
        gemm_q6_k_q8_smmla,
        gemm_q8_0_q8_smmla,
        #[target_feature(enable = "i8mm")]
    );
    smmla_tiles!(
        smmla_emulated,
        smmla_emulated_subblock32,
        gemm_q4_k_q8_smmla_emulated,
        gemm_q6_k_q8_smmla_emulated,
        gemm_q8_0_q8_smmla_emulated,
        #[allow(dead_code)] // the tests' instantiation on CPUs without `i8mm`
    );

    #[cfg(test)]
    pub(super) unsafe fn smmla_emulated_pub(
        acc: int32x4_t,
        a: int8x16_t,
        b: int8x16_t,
    ) -> int32x4_t {
        // SAFETY: as `smmla_emulated`.
        unsafe { smmla_emulated(acc, a, b) }
    }
}

#[cfg(target_arch = "aarch64")]
use neon::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matmul::{dot_q4_k_q8, dot_q6_k_q8, dot_q8_0_q8};

    fn lcg(seed: &mut u64) -> u8 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 33) as u8
    }

    /// Q4_K rows with well-formed scales (6-bit) and finite f16 d/dmin.
    fn q4_k_rows(n_rows: usize, superblocks: usize, seed: &mut u64) -> Vec<u8> {
        let mut v = Vec::with_capacity(n_rows * superblocks * 144);
        for _ in 0..n_rows * superblocks {
            let d = half::f16::from_f32(0.002 + (lcg(seed) as f32) / 20000.0);
            let dmin = half::f16::from_f32(0.001 + (lcg(seed) as f32) / 40000.0);
            v.extend(d.to_bits().to_le_bytes());
            v.extend(dmin.to_bits().to_le_bytes());
            for _ in 0..12 {
                v.push(lcg(seed));
            }
            for _ in 0..128 {
                v.push(lcg(seed));
            }
        }
        v
    }

    fn q6_k_rows(n_rows: usize, superblocks: usize, seed: &mut u64) -> Vec<u8> {
        let mut v = Vec::with_capacity(n_rows * superblocks * 210);
        for _ in 0..n_rows * superblocks {
            for _ in 0..192 {
                v.push(lcg(seed));
            }
            for _ in 0..16 {
                v.push(lcg(seed));
            }
            let d = half::f16::from_f32(0.001 + (lcg(seed) as f32) / 50000.0);
            v.extend(d.to_bits().to_le_bytes());
        }
        v
    }

    fn q8_0_rows(n_rows: usize, blocks: usize, seed: &mut u64) -> Vec<u8> {
        let mut v = Vec::with_capacity(n_rows * blocks * 34);
        for _ in 0..n_rows * blocks {
            let d = half::f16::from_f32(0.005 + (lcg(seed) as f32) / 20000.0);
            v.extend(d.to_bits().to_le_bytes());
            for _ in 0..32 {
                v.push(lcg(seed));
            }
        }
        v
    }

    fn activations(n_act: usize, n_in: usize, seed: &mut u64) -> Vec<f32> {
        (0..n_act * n_in)
            .map(|_| (lcg(seed) as f32 - 127.5) / 100.0)
            .collect()
    }

    #[test]
    fn panel_matches_per_vector_quantization() {
        let mut seed = 7;
        let (n_act, n_in) = (6usize, 96usize);
        let x = activations(n_act, n_in, &mut seed);
        let panel = Q8ActPanel::pack(&x, n_in, n_act);
        assert_eq!(panel.n_slots, 8);
        let mut xq = Vec::new();
        for a in 0..n_act {
            quantize_q8_act(&x[a * n_in..(a + 1) * n_in], &mut xq);
            for (b, blk) in xq.iter().enumerate() {
                let slot = b * panel.n_slots + a;
                assert_eq!(panel.d[slot], blk.d);
                assert_eq!(panel.sum[slot], blk.sum);
                assert_eq!(&panel.q[slot * 32..(slot + 1) * 32], &blk.q[..]);
                let pair = (b * panel.n_slots + (a & !1)) * 32;
                for seg in 0..4 {
                    let off = pair + seg * 16 + (a & 1) * 8;
                    assert_eq!(&panel.q_pairs[off..off + 8], &blk.q[seg * 8..seg * 8 + 8]);
                }
            }
        }
        // Padding slots are silent.
        for b in 0..panel.blocks {
            for a in n_act..panel.n_slots {
                let slot = b * panel.n_slots + a;
                assert_eq!(panel.d[slot], 0.0);
                assert_eq!(panel.sum[slot], 0);
                assert!(panel.q[slot * 32..(slot + 1) * 32].iter().all(|&q| q == 0));
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn emulated_smmla_matches_its_definition() {
        use core::arch::aarch64::*;
        let mut seed = 99;
        for _ in 0..50 {
            let a: [i8; 16] = std::array::from_fn(|_| lcg(&mut seed) as i8);
            let b: [i8; 16] = std::array::from_fn(|_| lcg(&mut seed) as i8);
            let acc0: [i32; 4] = std::array::from_fn(|_| lcg(&mut seed) as i32 * 1000);
            let dot = |r: usize, c: usize| -> i32 {
                (0..8)
                    .map(|k| a[r * 8 + k] as i32 * b[c * 8 + k] as i32)
                    .sum()
            };
            let expect = [
                acc0[0] + dot(0, 0),
                acc0[1] + dot(0, 1),
                acc0[2] + dot(1, 0),
                acc0[3] + dot(1, 1),
            ];
            // SAFETY: baseline NEON.
            let got = unsafe {
                let r = neon::smmla_emulated_pub(
                    vld1q_s32(acc0.as_ptr()),
                    vld1q_s8(a.as_ptr()),
                    vld1q_s8(b.as_ptr()),
                );
                let mut out = [0i32; 4];
                vst1q_s32(out.as_mut_ptr(), r);
                out
            };
            assert_eq!(got, expect);
        }
    }

    type Gemm = unsafe fn(&[u8], usize, &Q8ActPanel, &mut [f32]);

    /// Every variant equals the scalar reference to the bit, and the
    /// tile agrees with the single-row kernel (which sums in a different
    /// order) and with the f32 kernel on the dequantized activations.
    #[allow(clippy::too_many_arguments)]
    fn check_kind(
        name: &str,
        rows: &[u8],
        n_rows: usize,
        panel: &Q8ActPanel,
        scalar: fn(&[u8], usize, &Q8ActPanel, &mut [f32]),
        public: fn(&[u8], usize, &Q8ActPanel, &mut [f32]),
        variants: &[(&str, Gemm, bool)],
        single: &dyn Fn(&[u8], &[Q8Act]) -> f32,
        bytes_per_row: usize,
        x: &[f32],
        n_in: usize,
    ) {
        let n_act = panel.n_act;
        let mut expect = vec![0f32; n_rows * n_act];
        scalar(rows, n_rows, panel, &mut expect);
        for &(vname, f, available) in variants {
            if !available {
                eprintln!("{name}: {vname} not available on this CPU; skipped");
                continue;
            }
            let mut got = vec![0f32; n_rows * n_act];
            // SAFETY: availability checked above.
            unsafe { f(rows, n_rows, panel, &mut got) };
            for i in 0..got.len() {
                assert_eq!(
                    got[i].to_bits(),
                    expect[i].to_bits(),
                    "{name} {vname} elem {i}: {} vs scalar {}",
                    got[i],
                    expect[i]
                );
            }
        }
        let mut got = vec![0f32; n_rows * n_act];
        public(rows, n_rows, panel, &mut got);
        assert_eq!(got, expect, "{name} public dispatch");
        // Against the single-row kernel on the same quantized activations.
        let mut xq = Vec::new();
        for a in 0..n_act {
            quantize_q8_act(&x[a * n_in..(a + 1) * n_in], &mut xq);
            for r in 0..n_rows {
                let s = single(&rows[r * bytes_per_row..(r + 1) * bytes_per_row], &xq);
                let g = expect[r * n_act + a];
                let denom = s.abs().max(1.0);
                assert!(
                    (s - g).abs() / denom < 1e-4,
                    "{name} row {r} act {a}: gemm {g} vs single-row {s}"
                );
            }
        }
    }

    #[cfg(target_arch = "aarch64")]
    fn avail_dotprod() -> bool {
        std::arch::is_aarch64_feature_detected!("dotprod")
    }
    #[cfg(target_arch = "aarch64")]
    fn avail_i8mm() -> bool {
        std::arch::is_aarch64_feature_detected!("i8mm")
    }

    /// The vector variants of the Q4_K tile (NEON on aarch64, AVX-512
    /// on x86-64), with their availability on this CPU; none elsewhere,
    /// where the test still holds the scalar reference against the public
    /// entry point and the single-row kernel.
    #[cfg(target_arch = "aarch64")]
    fn variants_q4_k() -> Vec<(&'static str, Gemm, bool)> {
        vec![
            ("sdot", neon::gemm_q4_k_q8_sdot as Gemm, avail_dotprod()),
            (
                "smmla-emulated",
                neon::gemm_q4_k_q8_smmla_emulated as Gemm,
                true,
            ),
            ("smmla", neon::gemm_q4_k_q8_smmla as Gemm, avail_i8mm()),
        ]
    }
    #[cfg(target_arch = "x86_64")]
    fn variants_q4_k() -> Vec<(&'static str, Gemm, bool)> {
        vec![(
            "avx512-vnni",
            crate::gemm_avx512::gemm_q4_k_q8 as Gemm,
            crate::matmul_avx512::int8_available(),
        )]
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    fn variants_q4_k() -> Vec<(&'static str, Gemm, bool)> {
        Vec::new()
    }

    #[test]
    fn gemm_q4_k_variants_agree() {
        let mut seed = 1;
        for &(n_rows, n_act, superblocks) in &[
            (7usize, 6usize, 3usize),
            (2, 4, 1),
            (1, 1, 2),
            (4, 9, 1),
            (5, 1, 2),
            (4, 4, 1),
            (9, 7, 3),
        ] {
            let n_in = superblocks * 256;
            let rows = q4_k_rows(n_rows, superblocks, &mut seed);
            let x = activations(n_act, n_in, &mut seed);
            let panel = Q8ActPanel::pack(&x, n_in, n_act);
            check_kind(
                "q4_k",
                &rows,
                n_rows,
                &panel,
                gemm_q4_k_q8_scalar,
                gemm_q4_k_q8,
                &variants_q4_k(),
                &dot_q4_k_q8,
                superblocks * 144,
                &x,
                n_in,
            );
        }
    }

    /// The vector variants of the Q6_K tile; see `variants_q4_k`.
    #[cfg(target_arch = "aarch64")]
    fn variants_q6_k() -> Vec<(&'static str, Gemm, bool)> {
        vec![
            ("sdot", neon::gemm_q6_k_q8_sdot as Gemm, avail_dotprod()),
            (
                "smmla-emulated",
                neon::gemm_q6_k_q8_smmla_emulated as Gemm,
                true,
            ),
            ("smmla", neon::gemm_q6_k_q8_smmla as Gemm, avail_i8mm()),
        ]
    }
    #[cfg(target_arch = "x86_64")]
    fn variants_q6_k() -> Vec<(&'static str, Gemm, bool)> {
        vec![(
            "avx512-vnni",
            crate::gemm_avx512::gemm_q6_k_q8 as Gemm,
            crate::matmul_avx512::int8_available(),
        )]
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    fn variants_q6_k() -> Vec<(&'static str, Gemm, bool)> {
        Vec::new()
    }

    #[test]
    fn gemm_q6_k_variants_agree() {
        let mut seed = 2;
        for &(n_rows, n_act, superblocks) in &[
            (7usize, 6usize, 3usize),
            (2, 4, 1),
            (1, 1, 2),
            (4, 9, 1),
            (5, 1, 2),
            (4, 4, 1),
            (9, 7, 3),
        ] {
            let n_in = superblocks * 256;
            let rows = q6_k_rows(n_rows, superblocks, &mut seed);
            let x = activations(n_act, n_in, &mut seed);
            let panel = Q8ActPanel::pack(&x, n_in, n_act);
            check_kind(
                "q6_k",
                &rows,
                n_rows,
                &panel,
                gemm_q6_k_q8_scalar,
                gemm_q6_k_q8,
                &variants_q6_k(),
                &dot_q6_k_q8,
                superblocks * 210,
                &x,
                n_in,
            );
        }
    }

    /// The vector variants of the Q8_0 tile; see `variants_q4_k`.
    #[cfg(target_arch = "aarch64")]
    fn variants_q8_0() -> Vec<(&'static str, Gemm, bool)> {
        vec![
            ("sdot", neon::gemm_q8_0_q8_sdot as Gemm, avail_dotprod()),
            (
                "smmla-emulated",
                neon::gemm_q8_0_q8_smmla_emulated as Gemm,
                true,
            ),
            ("smmla", neon::gemm_q8_0_q8_smmla as Gemm, avail_i8mm()),
        ]
    }
    #[cfg(target_arch = "x86_64")]
    fn variants_q8_0() -> Vec<(&'static str, Gemm, bool)> {
        vec![(
            "avx512-vnni",
            crate::gemm_avx512::gemm_q8_0_q8 as Gemm,
            crate::matmul_avx512::int8_available(),
        )]
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    fn variants_q8_0() -> Vec<(&'static str, Gemm, bool)> {
        Vec::new()
    }

    #[test]
    fn gemm_q8_0_variants_agree() {
        let mut seed = 3;
        for &(n_rows, n_act, blocks) in &[
            (7usize, 6usize, 9usize),
            (2, 4, 1),
            (1, 1, 4),
            (4, 9, 2),
            (5, 1, 2),
            (4, 4, 1),
            (9, 7, 3),
        ] {
            let n_in = blocks * 32;
            let rows = q8_0_rows(n_rows, blocks, &mut seed);
            let x = activations(n_act, n_in, &mut seed);
            let panel = Q8ActPanel::pack(&x, n_in, n_act);
            check_kind(
                "q8_0",
                &rows,
                n_rows,
                &panel,
                gemm_q8_0_q8_scalar,
                gemm_q8_0_q8,
                &variants_q8_0(),
                &dot_q8_0_q8,
                blocks * 34,
                &x,
                n_in,
            );
        }
    }
}
