use clap::Parser;
use yoink_core::Result;
use yoink_desktop::{cli, storage::FilesystemStorage, tui};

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
            let storage = FilesystemStorage::discover()?;
            tui::run(storage)
        }
    }
}
