//! The custom schemes every CEF process must register identically (browser, renderer, GPU,
//! utility): Chromium serializes URLs by scheme registry, so a helper that misses one gets
//! mojo deserialization failures for every `ermine://` URL. Shared by `main.rs` and the
//! macOS helper via `#[path]`.

pub const SCHEMES: [&str; 2] = ["ermine", "qute"];

/// `CEF_SCHEME_OPTION_STANDARD | DISPLAY_ISOLATED | SECURE | CORS_ENABLED | FETCH_ENABLED`.
/// Display isolation (as for `chrome://`) means only pages of the same scheme may frame,
/// link to or navigate to these pages; Ermine itself still opens them (`:open`, the start
/// page). Without it a web page could frame `ermine://bookmarks`, whose links carry the
/// action token, and have the user click them (verified 1.1.2: the frame loaded).
pub fn scheme_options() -> i32 {
    1 | 4 | 8 | 16 | 64
}
