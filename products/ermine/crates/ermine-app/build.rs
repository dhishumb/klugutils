fn main() {
    // Linux: libcef.so and the CEF resources live next to the executable (`cargo xtask bundle`),
    // so let the dynamic loader find them without LD_LIBRARY_PATH.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
