//! URL match patterns (`*://*.example.com/*`, from `[[pattern]]` and settings such as
//! `auth.cookies.persist_session`), and matching them.
//!
//! Input: the pattern on the first line, an optional URL on the second.
//! Invariants: nothing panics; a pattern prints as text that parses to the same pattern.

#![no_main]

use ermine_core::urlmatch::UrlPattern;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let (pattern, url) = text.split_once('\n').unwrap_or((text, ""));
    let Ok(p) = UrlPattern::parse(pattern) else {
        return;
    };
    let again = UrlPattern::parse(&p.to_string()).expect("a printed pattern must parse");
    assert_eq!(again, p);
    for u in [
        url,
        pattern,
        "https://sub.example.com:8080/path/x?q#f",
        "file:///tmp/x",
        "http://[::1]:80/",
    ] {
        assert_eq!(p.matches_str(u), again.matches_str(u));
    }
});
