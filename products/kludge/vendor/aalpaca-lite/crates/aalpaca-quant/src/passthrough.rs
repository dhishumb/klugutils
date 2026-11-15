//! F32 and F16 "decoders" — really just little-endian copies.
//!
//! These exist so the dispatcher in [`crate::dequantize`] is uniform across
//! tensor kinds. The loader path in the engine doesn't care whether the
//! weight was quantized; it just asks for f32s.

/// Read `src` as little-endian F32 and write to `dst`. `src.len()` must equal
/// `dst.len() * 4`; callers should validate via [`crate::dequantize`] or its
/// helper.
pub fn dequantize_f32(src: &[u8], dst: &mut [f32]) {
    debug_assert_eq!(src.len(), dst.len() * 4);
    for (i, out) in dst.iter_mut().enumerate() {
        let b = i * 4;
        *out = f32::from_le_bytes([src[b], src[b + 1], src[b + 2], src[b + 3]]);
    }
}

/// Read `src` as little-endian F16 and write to `dst`. `src.len()` must equal
/// `dst.len() * 2`.
pub fn dequantize_f16(src: &[u8], dst: &mut [f32]) {
    debug_assert_eq!(src.len(), dst.len() * 2);
    for (i, out) in dst.iter_mut().enumerate() {
        let b = i * 2;
        let bits = u16::from_le_bytes([src[b], src[b + 1]]);
        *out = half::f16::from_bits(bits).to_f32();
    }
}
