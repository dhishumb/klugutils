//! Build the app: open the workspace, install logging, push the views,
//! run until quit.

use std::os::unix::fs::OpenOptionsExt;

use tracing_subscriber::prelude::*;

use crate::tui::{
    App, EventBus, RunOpts, Theme, TuiLogLayer,
    app::TabGroup,
    msg::Msg,
    views::{
        AGENT, PROJECT_TABS, STORY, agent::AgentView, debug::DebugView, env_grid::EnvGridView,
        lint::LintView, project_detail::ProjectView, run::RunTab, settings::SettingsView,
        sidebar::ProjectTab, stories::StoryTab, story::StoryView,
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
    {
        let mut w = ws.borrow_mut();
        let root = w.db.root().to_path_buf();
        w.engine = Some(crate::tui::engine::Engine::start(tx.clone(), root)?);
    }
    let mut app = App::new(bus, Theme::default());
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
        Box::new(DebugView::new(ws.clone(), tx.clone())),
        false,
    ));
    app.push_view(project_tab(
        Box::new(RunTab::new(ws.clone(), tx.clone())),
        false,
    ));
    app.push_view(Box::new(LintView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(SettingsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LogView::new("logs")));
    // The work half: the stories sidebar around the story and the agent.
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
    app.set_tab_divider(PROJECT_TABS);
    app.set_groups(
        vec![
            TabGroup {
                name: "env",
                views: (0..PROJECT_TABS).collect(),
            },
            TabGroup {
                name: "work",
                views: vec![STORY, AGENT],
            },
        ],
        (PROJECT_TABS..STORY).collect(),
    );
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
    // kludge on this machine: offer its agent once, then never ask again.
    if !ws.borrow().cfg.work.kludge_checked {
        let path = crate::work::knowledge::kludge_db_path(&ws.borrow().cfg.work.kludge_db);
        match crate::work::kludge::agents(&path) {
            Ok(Some(agents)) if crate::work::kludge::pick(&agents).is_some() => {
                let a = crate::work::kludge::pick(&agents).unwrap().clone();
                let tx2 = tx.clone();
                app.push_overlay(Box::new(crate::tui::widgets::Confirm::new(
                    "kludge found",
                    format!(
                        "kludge's store at {} knows the agent `{}` ({}). Use it as issei's agent command?",
                        path.display(),
                        a.name,
                        a.command.join(" ")
                    ),
                    false,
                    tx2,
                    move |yes| {
                        Some(crate::tui::msg::Msg::Confirm(
                            crate::tui::msg::ConfirmId::KludgeImport {
                                command: a.command.clone(),
                                env: a.env.clone(),
                            },
                            yes,
                        ))
                    },
                )));
            }
            Ok(_) => {
                let mut w = ws.borrow_mut();
                let mut cfg = w.cfg.clone();
                cfg.work.kludge_checked = true;
                if cfg.save(&w.db).is_ok() {
                    w.cfg = cfg;
                }
            }
            Err(e) => tracing::warn!("kludge store: {e}"),
        }
    }
    // A crashed run left `.env` files replaced: offer to put them back.
    if let Ok(open) = ws.borrow().db.runs_open()
        && !open.is_empty()
    {
        let n: usize = open.iter().map(|r| r.backups.len()).sum();
        let tx2 = tx.clone();
        app.push_overlay(Box::new(crate::tui::widgets::Confirm::new(
            "restore",
            format!("A previous issei run did not finish: {n} .env file(s) are still replaced. Restore the originals now?"),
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

/// An optional file log under the store (`logs/issei.log`), WARN and
/// above by default, `ISSEI_LOG` overrides. Values are never logged.
fn file_log_layer<S>() -> Option<impl tracing_subscriber::Layer<S>>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    let root = crate::db::store_root().ok()?;
    let dir = root.join("logs");
    crate::db::private_dir(&dir).ok()?;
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
