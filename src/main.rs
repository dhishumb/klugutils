//! Thin entry point: parse the CLI and dispatch.

fn main() {
    // Everything issei creates is the user's alone: env files, the
    // store, logs, a plan file, before any explicit mode is set.
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    if let Err(e) = issei::cli::main() {
        eprintln!("issei: {e:#}");
        std::process::exit(1);
    }
}
