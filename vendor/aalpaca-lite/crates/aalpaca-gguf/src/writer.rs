//! GGUF v3 writer, the inverse of [`crate::GgufFile::open`].
//!
//! Converters (`examples/convert-whisper`) and tests that synthesise small
//! models use it. It streams: the header, metadata and tensor index are
//! written by [`GgufWriter::begin`], then each tensor's bytes in index
//! order by [`GgufWriter::write_tensor`], so a 1.6 GB model never has to
//! sit in memory at once.
//!
//! Layout written (the reader's, see the crate docs):
//!
//! ```text
//! magic "GGUF" u32 | version 3 u32 | tensor_count u64 | kv_count u64
//! kv * kv_count            key: u64 len + bytes, type u32, value
//! tensor info * count      name, n_dims u32, dims u64 * n, type u32, offset u64
//! zero pad to alignment
//! tensor data              each tensor at its offset, zero pad between
//! ```
//!
//! Offsets are relative to the start of the data section and aligned to
//! `general.alignment` (32 unless the metadata says otherwise).

use std::io::{self, Write};

use crate::{GGUF_DEFAULT_ALIGNMENT, GGUF_MAGIC, GGUF_SUPPORTED_VERSION, GgufValue, TensorKind};

/// One tensor's index entry: name, dims (innermost first, as GGUF stores
/// them) and storage kind. Its byte length follows from dims and kind.
#[derive(Debug, Clone)]
pub struct TensorDesc {
    pub name: String,
    pub dims: Vec<u64>,
    pub kind: TensorKind,
}

impl TensorDesc {
    pub fn new(name: impl Into<String>, dims: &[u64], kind: TensorKind) -> Self {
        Self {
            name: name.into(),
            dims: dims.to_vec(),
            kind,
        }
    }

    pub fn byte_len(&self) -> u64 {
        self.kind.byte_len(self.dims.iter().product())
    }
}

/// Streaming GGUF writer. See the module docs.
pub struct GgufWriter<W: Write> {
    out: W,
    alignment: u64,
    tensors: Vec<TensorDesc>,
    next: usize,
    /// Bytes written into the data section so far.
    data_pos: u64,
}

impl<W: Write> GgufWriter<W> {
    /// Write the header, the metadata table and the tensor index, padded
    /// to the alignment. Tensors must then be written in `tensors` order.
    pub fn begin(
        mut out: W,
        metadata: &[(String, GgufValue)],
        tensors: Vec<TensorDesc>,
    ) -> io::Result<Self> {
        let alignment = metadata
            .iter()
            .find(|(k, _)| k == "general.alignment")
            .and_then(|(_, v)| v.as_u64())
            .unwrap_or(GGUF_DEFAULT_ALIGNMENT);
        if alignment == 0 {
            return Err(invalid("general.alignment must be non-zero"));
        }
        // The header is small next to the data (a vocabulary is a few MB),
        // so it is assembled in memory and written once.
        let mut head = Vec::new();
        head.extend_from_slice(&GGUF_MAGIC.to_le_bytes());
        head.extend_from_slice(&GGUF_SUPPORTED_VERSION.to_le_bytes());
        head.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
        head.extend_from_slice(&(metadata.len() as u64).to_le_bytes());
        for (key, value) in metadata {
            put_string(&mut head, key);
            head.extend_from_slice(&value_type(value)?.to_le_bytes());
            put_value(&mut head, value)?;
        }
        let mut offset: u64 = 0;
        for t in &tensors {
            put_string(&mut head, &t.name);
            head.extend_from_slice(&(t.dims.len() as u32).to_le_bytes());
            for d in &t.dims {
                head.extend_from_slice(&d.to_le_bytes());
            }
            head.extend_from_slice(&t.kind.as_u32().to_le_bytes());
            head.extend_from_slice(&offset.to_le_bytes());
            offset = align_up(offset + t.byte_len(), alignment);
        }
        let len = head.len() as u64;
        head.resize(align_up(len, alignment) as usize, 0);
        out.write_all(&head)?;
        Ok(Self {
            out,
            alignment,
            tensors,
            next: 0,
            data_pos: 0,
        })
    }

    /// Write the next tensor's bytes. `name` must be the next one in the
    /// index and `bytes` exactly its byte length.
    pub fn write_tensor(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let Some(t) = self.tensors.get(self.next) else {
            return Err(invalid(&format!(
                "tensor {name:?}: all tensors already written"
            )));
        };
        if t.name != name {
            return Err(invalid(&format!(
                "tensor {name:?} written out of order (expected {:?})",
                t.name
            )));
        }
        if bytes.len() as u64 != t.byte_len() {
            return Err(invalid(&format!(
                "tensor {name:?}: {} bytes, index says {}",
                bytes.len(),
                t.byte_len()
            )));
        }
        let start = align_up(self.data_pos, self.alignment);
        self.out
            .write_all(&vec![0u8; (start - self.data_pos) as usize])?;
        self.out.write_all(bytes)?;
        self.data_pos = start + bytes.len() as u64;
        self.next += 1;
        Ok(())
    }

    /// Check every indexed tensor was written and hand the sink back.
    pub fn finish(mut self) -> io::Result<W> {
        if self.next != self.tensors.len() {
            return Err(invalid(&format!(
                "{} of {} tensors written",
                self.next,
                self.tensors.len()
            )));
        }
        self.out.flush()?;
        Ok(self.out)
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_string())
}

fn align_up(pos: u64, alignment: u64) -> u64 {
    pos.div_ceil(alignment) * alignment
}

fn put_string(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

/// The GGUF value-type tag of `v`.
fn value_type(v: &GgufValue) -> io::Result<u32> {
    use crate::ValueType as T;
    Ok(match v {
        GgufValue::U8(_) => T::U8,
        GgufValue::I8(_) => T::I8,
        GgufValue::U16(_) => T::U16,
        GgufValue::I16(_) => T::I16,
        GgufValue::U32(_) => T::U32,
        GgufValue::I32(_) => T::I32,
        GgufValue::U64(_) => T::U64,
        GgufValue::I64(_) => T::I64,
        GgufValue::F32(_) => T::F32,
        GgufValue::F64(_) => T::F64,
        GgufValue::Bool(_) => T::Bool,
        GgufValue::String(_) => T::String,
        GgufValue::Array(_) => T::Array,
    } as u32)
}

/// A value's payload (no type tag). Array items must all carry the
/// array's declared item type.
fn put_value(buf: &mut Vec<u8>, v: &GgufValue) -> io::Result<()> {
    match v {
        GgufValue::U8(x) => buf.push(*x),
        GgufValue::I8(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::U16(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::I16(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::U32(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::I32(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::U64(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::I64(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::F32(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::F64(x) => buf.extend_from_slice(&x.to_le_bytes()),
        GgufValue::Bool(x) => buf.push(u8::from(*x)),
        GgufValue::String(s) => put_string(buf, s),
        GgufValue::Array(a) => {
            buf.extend_from_slice(&(a.item_type as u32).to_le_bytes());
            buf.extend_from_slice(&(a.items.len() as u64).to_le_bytes());
            for item in &a.items {
                if value_type(item)? != a.item_type as u32 {
                    return Err(invalid("array item does not match the array's item type"));
                }
                put_value(buf, item)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GgufArray, GgufFile, ValueType};

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("aalpaca-gguf-writer-{}-{name}", std::process::id()))
    }

    #[test]
    fn round_trips_metadata_and_tensors() {
        let meta = vec![
            (
                "general.architecture".to_string(),
                GgufValue::String("test".into()),
            ),
            ("test.n".to_string(), GgufValue::U32(7)),
            ("test.eps".to_string(), GgufValue::F32(1e-5)),
            ("test.flag".to_string(), GgufValue::Bool(true)),
            (
                "test.names".to_string(),
                GgufValue::Array(GgufArray {
                    item_type: ValueType::String,
                    items: vec![GgufValue::String("a".into()), GgufValue::String("".into())],
                }),
            ),
        ];
        let a: Vec<u8> = (0..3u8).collect(); // 3 x I8, forces padding
        let b: Vec<u8> = [1.0f32, -2.5, 3.25, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let tensors = vec![
            TensorDesc::new("a", &[3], TensorKind::I8),
            TensorDesc::new("b", &[2, 2], TensorKind::F32),
        ];
        let path = tmp("rt.gguf");
        let file = std::fs::File::create(&path).unwrap();
        let mut w = GgufWriter::begin(std::io::BufWriter::new(file), &meta, tensors).unwrap();
        w.write_tensor("a", &a).unwrap();
        w.write_tensor("b", &b).unwrap();
        w.finish().unwrap();

        let f = GgufFile::open(&path).unwrap();
        assert_eq!(f.architecture(), Some("test"));
        assert_eq!(f.metadata_u32("test.n"), Some(7));
        assert_eq!(f.metadata_f32("test.eps"), Some(1e-5));
        assert_eq!(f.metadata_bool("test.flag"), Some(true));
        let names = f.metadata("test.names").unwrap().as_array().unwrap();
        assert_eq!(names.items.len(), 2);
        assert_eq!(names.items[1].as_str(), Some(""));
        let ta = f.tensor("a").unwrap();
        assert_eq!(f.tensor_data(ta), &a[..]);
        let tb = f.tensor("b").unwrap();
        assert_eq!(tb.dims, vec![2, 2]);
        assert_eq!(tb.kind, TensorKind::F32);
        assert_eq!(tb.offset_within_data % 32, 0);
        assert_eq!(f.tensor_data(tb), &b[..]);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn refuses_out_of_order_wrong_size_and_missing_tensors() {
        let tensors = vec![
            TensorDesc::new("x", &[2], TensorKind::F16),
            TensorDesc::new("y", &[2], TensorKind::F16),
        ];
        let mut w = GgufWriter::begin(Vec::new(), &[], tensors.clone()).unwrap();
        assert!(w.write_tensor("y", &[0; 4]).is_err());
        assert!(w.write_tensor("x", &[0; 3]).is_err());
        w.write_tensor("x", &[0; 4]).unwrap();
        assert!(w.finish().is_err());
    }

    #[test]
    fn every_kind_round_trips_its_type_id() {
        for id in [
            0u32, 1, 2, 3, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 24, 25, 26, 27, 28, 30,
        ] {
            assert_eq!(TensorKind::try_from_u32(id).unwrap().as_u32(), id);
        }
    }
}
