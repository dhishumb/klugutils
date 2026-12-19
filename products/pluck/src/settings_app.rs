//! The Settings window: `pluck settings`, its own eframe process
//! (decision 2). A normal decorated, resizable window titled
//! `Pluck Settings`, with the Regular activation policy so it has a Dock
//! icon while it is open and a tiling window manager tiles it like any
//! app window (it gets none of the panel's `configure_window` treatment).
//!
//! It edits `config.json` (through `config::update`, atomic) and asks the
//! daemon to `Reload` after every change (debounced while dragging a
//! number). The Daemon section reads `Status` over the socket and the
//! LaunchAgent's state, and drives `launchagent` (start / restart / quit).
//! Without a daemon it still edits the config; the Daemon section then
//! says "not running" and offers Start.
//!
//! One window at a time: a second `pluck settings` brings the open one
//! forward and exits (`settings.lock`, holding the first one's pid).

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, Ui};

use crate::config::{self, Config};
use crate::ipc::{self, Request, Response};
use crate::launchagent::{self, AgentStatus};
use crate::platform::{self, ActivationPolicy};
use crate::{cli, settings};

/// The window title. A tiler rule can tell it from `Pluck panel`.
pub const TITLE: &str = crate::brand::SETTINGS_TITLE;
const SIZE: [f32; 2] = [520.0, 620.0];
/// How often the Daemon section is refreshed.
const POLL: Duration = Duration::from_secs(2);
/// A `Reload` is sent this long after the last change, so dragging a
/// number does not send one per pixel.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(300);

/// Run the window; returns the process exit status.
pub fn run() -> i32 {
    let Ok(_lock) = single_instance() else {
        return 0;
    };
    let cfg = config::init();
    say!(
        "settings: window open (build {}, pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    let viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_app_id(crate::brand::SETTINGS_APP_ID)
        .with_inner_size(SIZE)
        .with_min_inner_size([420.0, 360.0])
        .with_resizable(true)
        .with_decorations(true);
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    let result = eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            // The daemon is an Accessory app; this window is a normal one.
            platform::set_activation_policy(ActivationPolicy::Regular);
            platform::activate_app();
            crate::app::install_symbol_font(&cc.egui_ctx);
            Ok(Box::new(SettingsApp::new(&cc.egui_ctx, cfg)))
        }),
    );
    match result {
        Ok(()) => {
            say!("settings: window closed");
            0
        }
        Err(e) => {
            say!("settings: event loop failed: {e}");
            1
        }
    }
}

/// Take `settings.lock` and write our pid into it (Ok(None) when there is
/// no lock file to take: run anyway). If another Settings window holds
/// it, bring that one forward and return Err.
fn single_instance() -> Result<Option<File>, ()> {
    use std::fs::{OpenOptions, TryLockError};
    let Some(path) = crate::paths::file("settings.lock") else {
        return Ok(None);
    };
    let mut file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) => {
            say!("settings: could not open {}: {e}", path.display());
            return Ok(None);
        }
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.set_len(0);
            let _ = file.rewind();
            let _ = write!(file, "{}", std::process::id());
            let _ = file.flush();
            Ok(Some(file))
        }
        Err(TryLockError::WouldBlock) => {
            let mut s = String::new();
            let _ = file.read_to_string(&mut s);
            let pid: i32 = s.trim().parse().unwrap_or(0);
            let shown = pid > 0 && platform::activate_pid(pid);
            say!(
                "settings: already open (pid {pid}); {}",
                if shown {
                    "brought it forward"
                } else {
                    "could not bring it forward"
                }
            );
            Err(())
        }
        Err(TryLockError::Error(e)) => {
            say!("settings: lock failed ({e}); opening anyway");
            Ok(Some(file))
        }
    }
}

/// What the Daemon section shows, gathered off the UI thread.
#[derive(Clone, Default)]
struct DaemonView {
    /// The daemon's `Status` answer; None when nothing answers.
    status: Option<Response>,
    installed: bool,
    agent: Option<AgentStatus>,
    starts: Option<crate::log::Starts>,
    checked: bool,
}

fn gather() -> DaemonView {
    DaemonView {
        status: launchagent::daemon_status(),
        installed: launchagent::is_installed(),
        agent: launchagent::status(),
        starts: crate::log::starts(),
        checked: true,
    }
}

/// A Daemon-section button press, run on a worker thread.
#[derive(Clone, Copy, Debug)]
enum Op {
    Start,
    Restart,
    Quit,
    LaunchAtLogin(bool),
}

struct SettingsApp {
    cfg: Config,
    form: settings::Form,
    view: Arc<Mutex<DaemonView>>,
    /// Wake the poller for an immediate refresh.
    poke: Sender<()>,
    /// Results of `Op`s and `Reload`s, for the message line.
    results: Receiver<(bool, String)>,
    results_tx: Sender<(bool, String)>,
    busy: bool,
    message: Option<(bool, String)>,
    reload_due: Option<Instant>,
    security: crate::settings_security::Security,
}

impl SettingsApp {
    fn new(ctx: &egui::Context, cfg: Config) -> Self {
        let view = Arc::new(Mutex::new(DaemonView::default()));
        let (poke, wake) = mpsc::channel::<()>();
        {
            let view = Arc::clone(&view);
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("settings-poll".into())
                .spawn(move || {
                    loop {
                        let v = gather();
                        *view.lock().unwrap_or_else(|p| p.into_inner()) = v;
                        ctx.request_repaint();
                        match wake.recv_timeout(POLL) {
                            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })
                .expect("spawn settings poll thread");
        }
        let (results_tx, results) = mpsc::channel();
        SettingsApp {
            cfg,
            form: settings::Form::default(),
            view,
            poke,
            results,
            results_tx,
            busy: false,
            message: None,
            reload_due: None,
            security: Default::default(),
        }
    }

    fn view(&self) -> DaemonView {
        self.view.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn run_op(&mut self, ctx: &egui::Context, op: Op) {
        self.busy = true;
        self.message = Some((true, format!("{op:?}…")));
        let tx = self.results_tx.clone();
        let poke = self.poke.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            say!("settings: {op:?}");
            let r = match op {
                Op::Start => launchagent::control_start(),
                Op::Restart => launchagent::control_restart(),
                Op::Quit => launchagent::control_stop(),
                Op::LaunchAtLogin(true) => launchagent::install()
                    .map(|()| "launch at login on: LaunchAgent installed".to_string()),
                Op::LaunchAtLogin(false) => launchagent::uninstall(false).map(|()| {
                    "launch at login off: LaunchAgent removed (the daemon keeps running)"
                        .to_string()
                }),
            };
            say!("settings: {op:?} → {r:?}");
            let _ = tx.send(match r {
                Ok(m) => (true, m),
                Err(e) => (false, e),
            });
            let _ = poke.send(());
            ctx.request_repaint();
        });
    }

    /// Tell the daemon to re-read config.json (off the UI thread).
    fn send_reload(&mut self, ctx: &egui::Context) {
        self.reload_due = None;
        let tx = self.results_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let msg = match ipc::request(&Request::Reload) {
                Ok(Response::Ok) => (true, "saved; the daemon reloaded it".to_string()),
                Err(e) if e == ipc::DAEMON_NOT_RUNNING => (
                    true,
                    "saved; the daemon is not running (it reads it when it starts)".to_string(),
                ),
                Ok(Response::Error(e)) | Err(e) => (false, format!("saved, but reload: {e}")),
                Ok(other) => (false, format!("saved, but reload answered {other:?}")),
            };
            say!("settings: reload → {}", msg.1);
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn daemon_section(&mut self, ui: &mut Ui, v: &DaemonView) -> Option<Op> {
        settings::heading(ui, "Daemon");
        let mut op = None;
        let ok = Color32::from_rgb(70, 170, 90);
        let bad = Color32::from_rgb(220, 90, 80);
        if !v.checked {
            ui.label("checking…");
            return None;
        }
        match &v.status {
            Some(Response::Status {
                pid,
                uptime_s,
                items,
                pinned,
                secrets,
                hotkeys_ok,
                version,
                ..
            }) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("● running").color(ok).strong());
                    ui.label(format!(
                        "pid {pid} · up {} · version {version}",
                        cli::age(0, *uptime_s)
                    ));
                });
                ui.label(format!(
                    "{items} items ({pinned} pinned) · {secrets} secrets · hotkeys {}",
                    if *hotkeys_ok { "ok" } else { "not registered" }
                ));
            }
            _ => {
                ui.label(RichText::new("○ not running").color(bad).strong());
            }
        }
        settings::note(
            ui,
            cli::agent_summary(v.installed, v.agent.as_ref(), &launchagent::label()),
        );
        if let Some(s) = &v.starts {
            settings::note(ui, cli::restarts_summary(s));
        }
        ui.add_space(4.0);
        let running = v.status.is_some();
        ui.add_enabled_ui(!self.busy, |ui| {
            ui.horizontal(|ui| {
                if running {
                    if ui.button("Restart daemon").clicked() {
                        op = Some(Op::Restart);
                    }
                    if ui
                        .button("Quit daemon")
                        .on_hover_text(
                            "Unloads the LaunchAgent (so launchd does not restart it) and quits. \
                             It starts again at the next login if Launch at login is on.",
                        )
                        .clicked()
                    {
                        op = Some(Op::Quit);
                    }
                } else if ui
                    .button("Start daemon")
                    .on_hover_text(format!(
                        "Through the LaunchAgent when it is installed; otherwise a background \
                         `{} daemon` that nothing restarts.",
                        crate::brand::CLI
                    ))
                    .clicked()
                {
                    op = Some(Op::Start);
                }
                if ui.button("Open log").clicked() {
                    open_log();
                }
            });
        });
        op
    }
}

fn open_log() {
    let Some(p) = crate::paths::file(crate::log::FILE_NAME) else {
        return;
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let r = std::process::Command::new(
        crate::command::guarded(std::path::Path::new(crate::command::OPENER), &[&p]).as_ref(),
    )
    .arg(&p)
    .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let r: std::io::Result<std::process::Child> =
        Err(std::io::Error::other(launchagent::UNSUPPORTED));
    match r {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => say!("settings: open {}: {e}", p.display()),
    }
}

fn about_section(ui: &mut Ui) {
    settings::heading(ui, "About");
    settings::note(ui, crate::brand::TAGLINE);
    let row = |ui: &mut Ui, k: &str, v: String| {
        ui.horizontal(|ui| {
            ui.add_sized([150.0, 18.0], egui::Label::new(k));
            ui.add(egui::Label::new(RichText::new(v).monospace().size(11.0)).truncate());
        });
    };
    row(ui, "Version", env!("CARGO_PKG_VERSION").to_string());
    let show =
        |p: Option<std::path::PathBuf>| p.map_or("-".to_string(), |p| p.display().to_string());
    row(ui, "Data directory", show(crate::paths::dir()));
    row(ui, "Socket", show(ipc::socket_path()));
    row(ui, "Config", show(config::path()));
    row(ui, "Log", show(crate::paths::file(crate::log::FILE_NAME)));
    row(
        ui,
        "LaunchAgent",
        format!(
            "{} · {}",
            launchagent::label(),
            show(launchagent::plist_path())
        ),
    );
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, root: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        while let Ok((ok, msg)) = self.results.try_recv() {
            self.message = Some((ok, msg));
            self.busy = false;
        }
        let v = self.view();
        let mut edits = settings::Edits::default();
        let mut op = None;
        egui::CentralPanel::default().show(root, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let launch_at_login = cfg!(target_os = "macos").then_some(v.installed);
                    settings::general(ui, &mut self.cfg, launch_at_login, &mut edits);
                    settings::capture(ui, &mut self.cfg, &mut edits);
                    self.form.hotkeys(ui, &mut self.cfg, &mut edits);
                    settings::containers(ui, &mut self.cfg, &mut edits);
                    self.form.kludge(ui, &mut self.cfg, &mut edits);
                    self.form.artifactory(ui, &mut self.cfg, &mut edits);
                    self.form.browser(ui, &mut self.cfg, &mut edits);
                    settings::appearance(ui, &mut self.cfg, &mut edits);
                    self.form.help(ui, &self.cfg);
                    self.security.ui(ui);
                    op = self.daemon_section(ui, &v);
                    about_section(ui);
                    ui.add_space(8.0);
                    if let Some((ok, msg)) = &self.message {
                        let c = if *ok {
                            ui.visuals().weak_text_color()
                        } else {
                            Color32::from_rgb(220, 90, 80)
                        };
                        ui.label(RichText::new(msg).size(11.0).color(c));
                    }
                });
        });
        if let Some(on) = edits.launch_at_login {
            op = Some(Op::LaunchAtLogin(on));
        }
        if let Some(op) = op {
            self.run_op(&ctx, op);
        }
        if edits.saved {
            self.message = Some((true, "saved".into()));
            let due = if edits.hotkeys {
                Instant::now()
            } else {
                Instant::now() + RELOAD_DEBOUNCE
            };
            self.reload_due = Some(due);
        }
        if let Some(due) = self.reload_due {
            let now = Instant::now();
            if now >= due {
                self.send_reload(&ctx);
            } else {
                ctx.request_repaint_after(due - now);
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A change made in the last few hundred ms still reaches the daemon.
        if self.reload_due.take().is_some() {
            let r = ipc::request(&Request::Reload);
            say!("settings: reload on close → {r:?}");
        }
    }
}
