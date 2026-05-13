use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::seq::SliceRandom;
use rand::{Rng, RngCore};

const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
const SYMBOLS: &[u8] = b"!@#$%^&*()-_=+[]{};:,.<>/?";

/// Output format for the generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Mixed-class human-typeable password. Class toggles in Spec apply.
    Password,
    /// Lowercase hex. `length` = number of output chars (must be even,
    /// rounded up). Class toggles ignored.
    Hex,
    /// URL-safe base64 without padding. `length` = output char count.
    Base64Url,
    /// Mixed-case ASCII alphanumerics. Class toggles ignored.
    Alphanumeric,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Password => "password",
            Format::Hex => "hex",
            Format::Base64Url => "base64url",
            Format::Alphanumeric => "alnum",
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            Format::Password => Format::Hex,
            Format::Hex => Format::Base64Url,
            Format::Base64Url => Format::Alphanumeric,
            Format::Alphanumeric => Format::Password,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "password" | "pw" | "pass" => Some(Format::Password),
            "hex" => Some(Format::Hex),
            "base64" | "base64url" | "b64" => Some(Format::Base64Url),
            "alnum" | "alphanumeric" => Some(Format::Alphanumeric),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub format: Format,
    pub length: usize,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            format: Format::Password,
            length: 20,
            lower: true,
            upper: true,
            digits: true,
            symbols: true,
        }
    }
}

pub fn generate(spec: Spec) -> String {
    match spec.format {
        Format::Password => generate_password(spec),
        Format::Hex => generate_hex(spec.length),
        Format::Base64Url => generate_base64url(spec.length),
        Format::Alphanumeric => generate_alnum(spec.length),
    }
}

fn generate_password(spec: Spec) -> String {
    let mut pool: Vec<u8> = Vec::new();
    let mut required: Vec<u8> = Vec::new();
    let mut rng = rand::thread_rng();

    let mut pick = |bytes: &[u8], pool: &mut Vec<u8>, required: &mut Vec<u8>| {
        pool.extend_from_slice(bytes);
        required.push(bytes[rng.gen_range(0..bytes.len())]);
    };

    if spec.lower {
        pick(LOWER, &mut pool, &mut required);
    }
    if spec.upper {
        pick(UPPER, &mut pool, &mut required);
    }
    if spec.digits {
        pick(DIGITS, &mut pool, &mut required);
    }
    if spec.symbols {
        pick(SYMBOLS, &mut pool, &mut required);
    }

    if pool.is_empty() {
        pool.extend_from_slice(LOWER);
    }

    let length = spec.length.max(required.len()).max(1);
    let mut out: Vec<u8> = required;
    while out.len() < length {
        out.push(pool[rng.gen_range(0..pool.len())]);
    }
    out.shuffle(&mut rng);
    String::from_utf8(out).expect("ascii in, utf8 out")
}

fn generate_hex(length: usize) -> String {
    let bytes_needed = length.div_ceil(2).max(1);
    let mut buf = vec![0u8; bytes_needed];
    rand::thread_rng().fill_bytes(&mut buf);
    let mut s = String::with_capacity(bytes_needed * 2);
    for b in &buf {
        s.push_str(&format!("{b:02x}"));
    }
    s.truncate(length.max(1));
    s
}

fn generate_base64url(length: usize) -> String {
    // 4 base64 chars per 3 bytes, no padding for URL_SAFE_NO_PAD.
    let bytes_needed = ((length.max(1) * 3).div_ceil(4)).max(1);
    let mut buf = vec![0u8; bytes_needed];
    rand::thread_rng().fill_bytes(&mut buf);
    let mut s = URL_SAFE_NO_PAD.encode(&buf);
    s.truncate(length.max(1));
    s
}

fn generate_alnum(length: usize) -> String {
    let mut rng = rand::thread_rng();
    let pool: Vec<u8> = LOWER.iter().chain(UPPER).chain(DIGITS).copied().collect();
    let length = length.max(1);
    (0..length)
        .map(|_| pool[rng.gen_range(0..pool.len())] as char)
        .collect()
}

/// Shannon entropy in bits, assuming uniform draws from the relevant pool.
pub fn entropy_bits(spec: Spec) -> f64 {
    let (pool_size, length) = match spec.format {
        Format::Password => {
            let mut p = 0u32;
            if spec.lower {
                p += LOWER.len() as u32;
            }
            if spec.upper {
                p += UPPER.len() as u32;
            }
            if spec.digits {
                p += DIGITS.len() as u32;
            }
            if spec.symbols {
                p += SYMBOLS.len() as u32;
            }
            if p == 0 {
                p = LOWER.len() as u32;
            }
            (p, spec.length)
        }
        Format::Hex => (16, spec.length),
        Format::Base64Url => (64, spec.length),
        Format::Alphanumeric => (62, spec.length),
    };
    (length as f64) * (pool_size as f64).log2()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(format: Format, length: usize) -> Spec {
        Spec {
            format,
            length,
            ..Spec::default()
        }
    }

    #[test]
    fn password_default_length() {
        assert_eq!(generate(Spec::default()).len(), 20);
    }

    #[test]
    fn password_contains_all_classes() {
        let pw = generate(Spec::default());
        assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().any(|c| !c.is_ascii_alphanumeric()));
    }

    #[test]
    fn password_no_classes_falls_back_to_lower() {
        let pw = generate(Spec {
            length: 10,
            lower: false,
            upper: false,
            digits: false,
            symbols: false,
            ..Spec::default()
        });
        assert_eq!(pw.len(), 10);
        assert!(pw.chars().all(|c| c.is_ascii_lowercase()));
    }

    #[test]
    fn hex_length_and_charset() {
        for &len in &[1usize, 8, 32, 64, 65] {
            let s = generate(spec(Format::Hex, len));
            assert_eq!(s.len(), len.max(1), "len={len}");
            assert!(
                s.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
            );
        }
    }

    #[test]
    fn base64url_length_and_charset() {
        for &len in &[1usize, 8, 32, 43] {
            let s = generate(spec(Format::Base64Url, len));
            assert_eq!(s.len(), len.max(1));
            assert!(
                s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            );
        }
    }

    #[test]
    fn alnum_length_and_charset() {
        let s = generate(spec(Format::Alphanumeric, 24));
        assert_eq!(s.len(), 24);
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn entropy_grows_with_pool_and_length() {
        let a = entropy_bits(spec(Format::Hex, 32));
        let b = entropy_bits(spec(Format::Base64Url, 32));
        let c = entropy_bits(spec(Format::Hex, 64));
        assert!(b > a);
        assert!(c > a);
    }
}
