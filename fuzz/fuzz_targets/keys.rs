//! Key strings (`<Ctrl-x>ab`, from config.toml bindings and `:bind`) and raw key events.
//!
//! Invariants: parsing never panics; a parsed sequence prints as a string that parses to
//! the same sequence (three qutebrowser ambiguities aside, below); appending engine events
//! never panics.

#![no_main]

use ermine_core::keyparser::BindingTrie;
use ermine_core::keys::{Key, KeyEvent, KeyInfo, KeySequence, Modifiers, Platform};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The first 8 bytes double as one raw key event (key code, modifiers), as CEF hands
    // them over; the whole input is also tried as a key string.
    if data.len() >= 8 {
        let key = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let mods = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let text = String::from_utf8_lossy(&data[8..]);
        let ev = KeyEvent::new(Key(key), Modifiers(mods), text.as_ref());
        for platform in [Platform::Mac, Platform::Other] {
            if let Ok(seq) = KeySequence::new().append_event(&ev, platform) {
                let _ = seq.to_string();
                let _ = seq.strip_modifiers();
                for k in seq.iter() {
                    let _ = k.text();
                    let _ = KeyEvent::from_info(*k);
                }
            }
        }
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(seq) = KeySequence::parse(s) else {
        return;
    };
    // Printing is not injective for three kinds of key, all kept as qutebrowser has them:
    // bare `<`/`>` (`<less><less>` prints as `<<`, which its grammar reads as a single
    // `<`); Shift on an uncased key other than a US-shifted symbol (`<Shift-1>` prints as
    // `1`; no keypress produces it, `append_event` drops a lone Shift there); a modifier
    // key with its own modifier (`<Alt+Alt>` prints as `<Alt>`; never bound). Every other
    // sequence must survive print and parse.
    let printed = seq.to_string();
    let ambiguous = |k: &KeyInfo| {
        let uncased = char::from_u32(k.key.0).is_some_and(|c| {
            c.to_lowercase().eq(std::iter::once(c)) && c.to_uppercase().eq(std::iter::once(c))
        });
        k.is_modifier_key()
            || k.key == Key::from_char('<')
            || k.key == Key::from_char('>')
            || (k.modifiers == Modifiers::SHIFT && k.key.is_printable() && uncased)
    };
    if !seq.iter().any(ambiguous) {
        let again = KeySequence::parse(&printed)
            .unwrap_or_else(|e| panic!("{s:?} printed as {printed:?}, which fails: {e}"));
        assert_eq!(again, seq, "{s:?} printed as {printed:?}");
    } else {
        let _ = KeySequence::parse(&printed);
    }
    for k in seq.iter() {
        let _ = k.text();
        let _ = k.is_special();
    }
    let mut trie = BindingTrie::new();
    trie.insert(&seq, "nop");
    let _ = trie.matches(&seq);
    let _ = trie.matches(&seq.without_last());
    if seq.len() > 1 {
        let _ = trie.matches(&seq.slice(0..seq.len() / 2));
    }
    let _ = seq.with_mappings(|k| (k == &seq).then_some(&seq));
});
