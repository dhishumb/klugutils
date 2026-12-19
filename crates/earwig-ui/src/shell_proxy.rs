//! "HTTPS proxy for my shells": a toggle for the shared proxy
//! (`earwig_core::Session::shared_proxy`) that shells set up with `earwig
//! shell-init` follow, its state, and the one-time setup line.
//!
//! The widget only draws; the app owns the proxy session and acts on the
//! returned [`ShellProxyAction`].

use egui::{RichText, Ui};

use crate::theme::Tone;

/// Label of the toggle (also its accessibility name).
pub const TOGGLE_LABEL: &str = "HTTPS proxy for my shells";

/// What the shared proxy is doing, as the app sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellProxyState {
    /// Not running. `note` says what was ignored (a stale state file).
    Off { note: Option<String> },
    /// Running in this app.
    Running {
        address: String,
        connections: u64,
        decrypted: u64,
    },
    /// Running in another process (another earwig window, `earwig
    /// proxy`, an app using the SDK). Shown, never touched.
    Elsewhere {
        address: String,
        pid: u32,
        owner: String,
    },
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShellProxyAction {
    /// Start the shared proxy (and show its session).
    Start,
    /// Stop it (shells let go at their next prompt).
    Stop,
    /// Show the proxy's session tab.
    Show,
    /// Copy the setup line to the clipboard.
    CopySetup,
}

/// Everything the panel shows.
#[derive(Clone, Debug)]
pub struct ShellProxyPanel<'a> {
    pub state: &'a ShellProxyState,
    /// The line for the shell's rc file: `eval "$(earwig shell-init zsh)"`.
    pub setup_line: &'a str,
    /// Where it goes: `~/.zshrc`.
    pub rc_file: &'a str,
    /// The user's login shell (`$SHELL`), when known.
    pub login_shell: Option<&'a str>,
    /// Whether earwig can set up that shell (zsh or bash).
    pub shell_supported: bool,
    /// The last start failure.
    pub error: Option<&'a str>,
    /// The setup line was just copied.
    pub copied: bool,
    /// Whether "Shell setup" starts open (the user can toggle it; egui
    /// remembers). Closed suits short windows.
    pub setup_open: bool,
}

/// The proxy's state in one coloured line, for when the panel is folded
/// (`None` when it is off and there is nothing to say).
pub fn shell_proxy_status(state: &ShellProxyState) -> Option<(Tone, String)> {
    match state {
        ShellProxyState::Off { .. } => None,
        ShellProxyState::Running {
            address,
            connections,
            decrypted,
        } => Some((
            Tone::Good,
            format!("on \u{B7} {address} \u{B7} {connections} connections, {decrypted} decrypted"),
        )),
        ShellProxyState::Elsewhere {
            address,
            pid,
            owner,
            ..
        } => Some((
            Tone::Info,
            format!(
                "on in {} \u{B7} {address}",
                if owner.is_empty() {
                    format!("pid {pid}")
                } else {
                    format!("{owner} (pid {pid})")
                }
            ),
        )),
    }
}

/// Draw the panel; returns what the user clicked.
pub fn shell_proxy_panel(ui: &mut Ui, p: &ShellProxyPanel<'_>) -> Option<ShellProxyAction> {
    let mut action = None;
    let elsewhere = matches!(p.state, ShellProxyState::Elsewhere { .. });
    let mut on = !matches!(p.state, ShellProxyState::Off { .. });
    let r = ui
        .add_enabled(!elsewhere, egui::Checkbox::new(&mut on, TOGGLE_LABEL))
        .on_hover_text(
            "Runs earwig's HTTPS proxy on 127.0.0.1 for your shells. A shell set up once \
             (below) and switched on with `earwig-proxy on` sends the commands it starts \
             through it, so their HTTPS is decrypted and shown in a session tab. Turning \
             this off (or quitting earwig) stops it; those shells put their variables \
             back at their next prompt.",
        )
        .on_disabled_hover_text(
            "Another process runs the shared proxy; only one runs at a time. Turn it off \
             there.",
        );
    if r.changed() {
        action = Some(if on {
            ShellProxyAction::Start
        } else {
            ShellProxyAction::Stop
        });
    }
    match p.state {
        ShellProxyState::Off { note } => {
            ui.label(
                RichText::new("Off: shells that ran `earwig-proxy on` connect directly.")
                    .weak()
                    .small(),
            );
            if let Some(n) = note {
                ui.add(egui::Label::new(RichText::new(n).color(Tone::Warn.of(ui)).small()).wrap());
            }
        }
        ShellProxyState::Running {
            address,
            connections,
            decrypted,
        } => {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Running on {address}"))
                        .color(Tone::Good.of(ui))
                        .strong(),
                );
                ui.label(
                    RichText::new(format!("{connections} connections, {decrypted} decrypted"))
                        .weak()
                        .small(),
                );
                if ui
                    .small_button("Show")
                    .on_hover_text("show the proxy's traffic tab")
                    .clicked()
                {
                    action = Some(ShellProxyAction::Show);
                }
            });
        }
        ShellProxyState::Elsewhere {
            address,
            pid,
            owner,
        } => {
            let who = if owner.is_empty() {
                format!("pid {pid}")
            } else {
                format!("{owner}, pid {pid}")
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Running in another earwig process ({who}) on {address}."
                    ))
                    .color(Tone::Info.of(ui)),
                )
                .wrap(),
            );
            ui.label(
                RichText::new("Shells follow that one; its traffic shows there.")
                    .weak()
                    .small(),
            );
        }
    }
    if let Some(e) = p.error {
        ui.add(egui::Label::new(RichText::new(e).color(Tone::Bad.of(ui)).small()).wrap());
    }
    egui::CollapsingHeader::new(RichText::new("Shell setup").small())
        .id_salt("earwig-shell-setup")
        .default_open(p.setup_open)
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("Once, add this line to {}:", p.rc_file))
                    .weak()
                    .small(),
            );
            ui.horizontal(|ui| {
                let copy = if p.copied { "Copied" } else { "Copy" };
                // Button first, so a long line cannot push it out of view.
                if ui
                    .small_button(copy)
                    .on_hover_text("copy the line to the clipboard")
                    .clicked()
                {
                    action = Some(ShellProxyAction::CopySetup);
                }
                ui.add(egui::Label::new(RichText::new(p.setup_line).monospace().small()).wrap());
            });
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Then `earwig-proxy on` in a shell (`off` to stop, `status`). Only \
                         commands started from that shell while the proxy runs are decrypted, \
                         not apps already running or opened from the Finder or Dock.",
                    )
                    .weak()
                    .small(),
                )
                .wrap(),
            );
            match (p.login_shell, p.shell_supported) {
                (Some(sh), true) => {
                    ui.label(
                        RichText::new(format!("Your login shell: {sh}"))
                            .color(Tone::Good.of(ui))
                            .small(),
                    );
                }
                (Some(sh), false) => {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Your login shell is {sh}: earwig sets up zsh and bash only."
                            ))
                            .color(Tone::Warn.of(ui))
                            .small(),
                        )
                        .wrap(),
                    );
                }
                (None, _) => {
                    ui.label(
                        RichText::new("Login shell unknown ($SHELL is not set).")
                            .color(Tone::Warn.of(ui))
                            .small(),
                    );
                }
            }
        });
    action
}
