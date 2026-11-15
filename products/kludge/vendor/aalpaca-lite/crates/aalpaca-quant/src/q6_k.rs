//! Q6_K block decode.
//!
//! Each Q6_K block holds **256 elements in 210 bytes**:
//!
//! ```text
//!  offset 0       128       192     208 210
//!         | ql (128B) | qh (64B) | sc (16B) | d |
//! ```
//!
//! - `ql`: 256 *low 4 bits* of the quants, packed two per byte (128 bytes).
//! - `qh`: 256 *high 2 bits* of the quants, packed four per byte (64 bytes).
//! - `sc`: 16 signed-i8 sub-block scales (one per 16-element sub-block).
//! - `d`: f16 super-block scale.
//!
//! For each element, the 6-bit value is reconstructed as
//! `((ql_nibble) | (qh_pair << 4)) - 32`, giving a signed range `[-32, 31]`.
//! The output is `y = d * sc_sub * q`.
//!
//! Layout-wise, each block is split into two halves of 128 elements each;
//! within a half, sub-blocks of 32 alternate between low/high nibble of `ql`
//! and between the four 2-bit slots of `qh`.

pub const BLOCK_SIZE: usize = 256;
pub const BYTES_PER_BLOCK: usize = 210;

const QL_LEN: usize = 128;
const QH_LEN: usize = 64;
const SC_LEN: usize = 16;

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
    let ql = &block[0..QL_LEN];
    let qh = &block[QL_LEN..QL_LEN + QH_LEN];
    let sc = &block[QL_LEN + QH_LEN..QL_LEN + QH_LEN + SC_LEN];
    let d = read_f16(&block[QL_LEN + QH_LEN + SC_LEN..]);

    // Process two halves of 128 elements each.
    for half in 0..2 {
        let ql_off = half * 64;
        let qh_off = half * 32;
        let sc_off = half * 8;
        let y_off = half * 128;

        for l in 0..32 {
            let is = l / 16; // 0 for l in 0..16, 1 for l in 16..32
            let qh_l = qh[qh_off + l];

            let q1 = (((ql[ql_off + l] & 0x0F) | ((qh_l & 3) << 4)) as i32) - 32;
            let q2 = (((ql[ql_off + l + 32] & 0x0F) | (((qh_l >> 2) & 3) << 4)) as i32) - 32;
            let q3 = (((ql[ql_off + l] >> 4) | (((qh_l >> 4) & 3) << 4)) as i32) - 32;
            let q4 = (((ql[ql_off + l + 32] >> 4) | (((qh_l >> 6) & 3) << 4)) as i32) - 32;

            let sc1 = sc[sc_off + is] as i8 as f32;
            let sc2 = sc[sc_off + is + 2] as i8 as f32;
            let sc3 = sc[sc_off + is + 4] as i8 as f32;
            let sc4 = sc[sc_off + is + 6] as i8 as f32;

            out[y_off + l] = d * sc1 * (q1 as f32);
            out[y_off + l + 32] = d * sc2 * (q2 as f32);
            out[y_off + l + 64] = d * sc3 * (q3 as f32);
            out[y_off + l + 96] = d * sc4 * (q4 as f32);
        }
    }
}

fn read_f16(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes([bytes[0], bytes[1]]);
    half::f16::from_bits(bits).to_f32()
}
