fn main() {
    println!("cargo:rerun-if-changed=sqlite-vec.c");
    println!("cargo:rerun-if-changed=sqlite-vec.h");
    let mut b = cc::Build::new();
    b.file("sqlite-vec.c")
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
