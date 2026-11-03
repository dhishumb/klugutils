//! Q4_K block decode.
//!
//! Each Q4_K block holds **256 elements in 144 bytes**:
//!
//! ```text
//!  offset 0   2     4     16                  144
//!         | d | dmin| scales (12B) | qs (128B) |
//! ```
//!
//! - `d`, `dmin`: f16 super-block scales (for quantized scales / mins).
//! - `scales`: 12 packed bytes encoding 8 6-bit *sub-block scales* and 8 6-bit
//!   *sub-block mins* (16 6-bit values × 6 = 96 bits = 12 bytes).
//! - `qs`: 256 4-bit quants packed two-per-byte.
//!
//! The 256 elements are split into 8 sub-blocks of 32 elements each. For
//! sub-block `i`, the dequantized value is:
//!
//! ```text
//!     y = d * scale_i * q  -  dmin * min_i
//! ```
//!
//! where `scale_i, min_i ∈ [0, 63]` and `q ∈ [0, 15]`.
//!
//! `qs` is read 32 bytes at a time, alternating low and high nibble:
//! - Low nibbles of `qs[0..32]` → sub-block 0 (32 elements)
//! - High nibbles of `qs[0..32]` → sub-block 1 (32 elements)
//! - Low nibbles of `qs[32..64]` → sub-block 2
//! - High nibbles of `qs[32..64]` → sub-block 3
//! - …and so on through sub-block 7 at `qs[96..128]`.

pub const BLOCK_SIZE: usize = 256;
pub const BYTES_PER_BLOCK: usize = 144;

const SCALES_LEN: usize = 12;
const QS_LEN: usize = 128;

/// Dequantize a contiguous run of Q4_K blocks.
///
/// Callers should validate sizes via [`crate::dequantize`]; debug-mode asserts
/// catch wiring bugs in tests.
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
    let qs: &[u8] = &block[4 + SCALES_LEN..4 + SCALES_LEN + QS_LEN];

    // Each outer iteration emits 64 elements from one 32-byte slice of `qs`,
    // using the two adjacent sub-block scale/min pairs.
    let mut out_off = 0;
    let mut qs_off = 0;
    for outer in 0..4 {
        let is = outer * 2;
        let (sc1, m1_u) = scale_min_q4_k(is, scales);
        let (sc2, m2_u) = scale_min_q4_k(is + 1, scales);
        let d1 = d * (sc1 as f32);
        let m1 = dmin * (m1_u as f32);
        let d2 = d * (sc2 as f32);
        let m2 = dmin * (m2_u as f32);

        // Low nibbles: sub-block `is`.
        for l in 0..32 {
            let q = (qs[qs_off + l] & 0x0F) as f32;
            out[out_off + l] = d1 * q - m1;
        }
        // High nibbles: sub-block `is + 1`.
        for l in 0..32 {
            let q = (qs[qs_off + l] >> 4) as f32;
            out[out_off + 32 + l] = d2 * q - m2;
        }

        out_off += 64;
        qs_off += 32;
    }
}

/// Reproduces ggml's `get_scale_min_k4`. Extracts the 6-bit scale and min for
/// sub-block `j` (0..8) from the 12-byte packed scales array.
///
/// Packing layout (`s = scales`):
/// - `s[0..3]`: low 6 bits = scales[0..3]; high 2 bits = high2(scales[4..7])
/// - `s[4..7]`: low 6 bits = mins[0..3];   high 2 bits = high2(mins[4..7])
/// - `s[8..11]`: low 4 bits = low4(scales[4..7]); high 4 bits = low4(mins[4..7])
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
