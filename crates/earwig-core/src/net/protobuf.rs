//! Protobuf wire-format decoding without a schema.
//!
//! Field numbers and wire types are certain; what a value *is* is a
//! guess: a length-delimited field is shown as a string when it is
//! printable UTF-8, as a nested message when its bytes parse as one, and
//! as bytes otherwise (packed repeated numbers show up as bytes or as an
//! odd-looking message). Varints are shown unsigned (with the signed
//! reading when they are negative 64-bit values; `sint` zigzag values are
//! not recognisable without the schema), fixed-width values as integers
//! with their floating-point reading.
//!
//! Bounded: nesting depth, fields per decode and rendered string length.
//! Anything that is not a well-formed message is an error, never a panic.

use crate::model::{ProtoField, WireType};

/// Deepest nesting decoded; deeper messages are shown as bytes.
pub const MAX_DEPTH: usize = 8;
/// Fields decoded per message tree; the rest are left out (the decode
/// says so).
pub const MAX_FIELDS: usize = 256;
/// Characters of a string value shown.
const MAX_TEXT: usize = 200;
/// Bytes of a bytes value shown in hex.
const MAX_HEX: usize = 32;

/// A decode result: the fields, and whether some were left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub fields: Vec<ProtoField>,
    /// More than [`MAX_FIELDS`] fields: the rest are not shown.
    pub truncated: bool,
}

/// Decode `b` as a protobuf message. `Err` explains why it is not one.
pub fn decode(b: &[u8]) -> Result<Decoded, String> {
    let mut budget = MAX_FIELDS;
    let mut truncated = false;
    let fields = message(b, 0, &mut budget, &mut truncated)?;
    Ok(Decoded { fields, truncated })
}

fn varint(b: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    for i in 0..10 {
        let byte = *b.get(*pos)?;
        *pos += 1;
        v |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Bytes as lower-case hex, at most `max` of them, `…` after.
pub fn hex(b: &[u8], max: usize) -> String {
    let mut s: String = b.iter().take(max).map(|x| format!("{x:02x}")).collect();
    if b.len() > max {
        s.push('…');
    }
    s
}

fn printable_text(b: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(b).ok()?;
    let ok = s
        .chars()
        .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t');
    ok.then_some(s)
}

fn quoted(s: &str) -> String {
    let mut out: String = s.chars().take(MAX_TEXT).collect();
    if s.chars().count() > MAX_TEXT {
        out.push('…');
    }
    format!("{out:?}")
}

fn message(
    b: &[u8],
    depth: usize,
    budget: &mut usize,
    truncated: &mut bool,
) -> Result<Vec<ProtoField>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        let key = varint(b, &mut pos).ok_or("bad field key")?;
        let number = key >> 3;
        if number == 0 || number > (1 << 29) - 1 {
            return Err(format!("bad field number {number}"));
        }
        let (wire, value, nested) = match key & 7 {
            0 => {
                let v = varint(b, &mut pos).ok_or("truncated varint")?;
                // Negative int32/int64 values are 10-byte varints.
                let text = if v >= 1 << 63 {
                    format!("{v} (int64 {})", v as i64)
                } else {
                    v.to_string()
                };
                (WireType::Varint, text, Vec::new())
            }
            1 => {
                let raw = b.get(pos..pos + 8).ok_or("truncated i64")?;
                pos += 8;
                let mut a = [0u8; 8];
                a.copy_from_slice(raw);
                let u = u64::from_le_bytes(a);
                let f = f64::from_le_bytes(a);
                let text = if f.is_finite() && f != 0.0 && f.abs() > 1e-9 && f.abs() < 1e15 {
                    format!("{u} (double {f})")
                } else {
                    u.to_string()
                };
                (WireType::I64, text, Vec::new())
            }
            2 => {
                let len = varint(b, &mut pos).ok_or("truncated length")?;
                let len = usize::try_from(len).map_err(|_| "length too large")?;
                let end = pos.checked_add(len).ok_or("length too large")?;
                let raw = b
                    .get(pos..end)
                    .ok_or("length past the end of the message")?;
                pos = end;
                len_value(raw, depth, budget, truncated)
            }
            5 => {
                let raw = b.get(pos..pos + 4).ok_or("truncated i32")?;
                pos += 4;
                let mut a = [0u8; 4];
                a.copy_from_slice(raw);
                let u = u32::from_le_bytes(a);
                let f = f32::from_le_bytes(a);
                let text = if f.is_finite() && f != 0.0 && f.abs() > 1e-6 && f.abs() < 1e9 {
                    format!("{u} (float {f})")
                } else {
                    u.to_string()
                };
                (WireType::I32, text, Vec::new())
            }
            w => return Err(format!("wire type {w} (groups are not decoded)")),
        };
        if *budget == 0 {
            *truncated = true;
            continue;
        }
        *budget -= 1;
        out.push(ProtoField {
            number,
            wire,
            value,
            fields: nested,
        });
    }
    Ok(out)
}

fn len_value(
    raw: &[u8],
    depth: usize,
    budget: &mut usize,
    truncated: &mut bool,
) -> (WireType, String, Vec<ProtoField>) {
    if raw.is_empty() {
        return (WireType::Len, "\"\"".into(), Vec::new());
    }
    if let Some(s) = printable_text(raw) {
        return (WireType::Len, quoted(s), Vec::new());
    }
    if depth + 1 < MAX_DEPTH {
        // Try it as a message on a scratch budget so a failed attempt
        // costs nothing.
        let mut b = *budget;
        let mut t = false;
        if let Ok(fields) = message(raw, depth + 1, &mut b, &mut t)
            && !fields.is_empty()
        {
            *budget = b;
            *truncated |= t;
            return (WireType::Len, "message".into(), fields);
        }
    }
    (
        WireType::Len,
        format!("bytes[{}] {}", raw.len(), hex(raw, MAX_HEX)),
        Vec::new(),
    )
}

/// Render decoded fields as indented text: `1: 150`, `2 {` ... `}`.
pub fn render(fields: &[ProtoField], indent: usize, out: &mut String) {
    for f in fields {
        out.push_str(&"  ".repeat(indent));
        if f.fields.is_empty() {
            out.push_str(&format!("{}: {}\n", f.number, f.value));
        } else {
            out.push_str(&format!("{} {{\n", f.number));
            render(&f.fields, indent + 1, out);
            out.push_str(&"  ".repeat(indent));
            out.push_str("}\n");
        }
    }
}

#[cfg(test)]
pub(crate) mod encode {
    //! Building protobuf messages for tests.

    pub(crate) fn varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    pub(crate) fn uint(out: &mut Vec<u8>, field: u64, v: u64) {
        varint(out, field << 3);
        varint(out, v);
    }

    pub(crate) fn bytes(out: &mut Vec<u8>, field: u64, b: &[u8]) {
        varint(out, (field << 3) | 2);
        varint(out, b.len() as u64);
        out.extend_from_slice(b);
    }
}

#[cfg(test)]
mod tests {
    use super::encode::*;
    use super::*;

    #[test]
    fn decodes_scalars_strings_and_nested_messages() {
        // message Hello { string name = 1; int32 n = 2; Inner inner = 3;
        //   double d = 4; float f = 5; int64 s = 6; bytes raw = 7; }
        let mut inner = Vec::new();
        bytes(&mut inner, 1, b"nested");
        uint(&mut inner, 2, 7);
        let mut m = Vec::new();
        bytes(&mut m, 1, b"world");
        uint(&mut m, 2, 150);
        bytes(&mut m, 3, &inner);
        m.push((4 << 3) | 1);
        m.extend_from_slice(&1.5f64.to_le_bytes());
        m.push((5 << 3) | 5);
        m.extend_from_slice(&2.25f32.to_le_bytes());
        uint(&mut m, 6, u64::MAX - 1); // int64 -2
        bytes(&mut m, 7, &[0xff, 0x00, 0x01]);
        let d = decode(&m).unwrap();
        assert!(!d.truncated);
        let f = &d.fields;
        assert_eq!(
            (f[0].number, f[0].wire, f[0].value.as_str()),
            (1, WireType::Len, "\"world\"")
        );
        assert_eq!(f[1].value, "150");
        assert_eq!(f[2].value, "message");
        assert_eq!(f[2].fields[0].value, "\"nested\"");
        assert_eq!(f[2].fields[1].value, "7");
        assert_eq!(
            f[3].value,
            format!("{} (double 1.5)", u64::from_le_bytes(1.5f64.to_le_bytes()))
        );
        assert!(f[4].value.ends_with("(float 2.25)"), "{}", f[4].value);
        assert_eq!(f[5].value, format!("{} (int64 -2)", u64::MAX - 1));
        assert_eq!(f[6].value, "bytes[3] ff0001");
        let mut text = String::new();
        render(&d.fields, 0, &mut text);
        assert!(text.contains("3 {\n  1: \"nested\"\n  2: 7\n}\n"), "{text}");
        assert!(decode(&[]).unwrap().fields.is_empty());
    }

    #[test]
    fn garbage_is_an_error_never_a_panic() {
        let samples: Vec<Vec<u8>> = vec![
            vec![0x00], // field 0
            vec![0x0b], // group start
            vec![0x08], // missing varint
            vec![
                0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
            ],
            vec![0x0a, 0x05, b'a'], // length past the end
            vec![
                0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
            ],
            vec![0x09, 1, 2, 3], // short i64
            vec![0x0d, 1],       // short i32
            b"GET / HTTP/1.1\r\n".to_vec(),
        ];
        for s in &samples {
            assert!(decode(s).is_err(), "{s:?}");
            for n in 0..s.len() {
                let _ = decode(&s[..n]);
            }
        }
        for seed in 0u32..2000 {
            let b: Vec<u8> = (0..64u32)
                .map(|i| (seed.wrapping_mul(2654435761).wrapping_add(i * 40503) >> 13) as u8)
                .collect();
            let _ = decode(&b);
        }
        // Deep nesting stops at the bound; many fields are cut at the bound.
        let mut m = Vec::new();
        uint(&mut m, 1, 1);
        for _ in 0..40 {
            let mut outer = Vec::new();
            bytes(&mut outer, 1, &m);
            m = outer;
        }
        assert!(decode(&m).is_ok());
        let mut many = Vec::new();
        for i in 0..(MAX_FIELDS as u64 + 50) {
            uint(&mut many, 1, i);
        }
        let d = decode(&many).unwrap();
        assert_eq!(d.fields.len(), MAX_FIELDS);
        assert!(d.truncated);
    }
}
