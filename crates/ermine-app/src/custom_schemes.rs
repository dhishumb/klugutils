//! The custom schemes every CEF process must register identically (browser, renderer, GPU,
//! utility): Chromium serializes URLs by scheme registry, so a helper that misses one gets
//! mojo deserialization failures for every `ermine://` URL. Shared by `main.rs` and the
//! macOS helper via `#[path]`.

pub const SCHEMES: [&str; 2] = ["ermine", "qute"];

/// `CEF_SCHEME_OPTION_STANDARD | SECURE | CORS_ENABLED | FETCH_ENABLED`.
pub fn scheme_options() -> i32 {
    1 | 8 | 16 | 64
}
