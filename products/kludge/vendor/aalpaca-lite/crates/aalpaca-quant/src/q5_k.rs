//! Q5_K block decode.
//!
//! Each Q5_K block holds **256 elements in 176 bytes**:
//!
//! ```text
//!  offset 0   2     4     16          48                176
//!         | d | dmin| scales (12B) | qh (32B) | qs (128B) |
//! ```
//!
//! - `d`, `dmin`: f16 super-block scales (for quantized scales / mins).
//! - `scales`: 12 packed bytes encoding 8 6-bit *sub-block scales* and 8 6-bit
//!   *sub-block mins*. Identical layout to Q4_K's `scales`.
//! - `qh`: 32 bytes of high bits. For element at position `e ∈ 0..256`,
//!   `qh[e % 32] & (1 << (e / 32))` is the 5th bit of that quant.
//! - `qs`: 256 4-bit *low-nibble* quants packed two-per-byte. Same nibble
//!   order as Q4_K (low nibble = even sub-block; high nibble = odd
//!   sub-block).
//!
//! Per element: `y = d * scale_i * q  -  dmin * min_i`
//! where `scale_i, min_i ∈ [0, 63]` and `q = (low_nibble | (high_bit << 4)) ∈ [0, 31]`.

pub const BLOCK_SIZE: usize = 256;
pub const BYTES_PER_BLOCK: usize = 176;

const SCALES_LEN: usize = 12;
const QH_LEN: usize = 32;
const QS_LEN: usize = 128;

/// Dequantize a contiguous run of Q5_K blocks.
pub fn dequantize(src: &[u8], dst: &mut [f32]) {
    debug_assert_eq!(src.len() % BYTES_PER_BLOCK, 0);
    debug_assert_eq!(dst.len() % BLOCK_SIZE, 0);
    debug_assert_eq!(src.len() / BYTES_PER_BLOCK, dst.len() / BLOCK_SIZE);

    let n_blocks = dst.len() / BLOCK_SIZE;
    for b in 0..n_blocks {
        let bs = b * BYTES_PER_BLOCK;
        let block = &src[bs..bs + BYTES_PER_BLOCK];
        let out = &mut dst[b * BLOCK_SIZE..(b + 1) * BLOCK_SIZE];
        decode_block(block, out);
    }
}

fn decode_block(block: &[u8], out: &mut [f32]) {
    let d = read_f16(&block[0..2]);
    let dmin = read_f16(&block[2..4]);

    let scales: &[u8] = &block[4..4 + SCALES_LEN];
    let qh: &[u8] = &block[4 + SCALES_LEN..4 + SCALES_LEN + QH_LEN];
    let qs: &[u8] = &block[4 + SCALES_LEN + QH_LEN..4 + SCALES_LEN + QH_LEN + QS_LEN];

    let mut out_off = 0;
    for outer in 0..4 {
        let is = outer * 2;
        let (sc1, m1_u) = scale_min_q4_k(is, scales);
        let (sc2, m2_u) = scale_min_q4_k(is + 1, scales);
        let d1 = d * (sc1 as f32);
        let m1 = dmin * (m1_u as f32);
        let d2 = d * (sc2 as f32);
        let m2 = dmin * (m2_u as f32);

        let qs_chunk = &qs[outer * 32..(outer + 1) * 32];
        let bit_lo = is as u32;
        let bit_hi = (is + 1) as u32;

        // Sub-block `is`: low nibble + qh bit `bit_lo`.
        for l in 0..32 {
            let lo = (qs_chunk[l] & 0x0F) as u32;
            let hi = ((qh[l] as u32) >> bit_lo) & 1;
            let q = (lo | (hi << 4)) as f32;
            out[out_off + l] = d1 * q - m1;
        }
        // Sub-block `is + 1`: high nibble + qh bit `bit_hi`.
        for l in 0..32 {
            let lo = ((qs_chunk[l] >> 4) & 0x0F) as u32;
            let hi = ((qh[l] as u32) >> bit_hi) & 1;
            let q = (lo | (hi << 4)) as f32;
            out[out_off + 32 + l] = d2 * q - m2;
        }

        out_off += 64;
    }
}

/// Reproduces ggml's `get_scale_min_k4`. Same layout as Q4_K.
fn scale_min_q4_k(j: usize, s: &[u8]) -> (u8, u8) {
    if j < 4 {
        (s[j] & 0x3F, s[j + 4] & 0x3F)
    } else {
        let scale = (s[j + 4] & 0x0F) | ((s[j - 4] >> 6) << 4);
        let mn = (s[j + 4] >> 4) | ((s[j] >> 6) << 4);
        (scale, mn)
    }
}

fn read_f16(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([bytes[0], bytes[1]]);
    half::f16::from_bits(bits).to_f32()
}
