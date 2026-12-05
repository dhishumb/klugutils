use clap::Parser;
use yoink_core::Result;
use yoink_desktop::{cli, storage::Layout, tui};

fn main() {
    // Anything yoink creates without an explicit mode is the user's alone
    // (SQLite's -wal / -shm follow the database's 0600 regardless).
    #[cfg(unix)]
    // SAFETY: umask only sets this process's file-creation mask.
    unsafe {
        libc::umask(0o077);
    }
    let args = cli::Cli::parse();
    // A vault never moved to ~/.klugutils/data/yoink: say where it is,
    // once, and carry on with the new folder (nothing is moved here).
    if let Some(line) = yoink_desktop::storage::unmigrated_line() {
        eprintln!("{line}");
    }
    let code = match real_main(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("yoink: {e}");
            e.exit_code()
        }
    };
    std::process::exit(code);
}

fn real_main(args: cli::Cli) -> Result<()> {
    match args.command {
        Some(cmd) => cli::run(cmd, args.password_stdin),
        None => tui::run(Layout::discover()?),
    }
}
