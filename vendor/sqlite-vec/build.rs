fn main() {
    println!("cargo:rerun-if-changed=sqlite-vec.c");
    println!("cargo:rerun-if-changed=sqlite-vec.h");
    // kludge 7.0: the C file compiles against the `sqlite3.h` /
    // `sqlite3ext.h` of the engine it links into - libsqlite3-sys's
    // bundled SQLCipher amalgamation, whose directory it exports to its
    // direct dependents as `DEP_SQLITE3_INCLUDE` - never a copy of its own.
    let include = std::env::var("DEP_SQLITE3_INCLUDE")
        .expect("libsqlite3-sys exports DEP_SQLITE3_INCLUDE (a bundled build)");
    println!("cargo:rerun-if-env-changed=DEP_SQLITE3_INCLUDE");
    let mut b = cc::Build::new();
    b.include(&include)
        .file("sqlite-vec.c")
        .define("SQLITE_CORE", None)
        // The package does not ship these two optional index types' sources.
        .define("SQLITE_VEC_ENABLE_DISKANN", "0")
        .define("SQLITE_VEC_ENABLE_RESCORE", "0")
        // Upstream C, not ours to lint.
        .warnings(false);
    // NEON is part of every aarch64 CPU: the distance kernels' SIMD path
    // (AVX is not enabled: not every x86_64 CPU has it).
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        b.define("SQLITE_VEC_ENABLE_NEON", None);
    }
    b.compile("sqlite_vec0");
}
