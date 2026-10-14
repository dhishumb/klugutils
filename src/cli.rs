//! Command line surface. No subcommand = the TUI.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::{config::Config, db::Db};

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
    Add {
        path: PathBuf,
        /// Only print what would be stored.
        #[arg(long)]
        dry_run: bool,
    },
    /// List stored projects and their apps.
    List,
    /// Remove a project from the store (the repo is untouched).
    Remove { slug: String },
}

pub fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => tui_main(),
        Some(Command::Add { path, dry_run }) => add(&path, dry_run),
        Some(Command::List) => list(),
        Some(Command::Remove { slug }) => {
            let db = Db::open_default()?;
            if db.delete_project(&slug)? {
                println!("removed {slug}");
            } else {
                anyhow::bail!("no project `{slug}`");
            }
            Ok(())
        }
    }
}

fn add(path: &std::path::Path, dry_run: bool) -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let cfg = Config::load(&db)?;
    let draft = crate::detect::scan(path, &cfg)?;
    println!("{}  ({})", draft.name, draft.root.display());
    for a in &draft.apps {
        println!(
            "  {:<18} {:<7} {:<8} {:<24} port {:<12} run: {}",
            a.app_id,
            a.kind.to_string(),
            a.role.to_string(),
            a.dir.display(),
            match (&a.port_key, a.default_port) {
                (Some(k), Some(p)) => format!("{k}={p}"),
                (Some(k), None) => k.clone(),
                _ => "-".into(),
            },
            a.run.join(" ")
        );
        if let Some(s) = &a.sample {
            println!("  {:<18} sample: {}", "", s.display());
        }
    }
    for n in &draft.notes {
        println!("  note: {n}");
    }
    if dry_run {
        return Ok(());
    }
    let (_, report) = crate::onboard::onboard(&db, draft)?;
    println!(
        "stored as `{}`: {} app(s), {} env value(s) seeded",
        report.slug, report.apps, report.env_rows
    );
    Ok(())
}

fn list() -> anyhow::Result<()> {
    let db = Db::open_default()?;
    let projects = db.list_projects()?;
    if projects.is_empty() {
        println!("no projects yet — `issei add <path>`");
        return Ok(());
    }
    for p in projects {
        println!("{}  ({})", p.slug, p.root.display());
        for a in &p.apps {
            println!(
                "  {:<18} {:<7} {:<8} {}{}",
                a.app_id,
                a.kind.to_string(),
                a.role.to_string(),
                a.dir.display(),
                if a.enabled { "" } else { "  [disabled]" }
            );
        }
    }
    Ok(())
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
