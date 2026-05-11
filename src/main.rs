use clap::Parser;
use yoink::{cli, config::Paths, tui, Result};

fn main() {
    if let Err(e) = real_main() {
        eprintln!("yoink: {e}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let args = cli::Cli::parse();
    match args.command {
        Some(cmd) => cli::run(cmd),
        None => {
            let paths = Paths::discover()?;
            tui::run(paths)
        }
    }
}
