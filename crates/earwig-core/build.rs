//! Builds the in-process interposer (`interpose/earwig_interpose.c`) into
//! a universal (arm64 + x86_64) dylib that `src/inproc` embeds, when the
//! `interpose` feature is on and the target is macOS. Needs the system's
//! clang (Xcode or its command line tools; `EARWIG_CLANG` names another).
//! Without one the build goes on without the interposer and says so in a
//! warning; `capabilities()` then reports it unavailable.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(earwig_interposer)");
    println!("cargo:rustc-check-cfg=cfg(earwig_interposer_no_clang)");
    println!("cargo:rerun-if-changed=interpose/earwig_interpose.c");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=EARWIG_CLANG");
    let feature = std::env::var_os("CARGO_FEATURE_INTERPOSE").is_some();
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if !feature || !macos {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let dylib = out.join("libearwig_interpose.dylib");
    let src = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("interpose/earwig_interpose.c");
    let clang = std::env::var("EARWIG_CLANG").unwrap_or_else(|_| "clang".into());
    let status = Command::new(&clang)
        .args([
            "-dynamiclib",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-fvisibility=hidden",
            "-mmacosx-version-min=11.0",
            "-arch",
            "arm64",
            "-arch",
            "x86_64",
            "-install_name",
            "@rpath/libearwig_interpose.dylib",
            "-o",
        ])
        .arg(&dylib)
        .arg(&src)
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-cfg=earwig_interposer"),
        Ok(s) => panic!(
            "building the interposer with {clang} failed ({s}); install Xcode's command line tools, \
             or build without the `interpose` feature"
        ),
        // No compiler: build without the interposer, say so, and let
        // `capabilities()` report it unavailable at run time.
        Err(e) => {
            println!("cargo:rustc-cfg=earwig_interposer_no_clang");
            println!(
                "cargo:warning=earwig-core: cannot run {clang} ({e}), so this build has no in-process \
                 interposer (requests of launched programs need capture, the tap or the proxy). \
                 Install Xcode's command line tools (xcode-select --install) or set EARWIG_CLANG."
            );
        }
    }
}
