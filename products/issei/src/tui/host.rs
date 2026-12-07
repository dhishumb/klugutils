//! Build the app: open the workspace, install logging, push the views,
//! run until quit.

use std::os::unix::fs::OpenOptionsExt;

use tracing_subscriber::prelude::*;

use crate::tui::{
    App, EventBus, RunOpts, Theme, TuiLogLayer, UiSender,
    msg::Msg,
    views::{
        LINT, PROJECT_TABS, agent::AgentView, env_grid::EnvGridView, lint::LintView,
        project_detail::ProjectView, run::RunTab, settings::SettingsView, sidebar::ProjectTab,
        store::StoreView, stories::StoryTab, story::StoryView,
    },
    widgets::LogView,
    workspace::{Shared, Workspace},
};

pub fn run_tui() -> anyhow::Result<()> {
    let bus: EventBus<Msg> = EventBus::new();
    let file_layer = file_log_layer();
    tracing_subscriber::registry()
        .with(TuiLogLayer::new(bus.sender()))
        .with(file_layer)
        .init();
    // A panic reaches the file as a stamped ERROR record (the TUI's own
    // hook, installed later, wraps this one and routes the panic to the
    // Logs view as well).
    crate::logs::install_panic_hook();

    let ws = Workspace::open()?.shared();
    let tx = bus.sender();
    {
        let mut w = ws.borrow_mut();
        let root = w.db.root().to_path_buf();
        w.engine = Some(crate::tui::engine::Engine::start(tx.clone(), root)?);
        if let Some(e) = &w.engine {
            e.kludge_roots(w.cfg.work.clone());
        }
        // Once: kludge's agents become the agent settings.
        if let Some(lines) = crate::work::kludge::import_once(&mut w.cfg.work) {
            let saved = w.cfg.save(&w.db);
            match saved {
                Ok(()) => w.notice(format!("from kludge: {}", lines.join("; "))),
                Err(e) => w.error(e.to_string()),
            }
        }
    }
    let mut app = App::new(bus, Theme::default());
    push_tabs(&mut app, &ws, &tx);
    tracing::info!(
        "issei {} — store {}",
        env!("CARGO_PKG_VERSION"),
        ws.borrow().db.root().display()
    );
    // An empty store: open the browser so the first project is a few
    // keys away.
    if ws.borrow().projects.is_empty() {
        app.push_overlay(Box::new(crate::tui::views::browse::BrowseView::new(
            ws.clone(),
            tx.clone(),
        )));
    }
    // A crashed run left `.env` files replaced: offer to put them back.
    // A run whose issei is still going (a headless launch in another
    // terminal, say) is not a crash and is left alone.
    if let Ok(plans) = crate::launch::envwrite::restore_plan(&ws.borrow().db)
        && crate::launch::envwrite::crashed(&plans).next().is_some()
    {
        let open: Vec<_> = crate::launch::envwrite::crashed(&plans).collect();
        let n: usize = open.iter().map(|p| p.run.backups.len()).sum();
        let apps: usize = open.iter().map(|p| p.live.len()).sum();
        let tx2 = tx.clone();
        app.push_overlay(Box::new(crate::tui::widgets::Confirm::new(
            "restore",
            format!("A previous issei run did not finish: {n} .env file(s) are still replaced and {apps} app(s) may still be running. Stop them and restore the originals now?"),
            false,
            tx2,
            |yes| Some(crate::tui::msg::Msg::Confirm(crate::tui::msg::ConfirmId::RestoreBackups, yes)),
        )));
    }
    let result = crate::tui::run(
        app,
        RunOpts {
            title: "issei",
            confirm_quit: false,
            ..RunOpts::default()
        },
    );
    // Stop anything still running and put every `.env` back before exit.
    let (engine, grace) = {
        let mut w = ws.borrow_mut();
        (w.engine.take(), w.cfg.timeouts.term_grace_secs)
    };
    if let Some(e) = engine {
        e.shutdown(std::time::Duration::from_secs(grace + 3));
    }
    drop(ws);
    result
}

/// The nine tabs, in their order (a test builds the same app from it).
pub fn push_tabs(app: &mut App<Msg>, ws: &Shared, tx: &UiSender<Msg>) {
    // Project tabs carry the projects sidebar; the Apps tab is the one
    // that handles project bookkeeping messages (see `views::sidebar`).
    let project_tab = |inner: Box<dyn crate::tui::View<Msg>>, primary: bool| {
        Box::new(ProjectTab::new(ws.clone(), tx.clone(), inner, primary))
    };
    app.push_view(project_tab(
        Box::new(ProjectView::new(ws.clone(), tx.clone())),
        true,
    ));
    app.push_view(project_tab(
        Box::new(EnvGridView::new(ws.clone(), tx.clone())),
        false,
    ));
    app.push_view(project_tab(
        Box::new(RunTab::new(ws.clone(), tx.clone())),
        false,
    ));
    // The stories sidebar around the story and the agent.
    app.push_view(Box::new(StoryTab::new(
        ws.clone(),
        tx.clone(),
        Box::new(StoryView::new(ws.clone(), tx.clone())),
        true,
    )));
    app.push_view(Box::new(StoryTab::new(
        ws.clone(),
        tx.clone(),
        Box::new(AgentView::new(ws.clone(), tx.clone())),
        false,
    )));
    app.push_view(Box::new(LintView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(SettingsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(StoreView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LogView::new("logs")));
    app.set_tab_dividers(&[PROJECT_TABS, LINT]);
}

/// An optional file log under the store (`logs/issei.log`), WARN and
/// above by default, `ISSEI_LOG` overrides. Values are never logged.
fn file_log_layer<S>() -> Option<impl tracing_subscriber::Layer<S>>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    let root = crate::db::store_root().ok()?;
    let dir = root.join("logs");
    crate::db::private_dir(&dir).ok()?;
    // One hour of lines (a day of errors), trimmed now and every five
    // minutes while the TUI runs.
    crate::logs::start_sweeper(dir.clone());
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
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
