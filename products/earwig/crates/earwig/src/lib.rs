//! The earwig window as a library, so tests can drive the real app shell
//! (`tests/ui_tour.rs`). The binary (`main.rs`) is the CLI around it.

pub mod app;
pub mod detach;
pub mod keys;
pub mod settings;

/// How a setup line should name this earwig binary: `earwig` when that
/// is what `$PATH` finds, else the binary's absolute path (e.g. when it
/// runs from `target/release`).
pub fn earwig_command() -> String {
    let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
    else {
        return "earwig".into();
    };
    let on_path = std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p)
            .find_map(|d| d.join("earwig").canonicalize().ok())
            .is_some_and(|found| found == exe)
    });
    if on_path || exe.file_name().is_none_or(|n| n != "earwig") {
        "earwig".into()
    } else {
        exe.display().to_string()
    }
}
