//! Tracking parameters taken out of a navigation's URL (`content.tracking_params`).
//!
//! Input: the URL on the first line, the parameter list on the next lines (one per line).
//! Invariants: nothing panics; a stripped URL is shorter, keeps its scheme and fragment,
//! and stripping it again takes nothing more out.

#![no_main]

use ermine_core::urlclean::strip_params;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut lines = text.split('\n');
    let url = lines.next().unwrap_or("");
    let params: Vec<String> = lines.map(str::to_string).collect();
    let Some((clean, removed)) = strip_params(url, &params) else {
        return;
    };
    assert!(!removed.is_empty());
    assert!(clean.len() < url.len());
    let frag = |u: &str| u.find('#').map(|i| u[i..].to_string());
    assert_eq!(frag(&clean), frag(url));
    assert!(clean[..5].eq_ignore_ascii_case(&url[..5]));
    assert_eq!(strip_params(&clean, &params), None, "{url} -> {clean}");
});
