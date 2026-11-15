//! GGUF tensor kinds, info entries, and size accounting.
//!
//! The data section of a GGUF file is a flat blob of bytes; each tensor info
//! entry tells us where to find its tensor inside it. The byte length of a
//! tensor follows from `dims × kind`, with quantized kinds packing multiple
//! values into fixed-size blocks.
//!
//! Reference for block/type sizes:
//! <https://github.com/ggerganov/ggml/blob/master/src/ggml.c> (`ggml_type_traits`)

use crate::GgufError;

/// The ggml tensor element kind, as declared in the GGUF v3 tensor info header.
/// Phase 2 only consumes a handful of these (F32, F16, Q4_K, Q6_K), but the
/// parser knows about all standard kinds so it can read any well-formed v3
/// file without failing.
///
/// Variant names intentionally match canonical ggml names (`Q4_K`, `Q4_0`, …)
/// rather than upper-camel-case so that error messages and metadata round-trip
/// recognizable to anyone familiar with the ggml ecosystem.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TensorKind {
    F32,
    F16,
    Q4_0,
    Q4_1,
    Q5_0,
    Q5_1,
    Q8_0,
    Q8_1,
    Q2_K,
    Q3_K,
    Q4_K,
    Q5_K,
    Q6_K,
    Q8_K,
    I8,
    I16,
    I32,
    I64,
    F64,
    BF16,
}

impl TensorKind {
    /// The `ggml_type` id this kind is written as in a tensor info entry.
    pub fn as_u32(self) -> u32 {
        match self {
            TensorKind::F32 => 0,
            TensorKind::F16 => 1,
            TensorKind::Q4_0 => 2,
            TensorKind::Q4_1 => 3,
            TensorKind::Q5_0 => 6,
            TensorKind::Q5_1 => 7,
            TensorKind::Q8_0 => 8,
            TensorKind::Q8_1 => 9,
            TensorKind::Q2_K => 10,
            TensorKind::Q3_K => 11,
            TensorKind::Q4_K => 12,
            TensorKind::Q5_K => 13,
            TensorKind::Q6_K => 14,
            TensorKind::Q8_K => 15,
            TensorKind::I8 => 24,
            TensorKind::I16 => 25,
            TensorKind::I32 => 26,
            TensorKind::I64 => 27,
            TensorKind::F64 => 28,
            TensorKind::BF16 => 30,
        }
    }

    pub(crate) fn try_from_u32(v: u32) -> Result<Self, GgufError> {
        // Discriminants match `enum ggml_type` in ggml.h.
        Ok(match v {
            0 => TensorKind::F32,
            1 => TensorKind::F16,
            2 => TensorKind::Q4_0,
            3 => TensorKind::Q4_1,
            6 => TensorKind::Q5_0,
            7 => TensorKind::Q5_1,
            8 => TensorKind::Q8_0,
            9 => TensorKind::Q8_1,
            10 => TensorKind::Q2_K,
            11 => TensorKind::Q3_K,
            12 => TensorKind::Q4_K,
            13 => TensorKind::Q5_K,
            14 => TensorKind::Q6_K,
            15 => TensorKind::Q8_K,
            24 => TensorKind::I8,
            25 => TensorKind::I16,
            26 => TensorKind::I32,
            27 => TensorKind::I64,
            28 => TensorKind::F64,
            30 => TensorKind::BF16,
            n => return Err(GgufError::UnknownTensorKind(n)),
        })
    }

    /// (block_size, type_size) — elements per block, bytes per block.
    /// Numbers match `ggml_type_traits` in ggml.
    pub fn block_layout(self) -> (u64, u64) {
        match self {
            TensorKind::F32 => (1, 4),
            TensorKind::F16 => (1, 2),
            TensorKind::BF16 => (1, 2),
            TensorKind::F64 => (1, 8),
            TensorKind::I8 => (1, 1),
            TensorKind::I16 => (1, 2),
            TensorKind::I32 => (1, 4),
            TensorKind::I64 => (1, 8),
            TensorKind::Q4_0 => (32, 18),
            TensorKind::Q4_1 => (32, 20),
            TensorKind::Q5_0 => (32, 22),
            TensorKind::Q5_1 => (32, 24),
            TensorKind::Q8_0 => (32, 34),
            TensorKind::Q8_1 => (32, 36),
            TensorKind::Q2_K => (256, 84),
            TensorKind::Q3_K => (256, 110),
            TensorKind::Q4_K => (256, 144),
            TensorKind::Q5_K => (256, 176),
            TensorKind::Q6_K => (256, 210),
            TensorKind::Q8_K => (256, 292),
        }
    }

    /// Byte length of a tensor with the given element count, packed in blocks.
    pub fn byte_len(self, num_elements: u64) -> u64 {
        let (block_size, type_size) = self.block_layout();
        // ceildiv(n, b) * type_size, computed without overflow on realistic sizes.
        let blocks = num_elements.div_ceil(block_size);
        blocks * type_size
    }
}

/// Tensor info as listed in the GGUF tensor index.
#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub name: String,
    /// Shape, most-significant axis last (matches GGUF v3 wire order).
    pub dims: Vec<u64>,
    pub kind: TensorKind,
    /// Offset within the data section (not from the start of the file).
    pub offset_within_data: u64,
    /// Number of bytes the tensor occupies, derived from `dims × kind`.
    pub byte_len: u64,
}

impl TensorInfo {
    pub fn num_elements(&self) -> u64 {
        self.dims.iter().product()
    }
}
