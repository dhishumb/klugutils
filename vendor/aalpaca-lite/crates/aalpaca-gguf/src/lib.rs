#![forbid(unsafe_code)]

//! GGUF v3 file format reader.
//!
//! Parses the header, metadata KV table, and tensor info index. Tensor data
//! is not interpreted here — it's exposed as `&[u8]` slices into a memory map.
//! Interpretation lives in `aalpaca-quant` (de-quantization) and
//! `aalpaca-tensor` (typed views).
//!
//! GGUF spec: <https://github.com/ggerganov/ggml/blob/master/docs/gguf.md>
//!
//! ```text
//! +-----------------------------------------+
//! | magic = "GGUF" (u32 LE)                 |
//! | version (u32 LE)                        |
//! | tensor_count (u64 LE)                   |
//! | metadata_kv_count (u64 LE)              |
//! | metadata KV * metadata_kv_count         |
//! | tensor info * tensor_count              |
//! | <pad to general.alignment>              |
//! | tensor data (raw bytes)                 |
//! +-----------------------------------------+
//! ```
//!
//! ```ignore
//! use aalpaca_gguf::GgufFile;
//!
//! let f = GgufFile::open("model.gguf")?;
//! let arch = f.architecture();         // e.g. "llama"
//! let n_layers = f.metadata_u32("llama.block_count");
//! for t in f.tensors() {
//!     let data: &[u8] = f.tensor_data(t);
//!     // …
//! }
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aalpaca_kernels_portable::mmap::ReadMmap;
use thiserror::Error;

mod cursor;
mod tensor;
mod value;
pub mod writer;

use cursor::ByteCursor;

pub use tensor::{TensorInfo, TensorKind};
pub use value::{GgufArray, GgufValue, ValueType};
pub use writer::{GgufWriter, TensorDesc};

/// "GGUF" little-endian.
pub const GGUF_MAGIC: u32 = 0x46554747;

/// File-format version this build supports.
pub const GGUF_SUPPORTED_VERSION: u32 = 3;

/// Default alignment for the tensor data section when `general.alignment`
/// is absent. Matches ggml's default.
pub const GGUF_DEFAULT_ALIGNMENT: u64 = 32;

#[derive(Debug, Error)]
pub enum GgufError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("bad magic: expected 0x{GGUF_MAGIC:08x} (\"GGUF\"), got 0x{0:08x}")]
    BadMagic(u32),

    #[error("unsupported GGUF version: {0} (this build supports v{GGUF_SUPPORTED_VERSION})")]
    UnsupportedVersion(u32),

    #[error("file truncated at offset {offset} — wanted {want} more bytes")]
    Truncated { offset: usize, want: usize },

    #[error("malformed metadata at offset {offset}: {detail}{}", got.map(|v| format!(" (got {v})")).unwrap_or_default())]
    MalformedMetadata {
        offset: usize,
        detail: &'static str,
        got: Option<u64>,
    },

    #[error("unknown GGUF value type: {0}")]
    UnknownValueType(u32),

    #[error("unknown tensor kind: {0}")]
    UnknownTensorKind(u32),

    #[error("tensor {name:?}: data extends past the file ({end} > {len})")]
    TensorDataOutOfBounds { name: String, end: u64, len: u64 },
}

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub version: u32,
    pub tensor_count: u64,
    pub metadata_kv_count: u64,
}

/// A parsed GGUF file.
///
/// Holds the underlying memory mapping for its full lifetime; `tensor_data`
/// returns slices borrowed from it. Cheap to wrap in an `Arc` and share.
pub struct GgufFile {
    path: PathBuf,
    mmap: ReadMmap,
    header: Header,
    metadata: HashMap<String, GgufValue>,
    tensors: Vec<TensorInfo>,
    tensors_by_name: HashMap<String, usize>,
    data_offset: u64,
    alignment: u64,
}

impl GgufFile {
    /// Open and parse a GGUF v3 file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, GgufError> {
        let path = path.as_ref().to_path_buf();
        let mmap = ReadMmap::open(&path)?;
        Self::from_mmap(path, mmap)
    }

    /// Parse from an already-opened memory map. Useful for tests that
    /// construct a synthetic file.
    fn from_mmap(path: PathBuf, mmap: ReadMmap) -> Result<Self, GgufError> {
        let bytes = mmap.as_slice();
        let mut c = ByteCursor::new(bytes);

        // -- header --
        let magic = c.read_u32()?;
        if magic != GGUF_MAGIC {
            return Err(GgufError::BadMagic(magic));
        }
        let version = c.read_u32()?;
        if version != GGUF_SUPPORTED_VERSION {
            return Err(GgufError::UnsupportedVersion(version));
        }
        let tensor_count = c.read_u64()?;
        let metadata_kv_count = c.read_u64()?;
        let header = Header {
            version,
            tensor_count,
            metadata_kv_count,
        };

        // -- metadata --
        let mut metadata: HashMap<String, GgufValue> =
            HashMap::with_capacity(metadata_kv_count as usize);
        for _ in 0..metadata_kv_count {
            let key = c.read_string()?;
            let value_type = ValueType::try_from_u32(c.read_u32()?)?;
            let value = value::parse_value(&mut c, value_type)?;
            metadata.insert(key, value);
        }

        // -- tensor info --
        let mut tensors: Vec<TensorInfo> = Vec::with_capacity(tensor_count as usize);
        let mut tensors_by_name: HashMap<String, usize> =
            HashMap::with_capacity(tensor_count as usize);
        for _ in 0..tensor_count {
            let name = c.read_string()?;
            let n_dims = c.read_u32()? as usize;
            if n_dims > 8 {
                return Err(GgufError::MalformedMetadata {
                    offset: c.pos(),
                    detail: "tensor n_dims exceeds 8",
                    got: Some(n_dims as u64),
                });
            }
            let mut dims = Vec::with_capacity(n_dims);
            for _ in 0..n_dims {
                dims.push(c.read_u64()?);
            }
            let kind = TensorKind::try_from_u32(c.read_u32()?)?;
            let offset_within_data = c.read_u64()?;
            let num_elements: u64 = dims.iter().product();
            let byte_len = kind.byte_len(num_elements);
            let info = TensorInfo {
                name: name.clone(),
                dims,
                kind,
                offset_within_data,
                byte_len,
            };
            tensors_by_name.insert(name, tensors.len());
            tensors.push(info);
        }

        // -- alignment --
        let alignment = metadata
            .get("general.alignment")
            .and_then(GgufValue::as_u64)
            .unwrap_or(GGUF_DEFAULT_ALIGNMENT);
        let data_offset = align_up(c.pos() as u64, alignment);

        // -- bounds check tensor data --
        let file_len = bytes.len() as u64;
        for t in &tensors {
            let end = data_offset
                .checked_add(t.offset_within_data)
                .and_then(|o| o.checked_add(t.byte_len))
                .ok_or_else(|| GgufError::TensorDataOutOfBounds {
                    name: t.name.clone(),
                    end: u64::MAX,
                    len: file_len,
                })?;
            if end > file_len {
                return Err(GgufError::TensorDataOutOfBounds {
                    name: t.name.clone(),
                    end,
                    len: file_len,
                });
            }
        }

        Ok(GgufFile {
            path,
            mmap,
            header,
            metadata,
            tensors,
            tensors_by_name,
            data_offset,
            alignment,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn header(&self) -> Header {
        self.header
    }

    pub fn alignment(&self) -> u64 {
        self.alignment
    }

    pub fn data_offset(&self) -> u64 {
        self.data_offset
    }

    // ---- metadata accessors ----

    pub fn metadata(&self, key: &str) -> Option<&GgufValue> {
        self.metadata.get(key)
    }

    pub fn metadata_iter(&self) -> impl Iterator<Item = (&str, &GgufValue)> {
        self.metadata.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn metadata_str(&self, key: &str) -> Option<&str> {
        self.metadata.get(key)?.as_str()
    }

    pub fn metadata_u32(&self, key: &str) -> Option<u32> {
        self.metadata.get(key)?.as_u32()
    }

    pub fn metadata_u64(&self, key: &str) -> Option<u64> {
        self.metadata.get(key)?.as_u64()
    }

    pub fn metadata_f32(&self, key: &str) -> Option<f32> {
        self.metadata.get(key)?.as_f32()
    }

    pub fn metadata_bool(&self, key: &str) -> Option<bool> {
        self.metadata.get(key)?.as_bool()
    }

    /// Convenience for the standard `general.architecture` key.
    pub fn architecture(&self) -> Option<&str> {
        self.metadata_str("general.architecture")
    }

    // ---- tensor accessors ----

    pub fn tensors(&self) -> impl Iterator<Item = &TensorInfo> {
        self.tensors.iter()
    }

    pub fn tensor(&self, name: &str) -> Option<&TensorInfo> {
        self.tensors_by_name.get(name).map(|&i| &self.tensors[i])
    }

    /// Slice of the raw tensor bytes within the mmap. Length == `info.byte_len`.
    pub fn tensor_data(&self, info: &TensorInfo) -> &[u8] {
        let start = self.tensor_file_offset(info);
        let end = start + info.byte_len as usize;
        &self.mmap.as_slice()[start..end]
    }

    /// Drop this process's resident pages of the file mapping. For a GPU
    /// backend that copied the weights into device memory: resident
    /// memory falls to about one copy, and anything that still reads the
    /// mapping (the CPU path, tensor accessors) faults the same bytes back
    /// in from the page cache.
    pub fn release_resident_pages(&self) -> std::io::Result<()> {
        self.mmap.release_resident_pages()
    }

    /// Byte offset of a tensor from the start of the file (and so of the
    /// mapping). GPU backends wrap the whole mapping as one buffer and
    /// address tensors by this offset.
    pub fn tensor_file_offset(&self, info: &TensorInfo) -> usize {
        (self.data_offset + info.offset_within_data) as usize
    }
}

/// The metadata a GGUF file's first bytes carry, for a reader that has
/// only a prefix of the file: a catalog that fetched the head of a remote
/// model with an HTTP range request, before deciding whether to download
/// the rest. Keys are parsed in file order until the prefix runs out.
#[derive(Debug, Clone)]
pub struct MetadataPrefix {
    pub header: Header,
    /// Every key-value pair that fit whole in the prefix.
    pub metadata: HashMap<String, GgufValue>,
    /// All `metadata_kv_count` pairs were read; when false, the keys after
    /// the last one in `metadata` were cut off by the end of the prefix.
    pub complete: bool,
}

impl MetadataPrefix {
    pub fn metadata_str(&self, key: &str) -> Option<&str> {
        self.metadata.get(key)?.as_str()
    }

    pub fn metadata_u32(&self, key: &str) -> Option<u32> {
        self.metadata.get(key)?.as_u32()
    }

    pub fn architecture(&self) -> Option<&str> {
        self.metadata_str("general.architecture")
    }
}

/// Parse the header and as many metadata pairs as `bytes` (the start of a
/// GGUF file, of any length) holds whole. A bad magic or version is an
/// error; running out of bytes is not, it ends the read with
/// `complete = false`.
pub fn read_metadata_prefix(bytes: &[u8]) -> Result<MetadataPrefix, GgufError> {
    let mut c = ByteCursor::new(bytes);
    let magic = c.read_u32()?;
    if magic != GGUF_MAGIC {
        return Err(GgufError::BadMagic(magic));
    }
    let version = c.read_u32()?;
    if version != GGUF_SUPPORTED_VERSION {
        return Err(GgufError::UnsupportedVersion(version));
    }
    let header = Header {
        version,
        tensor_count: c.read_u64()?,
        metadata_kv_count: c.read_u64()?,
    };
    let mut metadata = HashMap::new();
    for _ in 0..header.metadata_kv_count {
        let pair = (|| -> Result<(String, GgufValue), GgufError> {
            let key = c.read_string()?;
            let value_type = ValueType::try_from_u32(c.read_u32()?)?;
            Ok((key, value::parse_value(&mut c, value_type)?))
        })();
        match pair {
            Ok((k, v)) => {
                metadata.insert(k, v);
            }
            Err(GgufError::Truncated { .. }) => {
                return Ok(MetadataPrefix {
                    header,
                    metadata,
                    complete: false,
                });
            }
            Err(e) => return Err(e),
        }
    }
    Ok(MetadataPrefix {
        header,
        metadata,
        complete: true,
    })
}

/// The whole file mapping. Lets a GPU backend wrap the mapping zero-copy
/// while holding the `GgufFile` alive through an `Arc`.
impl AsRef<[u8]> for GgufFile {
    fn as_ref(&self) -> &[u8] {
        self.mmap.as_slice()
    }
}

fn align_up(pos: u64, alignment: u64) -> u64 {
    let r = pos % alignment;
    if r == 0 { pos } else { pos + (alignment - r) }
}

#[cfg(test)]
mod align_tests {
    use super::align_up;
    #[test]
    fn aligns_correctly() {
        assert_eq!(align_up(0, 32), 0);
        assert_eq!(align_up(1, 32), 32);
        assert_eq!(align_up(31, 32), 32);
        assert_eq!(align_up(32, 32), 32);
        assert_eq!(align_up(33, 32), 64);
        assert_eq!(align_up(100, 8), 104);
    }
}
