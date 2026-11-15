#![forbid(unsafe_code)]

//! Tensor storage + ops for the aalpaca inference engine.
//!
//! Scope is intentionally narrow: only what the Llama-family forward pass
//! needs. Ops take primitive `&[f32]` / `&mut [f32]` slices and numeric shape
//! parameters; the [`Tensor`] type is a thin owned-buffer convenience for
//! setup paths (allocating activations, loading converted weights).
//!
//! Everything operates in F32 internally. Weights stored as F16 are upcast
//! at load time via [`ops::copy_f16_bytes_to_f32`]. Quantized weights are
//! dequantized via `aalpaca-quant`.

use thiserror::Error;

pub mod ops;

#[derive(Debug, Error)]
pub enum ShapeError {
    #[error("shape mismatch: expected {expected} elements, got {got}")]
    Mismatch { expected: usize, got: usize },

    #[error("rank mismatch: expected {expected}, got {got}")]
    Rank { expected: usize, got: usize },

    #[error("dim mismatch on axis {axis}: expected {expected}, got {got}")]
    Dim {
        axis: usize,
        expected: usize,
        got: usize,
    },
}

/// Owned, contiguous, row-major F32 tensor with a dynamic shape.
///
/// This is a storage convenience. Ops in [`ops`] take primitive slices and
/// shape parameters rather than `&Tensor` views so they compose freely with
/// raw buffers (de-quantization output, mmap-backed F32 slices, etc.).
#[derive(Debug, Clone)]
pub struct Tensor {
    data: Vec<f32>,
    shape: Vec<usize>,
}

impl Tensor {
    /// Zero-initialised tensor of the given shape.
    pub fn zeros(shape: &[usize]) -> Self {
        let n: usize = shape.iter().product();
        Self {
            data: vec![0.0; n],
            shape: shape.to_vec(),
        }
    }

    /// Wrap an owned vector with the given shape. Errors on size mismatch.
    pub fn from_vec(data: Vec<f32>, shape: &[usize]) -> Result<Self, ShapeError> {
        let expected: usize = shape.iter().product();
        if data.len() != expected {
            return Err(ShapeError::Mismatch {
                expected,
                got: data.len(),
            });
        }
        Ok(Self {
            data,
            shape: shape.to_vec(),
        })
    }

    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    pub fn rank(&self) -> usize {
        self.shape.len()
    }

    pub fn numel(&self) -> usize {
        self.data.len()
    }

    pub fn as_slice(&self) -> &[f32] {
        &self.data
    }

    pub fn as_mut_slice(&mut self) -> &mut [f32] {
        &mut self.data
    }

    /// Reshape in place. Errors if the new shape doesn't preserve `numel()`.
    pub fn reshape(&mut self, shape: &[usize]) -> Result<(), ShapeError> {
        let expected: usize = shape.iter().product();
        if expected != self.data.len() {
            return Err(ShapeError::Mismatch {
                expected,
                got: self.data.len(),
            });
        }
        self.shape = shape.to_vec();
        Ok(())
    }

    /// Fill every element with the same scalar.
    pub fn fill(&mut self, v: f32) {
        for x in self.data.iter_mut() {
            *x = v;
        }
    }
}

#[cfg(test)]
mod tensor_tests {
    use super::*;

    #[test]
    fn zeros_and_shape() {
        let t = Tensor::zeros(&[2, 3]);
        assert_eq!(t.shape(), &[2, 3]);
        assert_eq!(t.numel(), 6);
        assert!(t.as_slice().iter().all(|&v| v == 0.0));
    }

    #[test]
    fn from_vec_checks_size() {
        let ok = Tensor::from_vec(vec![1.0; 6], &[2, 3]).unwrap();
        assert_eq!(ok.shape(), &[2, 3]);
        let bad = Tensor::from_vec(vec![1.0; 5], &[2, 3]);
        assert!(matches!(
            bad,
            Err(ShapeError::Mismatch {
                expected: 6,
                got: 5
            })
        ));
    }

    #[test]
    fn reshape_preserves_numel() {
        let mut t = Tensor::from_vec(vec![1.0; 12], &[3, 4]).unwrap();
        t.reshape(&[2, 6]).unwrap();
        assert_eq!(t.shape(), &[2, 6]);
        let err = t.reshape(&[5, 5]);
        assert!(matches!(err, Err(ShapeError::Mismatch { .. })));
    }
}
