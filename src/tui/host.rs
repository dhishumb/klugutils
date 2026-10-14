//! Build the app: open the workspace, install logging, push the views,
//! run until quit.

use tracing_subscriber::prelude::*;

use crate::tui::{
    App, EventBus, RunOpts, Theme, TuiLogLayer,
    msg::Msg,
    views::{
        dashboard::DashboardView, env_grid::EnvGridView, launch::LaunchView, lint::LintView,
        project_detail::ProjectView, projects::ProjectsView, settings::SettingsView,
    },
    widgets::LogView,
    workspace::Workspace,
};

pub fn run_tui() -> anyhow::Result<()> {
    let bus: EventBus<Msg> = EventBus::new();
    let file_layer = file_log_layer();
    tracing_subscriber::registry()
        .with(TuiLogLayer::new(bus.sender()))
        .with(file_layer)
        .init();

    let ws = Workspace::open()?.shared();
    let tx = bus.sender();
    let mut app = App::new(bus, Theme::default());
    app.push_view(Box::new(ProjectsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(ProjectView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(EnvGridView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LaunchView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(DashboardView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LintView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(SettingsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LogView::new("logs")));
    tracing::info!(
        "issei {} — store {}",
        env!("CARGO_PKG_VERSION"),
        ws.borrow().db.root().display()
    );
    let result = crate::tui::run(
        app,
        RunOpts {
            title: "issei",
            confirm_quit: false,
            ..RunOpts::default()
        },
    );
    drop(ws);
    result
}

/// An optional file log under the store (`logs/issei.log`), WARN and
/// above by default, `ISSEI_LOG` overrides. Values are never logged.
fn file_log_layer<S>() -> Option<impl tracing_subscriber::Layer<S>>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    let root = crate::db::store_root().ok()?;
    let dir = root.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("issei.log"))
        .ok()?;
    let filter = tracing_subscriber::EnvFilter::try_from_env("ISSEI_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    Some(
        tracing_subscriber::fmt::layer()
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false)
            .with_filter(filter),
    )
}
