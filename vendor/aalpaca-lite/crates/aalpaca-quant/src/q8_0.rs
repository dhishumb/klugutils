//! Q8_0 block decode.
//!
//! Each Q8_0 block holds **32 elements in 34 bytes**:
//!
//! ```text
//!  offset 0       2          34
//!         | d (f16) | qs (32B) |
//! ```
//!
//! - `d`: f16 scale for the block.
//! - `qs`: 32 signed-i8 quants.
//!
//! Dequantized value: `y = d * (q as f32)`.

pub const BLOCK_SIZE: usize = 32;
pub const BYTES_PER_BLOCK: usize = 34;

pub fn dequantize(src: &[u8], dst: &mut [f32]) {
    debug_assert_eq!(src.len() % BYTES_PER_BLOCK, 0);
    debug_assert_eq!(dst.len() % BLOCK_SIZE, 0);
    debug_assert_eq!(src.len() / BYTES_PER_BLOCK, dst.len() / BLOCK_SIZE);

    let n_blocks = dst.len() / BLOCK_SIZE;
    for b in 0..n_blocks {
        let bs = b * BYTES_PER_BLOCK;
        let block = &src[bs..bs + BYTES_PER_BLOCK];
        let out = &mut dst[b * BLOCK_SIZE..(b + 1) * BLOCK_SIZE];
        let d = read_f16(&block[0..2]);
        for (i, out_v) in out.iter_mut().enumerate() {
            let q = block[2 + i] as i8 as f32;
            *out_v = d * q;
        }
    }
}

fn read_f16(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([bytes[0], bytes[1]]);
    half::f16::from_bits(bits).to_f32()
}
