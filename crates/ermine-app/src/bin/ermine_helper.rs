//! CEF helper process entry point (macOS).
//!
//! The main app bundle contains five helper bundles (`ermine Helper`, `ermine Helper (GPU)`, ...)
//! that all run this executable. It initializes the sandbox, loads the CEF framework from the
//! enclosing app bundle and hands control to CEF for the renderer/GPU/utility process.

use cef::{args::Args, *};

fn main() {
    let args = Args::new();

    #[cfg(all(target_os = "macos", feature = "sandbox"))]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };

    #[cfg(target_os = "macos")]
    let _loader = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), true);
        assert!(loader.load(), "failed to load CEF framework from helper");
        loader
    };

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let code = execute_process(
        Some(args.as_main_args()),
        None::<&mut App>,
        std::ptr::null_mut(),
    );
    std::process::exit(code);
}
