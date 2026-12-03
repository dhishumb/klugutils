use std::path::{Path, PathBuf};

use klug::{Ctx, Stdin, probe::System};

/// The klugutils checkout: `KLUG_REPO` (the ./klug shim sets it), else the
/// nearest directory up from here with klug.toml and products/.
fn repo() -> Option<PathBuf> {
    if let Some(r) = std::env::var_os("KLUG_REPO") {
        return Some(PathBuf::from(r));
    }
    let mut at = std::env::current_dir().ok()?;
    loop {
        if at.join("klug.toml").is_file() && at.join("products").is_dir() {
            return Some(at);
        }
        if !at.pop() {
            return None;
        }
    }
}

fn main() {
    let argv0 = std::env::args().next().unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The installers' hook (`"$KLUG_GRANT" <path>`) and `klug grant
    // <path>` need no checkout: they only talk to the klug that ran them.
    if let Some(code) = klug::grant::main_client(&argv0, &args) {
        std::process::exit(code);
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("klug: HOME is not set");
        std::process::exit(2);
    };
    let Some(repo) = repo() else {
        eprintln!("klug: not in a klugutils checkout (no klug.toml); run ./klug from the repo");
        std::process::exit(2);
    };
    let klug_home = std::env::var_os("KLUG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home).join(".klugutils"));
    let ctx = Ctx {
        repo,
        home,
        klug_home,
        env: Vec::new(),
        probe: Box::new(System),
        echo: true,
        os: std::env::consts::OS.to_string(),
        isolated: false,
        answers: Box::new(Stdin),
        overrides: Default::default(),
        run: Default::default(),
    };
    let mut out = std::io::stdout();
    let code = klug::run(&args, &ctx, &mut out);
    std::process::exit(code);
}
