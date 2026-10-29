//! `:bookmark-import`: the Chrome JSON, Netscape HTML and qutebrowser `bookmarks/urls`
//! parsers, every input through all three, then merged into a bookmark list and written.
//!
//! Invariants: nothing panics; an import always yields a `bookmarks.toml` Ermine reads
//! back with the same bookmarks.

#![no_main]

use ermine_core::urlmarks::{self, Bookmarks, Imported};
use libfuzzer_sys::fuzz_target;

fn merge(imported: Imported) {
    let mut b = Bookmarks::default();
    let _ = b
        .import(imported.clone(), "2026-01-01T00:00:00Z")
        .to_string();
    // A second import of the same file adds nothing.
    let before = b.len();
    let _ = b.import(imported, "2026-01-01T00:00:00Z");
    assert_eq!(b.len(), before, "re-import added bookmarks");
    let folders: std::collections::HashSet<&String> = b.folders().iter().collect();
    for m in b.iter() {
        assert!(m.folder.is_empty() || folders.contains(&m.folder));
    }
    let (back, warnings) = Bookmarks::from_toml(&b.to_toml()).expect("imported bookmarks refused");
    assert!(warnings.is_empty(), "imported then warned: {warnings:?}");
    assert_eq!(back.len(), b.len());
    for (x, y) in back.iter().zip(b.iter()) {
        assert_eq!((&x.url, &x.title, &x.folder), (&y.url, &y.title, &y.folder));
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(imported) = urlmarks::parse_chrome(text) {
        merge(imported);
    }
    merge(urlmarks::parse_netscape(text));
    merge(urlmarks::parse_qutebrowser(text));
});
