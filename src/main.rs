//! Thin entry point: parse the CLI and dispatch.

fn main() {
    if let Err(e) = issei::cli::main() {
        eprintln!("issei: {e:#}");
        std::process::exit(1);
    }
}
