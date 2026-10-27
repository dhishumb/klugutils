//! FFI binding to the statically linked sqlite-vec extension (vendored
//! from sqlite-vec 0.1.10-alpha.4; see `Cargo.toml`).

#[link(name = "sqlite_vec0")]
extern "C" {
    /// The extension's entry point, for `sqlite3_auto_extension`.
    pub fn sqlite3_vec_init();
}
