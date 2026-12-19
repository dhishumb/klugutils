//! `tatamid`: the daemon. Owns every window, workspace and keybinding on the
//! main thread's run loop; the socket server, signal handler and config
//! watcher run on std threads and hand work back through one channel.
//!
//! Everything that touches the reactor goes through `Daemon::step`, which
//! borrows the single `RefCell` once, runs one closure, handles the
//! outcomes and re-arms the timer. Platform callbacks only queue and poke.

mod child;
mod handoff;
mod ipc;
#[cfg(not(target_os = "linux"))]
mod launchd;
mod logtrim;
mod os;
mod signals;
mod snapshots;
mod watch;

use std::cell::RefCell;
use std::collections::VecDeque;
#[cfg(target_os = "linux")]
use std::os::fd::OwnedFd;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use tatami_core::platform::Platform;
use tatami_core::reactor::{Outcome, Reactor};
use tatami_core::{KeyDisposition, PlatformEvent, idle};
use tatami_protocol::{Action, DeskCmd, IpcEvent, ProfileCmd, Response, socket_path};
use tatami_state::SavedState;

use ipc::IpcMsg;
use os::{Backend, MainLoop};

const VERSION: &str = tatami_protocol::VERSION;
/// Layout changes are saved this long after the last one settles.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_secs(1);
/// And in any case this often, when the bytes changed.
const AUTOSAVE_PERIOD: Duration = Duration::from_secs(5);
/// A desk not seen for this long is forgotten when another is filed.
const DESK_KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long the main thread waits for a command it runs itself
/// (`tatami service enable`, the hot swap's `tatamid --version`).
const CHILD_TIMEOUT: Duration = Duration::from_secs(5);

/// Everything the main thread can be asked to do from another thread.
pub enum MainMsg {
    Ipc(IpcMsg),
    ReloadConfig,
    Shutdown(String),
    /// Hand over to the `tatamid` on disk (the reason, for the log).
    HotSwap(String),
    /// The handover's watcher thread: the new daemon's version, or why
    /// it never came up (this one then resumes).
    SwapResult(Result<String, String>),
    /// What the `[info] command` printed, for the sheet.
    InfoText(String),
}

impl From<IpcMsg> for MainMsg {
    fn from(m: IpcMsg) -> Self {
        MainMsg::Ipc(m)
    }
}

struct Daemon {
    reactor: Reactor<Backend>,
    main_loop: MainLoop,
    ipc: ipc::IpcServer,
    rx: Receiver<MainMsg>,
    /// For threads we start ourselves (the handover watcher).
    tx: Sender<MainMsg>,
    /// Platform events queued by callbacks while the daemon was busy.
    pending: Rc<RefCell<VecDeque<PlatformEvent>>>,
    /// At most `ipc::SUBSCRIBER_QUEUE` events each; dropped when the
    /// reader hangs up or stops reading.
    subscribers: Vec<ipc::Subscriber>,
    config_path: PathBuf,
    state_path: PathBuf,
    dirty_since: Option<Instant>,
    last_periodic: Instant,
    last_log_trim: Instant,
    /// The age sweep (`tatami_core::idle`), once an hour.
    last_sweep: Instant,
    last_saved: Vec<u8>,
    /// Automatic profiles (`[profiles] auto_every_min`).
    snapshots: snapshots::Snapshots,
    tap_installed: bool,
    /// Set by outcomes; acted on by `step` after the borrow is released.
    want_reload: bool,
    want_exit: bool,
    want_swap: bool,
    /// A new tatamid is starting with our socket and layout: nothing is
    /// touched until it says `ok` (we exit) or fails (we resume).
    handing_over: bool,
    main_loop_stopped: bool,
    /// The step under way answers a request on the socket, not a key.
    by_request: bool,
    _watcher: Option<watch::ConfigWatcher>,
}

/// How long the old daemon waits for the new one's `ok`.
#[cfg(not(target_os = "linux"))]
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(15);

fn main() {
    init_logging();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        // The second line is what a hot swap checks before exec'ing us.
        println!("tatamid {VERSION}\nhandoff {}", handoff::HANDOFF_FORMAT);
        return;
    }
    // `--adopt <manifest>`: we were exec'd by a previous image (hot swap);
    // the listener is our standard input and the layout is in the manifest.
    let adopt = args
        .windows(2)
        .find(|w| w[0] == "--adopt")
        .map(|w| PathBuf::from(&w[1]));
    let mut manifest = adopt
        .as_deref()
        .and_then(|p| match handoff::read_and_remove(p) {
            Ok(m) => Some(m),
            Err(e) => {
                tracing::error!("hot swap: {e}; starting from state.json instead");
                None
            }
        });
    // macOS: launchd started us with its fixed arguments; a swap's
    // manifest is at its fixed path, and only a fresh one is this swap's.
    let mut from_launchd_swap = false;
    if cfg!(not(target_os = "linux")) && adopt.is_none() {
        match handoff::take_fresh(&handoff::path(), handoff::now_secs()) {
            Some(Ok(m)) => {
                from_launchd_swap = true;
                manifest = Some(m);
            }
            Some(Err(e)) => tracing::warn!("hot swap: {e}; starting from state.json"),
            None => {}
        }
    }

    // Folders never moved to ~/.klugutils/data/tatami: named, never
    // moved; tatamid carries on with the new folder.
    if adopt.is_none()
        && let Some(line) = tatami_state::paths::unmigrated_line()
    {
        tracing::warn!("{line}");
    }

    let main_loop = os::main_loop();
    let wake = main_loop.waker();
    let (tx, rx) = channel::<MainMsg>();

    tighten_modes();
    trim_log();
    let sock = socket_path();
    let ipc = listen(sock.clone(), tx.clone(), wake.clone(), adopt.is_some());
    if let Err(e) = signals::start(tx.clone(), wake.clone()) {
        tracing::warn!("signal handler not installed: {e}");
    }

    let config_path = tatami_config::config_path();
    let (config, config_error) = load_config(&config_path);
    let watcher = watch::start(&config_path, tx.clone(), wake.clone());
    // Every option of this build, beside the user's config (which is never
    // rewritten for it); the watcher only reloads for config.toml itself.
    tatami_config::refresh_example(&config_path);

    let state_path = tatami_state::state_path();
    let mut enabled = true;
    let manifest_adopted = manifest.is_some();
    let saved = match manifest {
        Some(m) => {
            tracing::info!(
                "hot swap: tatamid {} → {VERSION}, pid {}, {} windows in the manifest",
                m.version,
                std::process::id(),
                m.state.window_count()
            );
            enabled = m.enabled;
            Some(m.state)
        }
        None => match tatami_state::load(&state_path) {
            Ok(Some(s)) if !config.restore.enabled => {
                tracing::info!("restore disabled; ignoring {}", state_path.display());
                drop(s);
                None
            }
            Ok(s) => {
                if let Some(s) = &s {
                    tracing::info!(
                        "restoring {} windows from {}",
                        s.window_count(),
                        state_path.display()
                    );
                }
                s
            }
            Err(e) => {
                tracing::warn!("state not loaded: {e}");
                None
            }
        },
    };

    let mut platform = os::platform(&main_loop);
    // The desk present now may not be the one state.json was saved on
    // (undocked, rebooted elsewhere): its own file, if any, is the layout
    // to restore. A hot-swap manifest is the live layout and wins.
    let saved = match (&manifest_adopted, saved) {
        (false, saved) => {
            let present: Vec<String> = tatami_core::distinct_screens(platform.screens())
                .into_iter()
                .map(|s| s.uuid)
                .collect();
            let here = tatami_state::desk_id_of(&present);
            let stale = saved.as_ref().is_none_or(|s| s.desk_id() != here);
            match tatami_state::desk_path(&here).filter(|p| stale && p.exists()) {
                Some(p) => match tatami_state::load(&p) {
                    Ok(Some(d)) => {
                        tracing::info!(
                            "desk {here} ({}): restoring its {} windows instead of state.json",
                            d.desk_name(),
                            d.window_count()
                        );
                        Some(d)
                    }
                    Ok(None) => saved,
                    Err(e) => {
                        tracing::warn!("desk {here} not loaded: {e}");
                        saved
                    }
                },
                None => saved,
            }
        }
        (true, saved) => saved,
    };
    let pending: Rc<RefCell<VecDeque<PlatformEvent>>> = Rc::default();
    let daemon_slot: Rc<RefCell<Option<Rc<RefCell<Daemon>>>>> = Rc::default();

    // Platform events: queue, then drain through the daemon if it is free.
    // A callback that fires while the daemon is already borrowed (it never
    // should, but AppKit has surprised people) just leaves its event queued
    // for the current step to pick up.
    {
        let pending = pending.clone();
        let slot = daemon_slot.clone();
        platform.set_event_sink(Box::new(move |ev| {
            pending.borrow_mut().push_back(ev);
            if let Some(d) = slot.borrow().as_ref() {
                drain_platform_events(d);
            }
        }));
    }
    platform.start_observing();

    let trusted = os::trusted();
    let now = Instant::now();
    // Adopting a manifest: the layout is milliseconds old, so a window
    // not found is gone and an app not running was just quit. No
    // placeholders held open for the restore timeout (half a screen for
    // a minute), nothing relaunched.
    // After a quit that was asked for (X11: it ended the session and
    // every app with it), likewise: the layout is kept for what is
    // running, and nothing is brought back.
    let settled = manifest_adopted || os::quit_was_clean();
    let mut reactor = Reactor::new_with(platform, config, saved, now, !settled);
    reactor.set_monitor_names(tatami_state::load_monitor_names(
        &tatami_state::monitor_names_path(),
    ));
    if settled {
        reactor.forget_pending();
    }
    if !trusted {
        let _ = reactor.on_platform_event(PlatformEvent::TrustChanged(false), now);
    }
    if !enabled {
        reactor.set_enabled(false);
    }
    reactor.set_start_at_login(os::start_at_login());
    if let Some(e) = &config_error {
        say_config_error(&mut reactor, "config.toml not loaded, default keys", e, now);
    }
    refresh_desks(&mut reactor);
    // Profiles were "checkpoints" once; carry the directory over.
    let (profiles, legacy) = (
        tatami_state::profiles_dir(),
        tatami_state::legacy_checkpoints_dir(),
    );
    if !profiles.exists() && legacy.exists() {
        match std::fs::rename(&legacy, &profiles) {
            Ok(()) => tracing::info!("moved checkpoints/ to profiles/"),
            Err(e) => tracing::warn!("checkpoints/ not moved to profiles/: {e}"),
        }
    }
    refresh_profiles(&mut reactor);
    let snapshots = snapshots::Snapshots::new(
        tatami_state::profiles_dir(),
        reactor.config().profiles.auto_every(),
        now,
    );
    let daemon = Rc::new(RefCell::new(Daemon {
        reactor,
        main_loop: main_loop.clone(),
        ipc,
        rx,
        tx: tx.clone(),
        pending: pending.clone(),
        subscribers: Vec::new(),
        config_path,
        state_path,
        dirty_since: Some(now),
        last_periodic: now,
        last_log_trim: now,
        last_sweep: now,
        last_saved: Vec::new(),
        snapshots,
        tap_installed: false,
        want_reload: false,
        want_exit: false,
        want_swap: false,
        handing_over: false,
        main_loop_stopped: false,
        by_request: false,
        _watcher: watcher,
    }));
    *daemon_slot.borrow_mut() = Some(daemon.clone());

    // Channel drain on wake; timer; key tap.
    {
        let d = Rc::downgrade(&daemon);
        main_loop.on_wake(Box::new(move || {
            if let Some(d) = d.upgrade() {
                drain_channel(&d);
            }
        }));
    }
    {
        let d = Rc::downgrade(&daemon);
        main_loop.on_timer(Box::new(move || {
            if let Some(d) = d.upgrade() {
                step(&d, |r, now| r.on_timer(now));
            }
        }));
    }
    install_tap(&daemon);
    // Anything the reactor queued during construction, and the first save.
    step(&daemon, |r, now| r.drain(now));
    drain_platform_events(&daemon);

    tracing::info!("tatamid {VERSION} ready on {}", sock.display());
    if adopt.is_some() || from_launchd_swap {
        handoff::write_status(&format!("ok {VERSION}"));
    }
    main_loop.run();
    // `quit` stopped the loop while its own reply was still in a
    // connection thread's hands.
    ipc::settle(Duration::from_millis(250));
}

/// The socket: bound fresh, or adopted from the previous image after a hot
/// swap. If the adoption fails (it should not: the old image checked this
/// build first) the stale socket file is replaced by a fresh one, so
/// clients keep working either way.
fn listen(sock: PathBuf, tx: Sender<MainMsg>, wake: ipc::Waker, adopting: bool) -> ipc::IpcServer {
    if adopting {
        match ipc::IpcServer::adopt(sock.clone(), tx.clone(), wake.clone()) {
            Ok(s) => return s,
            Err(e) => {
                tracing::error!("hot swap: cannot adopt the listener: {e}; binding anew");
                let _ = std::fs::remove_file(&sock);
            }
        }
    }
    match ipc::IpcServer::start(sock.clone(), tx, wake) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            // A daemon is already serving this user. Leave quietly with a
            // clean exit: launchd restarts a job that fails, and a second
            // tatamid respawning every ten seconds helps nobody.
            tracing::error!("{e}; this one exits");
            std::process::exit(0);
        }
        Err(e) => {
            tracing::error!("cannot listen on {}: {e}", sock.display());
            std::process::exit(2);
        }
    }
}

/// Our directories to 0700 and files to 0600, for installs from before
/// tatami made them so and for the log launchd creates 0644. A path named
/// by `TATAMI_CONFIG` or `TATAMI_SOCK` can sit in a directory of the
/// user's, so only the file itself is touched then.
fn tighten_modes() {
    use tatami_protocol::private::tighten;
    tighten(&tatami_state::paths::state_dir());
    let config = tatami_config::config_path();
    match config.parent() {
        Some(dir) if std::env::var_os("TATAMI_CONFIG").is_none() => tighten(dir),
        _ => tighten(&config),
    }
    if std::env::var_os("TATAMI_SOCK").is_none() {
        tighten(&tatami_protocol::socket_dir());
    }
    // The folder above the socket's: `~/.klugutils/data/tatami` (it holds
    // all three).
    if let Some(dir) = klug_paths::data_dir(klug_paths::Product::Tatami) {
        tighten(&dir);
    }
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Colour only for a terminal: in the log file the codes are noise
    // that breaks every grep.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_target(false)
        .compact()
        .init();
    // A panic as a stamped error line first, so the log keeps it a day
    // (`logtrim`); the default message and backtrace follow it.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic: {info}");
        default(info);
    }));
}

/// The `tatami` CLI installed next to this binary.
fn sibling_cli() -> Option<PathBuf> {
    let cli = own_exe().ok()?.with_file_name("tatami");
    cli.exists().then_some(cli)
}

/// Where this binary is installed: what a hot swap runs next. Linux's
/// `/proc/self/exe` says `<path> (deleted)` once an install has put a
/// new file at that path, and the new file is exactly the one wanted;
/// taken as it was, the swap after every install failed on a missing
/// file and the old daemon went on.
fn own_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(if cfg!(target_os = "linux") {
        installed_path(exe)
    } else {
        exe
    })
}

/// `exe` without the kernel's ` (deleted)` mark.
fn installed_path(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(p) => PathBuf::from(p),
        None => exe,
    }
}

/// The config, or the defaults and why the file was not used.
fn load_config(path: &std::path::Path) -> (tatami_config::Config, Option<String>) {
    match tatami_config::load(path) {
        Ok(c) => {
            for w in &c.warnings {
                tracing::warn!("config: {w}");
            }
            (c, None)
        }
        Err(e) => {
            tracing::error!("config: {e}; using defaults");
            (tatami_config::Config::default(), Some(e.to_string()))
        }
    }
}

/// How long a config that did not load is said on screen (X11).
const CONFIG_FLASH_FOR: Duration = Duration::from_secs(20);

/// On X11 the daemon is the session and its log is a file nobody has
/// open: a config that did not load is also said on screen, or the keys
/// someone set up just stop working with no word why.
/// `what` happened because of `err`; the pill has room for one line, the
/// log has the rest.
fn say_config_error(reactor: &mut Reactor<Backend>, what: &str, err: &str, now: Instant) {
    if cfg!(target_os = "linux") {
        let first = err.lines().next().unwrap_or(err).trim();
        reactor.flash(
            format!("{what} ({first}); see tatami's log"),
            now,
            CONFIG_FLASH_FOR,
        );
    }
}

/// Run one reactor operation under the single borrow, then handle what
/// came out of it. Every path into the reactor goes through here.
fn step<F>(daemon: &Rc<RefCell<Daemon>>, f: F)
where
    F: FnOnce(&mut Reactor<Backend>, Instant) -> Vec<Outcome>,
{
    let Ok(mut d) = daemon.try_borrow_mut() else {
        tracing::warn!("reactor re-entered; step skipped");
        return;
    };
    if d.handing_over {
        // The new daemon owns the windows now; events wait in `pending`
        // for the case it fails and we resume.
        return;
    }
    let now = Instant::now();
    let outcomes = f(&mut d.reactor, now);
    d.handle_outcomes(outcomes, now);
    // Events that arrived while we held the borrow.
    loop {
        let ev = d.pending.borrow_mut().pop_front();
        let Some(ev) = ev else { break };
        let out = d.reactor.on_platform_event(ev, now);
        d.handle_outcomes(out, now);
    }
    d.after_step(now);
    let want_reload = std::mem::take(&mut d.want_reload);
    let want_swap = std::mem::take(&mut d.want_swap);
    let want_exit = d.want_exit;
    let want_tap = !d.tap_installed && d.reactor.trusted();
    let main_loop = d.main_loop.clone();
    drop(d);
    if want_tap {
        install_tap(daemon);
    }
    if want_reload {
        reload(daemon);
    }
    if want_exit {
        shutdown(daemon);
    } else if want_swap {
        // On the next run-loop pass, so the reply to `tatami hot-swap` is
        // on its way before this process is replaced.
        let d = daemon.clone();
        main_loop.perform(Box::new(move || hot_swap(&d)));
    }
}

fn drain_platform_events(daemon: &Rc<RefCell<Daemon>>) {
    if daemon.try_borrow().is_err() {
        return; // the running step drains the queue before it returns
    }
    step(daemon, |_, _| Vec::new());
}

fn drain_channel(daemon: &Rc<RefCell<Daemon>>) {
    loop {
        let msg = match daemon.try_borrow() {
            Ok(d) => d.rx.try_recv().ok(),
            Err(_) => return,
        };
        let Some(msg) = msg else { return };
        let handing_over = daemon.try_borrow().is_ok_and(|d| d.handing_over);
        match msg {
            MainMsg::Ipc(IpcMsg::Request { reply, .. }) if handing_over => {
                let _ = reply.send(Response::err(
                    0,
                    "a hot swap is in progress; try again in a second",
                ));
            }
            MainMsg::Ipc(IpcMsg::Request { req, reply }) => {
                let mut resp = None;
                let by_request = |on: bool| {
                    if let Ok(mut d) = daemon.try_borrow_mut() {
                        d.by_request = on;
                    }
                };
                by_request(true);
                step(daemon, |r, now| {
                    let (response, outcomes) = handle_request(r, &req.args, now);
                    resp = Some(response);
                    outcomes
                });
                by_request(false);
                let _ = reply.send(resp.unwrap_or_else(|| Response::err(0, "daemon busy")));
            }
            MainMsg::Ipc(IpcMsg::Subscribe { ack, sub }) => {
                let topics = &sub.topics;
                let bad: Vec<&String> = topics
                    .iter()
                    .filter(|t| !IpcEvent::TOPICS.contains(&t.as_str()))
                    .collect();
                if topics.is_empty() || !bad.is_empty() {
                    let _ = ack.send(Response::err(
                        0,
                        format!(
                            "subscribe: unknown topic(s) {bad:?}; known: {:?}",
                            IpcEvent::TOPICS
                        ),
                    ));
                } else {
                    let _ = ack.send(Response::ok(0, ""));
                    if let Ok(mut d) = daemon.try_borrow_mut() {
                        d.subscribers.push(sub);
                    }
                }
            }
            MainMsg::Ipc(IpcMsg::Unsubscribe(id)) => {
                if let Ok(mut d) = daemon.try_borrow_mut() {
                    ipc::unsubscribe(&mut d.subscribers, id);
                }
            }
            MainMsg::ReloadConfig => reload(daemon),
            MainMsg::SwapResult(res) => swap_result(daemon, res),
            MainMsg::InfoText(text) => step(daemon, |r, now| r.set_info_text(&text, now)),
            MainMsg::HotSwap(why) => {
                tracing::info!("hot swap requested: {why}");
                hot_swap(daemon);
            }
            // launchd's `kickstart -k` stopping us for the daemon it starts
            // next: the windows and the layout are that one's now, so no
            // save and no un-park.
            MainMsg::Shutdown(why) if handing_over => {
                tracing::info!(
                    "hot swap: {why} while handing over; tatamid {VERSION} (pid {}) exits for launchd's",
                    std::process::id()
                );
                std::process::exit(0);
            }
            MainMsg::Shutdown(why) => {
                tracing::info!("shutting down: {why}");
                signals::shutdown_begun();
                shutdown(daemon);
                return;
            }
        }
    }
}

/// Requests the daemon answers itself, before the reactor sees them.
fn handle_request(
    r: &mut Reactor<Backend>,
    args: &[String],
    now: Instant,
) -> (Response, Vec<Outcome>) {
    match args.first().map(String::as_str) {
        Some("profile") | Some("checkpoint") => match Action::parse(args) {
            // "Save profile…" asks for the name on the sheet (the reactor's).
            Ok(Action::Profile(ProfileCmd::SaveAsk)) => r.handle_request(args, now),
            Ok(Action::Profile(c)) => profile(r, c, now),
            Ok(_) => (Response::err(0, "profile: unexpected parse"), Vec::new()),
            Err(e) => (Response::err(0, e.to_string()), Vec::new()),
        },
        Some("desk") => match Action::parse(args) {
            // The live layout only: the reactor's, after the pointer.
            Ok(Action::Desk(DeskCmd::Spread)) => r.handle_request(args, now),
            Ok(Action::Desk(c)) => desk(r, c, now),
            Ok(_) => (Response::err(0, "desk: unexpected parse"), Vec::new()),
            Err(e) => (Response::err(0, e.to_string()), Vec::new()),
        },
        _ => r.handle_request(args, now),
    }
}

/// The saved desks, as the reactor's menu shows them.
fn refresh_desks(r: &mut Reactor<Backend>) {
    r.set_desks(tatami_state::list_desks(&tatami_state::desks_dir()));
}

/// Write `state` as desk `id`'s layout.
fn file_desk(id: &str, mut state: SavedState) -> Result<String, String> {
    let path = tatami_state::desk_path(id).ok_or_else(|| format!("bad desk id `{id}`"))?;
    state.saved_at = rfc3339_now();
    tatami_state::save(&path, &state).map_err(|e| e.to_string())?;
    Ok(state.desk_name())
}

/// `desk list|save|restore|delete`: one layout per set of monitors, keyed
/// by the uuids' fingerprint. `restore` applies a desk's layout to the
/// monitors present, launching nothing.
fn desk(r: &mut Reactor<Backend>, cmd: DeskCmd, now: Instant) -> (Response, Vec<Outcome>) {
    let here = r.desk_id();
    match cmd {
        DeskCmd::List => {
            let list = tatami_state::list_desks(&tatami_state::desks_dir());
            let mut text = Vec::new();
            let mut data = Vec::new();
            for d in &list {
                let mark = if d.id == here { "*" } else { " " };
                text.push(format!(
                    "{mark} {}  {}  (saved {})",
                    d.id, d.name, d.saved_at
                ));
                data.push(serde_json::json!({
                    "id": d.id, "name": d.name, "monitors": d.monitors,
                    "saved_at": d.saved_at, "present": d.id == here,
                }));
            }
            if list.is_empty() {
                text.push(format!(
                    "no saved desks yet; this one is {here} ({}), saved with the layout",
                    r.desk_name()
                ));
            }
            r.set_desks(list);
            (
                Response::with_data(0, text.join("\n"), serde_json::json!(data)),
                Vec::new(),
            )
        }
        DeskCmd::Save => {
            let s = r.snapshot();
            let n = s.window_count();
            let res = file_desk(&here, s);
            refresh_desks(r);
            match res {
                Ok(name) => (
                    Response::ok(0, format!("saved desk {here} ({name}, {n} windows)")),
                    Vec::new(),
                ),
                Err(e) => (Response::err(0, e), Vec::new()),
            }
        }
        DeskCmd::Restore(id) => {
            let Some(path) = tatami_state::desk_path(&id) else {
                return (Response::err(0, format!("bad desk id `{id}`")), Vec::new());
            };
            match tatami_state::load(&path) {
                Ok(Some(s)) => {
                    let (n, name) = (s.window_count(), s.desk_name());
                    let out = r.restore_desk(s, false, now);
                    (
                        Response::ok(0, format!("restoring {n} windows of desk {name}")),
                        out,
                    )
                }
                Ok(None) => (Response::err(0, format!("no desk `{id}`")), Vec::new()),
                Err(e) => (Response::err(0, e.to_string()), Vec::new()),
            }
        }
        DeskCmd::Delete(id) => {
            let Some(path) = tatami_state::desk_path(&id) else {
                return (Response::err(0, format!("bad desk id `{id}`")), Vec::new());
            };
            let res = std::fs::remove_file(&path);
            refresh_desks(r);
            match res {
                Ok(()) => (Response::ok(0, format!("deleted desk {id}")), Vec::new()),
                Err(e) => (
                    Response::err(0, format!("{}: {e}", path.display())),
                    Vec::new(),
                ),
            }
        }
        // The reactor's own (no file, only the live layout): the socket
        // and keys reach it there; this is for any other caller.
        DeskCmd::Spread => {
            let (res, out) = r.run_actions(&[Action::Desk(DeskCmd::Spread)], now);
            let resp = match res {
                Ok(text) => Response::ok(0, text),
                Err(e) => Response::err(0, e),
            };
            (resp, out)
        }
    }
}

/// The profiles, named then automatic, as the reactor's menu shows them.
fn refresh_profiles(r: &mut Reactor<Backend>) {
    let (_, names) = snapshots::profile_listing(&tatami_state::profiles_dir());
    r.set_profiles(names);
}

/// `profile save|restore|list|delete`: named layouts, the files the
/// daemon owns. `save-as` never gets here (it asks first).
fn profile(r: &mut Reactor<Backend>, cmd: ProfileCmd, now: Instant) -> (Response, Vec<Outcome>) {
    let dir = tatami_state::profiles_dir();
    match cmd {
        ProfileCmd::SaveAsk => (
            Response::err(0, "profile save-as is asked, not run"),
            Vec::new(),
        ),
        ProfileCmd::Save(name) => {
            let name = name.unwrap_or_else(timestamp_name);
            if tatami_state::is_auto(&name) {
                return (
                    Response::err(
                        0,
                        format!(
                            "`{name}`: auto/ is the automatic profiles' folder; pick another name"
                        ),
                    ),
                    Vec::new(),
                );
            }
            let Some(path) = tatami_state::profile_path(&name) else {
                return (
                    Response::err(0, format!("bad profile name `{name}`")),
                    Vec::new(),
                );
            };
            let mut s = r.snapshot();
            s.saved_at = rfc3339_now();
            let res = tatami_state::save(&path, &s);
            refresh_profiles(r);
            match res {
                Ok(()) => (
                    Response::ok(
                        0,
                        format!("saved profile {name} ({} windows)", s.window_count()),
                    ),
                    Vec::new(),
                ),
                Err(e) => (Response::err(0, e.to_string()), Vec::new()),
            }
        }
        ProfileCmd::Restore(name) => {
            let Some(path) = tatami_state::profile_path(&name) else {
                return (
                    Response::err(0, format!("bad profile name `{name}`")),
                    Vec::new(),
                );
            };
            match tatami_state::load(&path) {
                Ok(Some(s)) => {
                    let n = s.window_count();
                    let out = r.restore(s, now);
                    (
                        Response::ok(0, format!("restoring {n} windows from profile {name}")),
                        out,
                    )
                }
                Ok(None) => (Response::err(0, format!("no profile `{name}`")), Vec::new()),
                Err(e) => (Response::err(0, e.to_string()), Vec::new()),
            }
        }
        ProfileCmd::List => {
            let (lines, names) = snapshots::profile_listing(&dir);
            let data = serde_json::json!(names);
            r.set_profiles(names);
            (Response::with_data(0, lines.join("\n"), data), Vec::new())
        }
        ProfileCmd::Delete(name) => {
            let Some(path) = tatami_state::profile_path(&name) else {
                return (
                    Response::err(0, format!("bad profile name `{name}`")),
                    Vec::new(),
                );
            };
            let res = std::fs::remove_file(&path);
            refresh_profiles(r);
            match res {
                Ok(()) => (
                    Response::ok(0, format!("deleted profile {name}")),
                    Vec::new(),
                ),
                Err(e) => (
                    Response::err(0, format!("{}: {e}", path.display())),
                    Vec::new(),
                ),
            }
        }
    }
}

fn reload(daemon: &Rc<RefCell<Daemon>>) {
    let path = match daemon.try_borrow() {
        Ok(d) => d.config_path.clone(),
        Err(_) => return,
    };
    let (config, msg, ok) = match tatami_config::load(&path) {
        Ok(c) => {
            for w in &c.warnings {
                tracing::warn!("config: {w}");
            }
            let msg = if c.warnings.is_empty() {
                "config reloaded".to_string()
            } else {
                format!("config reloaded with {} warning(s)", c.warnings.len())
            };
            (Some(c), msg, true)
        }
        Err(e) => (None, e.to_string(), false),
    };
    tracing::info!("{msg}");
    step(daemon, |r, now| {
        let mut out = match config {
            Some(c) => r.reload_config(c, now),
            None => {
                say_config_error(r, "config.toml not reloaded, the last one kept", &msg, now);
                Vec::new()
            }
        };
        out.push(Outcome::Broadcast(IpcEvent::ConfigReloaded {
            ok,
            message: msg,
        }));
        out
    });
}

fn shutdown(daemon: &Rc<RefCell<Daemon>>) {
    let Ok(mut d) = daemon.try_borrow_mut() else {
        return;
    };
    if d.want_exit && d.main_loop_stopped {
        return;
    }
    tracing::info!("shutting down: quit requested");
    d.want_exit = true;
    let out = d.reactor.shutdown();
    let now = Instant::now();
    d.handle_outcomes(out, now);
    d.save_now(true);
    os::note_clean_quit();
    d.main_loop_stopped = true;
    d.main_loop.stop();
}

/// Hand over to the `tatamid` on disk: the layout crosses in a manifest;
/// every window stays exactly where it is, parked ones included, and the
/// new daemon finds them again by pid and window id. macOS: launchd
/// starts the new process (`launchd.rs`: one we started would be our
/// terminal's for Accessibility), not an exec over this one (macOS
/// refuses a menu bar item to a process that exec'd itself). Linux: an
/// exec with the listener as standard input. This process stops touching
/// anything once the handover starts and exits when the new one says
/// `ok`; if it never does, this one resumes and `swap-status` says why.
fn hot_swap(daemon: &Rc<RefCell<Daemon>>) {
    let Ok(mut d) = daemon.try_borrow_mut() else {
        tracing::warn!("hot swap: daemon busy; not swapped");
        return;
    };
    if d.want_exit || d.handing_over {
        return;
    }
    if let Err(e) = d.start_handover() {
        tracing::warn!("hot swap failed: {e}; still running tatamid {VERSION}");
        handoff::write_status(&format!("failed {e}"));
    }
}

/// The watcher's verdict on the new daemon.
fn swap_result(daemon: &Rc<RefCell<Daemon>>, res: Result<String, String>) {
    {
        let Ok(mut d) = daemon.try_borrow_mut() else {
            return;
        };
        if !d.handing_over {
            return;
        }
        match res {
            Ok(version) => {
                tracing::info!(
                    "hot swap: tatamid {version} is serving; tatamid {VERSION} (pid {}) exits",
                    std::process::id()
                );
                // No save, no un-park, no socket removal: all of it is the
                // new daemon's now. `exit` skips the destructors on purpose.
                std::process::exit(0);
            }
            Err(e) => {
                tracing::warn!("hot swap failed: {e}; tatamid {VERSION} resumes");
                handoff::write_status(&format!("failed {e}"));
                let _ = std::fs::remove_file(handoff::path());
                // macOS gave the socket up for launchd's daemon: take it
                // back, unless that one came up late and holds it.
                #[cfg(not(target_os = "linux"))]
                {
                    let (tx, wake) = (d.tx.clone(), d.main_loop.waker());
                    match d.ipc.rebind(tx, wake) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                            tracing::info!(
                                "hot swap: {e}; the new tatamid serves after all, this one exits"
                            );
                            std::process::exit(0);
                        }
                        Err(e) => tracing::error!("hot swap: cannot listen again: {e}"),
                    }
                }
                d.handing_over = false;
            }
        }
    }
    // Whatever the child moved before giving up, put back.
    step(daemon, |r, now| r.resume(now));
}

fn install_tap(daemon: &Rc<RefCell<Daemon>>) {
    let weak: Weak<RefCell<Daemon>> = Rc::downgrade(daemon);
    let Ok(mut d) = daemon.try_borrow_mut() else {
        return;
    };
    if d.tap_installed {
        return;
    }
    let main_loop = d.main_loop.clone();
    let sink = Box::new(move |raw| -> KeyDisposition {
        let Some(d) = weak.upgrade() else {
            return KeyDisposition::Pass;
        };
        // The platform calls this on the main thread between run-loop
        // callouts (the tap itself is on its own thread and waits for the
        // answer only briefly), so the daemon is free; if it somehow is
        // not, the key must reach the app rather than vanish.
        let Ok(mut dm) = d.try_borrow_mut() else {
            return KeyDisposition::Pass;
        };
        if dm.handing_over {
            return KeyDisposition::Pass;
        }
        let disp = dm.reactor.on_key(raw, Instant::now());
        drop(dm);
        // Run the actions (and overlay changes, which an Alt press alone
        // can cause) after returning from the tap, never inside it.
        let d2 = d.clone();
        main_loop.perform(Box::new(move || step(&d2, |r, now| r.drain(now))));
        disp
    });
    match d.reactor.platform().install_key_tap(sink) {
        Ok(()) => {
            d.tap_installed = true;
            tracing::info!("key tap installed");
        }
        Err(e) => {
            tracing::warn!("key tap not installed: {e} (will retry when Accessibility is granted)")
        }
    }
}

impl Daemon {
    fn handle_outcomes(&mut self, outcomes: Vec<Outcome>, now: Instant) {
        for o in outcomes {
            match o {
                // Trailing: the clock restarts on every change, and the 5 s
                // periodic save bounds the wait under continuous change.
                Outcome::Dirty => self.dirty_since = Some(now),
                Outcome::Broadcast(ev) => self.broadcast(ev),
                Outcome::Profile(cmd) => {
                    let (resp, more) = profile(&mut self.reactor, cmd, now);
                    if resp.ok {
                        tracing::info!("{}", resp.stdout);
                    } else {
                        tracing::warn!("profile: {}", resp.error);
                    }
                    self.handle_outcomes(more, now);
                }

                // A script named in a folder `--migrate` has since moved
                // (a config restored from a backup) runs from its new one.
                // A key's is the person's launch; one asked for over the
                // socket (`tatami exec-and-forget`, any script) is not.
                Outcome::Exec(cmd) => {
                    let cmd = tatami_config::legacy::fallback("exec", &cmd).unwrap_or(cmd);
                    if let Err(e) = spawn_detached(&cmd, !self.by_request) {
                        tracing::warn!("exec: cannot start /bin/sh: {e}");
                    }
                }
                Outcome::Info(cmd) => {
                    self.run_info(tatami_config::legacy::fallback("info", &cmd).unwrap_or(cmd))
                }
                // `ctrl+p` on the overview: written as `tatami rule add`
                // writes it (comments kept, the file checked before and
                // after, replaced atomically), then reloaded. A refusal
                // leaves the file alone and is said in the menu bar.
                Outcome::Rule(spec) => match tatami_config::rules::add(&self.config_path, &spec) {
                    Ok(msg) => {
                        tracing::info!("rule saved: {msg}");
                        self.want_reload = true;
                    }
                    Err(e) => {
                        tracing::warn!("rule for {} not saved: {e}", spec.app);
                        self.reactor
                            .flash(format!("rule not saved: {e}"), now, CONFIG_FLASH_FOR);
                    }
                },
                Outcome::MonitorNames(names) => {
                    let path = tatami_state::monitor_names_path();
                    if let Err(e) = tatami_state::save_monitor_names(&path, &names) {
                        tracing::warn!("monitor names not saved to {}: {e}", path.display());
                    }
                }
                // These need the Rc, so `step` acts on them after the borrow ends.
                Outcome::ReloadConfig => self.want_reload = true,
                Outcome::Exit => self.want_exit = true,
                Outcome::HotSwap => self.want_swap = true,
                Outcome::EditConfig(editor) => self.edit_config(&editor),
                Outcome::Desk(cmd) => {
                    let (resp, more) = desk(&mut self.reactor, cmd, now);
                    if resp.ok {
                        tracing::info!("{}", resp.stdout);
                    } else {
                        tracing::warn!("desk: {}", resp.error);
                    }
                    self.handle_outcomes(more, now);
                }
                // A dock or undock: file the desk we left, bring back the
                // one we are on if it was ever saved.
                Outcome::DeskChanged {
                    from,
                    saved,
                    to,
                    spread,
                } => {
                    match saved.map(|s| file_desk(&from, *s)) {
                        Some(Ok(name)) => tracing::info!("desk {from} ({name}) filed"),
                        Some(Err(e)) => tracing::warn!("desk {from} not filed: {e}"),
                        None => tracing::info!("desk {from} stood briefly; not filed"),
                    }
                    for id in
                        tatami_state::prune_desks(&tatami_state::desks_dir(), DESK_KEEP_FOR, &to)
                    {
                        tracing::info!("desk {id} not seen for 30 days; forgotten");
                    }
                    let back = tatami_state::desk_path(&to).filter(|p| p.exists());
                    match back.map(|p| tatami_state::load(&p)) {
                        Some(Ok(Some(s))) => {
                            tracing::info!(
                                "desk {to} ({}): restoring {} windows",
                                s.desk_name(),
                                s.window_count()
                            );
                            let more = self.reactor.restore_desk(s, spread, now);
                            self.handle_outcomes(more, now);
                        }
                        Some(Err(e)) => tracing::warn!("desk {to} not loaded: {e}"),
                        _ => tracing::info!(
                            "desk {to} ({}) has no saved layout yet",
                            self.reactor.desk_name()
                        ),
                    }
                    refresh_desks(&mut self.reactor);
                }
                Outcome::StartAtLogin(on) => {
                    // The CLI next to us owns the launchd agent; run it and
                    // believe the file system, not the exit code.
                    match sibling_cli() {
                        Some(cli) => {
                            let out = child::output_within(
                                Command::new(cli)
                                    .args(["service", if on { "enable" } else { "disable" }]),
                                CHILD_TIMEOUT,
                            );
                            match out {
                                Ok(o) if o.status.success() => {
                                    tracing::info!("{}", o.stdout.trim())
                                }
                                Ok(o) => tracing::warn!("start-at-login: {}", o.stderr.trim()),
                                Err(e) => tracing::warn!("start-at-login: {e}"),
                            }
                        }
                        None => tracing::warn!("start-at-login: no `tatami` next to tatamid"),
                    }
                    self.reactor.set_start_at_login(os::start_at_login());
                }
            }
        }
    }

    /// `edit-config`: make sure there is a file to edit (the commented
    /// template, every option at its default), then open it. `editor` is
    /// `general.editor`; empty means the OS's own opener.
    fn edit_config(&self, editor: &str) {
        let path = &self.config_path;
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = tatami_protocol::private::create_dir(dir);
            }
            match tatami_protocol::private::write(path, tatami_config::CONFIG_TEMPLATE.as_bytes()) {
                Ok(()) => tracing::info!("wrote the config template to {}", path.display()),
                Err(e) => {
                    tracing::warn!("edit-config: cannot write {}: {e}", path.display());
                    return;
                }
            }
        }
        let cmd = if editor.trim().is_empty() {
            format!("{} '{}'", os::DEFAULT_EDITOR, path.display())
        } else {
            format!("{editor} '{}'", path.display())
        };
        if let Err(e) = spawn_detached(&cmd, false) {
            tracing::warn!("edit-config: cannot start /bin/sh: {e}");
        }
    }

    /// Run the info command on a thread of its own (the main thread
    /// never waits for a child) and send what it printed back. A command
    /// that hangs is killed, and says so on the sheet. There is always an
    /// answer: the reactor runs the next one only after it.
    fn run_info(&self, cmd: String) {
        let (tx, wake) = (self.tx.clone(), self.main_loop.waker());
        let spawned = std::thread::Builder::new()
            .name("tatami-info".into())
            .spawn(move || {
                let text = info_output(&cmd).unwrap_or_else(|e| format!("info\t{e}"));
                let _ = tx.send(MainMsg::InfoText(text));
                wake();
            });
        if let Err(e) = spawned {
            tracing::warn!("info: {e}");
            let _ = self
                .tx
                .send(MainMsg::InfoText(format!("info\tno thread: {e}")));
            (self.main_loop.waker())();
        }
    }

    fn broadcast(&mut self, ev: IpcEvent) {
        ipc::broadcast(&mut self.subscribers, &ev);
    }

    /// Timer re-arm and autosave, after every step.
    fn after_step(&mut self, now: Instant) {
        if self.want_exit {
            return;
        }
        let mut due = self.reactor.next_due();
        if let Some(since) = self.dirty_since {
            let t = since + AUTOSAVE_DEBOUNCE;
            if t <= now {
                self.save_now(false);
            } else {
                due = Some(due.map_or(t, |d| d.min(t)));
            }
        }
        let periodic = self.last_periodic + AUTOSAVE_PERIOD;
        if periodic <= now {
            self.last_periodic = now;
            self.save_now(false);
        } else {
            due = Some(due.map_or(periodic, |d| d.min(periodic)));
        }
        let trim = self.last_log_trim + logtrim::EVERY;
        if trim <= now {
            self.last_log_trim = now;
            trim_log();
        } else {
            due = Some(due.map_or(trim, |d| d.min(trim)));
        }
        // The age rule (`tatami_core::idle`): once an hour, what has not
        // been used for a day is released. No timer of its own.
        let sweep = self.last_sweep + idle::SWEEP_EVERY;
        if sweep <= now {
            self.last_sweep = now;
            self.reactor.sweep_idle(now);
        } else {
            due = Some(due.map_or(sweep, |d| d.min(sweep)));
        }
        self.snapshot_if_due(now);
        if let Some(t) = self.snapshots.due() {
            due = Some(due.map_or(t, |d| d.min(t)));
        }
        self.main_loop.set_timer(due);
    }

    /// An automatic profile when one is due (`snapshots.rs`).
    fn snapshot_if_due(&mut self, now: Instant) {
        let cfg = self.reactor.config().profiles;
        self.snapshots.configure(cfg.auto_every(), now);
        if self.snapshots.due().is_none_or(|t| t > now) {
            return;
        }
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let reactor = &self.reactor;
        // Without Accessibility the daemon has seen no window.
        let take = || reactor.trusted().then(|| reactor.snapshot());
        match self.snapshots.tick(now, take, cfg.auto_keep, secs) {
            Some(snapshots::Took::Saved { name, pruned }) => {
                tracing::info!("profile {name} saved automatically");
                for p in pruned {
                    tracing::debug!("automatic profile {p} deleted (auto_keep)");
                }
                refresh_profiles(&mut self.reactor);
            }
            Some(snapshots::Took::Failed(e)) => tracing::warn!("automatic profile not saved: {e}"),
            Some(snapshots::Took::Unchanged | snapshots::Took::Empty) | None => {}
        }
    }

    /// Linux: returns only on failure (a successful exec never comes
    /// back). macOS: returns once launchd has been asked; the watcher's
    /// verdict comes back as `SwapResult`.
    fn start_handover(&mut self) -> Result<(), String> {
        let exe = own_exe().map_err(|e| format!("current_exe: {e}"))?;
        let next = handoff::preflight(&exe, CHILD_TIMEOUT)?;
        // macOS: only launchd may start the new daemon. Without the agent
        // there is nothing to ask, and a daemon we spawned would be this
        // one's terminal's for Accessibility: refuse, and keep serving.
        #[cfg(not(target_os = "linux"))]
        {
            use launchd::Launchd;
            let target = launchd::target(ipc::unsafe_geteuid());
            if !launchd::System.loaded(&target) {
                return Err(format!(
                    "the launchd agent ({target}) is not loaded, and only launchd may start tatamid \
                     (one started from here would not have the Accessibility grant); \
                     `tatami service install` loads it, then swap again"
                ));
            }
        }
        // The layout as of this instant, to state.json too in case the
        // new image never comes up.
        self.save_now(true);
        let manifest = handoff::Manifest {
            handoff: handoff::HANDOFF_FORMAT,
            version: VERSION.to_string(),
            enabled: self.reactor.enabled(),
            state: self.reactor.snapshot(),
            written_at: handoff::now_secs(),
        };
        let path = handoff::path();
        let status = handoff::status_path();
        let _ = std::fs::remove_file(&status);
        handoff::write(&path, &manifest)?;
        tracing::info!(
            "hot swap: tatamid {VERSION} → {next} ({}), {} windows",
            exe.display(),
            manifest.state.window_count()
        );
        // X11: only one client can be the window manager, so the new
        // image cannot start beside this one; it replaces it. The X
        // connection is close-on-exec, which hands the display back (and
        // with it every grab) the instant the new image starts; windows
        // we hid stay hidden and are adopted by their `WM_STATE`.
        #[cfg(target_os = "linux")]
        {
            let listener = self.ipc.listener().try_clone().map_err(|e| {
                let _ = std::fs::remove_file(&path);
                format!("dup listener: {e}")
            })?;
            let err = Command::new(&exe)
                .arg("--adopt")
                .arg(&path)
                .stdin(Stdio::from(OwnedFd::from(listener)))
                .exec();
            let _ = std::fs::remove_file(&path);
            Err(format!("exec {}: {err}", exe.display()))
        }
        #[cfg(not(target_os = "linux"))]
        self.launchd_handover(status).inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })
    }

    /// macOS: launchd starts the new daemon (`launchd.rs` says why it
    /// must be launchd), watched until it says `ok` or fails.
    #[cfg(not(target_os = "linux"))]
    fn launchd_handover(&mut self, status: PathBuf) -> Result<(), String> {
        let target = launchd::target(ipc::unsafe_geteuid());
        self.ipc.release();
        self.handing_over = true;
        tracing::info!(
            "hot swap: asking launchd for the new tatamid (launchctl kickstart -k {target})"
        );
        let (tx, wake) = (self.tx.clone(), self.main_loop.waker());
        std::thread::Builder::new()
            .name("tatami-handover".into())
            .spawn(move || {
                let res = launchd::hand_over(&launchd::System, &target, &status, HANDOVER_TIMEOUT);
                let _ = tx.send(MainMsg::SwapResult(res));
                wake();
            })
            .map_err(|e| format!("watcher thread: {e}"))?;
        Ok(())
    }

    /// Serialize and write if the bytes changed (or `force`).
    fn save_now(&mut self, force: bool) {
        self.dirty_since = None;
        // Without Accessibility the daemon has seen no window; what is on
        // disk is the truth and must not be replaced by an empty desk.
        if !self.reactor.trusted() {
            tracing::debug!("state not saved: Accessibility not granted");
            return;
        }
        let mut s: SavedState = self.reactor.snapshot();
        let bytes = serde_json::to_vec(&s).unwrap_or_default();
        if !force && bytes == self.last_saved {
            return;
        }
        s.saved_at = rfc3339_now();
        match tatami_state::save(&self.state_path, &s) {
            Ok(()) => {
                self.last_saved = bytes;
                tracing::debug!("state saved ({} windows)", s.window_count());
            }
            Err(e) => tracing::warn!("state not saved: {e}"),
        }
        // The same layout is this desk's; keep its file current so a
        // dock or undock finds the latest arrangement, not a stale one.
        if let Some(p) = tatami_state::desk_path(&s.desk_id())
            && let Err(e) = tatami_state::save(&p, &s)
        {
            tracing::warn!("desk not saved: {e}");
        }
    }
}

/// Run `cmd` through `/bin/sh` and forget it. The shell backgrounds the
/// command and exits at once, so the command belongs to init and the
/// only child we wait for is a shell that is already done: a daemon that
/// lives as long as the session (X11) would otherwise collect a zombie
/// for every program it ever started.
///
/// `for_person` (a key press): the command runs with `LAUNCH_PID_ENV`
/// set to the pid it runs as. The backgrounded shell is a fresh one, so
/// its `$$` is its own pid, and it `exec`s the shell that runs `cmd`,
/// which keeps that pid, as does a last command `exec`'d from there
/// (`ply-main`'s `exec ply`).
fn spawn_detached(cmd: &str, for_person: bool) -> std::io::Result<()> {
    let mut sh = Command::new("/bin/sh");
    if for_person {
        let v = tatami_protocol::LAUNCH_PID_ENV;
        sh.arg("-c")
            .arg(format!(
                "/bin/sh -c '{v}=$$; export {v}; exec /bin/sh -c \"$1\"' sh \"$1\" &"
            ))
            .arg("sh")
            .arg(cmd);
    } else {
        sh.arg("-c").arg(format!("( {cmd}\n) &"));
    }
    sh.env_remove(tatami_protocol::LAUNCH_PID_ENV)
        .stdin(Stdio::null())
        .status()
        .map(drop)
}

/// How long the info command may take before it is killed.
const INFO_TIMEOUT: Duration = Duration::from_secs(5);

/// What the sheet reads of the info command's output, at most: far more
/// than its rows (`info::MAX_ROWS`) need, far less than a runaway loop
/// prints in `INFO_TIMEOUT`.
const INFO_CAP: usize = 64 * 1024;

/// Standard output of `/bin/sh -c cmd`, or why there is none: a command
/// that failed and printed nothing says how, in one line.
fn info_output(cmd: &str) -> Result<String, String> {
    let o = child::output_capped(
        Command::new("/bin/sh").arg("-c").arg(cmd),
        INFO_TIMEOUT,
        INFO_CAP,
    )
    .map_err(|e| format!("`{cmd}`: {e}"))?;
    if o.status.success() || !o.stdout.trim().is_empty() {
        return Ok(o.stdout);
    }
    let why = o
        .stderr
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    Err(format!("`{cmd}`: {}  {why}", o.status))
}

fn timestamp_name() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("auto-{secs}")
}

/// Cut the log to its last hour, and its warnings and errors to the last
/// day (`logtrim`).
fn trim_log() {
    let now = std::time::SystemTime::now();
    let cutoff = rfc3339_at(now - logtrim::KEEP);
    let error_cutoff = rfc3339_at(now - logtrim::KEEP_ERRORS);
    match logtrim::trim(&tatami_state::log_path(), &cutoff, &error_cutoff) {
        Ok(0) => {}
        Ok(n) => tracing::debug!(bytes = n, "log: dropped old lines"),
        Err(e) => tracing::warn!("log not trimmed: {e}"),
    }
}

fn rfc3339_now() -> String {
    rfc3339_at(std::time::SystemTime::now())
}

/// RFC 3339 in UTC without pulling in a time crate.
fn rfc3339_at(t: std::time::SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    snapshots::rfc3339(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_info_command_answers_in_one_capped_piece_whatever_it_does() {
        // Output is output, whatever the exit status.
        assert_eq!(info_output("printf 'a\\tb\\n'; exit 3").unwrap(), "a\tb\n");
        // A failure with nothing printed says how, in one line.
        let e = info_output("echo 'no such thing' >&2; echo more >&2; exit 127").unwrap_err();
        assert!(e.contains("127") && e.ends_with("no such thing"), "{e}");
        assert!(info_output("/nonexistent/sysinfo.sh").is_err());
        // A flood is cut at INFO_CAP.
        let o = info_output("yes 'cpu\t1%' | head -c 3000000").unwrap();
        assert_eq!(o.len(), INFO_CAP);
    }

    #[test]
    fn a_replaced_binary_is_found_at_its_path() {
        assert_eq!(
            installed_path(PathBuf::from("/home/u/.local/bin/tatamid (deleted)")),
            PathBuf::from("/home/u/.local/bin/tatamid")
        );
        assert_eq!(
            installed_path(PathBuf::from("/usr/bin/tatamid")),
            PathBuf::from("/usr/bin/tatamid")
        );
    }

    /// What a command started with `spawn_detached` wrote to `out`, once
    /// it has (the shell that started it is gone at once).
    fn wait_for(out: &std::path::Path) -> String {
        for _ in 0..100 {
            if let Ok(s) = std::fs::read_to_string(out)
                && s.ends_with('\n')
            {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{} never written", out.display());
    }

    #[test]
    fn a_keys_launch_carries_its_own_pid_and_a_requests_does_not() {
        let dir = std::env::temp_dir().join(format!("tt-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let v = tatami_protocol::LAUNCH_PID_ENV;
        let say = |name: &str| {
            let out = dir.join(name);
            // `exec` as ply-main does; quotes and a comment, as in a
            // config line.
            let cmd = format!(
                "exec /bin/sh -c 'echo \"${{{v}:-none}} $$\" > \"$0\"' '{}' # a comment",
                out.display()
            );
            (cmd, out)
        };
        let (cmd, out) = say("key");
        spawn_detached(&cmd, true).unwrap();
        let got = wait_for(&out);
        let (mark, pid) = got.trim().split_once(' ').unwrap();
        assert_eq!(mark, pid, "the mark is the launched program's pid: {got}");
        assert_ne!(pid, std::process::id().to_string());

        let (cmd, out) = say("request");
        spawn_detached(&cmd, false).unwrap();
        let got = wait_for(&out);
        assert!(got.starts_with("none "), "no mark: {got}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
