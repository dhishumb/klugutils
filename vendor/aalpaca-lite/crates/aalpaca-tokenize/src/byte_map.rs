//! The GPT-2 bytes-to-unicode bijection.
//!
//! Maps each of the 256 byte values to a unique printable Unicode character.
//! Bytes that are already printable (ASCII 33..127 and Latin-1 161..173,
//! 174..256) map to themselves; the remaining 68 bytes get sequential code
//! points starting at U+0100. The result is that any byte string can be
//! losslessly represented as printable text, so the BPE vocabulary doesn't
//! need to deal with raw bytes or unprintable characters.
//!
//! Reference: <https://github.com/openai/gpt-2/blob/master/src/encoder.py>

/// Build the forward map: `byte -> char`.
pub fn byte_encoder() -> [char; 256] {
    // Start with the printable byte ranges.
    let mut bs: Vec<u8> = (33u8..127).chain(161u8..173).chain(174u8..=255).collect();
    let mut cs: Vec<u32> = bs.iter().map(|&b| b as u32).collect();

    // Append every byte not already mapped, with code points starting at 0x100.
    let mut n: u32 = 0;
    for b in 0u8..=255 {
        if !bs.contains(&b) {
            bs.push(b);
            cs.push(0x100 + n);
            n += 1;
        }
    }
    debug_assert_eq!(bs.len(), 256);

    let mut encoder = [' '; 256];
    for (i, &b) in bs.iter().enumerate() {
        encoder[b as usize] =
            char::from_u32(cs[i]).expect("byte_encoder cs entry is a valid code point");
    }
    encoder
}

/// Build the inverse map: `char -> byte`.
pub fn byte_decoder(encoder: &[char; 256]) -> std::collections::HashMap<char, u8> {
    let mut out = std::collections::HashMap::with_capacity(256);
    for (b, &c) in encoder.iter().enumerate() {
        out.insert(c, b as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_letters_map_to_themselves() {
        let enc = byte_encoder();
        assert_eq!(enc[b'a' as usize], 'a');
        assert_eq!(enc[b'Z' as usize], 'Z');
        assert_eq!(enc[b'0' as usize], '0');
    }

    #[test]
    fn space_maps_to_g_with_dot() {
        // Space (0x20) is the first non-printable byte processed, so it gets
        // the first synthetic code point U+0120 ("Ġ").
        let enc = byte_encoder();
        assert_eq!(enc[b' ' as usize], 'Ġ');
    }

    #[test]
    fn all_256_chars_distinct() {
        let enc = byte_encoder();
        let mut seen = std::collections::HashSet::new();
        for &c in enc.iter() {
            assert!(seen.insert(c), "duplicate char in encoder: {c:?}");
        }
    }

    #[test]
    fn decoder_inverts_encoder_for_every_byte() {
        let enc = byte_encoder();
        let dec = byte_decoder(&enc);
        for b in 0u8..=255 {
            assert_eq!(dec.get(&enc[b as usize]), Some(&b));
        }
    }
}
