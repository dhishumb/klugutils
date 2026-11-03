//! GGUF metadata KV values.
//!
//! A GGUF file stores a flat list of `(key, value)` metadata entries. Keys are
//! UTF-8 strings; values are tagged unions over the 13 types defined in
//! [`ValueType`]. Arrays may nest — an array of arrays of strings is legal.
//!
//! For Phase 2 we parse arrays eagerly into `Vec<GgufValue>`. The largest
//! arrays in practice are tokenizer vocabularies (≤128k strings); a one-shot
//! ~10 MB allocation is acceptable. If we ever need to skip a huge array,
//! we'll add a lazy variant later.

use crate::GgufError;
use crate::cursor::ByteCursor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    U8 = 0,
    I8 = 1,
    U16 = 2,
    I16 = 3,
    U32 = 4,
    I32 = 5,
    F32 = 6,
    Bool = 7,
    String = 8,
    Array = 9,
    U64 = 10,
    I64 = 11,
    F64 = 12,
}

impl ValueType {
    pub(crate) fn try_from_u32(v: u32) -> Result<Self, GgufError> {
        Ok(match v {
            0 => ValueType::U8,
            1 => ValueType::I8,
            2 => ValueType::U16,
            3 => ValueType::I16,
            4 => ValueType::U32,
            5 => ValueType::I32,
            6 => ValueType::F32,
            7 => ValueType::Bool,
            8 => ValueType::String,
            9 => ValueType::Array,
            10 => ValueType::U64,
            11 => ValueType::I64,
            12 => ValueType::F64,
            n => return Err(GgufError::UnknownValueType(n)),
        })
    }
}

#[derive(Debug, Clone)]
pub enum GgufValue {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    F32(f32),
    F64(f64),
    Bool(bool),
    String(String),
    Array(GgufArray),
}

#[derive(Debug, Clone)]
pub struct GgufArray {
    pub item_type: ValueType,
    pub items: Vec<GgufValue>,
}

impl GgufValue {
    /// Borrow a string value if this is a `String`.
    pub fn as_str(&self) -> Option<&str> {
        if let GgufValue::String(s) = self {
            Some(s.as_str())
        } else {
            None
        }
    }

    /// Widening accessor — returns the value as `u64` from any unsigned-int or
    /// non-negative signed-int variant. Useful because `general.alignment`
    /// is u32 in some files and u64 in others.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            GgufValue::U8(v) => Some(u64::from(*v)),
            GgufValue::U16(v) => Some(u64::from(*v)),
            GgufValue::U32(v) => Some(u64::from(*v)),
            GgufValue::U64(v) => Some(*v),
            GgufValue::I8(v) if *v >= 0 => Some(*v as u64),
            GgufValue::I16(v) if *v >= 0 => Some(*v as u64),
            GgufValue::I32(v) if *v >= 0 => Some(*v as u64),
            GgufValue::I64(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|v| u32::try_from(v).ok())
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            GgufValue::F32(v) => Some(*v),
            GgufValue::F64(v) => Some(*v as f32),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        if let GgufValue::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    pub fn as_array(&self) -> Option<&GgufArray> {
        if let GgufValue::Array(a) = self {
            Some(a)
        } else {
            None
        }
    }
}

pub(crate) fn parse_value(c: &mut ByteCursor, ty: ValueType) -> Result<GgufValue, GgufError> {
    Ok(match ty {
        ValueType::U8 => GgufValue::U8(c.read_u8()?),
        ValueType::I8 => GgufValue::I8(c.read_i8()?),
        ValueType::U16 => GgufValue::U16(c.read_u16()?),
        ValueType::I16 => GgufValue::I16(c.read_i16()?),
        ValueType::U32 => GgufValue::U32(c.read_u32()?),
        ValueType::I32 => GgufValue::I32(c.read_i32()?),
        ValueType::U64 => GgufValue::U64(c.read_u64()?),
        ValueType::I64 => GgufValue::I64(c.read_i64()?),
        ValueType::F32 => GgufValue::F32(c.read_f32()?),
        ValueType::F64 => GgufValue::F64(c.read_f64()?),
        ValueType::Bool => GgufValue::Bool(c.read_bool()?),
        ValueType::String => GgufValue::String(c.read_string()?),
        ValueType::Array => {
            let item_type = ValueType::try_from_u32(c.read_u32()?)?;
            let count = c.read_u64()? as usize;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                items.push(parse_value(c, item_type)?);
            }
            GgufValue::Array(GgufArray { item_type, items })
        }
    })
}
