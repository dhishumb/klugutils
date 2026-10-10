//! vim's increment / decrement (`Ctrl-A` / `Ctrl-X`; kludge binds them
//! to `<leader> =` / `<leader> -`): the number under or after the cursor
//! on the line, as vim's default `nrformats=bin,hex` reads it.
//!
//! - `0x1f` / `0X1F` hex: case kept (the first letter digit decides),
//!   leading zeros kept, wraps as unsigned 64-bit.
//! - `0b101` binary: width kept.
//! - Decimal, with a `-` right before the digits read as the sign (vim's
//!   default; `x-1` plus one is `x0`). Leading zeros keep the width
//!   (`007` -> `008`, no octal).
//! - The cursor ends on the number's last character.

/// The number found on a line: char range and kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Dec,
    Hex,
    Bin,
}

fn is_hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

/// Locate the number at or after `col`: `(start, end, kind)` with `start`
/// the first char of the whole literal (sign or `0x` included), `end`
/// exclusive.
fn locate(line: &[char], col: usize) -> Option<(usize, usize, Kind)> {
    let n = line.len();
    if n == 0 {
        return None;
    }
    let col = col.min(n - 1);
    // A hex / binary literal the cursor sits in (on its `0x`, on a digit).
    let mut s = col;
    while s > 0 && (line[s - 1].is_ascii_alphanumeric()) {
        s -= 1;
    }
    // Scan words from the cursor's word start for the first literal that
    // ends at or after the cursor.
    let mut i = s;
    while i < n {
        let c = line[i];
        if c == '0'
            && i + 2 <= n
            && matches!(line.get(i + 1), Some('x' | 'X'))
            && line.get(i + 2).is_some_and(|c| is_hex(*c))
        {
            let mut e = i + 2;
            while e < n && is_hex(line[e]) {
                e += 1;
            }
            if e > col {
                return Some((i, e, Kind::Hex));
            }
            i = e;
            continue;
        }
        if c == '0'
            && matches!(line.get(i + 1), Some('b' | 'B'))
            && line.get(i + 2).is_some_and(|c| matches!(c, '0' | '1'))
        {
            let mut e = i + 2;
            while e < n && matches!(line[e], '0' | '1') {
                e += 1;
            }
            if e > col {
                return Some((i, e, Kind::Bin));
            }
            i = e;
            continue;
        }
        if c.is_ascii_digit() {
            let mut e = i;
            while e < n && line[e].is_ascii_digit() {
                e += 1;
            }
            if e > col {
                let start = if i > 0 && line[i - 1] == '-' {
                    i - 1
                } else {
                    i
                };
                return Some((start, e, Kind::Dec));
            }
            i = e;
            continue;
        }
        i += 1;
    }
    None
}

/// Add `delta` to the number at or after `col` on `line`. Returns the new
/// line and the cursor column (the number's last char), or `None` when
/// there is no number from the cursor on.
#[must_use]
pub fn increment(line: &[char], col: usize, delta: i64) -> Option<(Vec<char>, usize)> {
    let (start, end, kind) = locate(line, col)?;
    let lit: String = line[start..end].iter().collect();
    let replacement = match kind {
        Kind::Hex => {
            let digits = &lit[2..];
            let v = u64::from_str_radix(digits, 16).ok()?;
            let nv = v.wrapping_add(delta as u64);
            let upper = digits
                .chars()
                .find(|c| c.is_ascii_alphabetic())
                .is_some_and(|c| c.is_ascii_uppercase());
            let body = if upper {
                format!("{nv:0w$X}", w = digits.len())
            } else {
                format!("{nv:0w$x}", w = digits.len())
            };
            format!("{}{body}", &lit[..2])
        }
        Kind::Bin => {
            let digits = &lit[2..];
            let v = u64::from_str_radix(digits, 2).ok()?;
            let nv = v.wrapping_add(delta as u64);
            format!("{}{nv:0w$b}", &lit[..2], w = digits.len())
        }
        Kind::Dec => {
            let neg = lit.starts_with('-');
            let digits = lit.trim_start_matches('-');
            let mag: i128 = digits.parse().ok()?;
            let v: i128 = if neg { -mag } else { mag };
            let nv = v + delta as i128;
            let width = if digits.len() > 1 && digits.starts_with('0') {
                digits.len()
            } else {
                0
            };
            let abs = nv.unsigned_abs();
            let body = format!("{abs:0width$}");
            if nv < 0 { format!("-{body}") } else { body }
        }
    };
    let mut out: Vec<char> = line[..start].to_vec();
    out.extend(replacement.chars());
    let cursor = out.len().saturating_sub(1);
    out.extend_from_slice(&line[end..]);
    Some((out, cursor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inc(s: &str, col: usize, d: i64) -> Option<(String, usize)> {
        let v: Vec<char> = s.chars().collect();
        increment(&v, col, d).map(|(l, c)| (l.into_iter().collect(), c))
    }

    #[test]
    fn decimal_under_and_after_the_cursor() {
        assert_eq!(inc("x = 41;", 0, 1), Some(("x = 42;".into(), 5)));
        assert_eq!(inc("x = 41;", 5, 1), Some(("x = 42;".into(), 5)));
        assert_eq!(inc("x = 9", 4, 1), Some(("x = 10".into(), 5)));
        assert_eq!(inc("abc", 0, 1), None);
        assert_eq!(inc("12 x", 3, 1), None, "nothing after the cursor");
    }

    #[test]
    fn counts_and_negative_numbers() {
        assert_eq!(inc("n = 3", 0, 5), Some(("n = 8".into(), 4)));
        assert_eq!(inc("n = 3", 0, -5), Some(("n = -2".into(), 5)));
        assert_eq!(inc("n = -3", 0, 1), Some(("n = -2".into(), 5)));
        assert_eq!(inc("n = -1", 0, 1), Some(("n = 0".into(), 4)));
        // vim's default: the dash right before the digits is the sign.
        assert_eq!(inc("x-1", 0, 1), Some(("x0".into(), 1)));
    }

    #[test]
    fn leading_zeros_keep_their_width() {
        assert_eq!(inc("v007", 0, 1), Some(("v008".into(), 3)));
        assert_eq!(inc("099", 0, 1), Some(("100".into(), 2)));
        assert_eq!(inc("10", 0, -1), Some(("9".into(), 0)));
    }

    #[test]
    fn hex_keeps_case_and_width() {
        assert_eq!(inc("c = 0x0f;", 0, 1), Some(("c = 0x10;".into(), 7)));
        assert_eq!(inc("c = 0xFF", 6, 1), Some(("c = 0x100".into(), 8)));
        assert_eq!(inc("0x0A", 0, 1), Some(("0x0B".into(), 3)));
        assert_eq!(inc("0x00", 0, -1), Some(("0xffffffffffffffff".into(), 17)));
    }

    #[test]
    fn binary_keeps_width() {
        assert_eq!(inc("m = 0b0011", 0, 1), Some(("m = 0b0100".into(), 9)));
        assert_eq!(inc("0b1", 0, 1), Some(("0b10".into(), 3)));
    }

    #[test]
    fn word_boundaries_as_vim() {
        // A number inside a word is still found (vim's Ctrl-A on `abc12`).
        assert_eq!(inc("abc12", 0, 1), Some(("abc13".into(), 4)));
        // The cursor past the first number: the next one.
        assert_eq!(inc("1 and 2", 2, 1), Some(("1 and 3".into(), 6)));
        // On the `x` of a hex literal.
        assert_eq!(inc("0x9", 1, 1), Some(("0xa".into(), 2)));
    }
}
