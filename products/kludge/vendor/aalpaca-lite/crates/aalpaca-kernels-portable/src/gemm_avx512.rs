//! AVX-512 VNNI GEMM tiles for x86-64: four weight rows against four
//! activations per register tile, the activation group outermost (as the
//! `SDOT` tile, and for the same reason: the group's panel slice stays
//! in L1 while the weight rows stream past).
//!
//! The tile reads the panel's `q` layout (`[block][slot][32]`); the four
//! activations of a group are 128 contiguous bytes per block. One
//! `vpdpbusd` multiplies the same 16 weight bytes (broadcast to all four
//! 128-bit chunks) by 16 bytes of each of the four activations, so chunk
//! `a` of a result holds four partial sums of (row, activation `a`).
//! Four rows' results fold into one vector whose lane `4a + r` is the
//! integer dot of row `r` and activation `a`; every float step then
//! runs on all sixteen (row, activation) pairs at once.
//!
//! Per pair the steps are those of the scalar references in `gemm.rs`,
//! in the same order and into the same two accumulator sets, so the tile
//! equals the reference to the bit. Rows past the end of a chunk repeat
//! the last row and their outputs are dropped (the NEON tile pairs an
//! odd tail row with itself the same way); padding slots of the panel
//! are zero and contribute nothing.
//!
//! Operand signs as in `matmul_avx512`: Q4_K nibbles are unsigned as
//! they lie, Q8_0 bytes are XOR 0x80 with `128 · Σx` (the panel's `sum`)
//! subtracted, Q6_K quants are the unsigned 6-bit value with `32 · Σx`
//! over the 16-wide sub-block subtracted.

// The tiles are written against the block layouts line for line.
#![allow(clippy::needless_range_loop)]

use core::arch::x86_64::*;

use crate::gemm::Q8ActPanel;
use crate::matmul_avx512::q4_k_scale_words;

/// Lane `4a + r` → activation `a`: broadcast four per-activation values
/// over their 128-bit chunks.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn per_act_index() -> __m512i {
    _mm512_setr_epi32(0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3)
}

/// Four rows' pointers for row group `rg`; rows past `n_rows` repeat
/// the last one.
#[inline(always)]
fn row_quad(rows: &[u8], n_rows: usize, bytes_per_row: usize, rg: usize) -> [*const u8; 4] {
    core::array::from_fn(|k| {
        let r = (rg * 4 + k).min(n_rows - 1);
        rows[r * bytes_per_row..].as_ptr()
    })
}

/// Four f16 values, one at `p[k] + off` per row, as `[v0, v1, v2, v3]`
/// in every 128-bit chunk (lane `4a + r` → row `r`).
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn f16_rows(p: [*const u8; 4], off: usize) -> __m512 {
    // SAFETY: the caller points each `p[k] + off` at two readable bytes.
    let h = |k: usize| unsafe { (p[k].add(off) as *const u16).read_unaligned() } as u64;
    let bits = h(0) | (h(1) << 16) | (h(2) << 32) | (h(3) << 48);
    _mm512_broadcast_f32x4(_mm_cvtph_ps(_mm_cvtsi64_si128(bits as i64)))
}

/// Fold four rows' results (chunk `a`: four partial sums of row `r`,
/// activation `a`) into lane `4a + r`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn fold_rows(r: [__m512i; 4]) -> __m512i {
    let u = _mm512_add_epi32(
        _mm512_unpacklo_epi32(r[0], r[1]),
        _mm512_unpackhi_epi32(r[0], r[1]),
    );
    let v = _mm512_add_epi32(
        _mm512_unpacklo_epi32(r[2], r[3]),
        _mm512_unpackhi_epi32(r[2], r[3]),
    );
    _mm512_add_epi32(_mm512_unpacklo_epi64(u, v), _mm512_unpackhi_epi64(u, v))
}

/// Chunk `c` of `v` in all four chunks.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn chunk_bcast(v: __m512i, c: usize) -> __m512i {
    match c {
        0 => _mm512_shuffle_i32x4::<0x00>(v, v),
        1 => _mm512_shuffle_i32x4::<0x55>(v, v),
        2 => _mm512_shuffle_i32x4::<0xAA>(v, v),
        _ => _mm512_shuffle_i32x4::<0xFF>(v, v),
    }
}

/// The four activations' bytes `[h * 16..h * 16 + 16]` of the block at
/// `x` (four consecutive 32-byte slots), one activation per chunk.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn act_halves(x: *const i8) -> (__m512i, __m512i) {
    // SAFETY: the caller points `x` at 128 readable bytes.
    unsafe {
        let x01 = _mm512_loadu_si512(x as *const __m512i);
        let x23 = _mm512_loadu_si512(x.add(64) as *const __m512i);
        (
            _mm512_shuffle_i32x4::<0x88>(x01, x23),
            _mm512_shuffle_i32x4::<0xDD>(x01, x23),
        )
    }
}

/// 16 bytes at `p` in every 128-bit chunk.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn bcast16(p: *const u8) -> __m512i {
    // SAFETY: the caller points `p` at 16 readable bytes.
    unsafe { _mm512_broadcast_i32x4(_mm_loadu_si128(p as *const __m128i)) }
}

/// Four f32 / i32 panel values at `slot..slot + 4` over their chunks.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn per_act_f32(p: *const f32) -> __m512 {
    // SAFETY: the caller points `p` at four readable floats.
    unsafe { _mm512_permutexvar_ps(per_act_index(), _mm512_castps128_ps512(_mm_loadu_ps(p))) }
}
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
unsafe fn per_act_i32(p: *const i32) -> __m512i {
    // SAFETY: the caller points `p` at four readable i32s.
    unsafe {
        _mm512_permutexvar_epi32(
            per_act_index(),
            _mm512_castsi128_si512(_mm_loadu_si128(p as *const __m128i)),
        )
    }
}

/// Store a tile (lane `4a + r`) to `out[row * n_act + act]`, dropping
/// repeated rows and padding slots.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
#[inline]
fn store_tile(out: &mut [f32], n_rows: usize, n_act: usize, rg: usize, g: usize, acc: __m512) {
    let mut lanes = [0f32; 16];
    // SAFETY: `lanes` is 16 floats.
    unsafe { _mm512_storeu_ps(lanes.as_mut_ptr(), acc) };
    for r in 0..4 {
        let row = rg * 4 + r;
        if row >= n_rows {
            break;
        }
        for a in 0..4 {
            let act = g * 4 + a;
            if act < n_act {
                out[row * n_act + act] = lanes[a * 4 + r];
            }
        }
    }
}

fn check(rows: &[u8], n_rows: usize, bytes_per_row: usize, panel: &Q8ActPanel, out: &[f32]) {
    assert_eq!(rows.len(), n_rows * bytes_per_row, "weight rows length");
    assert_eq!(out.len(), n_rows * panel.n_act, "output length");
    assert_eq!(panel.n_slots % 4, 0, "panel slots");
    assert!(
        panel.q.len() >= panel.blocks * panel.n_slots * 32,
        "panel bytes"
    );
    assert!(
        panel.d.len() >= panel.blocks * panel.n_slots,
        "panel scales"
    );
    assert!(
        panel.sum.len() >= panel.blocks * panel.n_slots,
        "panel sums"
    );
}

/// Q4_K rows × panel; bit-identical to `gemm_q4_k_q8_scalar`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn gemm_q4_k_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks / 8 * 144;
    check(rows, n_rows, bytes_per_row, panel, out);
    if n_rows == 0 {
        return;
    }
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    // SAFETY: weight reads stay inside the four rows' super-block `sb`
    // (rows asserted `n_rows * bytes_per_row` long, row indices clamped
    // below `n_rows`); panel reads are slots `blk * n_slots + g * 4 ..+4`
    // with `blk < blocks` and `g * 4 + 4 <= n_slots`, inside the asserted
    // panel vectors.
    unsafe {
        let m4 = _mm512_set1_epi8(0x0F);
        let z = _mm512_setzero_si512();
        for g in 0..n_slots / 4 {
            for rg in 0..n_rows.div_ceil(4) {
                let p = row_quad(rows, n_rows, bytes_per_row, rg);
                // Two accumulator sets by sub-block parity, as the reference.
                let mut acc = [_mm512_setzero_ps(); 2];
                for sb in 0..panel.blocks / 8 {
                    let bq: [*const u8; 4] = core::array::from_fn(|k| p[k].add(sb * 144));
                    let d = f16_rows(bq, 0);
                    let dmin = f16_rows(bq, 2);
                    // Scales and mins transposed to [sub-block][row]:
                    // lane 4s + r of `sc[s / 4]` is row r's scale of
                    // sub-block s.
                    let words: [[u32; 4]; 4] = core::array::from_fn(|k| {
                        q4_k_scale_words(core::slice::from_raw_parts(bq[k].add(4), 12))
                    });
                    let lo64 =
                        |w: [u32; 4], i: usize| (w[i] as u64 | ((w[i + 1] as u64) << 32)) as i64;
                    let transpose = |i: usize| {
                        let a = _mm_set_epi64x(lo64(words[2], i), lo64(words[0], i));
                        let b = _mm_set_epi64x(lo64(words[3], i), lo64(words[1], i));
                        let lo = _mm_unpacklo_epi8(a, b);
                        let hi = _mm_unpackhi_epi8(a, b);
                        [
                            _mm512_cvtepu8_epi32(_mm_unpacklo_epi16(lo, hi)),
                            _mm512_cvtepu8_epi32(_mm_unpackhi_epi16(lo, hi)),
                        ]
                    };
                    let sc = transpose(0);
                    let mn = transpose(2);
                    for outer in 0..4 {
                        // Rows' qs bytes [outer * 32..+32] as two broadcast
                        // halves; low nibbles are sub-block 2·outer, high
                        // nibbles 2·outer + 1.
                        let raw: [(__m512i, __m512i); 4] = core::array::from_fn(|k| {
                            let q = bq[k].add(16 + outer * 32);
                            (bcast16(q), bcast16(q.add(16)))
                        });
                        for hi in 0..2 {
                            let s = outer * 2 + hi;
                            let slot = (sb * 8 + s) * n_slots + g * 4;
                            let (xh0, xh1) = act_halves(panel.q.as_ptr().add(slot * 32));
                            let nib = |v: __m512i| {
                                if hi == 0 {
                                    _mm512_and_si512(v, m4)
                                } else {
                                    _mm512_and_si512(_mm512_srli_epi16::<4>(v), m4)
                                }
                            };
                            let r: [__m512i; 4] = core::array::from_fn(|k| {
                                let (w0, w1) = raw[k];
                                _mm512_dpbusd_epi32(
                                    _mm512_dpbusd_epi32(z, nib(w0), xh0),
                                    nib(w1),
                                    xh1,
                                )
                            });
                            let dots = fold_rows(r);
                            let xd = per_act_f32(panel.d.as_ptr().add(slot));
                            let xs = per_act_i32(panel.sum.as_ptr().add(slot));
                            let scv = chunk_bcast(sc[s / 4], s % 4);
                            let mnv = chunk_bcast(mn[s / 4], s % 4);
                            let pv = _mm512_mul_ps(
                                _mm512_cvtepi32_ps(_mm512_mullo_epi32(scv, dots)),
                                xd,
                            );
                            acc[hi] = _mm512_fmadd_ps(pv, d, acc[hi]);
                            let pm =
                                _mm512_mul_ps(_mm512_cvtepi32_ps(_mm512_mullo_epi32(mnv, xs)), xd);
                            acc[hi] = _mm512_fnmadd_ps(pm, dmin, acc[hi]);
                        }
                    }
                }
                store_tile(out, n_rows, n_act, rg, g, _mm512_add_ps(acc[0], acc[1]));
            }
        }
    }
}

/// Q6_K rows × panel; bit-identical to `gemm_q6_k_q8_scalar`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn gemm_q6_k_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks / 8 * 210;
    check(rows, n_rows, bytes_per_row, panel, out);
    if n_rows == 0 {
        return;
    }
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    // SAFETY: as in the Q4_K tile, with 210-byte super-blocks.
    unsafe {
        let m4 = _mm512_set1_epi8(0x0F);
        let m30 = _mm512_set1_epi8(0x30);
        let c32 = _mm512_set1_epi8(32);
        let z = _mm512_setzero_si512();
        for g in 0..n_slots / 4 {
            for rg in 0..n_rows.div_ceil(4) {
                let p = row_quad(rows, n_rows, bytes_per_row, rg);
                let mut acc = [_mm512_setzero_ps(); 2];
                for sb in 0..panel.blocks / 8 {
                    let bq: [*const u8; 4] = core::array::from_fn(|k| p[k].add(sb * 210));
                    let d = f16_rows(bq, 208);
                    // Scales transposed to [sub-block][row]: lane
                    // 4 (s % 4) + r of `sc[s / 4]`, sign-extended.
                    let v: [__m128i; 4] =
                        core::array::from_fn(|k| _mm_loadu_si128(bq[k].add(192) as *const __m128i));
                    let ab_lo = _mm_unpacklo_epi8(v[0], v[1]);
                    let ab_hi = _mm_unpackhi_epi8(v[0], v[1]);
                    let cd_lo = _mm_unpacklo_epi8(v[2], v[3]);
                    let cd_hi = _mm_unpackhi_epi8(v[2], v[3]);
                    let sc = [
                        _mm512_cvtepi8_epi32(_mm_unpacklo_epi16(ab_lo, cd_lo)),
                        _mm512_cvtepi8_epi32(_mm_unpackhi_epi16(ab_lo, cd_lo)),
                        _mm512_cvtepi8_epi32(_mm_unpacklo_epi16(ab_hi, cd_hi)),
                        _mm512_cvtepi8_epi32(_mm_unpackhi_epi16(ab_hi, cd_hi)),
                    ];
                    // The reference's order: (half, j, qidx) → sub-block
                    // half·8 + qidx·2 + j, accumulator set j.
                    for half in 0..2 {
                        for j in 0..2 {
                            for qidx in 0..4 {
                                let s = half * 8 + qidx * 2 + j;
                                let blk = sb * 8 + half * 4 + qidx;
                                let slot = blk * n_slots + g * 4;
                                let (xh0, xh1) = act_halves(panel.q.as_ptr().add(slot * 32));
                                let x = if j == 0 { xh0 } else { xh1 };
                                // −32 · Σx per lane group, the bias of the
                                // unsigned quants.
                                let bias = _mm512_sub_epi32(z, _mm512_dpbusd_epi32(z, c32, x));
                                let r: [__m512i; 4] = core::array::from_fn(|k| {
                                    let l = j * 16;
                                    let ql = bq[k].add(half * 64 + l + (qidx & 1) * 32);
                                    let qh = bcast16(bq[k].add(128 + half * 32 + l));
                                    let nib = if qidx < 2 {
                                        _mm512_and_si512(bcast16(ql), m4)
                                    } else {
                                        _mm512_and_si512(_mm512_srli_epi16::<4>(bcast16(ql)), m4)
                                    };
                                    // The two high bits at bit 4.
                                    let h = match qidx {
                                        0 => _mm512_slli_epi16::<4>(qh),
                                        1 => _mm512_slli_epi16::<2>(qh),
                                        2 => qh,
                                        _ => _mm512_srli_epi16::<2>(qh),
                                    };
                                    let u = _mm512_or_si512(nib, _mm512_and_si512(h, m30));
                                    _mm512_dpbusd_epi32(bias, u, x)
                                });
                                let dots = fold_rows(r);
                                let xd = per_act_f32(panel.d.as_ptr().add(slot));
                                let scv = chunk_bcast(sc[s / 4], s % 4);
                                let pv = _mm512_mul_ps(
                                    _mm512_cvtepi32_ps(_mm512_mullo_epi32(scv, dots)),
                                    xd,
                                );
                                acc[j] = _mm512_fmadd_ps(pv, d, acc[j]);
                            }
                        }
                    }
                }
                store_tile(out, n_rows, n_act, rg, g, _mm512_add_ps(acc[0], acc[1]));
            }
        }
    }
}

/// Q8_0 rows × panel; bit-identical to `gemm_q8_0_q8_scalar`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
pub(crate) unsafe fn gemm_q8_0_q8(rows: &[u8], n_rows: usize, panel: &Q8ActPanel, out: &mut [f32]) {
    let bytes_per_row = panel.blocks * 34;
    check(rows, n_rows, bytes_per_row, panel, out);
    if n_rows == 0 {
        return;
    }
    let (n_act, n_slots) = (panel.n_act, panel.n_slots);
    // SAFETY: as in the Q4_K tile, with 34-byte blocks.
    unsafe {
        let flip = _mm512_set1_epi8(0x80u8 as i8);
        let z = _mm512_setzero_si512();
        for g in 0..n_slots / 4 {
            for rg in 0..n_rows.div_ceil(4) {
                let p = row_quad(rows, n_rows, bytes_per_row, rg);
                // Two accumulator sets by block parity, as the reference.
                let mut acc = [_mm512_setzero_ps(); 2];
                macro_rules! block {
                    ($b:expr, $set:literal) => {{
                        let b = $b;
                        let bq: [*const u8; 4] = core::array::from_fn(|k| p[k].add(b * 34));
                        let slot = b * n_slots + g * 4;
                        let (xh0, xh1) = act_halves(panel.q.as_ptr().add(slot * 32));
                        let r: [__m512i; 4] = core::array::from_fn(|k| {
                            let w0 = _mm512_xor_si512(bcast16(bq[k].add(2)), flip);
                            let w1 = _mm512_xor_si512(bcast16(bq[k].add(18)), flip);
                            _mm512_dpbusd_epi32(_mm512_dpbusd_epi32(z, w0, xh0), w1, xh1)
                        });
                        let bias =
                            _mm512_slli_epi32::<7>(per_act_i32(panel.sum.as_ptr().add(slot)));
                        let dots = _mm512_sub_epi32(fold_rows(r), bias);
                        let dx =
                            _mm512_mul_ps(f16_rows(bq, 0), per_act_f32(panel.d.as_ptr().add(slot)));
                        acc[$set] = _mm512_fmadd_ps(dx, _mm512_cvtepi32_ps(dots), acc[$set]);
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
                store_tile(out, n_rows, n_act, rg, g, _mm512_add_ps(acc[0], acc[1]));
            }
        }
    }
}
