#![forbid(unsafe_code)]

//! Quantization codecs for the aalpaca inference engine.
//!
//! Phase 2 ships:
//! - **F32** and **F16** passthrough (loader helpers).
//! - **Q4_K** block decode — the bulk of a Q4_K_M model's weights.
//! - **Q6_K** block decode — used by Q4_K_M models for `output.weight` and
//!   some `attn_v.weight` tensors.
//!
//! All decoders read raw GGUF bytes (as returned by
//! `aalpaca_gguf::GgufFile::tensor_data`) and write to a caller-provided
//! `&mut [f32]` destination. The dispatcher [`dequantize`] picks the right
//! decoder from a [`TensorKind`].
//!
//! Reference: <https://github.com/ggerganov/ggml/blob/master/src/ggml-quants.c>

use aalpaca_gguf::TensorKind;
use thiserror::Error;

pub mod file_type;
pub mod matmul;
pub mod passthrough;
pub mod q3_k;
pub mod q4_k;
pub mod q5_k;
pub mod q6_k;
pub mod q8_0;

pub use file_type::{QUANTS, Quant, decodes};
pub use matmul::{
    int8_activations, matmul_q3_k_f32, matmul_q3_k_f32_batched, matmul_q4_k_f32,
    matmul_q4_k_f32_batched, matmul_q5_k_f32, matmul_q5_k_f32_batched, matmul_q6_k_f32,
    matmul_q6_k_f32_batched, matmul_q8_0_f32, matmul_q8_0_f32_batched, set_int8_activations,
};

#[derive(Debug, Error)]
pub enum QuantError {
    #[error(
        "source length {src_len} does not match expected {expected} for {kind:?} on {dst_len} elements"
    )]
    SizeMismatch {
        kind: TensorKind,
        src_len: usize,
        dst_len: usize,
        expected: usize,
    },

    #[error(
        "element count {dst_len} is not a multiple of the block size {block_size} for {kind:?}"
    )]
    BadBlockCount {
        kind: TensorKind,
        dst_len: usize,
        block_size: u64,
    },

    #[error("dequantization for {0:?} is not implemented in this build")]
    UnsupportedKind(TensorKind),
}

/// Dequantize `src` bytes into `dst` f32s, dispatching on `kind`.
///
/// Both lengths are checked up-front using the block layout from
/// [`TensorKind::block_layout`]; on mismatch we return a structured error
/// rather than panicking, since the upstream `src` came from a file and may
/// be malformed.
pub fn dequantize(kind: TensorKind, src: &[u8], dst: &mut [f32]) -> Result<(), QuantError> {
    check_sizes(kind, src.len(), dst.len())?;
    match kind {
        TensorKind::F32 => passthrough::dequantize_f32(src, dst),
        TensorKind::F16 => passthrough::dequantize_f16(src, dst),
        TensorKind::Q3_K => q3_k::dequantize(src, dst),
        TensorKind::Q4_K => q4_k::dequantize(src, dst),
        TensorKind::Q5_K => q5_k::dequantize(src, dst),
        TensorKind::Q6_K => q6_k::dequantize(src, dst),
        TensorKind::Q8_0 => q8_0::dequantize(src, dst),
        other => return Err(QuantError::UnsupportedKind(other)),
    }
    Ok(())
}

/// Validate that `(src_len, dst_len)` agree with the kind's block layout.
fn check_sizes(kind: TensorKind, src_len: usize, dst_len: usize) -> Result<(), QuantError> {
    let (block_size, type_size) = kind.block_layout();
    let dst_u = dst_len as u64;
    if dst_u % block_size != 0 {
        return Err(QuantError::BadBlockCount {
            kind,
            dst_len,
            block_size,
        });
    }
    let blocks = dst_u / block_size;
    let expected = (blocks * type_size) as usize;
    if src_len != expected {
        return Err(QuantError::SizeMismatch {
            kind,
            src_len,
            dst_len,
            expected,
        });
    }
    Ok(())
}

#[cfg(test)]
mod size_check_tests {
    use super::*;

    #[test]
    fn q4_k_size_check() {
        // 256 elements per block, 144 bytes per block.
        assert!(check_sizes(TensorKind::Q4_K, 144, 256).is_ok());
        assert!(check_sizes(TensorKind::Q4_K, 288, 512).is_ok());
        assert!(matches!(
            check_sizes(TensorKind::Q4_K, 144, 255),
            Err(QuantError::BadBlockCount { .. })
        ));
        assert!(matches!(
            check_sizes(TensorKind::Q4_K, 143, 256),
            Err(QuantError::SizeMismatch { .. })
        ));
    }

    #[test]
    fn f32_size_check() {
        assert!(check_sizes(TensorKind::F32, 16, 4).is_ok());
        assert!(matches!(
            check_sizes(TensorKind::F32, 12, 4),
            Err(QuantError::SizeMismatch { .. })
        ));
    }
}
