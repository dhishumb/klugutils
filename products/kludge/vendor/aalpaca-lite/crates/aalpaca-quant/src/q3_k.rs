//! Q3_K block decode.
//!
//! Each Q3_K block holds **256 elements in 110 bytes**:
//!
//! ```text
//!  offset 0       32       96       108  110
//!         | hmask  |   qs   | scales |  d  |
//!           (32B)   (64B)    (12B)    (2B)
//! ```
//!
//! - `hmask`: 32 bytes carrying the **3rd bit** (high bit) of each 3-bit
//!   signed quant. The byte at `hmask[l]` holds 8 bits; bit `i` covers
//!   element `i * 32 + l` within the block. Each bit serves one 32-element
//!   run — bit 0 covers elements 0..32, bit 1 covers 32..64, …, bit 7 covers
//!   224..256 — matching ggml's `dequantize_row_q3_K`, which shifts its mask
//!   (`m <<= 1`) after every 32-element run across the whole block.
//! - `qs`: 64 bytes carrying the **lower 2 bits** of each quant, packed 4
//!   quants per byte (2 bits × 4 = 8). Each byte has the 2-bit slot for the
//!   same `l` across 4 different sub-blocks (different `shift` values
//!   0/2/4/6).
//! - `scales`: 12 bytes encoding **16 6-bit signed scales** (one per
//!   16-element sub-block). The packing is awkward; see [`unpack_scales`].
//! - `d`: f16 super-block scale.
//!
//! Per-element math:
//! ```text
//!     correction = (hmask_bit ? 0 : 4)
//!     q = ((qs[l] >> shift) & 0b11) - correction       // signed [-4, 3]
//!     y = d * (scale_sb - 32) * q
//! ```

// Index loops are deliberate in kernel code so they match the scalar
// references and the block layouts line for line.
#![allow(clippy::needless_range_loop)]

pub const BLOCK_SIZE: usize = 256;
pub const BYTES_PER_BLOCK: usize = 110;

const HMASK_LEN: usize = 32;
const QS_LEN: usize = 64;
const SCALES_LEN: usize = 12;

/// Dequantize a contiguous run of Q3_K blocks.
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
    let hmask: &[u8] = &block[0..HMASK_LEN];
    let qs: &[u8] = &block[HMASK_LEN..HMASK_LEN + QS_LEN];
    let scales_packed: &[u8] = &block[HMASK_LEN + QS_LEN..HMASK_LEN + QS_LEN + SCALES_LEN];
    let d = read_f16(&block[HMASK_LEN + QS_LEN + SCALES_LEN..]);

    let scales = unpack_scales(scales_packed);

    let mut out_pos = 0;
    let mut is = 0usize;
    for outer in 0..2 {
        // Each 128-element half reads its own 32 bytes of `qs`.
        let qs_off = outer * 32;

        for j in 0..4 {
            let shift = j * 2;
            // hmask bit `outer * 4 + j` covers this 32-element run (elements
            // `out_pos..out_pos + 32`); `hmask` itself does not advance.
            let bit_mask: u8 = 1u8 << (outer * 4 + j);
            let sc_a = scales[is] as i32 - 32;
            let sc_b = scales[is + 1] as i32 - 32;
            is += 2;
            let d_a = d * sc_a as f32;
            let d_b = d * sc_b as f32;

            // First 16 elements: qs[qs_off..qs_off + 16] with hmask[0..16].
            for l in 0..16 {
                let lo = ((qs[qs_off + l] >> shift) & 0x03) as i32;
                let bit_set = (hmask[l] & bit_mask) != 0;
                let q = lo - if bit_set { 0 } else { 4 };
                out[out_pos + l] = d_a * q as f32;
            }
            // Next 16 elements: qs[qs_off + 16..qs_off + 32] with hmask[16..32].
            for l in 0..16 {
                let lo = ((qs[qs_off + 16 + l] >> shift) & 0x03) as i32;
                let bit_set = (hmask[16 + l] & bit_mask) != 0;
                let q = lo - if bit_set { 0 } else { 4 };
                out[out_pos + 16 + l] = d_b * q as f32;
            }

            out_pos += 32;
        }
    }
}

/// Unpack the 12-byte packed scales into 16 6-bit values (0..63 unsigned).
///
/// Layout (see `dequantize_row_q3_K` in ggml):
/// - Low 4 bits of scale `i` lives in `packed[(i % 8)]`, low or high nibble
///   depending on `i / 8`.
/// - High 2 bits of scale `i` lives in `packed[8 + (i % 4)]`, shifted by
///   `2 * (i / 4)`.
pub fn unpack_scales(packed: &[u8]) -> [u8; 16] {
    debug_assert_eq!(packed.len(), SCALES_LEN);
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

fn read_f16(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([bytes[0], bytes[1]]);
    half::f16::from_bits(bits).to_f32()
}
