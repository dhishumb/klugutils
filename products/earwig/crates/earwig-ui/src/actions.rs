//! What a session view offers when earwig cannot see something: restart
//! the program under earwig, tap incoming requests, enable full capture.
//! The dialogs ask first and run the slow part on a background thread.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use earwig_core::admin::{AdminOutcome, AdminRunner, EnableCapture, WHY_PASSWORD, outcome_message};
use earwig_core::overview::{ProcessOverview, StdStream, StreamKind};
use earwig_core::{RestartOptions, RestartPlan, Session, SessionOptions, TapStatus};
use egui::{RichText, Ui};

use crate::badge::panel_tint;
use crate::theme::Tone;

/// What the user asked for from a banner, the Overview or the Logs tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAction {
    /// Open the restart dialog.
    Restart,
    /// Open the restart dialog with HTTPS decryption ticked.
    RestartDecrypting,
    /// Open the restart dialog with Node's inspector ticked.
    RestartInspecting,
    StartTap,
    StopTap,
    /// Open the enable-capture dialog.
    EnableCapture,
}

/// A coloured box for a banner or an explanation.
pub fn callout<R>(ui: &mut Ui, tone: Tone, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .fill(panel_tint(ui, tone))
        .stroke(egui::Stroke::new(1.0, tone.of(ui).gamma_multiply(0.5)))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The tap's line while it runs: where to send requests, a copy button,
/// counts, stop. Returns Stop when pressed.
pub fn tap_running(ui: &mut Ui, t: &TapStatus, live: bool) -> Option<SessionAction> {
    let mut action = None;
    let url = t.url().unwrap_or_default();
    let app = t
        .upstream
        .as_deref()
        .and_then(|u| u.rsplit(':').next())
        .unwrap_or("?");
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Tapping incoming requests:")
                .color(Tone::Teal.of(ui))
                .strong(),
        );
        ui.label(format!("send them to {url} instead of :{app}"));
        if ui
            .small_button("Copy")
            .on_hover_text("copy the tap's address")
            .clicked()
        {
            ui.ctx().copy_text(url.clone());
        }
        ui.label(
            RichText::new(format!(
                "{} connections, {} requests",
                t.connections, t.requests
            ))
            .weak(),
        );
        if live && ui.small_button("Stop tap").clicked() {
            action = Some(SessionAction::StopTap);
        }
    });
    if let Some(e) = &t.error {
        ui.label(RichText::new(e).color(Tone::Bad.of(ui)));
    }
    action
}

/// The reduced-mode banner of the Traffic tab: what is shown, what is
/// missing, and the three ways to see more.
pub fn reduced_banner(
    ui: &mut Ui,
    access_rows: usize,
    tap: Option<&TapStatus>,
    launched: bool,
    live: bool,
) -> Option<SessionAction> {
    let mut action = None;
    callout(ui, Tone::Warn, |ui| {
        ui.label(
            RichText::new("No packet capture: earwig cannot read this app's traffic directly.")
                .color(Tone::Warn.of(ui))
                .strong(),
        );
        let now = if access_rows > 0 {
            "Shown: requests from the app's access log (method, path, status) and tapped requests."
        } else if tap.is_some_and(|t| t.running) {
            "Shown: requests sent through the tap, in full."
        } else {
            "Shown: connections from socket polling (addresses and byte counts)."
        };
        ui.label(now);
        ui.label(
            RichText::new(
                "Missing: headers and bodies of requests that do not go through the tap, \
                 outgoing calls, TLS hostnames.",
            )
            .weak(),
        );
        if let Some(t) = tap.filter(|t| t.running)
            && let Some(a) = tap_running(ui, t, live)
        {
            action = Some(a);
        }
        if !live {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Enable full capture")
                .on_hover_text(
                    "a one-time setup (administrator password) that lets earwig read \
                     network packets: every request and response, in and out",
                )
                .clicked()
            {
                action = Some(SessionAction::EnableCapture);
            }
            if !tap.is_some_and(|t| t.running)
                && ui
                    .button("Tap incoming requests")
                    .on_hover_text(
                        "listen on a new local port and relay to the app, decoding every \
                         request and response sent there (no password, nothing changes \
                         for clients that keep using the app's own port)",
                    )
                    .clicked()
            {
                action = Some(SessionAction::StartTap);
            }
            if !launched {
                if ui
                    .button("Restart under earwig with HTTPS decryption")
                    .on_hover_text(
                        "stop the program and start it again under earwig, through its \
                         local HTTPS proxy: its outgoing HTTPS calls are decrypted and its \
                         output is read (asks first)",
                    )
                    .clicked()
                {
                    action = Some(SessionAction::RestartDecrypting);
                }
                crate::lead::command_note(ui, SessionAction::RestartDecrypting);
            }
        });
    });
    action
}

fn where_it_goes(s: &StdStream) -> String {
    match s.kind {
        StreamKind::Terminal => format!(
            "This app prints to its terminal ({}).",
            s.path.as_deref().unwrap_or("a tty")
        ),
        StreamKind::Pipe => format!(
            "This app's output goes into a pipe{}.",
            s.peer
                .as_ref()
                .map(|p| format!(" to {}", p.label()))
                .unwrap_or_default()
        ),
        StreamKind::Null => "This app discards its output (/dev/null).".into(),
        _ => String::new(),
    }
}

/// The Logs tab's explanation for an attached program whose output earwig
/// cannot read (terminal, pipe, /dev/null). `None` when it can be read.
pub fn logs_explainer(
    ui: &mut Ui,
    o: &ProcessOverview,
    compact: bool,
    live: bool,
    unified: &mut Option<bool>,
) -> Option<SessionAction> {
    let p = &o.process;
    let s = [&p.stdout, &p.stderr].into_iter().find(|s| {
        matches!(
            s.kind,
            StreamKind::Terminal | StreamKind::Pipe | StreamKind::Null
        )
    })?;
    let mut action = None;
    callout(ui, Tone::Info, |ui| {
        let head = where_it_goes(s);
        let why = match s.kind {
            StreamKind::Terminal if cfg!(target_os = "linux") => {
                "Linux does not let another program read that."
            }
            StreamKind::Terminal => "macOS does not let another program read that.",
            StreamKind::Pipe => "earwig cannot read from another program's pipe.",
            _ => "Nothing is left to read.",
        };
        if compact {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&head).strong());
                ui.label(why);
                if live && ui.small_button("Restart under earwig").clicked() {
                    action = Some(SessionAction::Restart);
                }
            });
        } else {
            ui.label(RichText::new(&head).strong().size(15.0));
            ui.label(format!(
                "{why} To see its output here, restart it under earwig."
            ));
            ui.add_space(4.0);
            if live {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(RichText::new("Restart under earwig").strong())
                        .on_hover_text(
                            "stop it and start it again with the same command, folder and \
                             environment, with its output going to earwig (asks first)",
                        )
                        .clicked()
                    {
                        action = Some(SessionAction::Restart);
                    }
                });
            }
        }
        if let Some(on) = unified.as_mut() {
            ui.checkbox(
                on,
                "Also follow the macOS unified log (os_log messages, not its output)",
            )
            .on_hover_text(
                "a secondary source: what the program sends to Apple's logging system; \
                 most servers send nothing there",
            );
        }
    });
    action
}

/// The restart dialog's state.
#[derive(Default)]
pub enum RestartFlow {
    #[default]
    Closed,
    /// Shown, waiting for the user.
    Confirm {
        plan: Box<RestartPlan>,
        decrypt: bool,
        malloc: bool,
        /// Open Node's inspector in every node process.
        inspect: bool,
    },
    /// Could not plan (another user's process, a system one, ...).
    Refused(String),
    Running {
        what: String,
        rx: Receiver<Result<Session, String>>,
    },
    Failed(String),
}

/// What the restart dialog produced this frame.
pub enum RestartOutcome {
    None,
    /// The new session, to replace the old one in place.
    Restarted(Box<Session>),
}

impl RestartFlow {
    pub fn is_open(&self) -> bool {
        !matches!(self, RestartFlow::Closed)
    }

    /// Plan for `session` and open the dialog, with HTTPS decryption
    /// and Node's inspector ticked as asked.
    pub fn open(&mut self, session: &Session, decrypt: bool, inspect: bool) {
        *self = match session.restart_plan() {
            Ok(plan) => RestartFlow::Confirm {
                plan: Box::new(plan),
                decrypt,
                malloc: false,
                inspect,
            },
            Err(e) => RestartFlow::Refused(e.to_string()),
        };
    }

    /// Open with a given plan (demos, screenshots).
    pub fn open_with(&mut self, plan: RestartPlan, decrypt: bool) {
        *self = RestartFlow::Confirm {
            plan: Box::new(plan),
            decrypt,
            malloc: false,
            inspect: false,
        };
    }

    /// Draw the dialog (when open) and collect a finished restart.
    pub fn show(&mut self, ui: &mut Ui, session_opts: SessionOptions) -> RestartOutcome {
        if let RestartFlow::Running { rx, .. } = self {
            match rx.try_recv() {
                Ok(Ok(s)) => {
                    *self = RestartFlow::Closed;
                    return RestartOutcome::Restarted(Box::new(s));
                }
                Ok(Err(e)) => *self = RestartFlow::Failed(e),
                Err(TryRecvError::Empty) => ui.ctx().request_repaint(),
                Err(TryRecvError::Disconnected) => {
                    *self = RestartFlow::Failed("the restart stopped unexpectedly".into())
                }
            }
        }
        if !self.is_open() {
            return RestartOutcome::None;
        }
        let mut close = false;
        let mut start: Option<(RestartPlan, RestartOptions)> = None;
        let modal = egui::Modal::new(egui::Id::new("earwig-restart")).show(ui.ctx(), |ui| {
            ui.set_max_width(620.0);
            ui.heading("Restart under earwig");
            ui.add_space(4.0);
            match self {
                RestartFlow::Closed => {}
                RestartFlow::Refused(why) => {
                    ui.label(RichText::new(format!("Cannot restart it: {why}")).color(Tone::Bad.of(ui)));
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                RestartFlow::Failed(why) => {
                    ui.label(RichText::new(format!("Restart failed: {why}")).color(Tone::Bad.of(ui)));
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                RestartFlow::Running { what, .. } => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(what.as_str());
                    });
                }
                RestartFlow::Confirm {
                    plan,
                    decrypt,
                    malloc,
                    inspect,
                } => {
                    ui.label(format!(
                        "This stops {} and starts it again under earwig, so its output \
                         shows here.",
                        plan.target.label()
                    ));
                    ui.label(RichText::new(&plan.why).weak());
                    ui.add_space(6.0);
                    egui::Grid::new("restart-plan")
                        .num_columns(2)
                        .spacing([10.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Stops").strong());
                            ui.label(format!(
                                "{} (SIGTERM, then SIGKILL if still running after 8 s)",
                                plan.chain
                                    .iter()
                                    .rev()
                                    .map(|p| p.label())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                            ui.end_row();
                            ui.label(RichText::new("Runs").strong());
                            ui.add(
                                egui::Label::new(RichText::new(plan.command_line()).monospace())
                                    .wrap(),
                            );
                            ui.end_row();
                            ui.label(RichText::new("Program").strong());
                            ui.add(egui::Label::new(RichText::new(&plan.executable).monospace()).wrap());
                            ui.end_row();
                            ui.label(RichText::new("In").strong());
                            ui.add(egui::Label::new(RichText::new(&plan.cwd).monospace()).wrap());
                            ui.end_row();
                            ui.label(RichText::new("Environment").strong());
                            let mut env = format!(
                                "the same {} variables",
                                plan.env_names.len()
                            );
                            for (k, v) in &plan.env_added {
                                env.push_str(&format!(", plus {k}={v}"));
                            }
                            ui.label(env).on_hover_text(plan.env_names.join("\n"));
                            ui.end_row();
                            if !plan.ports.is_empty() {
                                ui.label(RichText::new("Ports").strong());
                                ui.label(format!(
                                    "waits for {} to be free first",
                                    plan.ports
                                        .iter()
                                        .map(u16::to_string)
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                                ui.end_row();
                            }
                        });
                    for w in &plan.warnings {
                        ui.label(RichText::new(w).color(Tone::Warn.of(ui)));
                    }
                    ui.add_space(6.0);
                    ui.label(
                        "The terminal it runs in now will show that it ended. From then on it \
                         runs inside earwig and stops when you close this tab or quit earwig.",
                    );
                    ui.add_space(6.0);
                    ui.checkbox(decrypt, "Decrypt HTTPS (launch through proxy)")
                        .on_hover_text(
                            "start it through earwig's local HTTPS proxy with proxy and CA \
                             variables for this program only; nothing system-wide changes",
                        );
                    ui.checkbox(malloc, "Record allocation stacks (slower)")
                        .on_hover_text("start it with MallocStackLogging=1 for the Whole program tab's allocation sites");
                    ui.checkbox(inspect, "Open Node's inspector (profile its JavaScript per call)")
                        .on_hover_text(
                            "adds --inspect=127.0.0.1:0 to NODE_OPTIONS for this program only: \
                             each node process opens V8's inspector on a free loopback port, \
                             which earwig samples. Other programs on this machine can reach that \
                             port too while it runs.",
                        );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new("Stop and restart").strong())
                            .clicked()
                        {
                            start = Some((
                                (**plan).clone(),
                                RestartOptions {
                                    proxy: *decrypt,
                                    malloc_stacks: *malloc,
                                    node_inspect: *inspect,
                                    ..RestartOptions::default()
                                },
                            ));
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if modal.should_close() && !matches!(self, RestartFlow::Running { .. }) {
            close = true;
        }
        if close {
            *self = RestartFlow::Closed;
        }
        if let Some((plan, opts)) = start {
            let (tx, rx) = mpsc::channel();
            let what = format!("Stopping {} and starting it again...", plan.target.label());
            let _ = thread::Builder::new()
                .name("earwig-restart".into())
                .spawn(move || {
                    let r = earwig_core::restart_process(&plan, &opts, session_opts)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(r);
                });
            *self = RestartFlow::Running { what, rx };
        }
        RestartOutcome::None
    }
}

/// The enable-capture dialog's state.
#[derive(Default)]
pub enum CaptureFlow {
    #[default]
    Closed,
    Confirm(Box<EnableCapture>),
    Running(Receiver<(AdminOutcome, String)>),
    Done {
        ok: bool,
        message: String,
    },
}

impl CaptureFlow {
    pub fn is_open(&self) -> bool {
        !matches!(self, CaptureFlow::Closed)
    }

    pub fn open(&mut self) {
        *self = match EnableCapture::new(None) {
            Ok(e) => CaptureFlow::Confirm(Box::new(e)),
            Err(e) => CaptureFlow::Done {
                ok: false,
                message: e,
            },
        };
    }

    /// Draw the dialog. `runner` shows macOS's administrator prompt (a
    /// fake one in tests).
    pub fn show(&mut self, ui: &mut Ui, runner: &Arc<dyn AdminRunner + Send + Sync>) {
        if let CaptureFlow::Running(rx) = self {
            match rx.try_recv() {
                Ok((outcome, message)) => {
                    *self = CaptureFlow::Done {
                        ok: matches!(outcome, AdminOutcome::Done(_)),
                        message,
                    }
                }
                Err(TryRecvError::Empty) => ui.ctx().request_repaint(),
                Err(TryRecvError::Disconnected) => {
                    *self = CaptureFlow::Done {
                        ok: false,
                        message: "the administrator prompt stopped unexpectedly".into(),
                    }
                }
            }
        }
        if !self.is_open() {
            return;
        }
        let mut close = false;
        let mut go: Option<EnableCapture> = None;
        let modal = egui::Modal::new(egui::Id::new("earwig-enable-capture")).show(ui.ctx(), |ui| {
            ui.set_max_width(620.0);
            ui.heading("Enable full capture");
            ui.add_space(4.0);
            match self {
                CaptureFlow::Closed => {}
                CaptureFlow::Confirm(plan) if !earwig_core::admin::IN_WINDOW => {
                    // Linux: no prompt of the system's to show; sudo asks
                    // in a terminal.
                    ui.label(earwig_core::admin::why_password());
                    ui.add_space(6.0);
                    ui.label(RichText::new("What it does (once, as root):").strong());
                    for line in plan.summary() {
                        ui.label(format!("  - {line}"));
                    }
                    ui.add_space(6.0);
                    ui.label("In a terminal, run:");
                    ui.add(
                        egui::Label::new(
                            RichText::new(earwig_core::admin::TERMINAL_COMMAND)
                                .monospace()
                                .strong(),
                        )
                        .selectable(true),
                    );
                    ui.label(
                        RichText::new(
                            "(or `./klug admin earwig` from klugutils). Then attach again to capture packets.",
                        )
                        .weak(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Copy the command").clicked() {
                            ui.ctx()
                                .copy_text(earwig_core::admin::TERMINAL_COMMAND.to_string());
                        }
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                }
                CaptureFlow::Confirm(plan) => {
                    ui.label(WHY_PASSWORD);
                    ui.add_space(6.0);
                    ui.label(RichText::new("What it does (once, as root):").strong());
                    for line in plan.summary() {
                        ui.label(format!("  - {line}"));
                    }
                    ui.add_space(4.0);
                    egui::CollapsingHeader::new("The script that runs as root")
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&plan.script).monospace().small(),
                                        )
                                        .selectable(true),
                                    );
                                });
                        });
                    ui.label(
                        RichText::new(
                            "Cancel in macOS's prompt changes nothing. Afterwards you may need to \
                             log out and back in.",
                        )
                        .weak(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new("Enable (macOS asks for your password)").strong())
                            .clicked()
                        {
                            go = Some((**plan).clone());
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                CaptureFlow::Running(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Waiting for macOS's administrator prompt...");
                    });
                }
                CaptureFlow::Done { ok, message } => {
                    let tone = if *ok { Tone::Good } else { Tone::Warn };
                    ui.label(RichText::new(message.as_str()).color(tone.of(ui)));
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
            }
        });
        if modal.should_close() && !matches!(self, CaptureFlow::Running(_)) {
            close = true;
        }
        if close {
            *self = CaptureFlow::Closed;
        }
        if let Some(plan) = go {
            let (tx, rx) = mpsc::channel();
            let runner = Arc::clone(runner);
            let _ = thread::Builder::new()
                .name("earwig-enable-capture".into())
                .spawn(move || {
                    let outcome = plan.run(runner.as_ref());
                    let after = earwig_core::install::status(Some(&plan.user));
                    let msg = outcome_message(&outcome, &after);
                    let _ = tx.send((outcome, msg));
                });
            *self = CaptureFlow::Running(rx);
        }
    }
}
