//! Builds the in-process interposer (`interpose/earwig_interpose.c`) into
//! a universal (arm64 + x86_64) dylib that `src/inproc` embeds, when the
//! `interpose` feature is on and the target is macOS. Needs the system's
//! clang (Xcode or its command line tools; `EARWIG_CLANG` names another).
//! Without one the build goes on without the interposer and says so in a
//! warning; `capabilities()` then reports it unavailable.
//!
//! `EARWIG_SIGN_IDENTITY` (set by scripts/install.sh from the identity it
//! signs the binary with; `-` is ad hoc) signs the library with `codesign`
//! before it is embedded, so the library a launched program loads carries
//! the same signature as earwig itself. A signature that fails fails the
//! build: the installer then installs nothing. Unset, the library keeps
//! the linker's ad-hoc signature (a plain `cargo build`).

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(earwig_interposer)");
    println!("cargo:rustc-check-cfg=cfg(earwig_interposer_no_clang)");
    println!("cargo:rerun-if-changed=interpose/earwig_interpose.c");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=EARWIG_CLANG");
    println!("cargo:rerun-if-env-changed=EARWIG_SIGN_IDENTITY");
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
        Ok(s) if s.success() => {
            sign(&dylib);
            println!("cargo:rustc-cfg=earwig_interposer");
        }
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

/// Signs the library with `EARWIG_SIGN_IDENTITY`, when set.
fn sign(dylib: &std::path::Path) {
    let Some(id) = std::env::var("EARWIG_SIGN_IDENTITY")
        .ok()
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let ok = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", &id])
        .arg(dylib)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        panic!(
            "codesign --sign {id:?} of the interposer failed; unset EARWIG_SIGN_IDENTITY to keep the linker's ad-hoc signature"
        );
    }
}
