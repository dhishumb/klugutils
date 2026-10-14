//! Command line surface. No subcommand = the TUI.

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "issei",
    version,
    about = "one env store and launcher for all your projects"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Onboard a project from its path (scan for apps and env samples).
    Add { path: std::path::PathBuf },
}

pub fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => tui_main(),
        Some(Command::Add { path }) => {
            println!("add: {} (not implemented yet)", path.display());
            Ok(())
        }
    }
}

fn tui_main() -> anyhow::Result<()> {
    use crate::tui::{App, EventBus, RunOpts, Theme, TuiLogLayer, widgets::LogView};
    use tracing_subscriber::prelude::*;

    let bus: EventBus<()> = EventBus::new();
    tracing_subscriber::registry()
        .with(TuiLogLayer::new(bus.sender()))
        .init();
    let mut app = App::new(bus, Theme::default());
    app.push_view(Box::new(LogView::new("logs")));
    tracing::info!("issei {} started", env!("CARGO_PKG_VERSION"));
    crate::tui::run(
        app,
        RunOpts {
            title: "issei",
            ..RunOpts::default()
        },
    )
}
