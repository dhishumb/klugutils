//! Stand-in apps for tests: `issei fake listen <port>`, `fake exit
//! <code>`, `fake hang`. Hidden from `--help`.

use std::{net::TcpListener, thread, time::Duration};

use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum Fake {
    /// Open a TCP port (after an optional delay) and serve forever.
    Listen {
        port: u16,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Exit with `code` after an optional delay.
    Exit {
        code: i32,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Never exit; with `--ignore-term`, survive SIGTERM.
    Hang {
        #[arg(long)]
        ignore_term: bool,
    },
}

pub fn run(cmd: Fake) -> anyhow::Result<()> {
    match cmd {
        Fake::Listen { port, after } => {
            println!("fake: starting (listen on {port} after {after}ms)");
            thread::sleep(Duration::from_millis(after));
            let l = TcpListener::bind(("127.0.0.1", port))?;
            println!("fake: listening on {port}");
            for conn in l.incoming() {
                drop(conn);
            }
            Ok(())
        }
        Fake::Exit { code, after } => {
            println!("fake: exiting {code} after {after}ms");
            thread::sleep(Duration::from_millis(after));
            eprintln!("fake: bye");
            std::process::exit(code);
        }
        Fake::Hang { ignore_term } => {
            if ignore_term {
                // SAFETY: setting a signal disposition to SIG_IGN.
                unsafe {
                    nix::sys::signal::signal(
                        nix::sys::signal::Signal::SIGTERM,
                        nix::sys::signal::SigHandler::SigIgn,
                    )?;
                }
                println!("fake: ignoring SIGTERM");
            }
            println!("fake: hanging");
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
        }
    }
}
