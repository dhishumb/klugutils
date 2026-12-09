//! Build the app: open the workspace, install logging, push the views,
//! run until quit.

use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

use tracing_subscriber::prelude::*;

use crate::config::Layout;
use crate::tui::{
    App, EventBus, RunOpts, Theme, TuiLogLayer, UiSender,
    msg::Msg,
    views::{
        LINT, PROJECT_TABS, agent::AgentView, env_grid::EnvGridView, lint::LintView,
        profiles::ProfilesView, project_detail::ProjectView, projects::ProjectsView, run::RunTab,
        running::RunningView, settings::SettingsView, sidebar::ProjectTab, store::StoreView,
        stories::StoryTab, story::StoryView,
    },
    widgets::LogView,
    workspace::{Shared, Workspace},
};

/// The layout a start opens: the flag's (`--projects` / `--classic`),
/// else the *layout* setting's (classic unless it says projects).
pub fn layout_for(flag: Option<Layout>, cfg: &crate::config::Config) -> Layout {
    flag.unwrap_or_else(|| cfg.layout_value())
}

/// Push the tabs of `layout` (a test builds the same app from it).
pub fn push_layout(app: &mut App<Msg>, ws: &Shared, tx: &UiSender<Msg>, layout: Layout) {
    match layout {
        Layout::Classic => push_tabs(app, ws, tx),
        Layout::Projects => push_project_tabs(app, ws, tx),
    }
}

/// The signal that asked the TUI to stop (SIGHUP: the terminal went
/// away; SIGTERM: a kill), 0 for none. The handler only stores it, the
/// one thing a handler may safely do; the loop reads it (at most a tick
/// later, or at once when the signal interrupts its wait) and returns,
/// and [`run_tui`] tears down as a quit does.
static STOP_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_stop_signal(sig: nix::libc::c_int) {
    STOP_SIGNAL.store(sig, Ordering::SeqCst);
}

/// Set once the controlling terminal hung up with no signal to say so
/// (a pty whose master closed without a SIGHUP: a multiplexer's pane
/// gone, a CLOCAL line). Without this check the input reader sees EOF
/// forever and the loop spins with every app still running.
static TTY_GONE: AtomicBool = AtomicBool::new(false);

/// Whether stdin (the keys) and stdout (the screen) were terminals when
/// the TUI started: only then is a hang-up on one the terminal's loss.
static STDIN_WATCHED: AtomicBool = AtomicBool::new(false);
static STDOUT_WATCHED: AtomicBool = AtomicBool::new(false);

fn stop_requested() -> bool {
    if STOP_SIGNAL.load(Ordering::SeqCst) != 0 || TTY_GONE.load(Ordering::SeqCst) {
        return true;
    }
    let watched = |w: &AtomicBool| w.load(Ordering::Relaxed);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    if (watched(&STDIN_WATCHED) && hung_up(std::os::fd::AsFd::as_fd(&stdin)))
        || (watched(&STDOUT_WATCHED) && hung_up(std::os::fd::AsFd::as_fd(&stdout)))
    {
        TTY_GONE.store(true, Ordering::SeqCst);
        return true;
    }
    false
}

/// The terminal on `fd` hung up or failed (`poll`, no wait, nothing
/// read). Readiness is asked for (`POLLIN`, and `POLLOUT` for a screen
/// opened write-only): macOS reports nothing at all for a pty whose
/// master closed when no event is asked, only `POLLIN | POLLHUP` when
/// `POLLIN` is, and with no controlling terminal no SIGHUP says so
/// either. Readable input is not a hang-up; a hang-up or an error is,
/// and `POLLNVAL` only when the descriptor is really gone
/// ([`crate::cli::closed_by`], as for a headless launch's stdout).
fn hung_up(fd: std::os::fd::BorrowedFd<'_>) -> bool {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let mut fds = [PollFd::new(fd, PollFlags::POLLIN | PollFlags::POLLOUT)];
    let revents = match poll(&mut fds, PollTimeout::ZERO) {
        Ok(n) if n > 0 => fds[0].revents(),
        _ => None,
    };
    crate::cli::closed_by(revents, || nix::sys::stat::fstat(fd).is_ok())
}

/// SIGHUP and SIGTERM set [`STOP_SIGNAL`] instead of ending the process
/// with every app still running and every `.env` still replaced. No
/// `SA_RESTART`: a blocked wait returns at once. A second signal during
/// the teardown changes nothing (the teardown is already going).
fn install_stop_signals() {
    use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
    use std::io::IsTerminal;
    STDIN_WATCHED.store(std::io::stdin().is_terminal(), Ordering::Relaxed);
    STDOUT_WATCHED.store(std::io::stdout().is_terminal(), Ordering::Relaxed);
    let act = SigAction::new(
        SigHandler::Handler(on_stop_signal),
        SaFlags::empty(),
        SigSet::empty(),
    );
    for sig in [Signal::SIGHUP, Signal::SIGTERM] {
        // SAFETY: the handler only stores into an atomic.
        if let Err(e) = unsafe { sigaction(sig, &act) } {
            tracing::warn!("{sig}: no handler ({e}); it would end issei without a teardown");
        }
    }
}

/// Who tears down: nobody yet, the UI thread (its loop came back), the
/// watcher (it did not, in time).
static TEARDOWN: AtomicU8 = AtomicU8::new(0);
const BY_UI: u8 = 1;
const BY_WATCHER: u8 = 2;

fn claim_teardown(who: u8) -> bool {
    TEARDOWN
        .compare_exchange(0, who, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

fn stop_reason() -> Option<&'static str> {
    match STOP_SIGNAL.load(Ordering::SeqCst) {
        nix::libc::SIGHUP => Some("SIGHUP (the terminal went away)"),
        nix::libc::SIGTERM => Some("SIGTERM"),
        _ if TTY_GONE.load(Ordering::SeqCst) => Some("the terminal hung up"),
        _ => None,
    }
}

/// How long the UI thread has, after a stop, to come back and tear down
/// itself (its loop looks at least once a tick, 250 ms).
const UI_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);

/// A thread that, once a stop is asked ([`stop_requested`]) and the UI
/// thread has not started the teardown within [`UI_GRACE`], does it:
/// the supervisor stops every app (the same grace as `x` and the CLI)
/// and puts every `.env` back, journalled as any stop is; the terminal
/// is handed back where there still is one; the process exits 0. The UI
/// thread is left where it is (stuck in a read, or an editor).
fn spawn_stop_watcher(sup: crate::launch::Supervisor, rt: tokio::runtime::Handle, grace_secs: u64) {
    let spawned = std::thread::Builder::new()
        .name("issei-stop-watch".into())
        .spawn(move || {
            let mut since: Option<std::time::Instant> = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if TEARDOWN.load(Ordering::SeqCst) != 0 {
                    return;
                }
                if !stop_requested() {
                    continue;
                }
                let at = *since.get_or_insert_with(std::time::Instant::now);
                if at.elapsed() < UI_GRACE || !claim_teardown(BY_WATCHER) {
                    continue;
                }
                tracing::warn!(
                    "{}: the screen did not answer; stopping every app and putting every .env back",
                    stop_reason().unwrap_or("stop")
                );
                let ack = sup.shutdown();
                let wait = std::time::Duration::from_secs(grace_secs + 3);
                let _ = rt.block_on(async { tokio::time::timeout(wait, ack).await });
                let _ = crossterm::execute!(
                    std::io::stdout(),
                    crossterm::event::DisableBracketedPaste,
                    crossterm::terminal::LeaveAlternateScreen
                );
                let _ = crossterm::terminal::disable_raw_mode();
                std::process::exit(0);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("no stop watcher ({e}): a stuck screen would not tear down on a signal");
    }
}

/// Run `ui`, then `teardown`, whatever `ui` did: returned, failed (the
/// terminal gone mid-draw or mid-read), or panicked; a panic goes on
/// after the teardown.
pub fn run_then_teardown<T>(ui: impl FnOnce() -> T, teardown: impl FnOnce()) -> T {
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ui));
    teardown();
    match out {
        Ok(v) => v,
        Err(p) => std::panic::resume_unwind(p),
    }
}

pub fn run_tui(flag: Option<Layout>) -> anyhow::Result<()> {
    install_stop_signals();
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
        // Editor files a crash left (they may hold secrets in plain
        // text): gone before anything else; never stops the start.
        crate::tui::views::store_env::sweep_stale(&root);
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
    let layout = layout_for(flag, &ws.borrow().cfg);
    push_layout(&mut app, &ws, &tx, layout);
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
    // The UI thread may not come back to see a stop (crossterm's reader
    // spins forever on a terminal that hung up; an editor `E` runs in the
    // foreground): a watcher does the teardown then.
    if let Some(e) = &ws.borrow().engine {
        let (sup, rt) = e.teardown_handle();
        let grace = ws.borrow().cfg.timeouts.term_grace_secs;
        spawn_stop_watcher(sup, rt, grace);
    }
    // Stop anything still running and put every `.env` back before exit,
    // on every way out: `q`, SIGHUP / SIGTERM, the terminal lost (the
    // loop's draw or read fails), a panic on the UI thread.
    let teardown = || {
        if !claim_teardown(BY_UI) {
            // The watcher has it and ends the process when done.
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        if let Some(why) = stop_reason() {
            tracing::warn!("{why}: stopping every app and putting every .env back");
        }
        let (engine, grace) = match ws.try_borrow_mut() {
            Ok(mut w) => (w.engine.take(), w.cfg.timeouts.term_grace_secs),
            Err(_) => (None, 0),
        };
        if let Some(e) = engine {
            e.shutdown(std::time::Duration::from_secs(grace + 3));
        }
    };
    let result = run_then_teardown(
        || {
            crate::tui::run(
                app,
                RunOpts {
                    title: "issei",
                    confirm_quit: false,
                    stop: Some(stop_requested),
                    ..RunOpts::default()
                },
            )
        },
        teardown,
    );
    drop(ws);
    // Ended by a signal: the work is done; the loop's own error (a dead
    // terminal's EIO) is not news.
    if stop_requested() {
        return Ok(());
    }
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

/// The project-first layout's nine tabs: projects, profiles, running,
/// then the story, agent, lint, settings, store and logs tabs exactly as
/// the classic layout has them (the same views, at the same digits).
/// Every engine job, message and view it uses is the classic one's;
/// only the first three screens are its own.
pub fn push_project_tabs(app: &mut App<Msg>, ws: &Shared, tx: &UiSender<Msg>) {
    app.push_view(Box::new(ProjectsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(ProfilesView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(RunningView::new(ws.clone(), tx.clone())));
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
    // Lint's Enter goes to the env cell: here the project page's env.
    app.push_view(Box::new(
        LintView::new(ws.clone(), tx.clone()).env_tab(crate::tui::views::PROJECTS),
    ));
    app.push_view(Box::new(SettingsView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(StoreView::new(ws.clone(), tx.clone())));
    app.push_view(Box::new(LogView::new("logs")));
    app.set_tab_dividers(&[crate::tui::views::STORY, LINT]);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A panic on the UI thread still tears down, then goes on as the
    /// panic it was; a return and an error tear down once too.
    #[test]
    fn the_teardown_runs_after_a_return_an_error_and_a_panic() {
        let ran = std::cell::Cell::new(0);
        assert_eq!(run_then_teardown(|| 7, || ran.set(ran.get() + 1)), 7);
        let err: anyhow::Result<()> = run_then_teardown(
            || Err(anyhow::anyhow!("tty gone")),
            || ran.set(ran.get() + 1),
        );
        assert!(err.is_err());
        assert_eq!(ran.get(), 2);
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_then_teardown(|| -> u8 { panic!("ui thread") }, || ran.set(ran.get() + 1))
        }));
        std::panic::set_hook(hook);
        assert_eq!(ran.get(), 3);
        let p = out.expect_err("the panic goes on");
        assert_eq!(p.downcast_ref::<&str>(), Some(&"ui thread"));
    }

    /// A pty that is nobody's controlling terminal: live, live with
    /// input waiting (not a hang-up, and the input is still there after),
    /// then its master closed (a hang-up, which macOS reports only when
    /// input is asked for).
    #[test]
    fn a_pty_slave_is_hung_up_only_once_its_master_closed() {
        use std::os::fd::AsFd;
        let pty = nix::pty::openpty(None, None).unwrap();
        let slave = pty.slave.as_fd();
        assert!(!hung_up(slave), "a live terminal");
        // Raw, so one byte is readable at once (no line to wait for).
        let mut t = nix::sys::termios::tcgetattr(slave).unwrap();
        nix::sys::termios::cfmakeraw(&mut t);
        nix::sys::termios::tcsetattr(slave, nix::sys::termios::SetArg::TCSANOW, &t).unwrap();
        nix::unistd::write(&pty.master, b"k").unwrap();
        let readable = || {
            let mut fds = [nix::poll::PollFd::new(slave, nix::poll::PollFlags::POLLIN)];
            nix::poll::poll(&mut fds, nix::poll::PollTimeout::from(1000u16)).unwrap() > 0
        };
        assert!(readable(), "the key is waiting");
        assert!(!hung_up(slave), "input waiting is not a hang-up");
        assert!(readable(), "and it was not consumed");
        let mut buf = [0u8; 4];
        assert_eq!(nix::unistd::read(slave, &mut buf).unwrap(), 1);
        drop(pty.master);
        assert!(hung_up(slave), "the master closed");
    }
}
