//! earwig: watch a local app's connections and logs.
//!
//! `earwig` with no command opens the window; the subcommands are the
//! scriptable surface (every one takes `--json`), and `earwig stream` is
//! what other programs (Pluck) read.

mod app;
mod cli;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "earwig",
    version,
    about = "Watch a local app's connections and logs",
    after_help = "With no command, opens the window."
)]
struct Cli {
    /// Machine-readable output: JSON for one-shot commands, newline-delimited
    /// JSON events (schema-versioned) for `stream` and `run`.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Clone, Copy, ValueEnum)]
enum UnifiedLogArg {
    Auto,
    Always,
    Never,
}

#[derive(clap::Args, Clone)]
struct StreamOpts {
    /// Stop after this many seconds (default: until the process exits).
    #[arg(long = "for", value_name = "SECS")]
    duration: Option<f64>,
    /// Do not poll connections.
    #[arg(long)]
    no_connections: bool,
    /// Do not read logs.
    #[arg(long)]
    no_logs: bool,
    /// When to follow the macOS unified log.
    #[arg(long, value_enum, default_value = "auto")]
    unified_log: UnifiedLogArg,
    /// Watch only the process itself, not its children.
    #[arg(long)]
    no_children: bool,
    /// Socket poll interval in milliseconds.
    #[arg(long, default_value_t = 500, value_name = "MS")]
    poll_ms: u64,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the window (the default).
    Gui,
    /// Processes listening on local TCP ports.
    List,
    /// What can be observed on this machine (full or reduced mode).
    Caps,
    /// Follow a running process: connections and logs as events.
    /// Always newline-delimited JSON unless output is a terminal and
    /// `--json` is not given.
    Stream {
        pid: u32,
        #[command(flatten)]
        opts: StreamOpts,
    },
    /// Start a command under earwig, capturing its stdout/stderr as parsed
    /// log lines. Exits with the command's exit code.
    Run {
        #[command(flatten)]
        opts: StreamOpts,
        /// The command and its arguments (after `--`).
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.command {
        None | Some(Cmd::Gui) => app::run(),
        Some(Cmd::List) => cli::list(cli.json),
        Some(Cmd::Caps) => cli::caps(cli.json),
        Some(Cmd::Stream { pid, opts }) => cli::stream(pid, &opts, cli.json),
        Some(Cmd::Run { opts, command }) => cli::run(&command, &opts, cli.json),
    };
    std::process::exit(code);
}
