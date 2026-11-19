//! Manual probe of the macOS platform layer; see `mac.rs` for the
//! commands. Elsewhere it only says so (`tatami-x11` has its own probe).

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    mac::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("probe: the tatami-platform probe is macOS only");
}
