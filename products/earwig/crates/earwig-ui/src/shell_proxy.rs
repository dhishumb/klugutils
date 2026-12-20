//! "HTTPS proxy for my shells": the one toggle for the shared proxy
//! (`earwig_core::Session::shared_proxy`) that every shell with earwig's
//! integration follows at its next prompt, its state, and whether the
//! integration is installed (with Install / Remove).
//!
//! The widget only draws; the app owns the proxy session and the rc files
//! (`earwig_core::proxy::rc`) and acts on the returned
//! [`ShellProxyAction`].

use egui::{RichText, Ui};

use crate::theme::Tone;

/// Label of the toggle (also its accessibility name).
pub const TOGGLE_LABEL: &str = "HTTPS proxy for my shells";
/// Label of the button that installs the shell integration.
pub const INSTALL_LABEL: &str = "Install shell integration";
/// Label of the button that removes it.
pub const REMOVE_LABEL: &str = "Remove";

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
    /// Running in another process (`earwig proxy on`, another earwig
    /// window, an app using the SDK). Unticking asks it to stop.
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
    /// Stop it, wherever it runs (shells let go at their next prompt).
    Stop,
    /// Show the proxy's session tab.
    Show,
    /// Copy the manual setup line to the clipboard.
    CopySetup,
    /// Install the shell integration (no sudo).
    InstallShell,
    /// Remove the shell integration.
    RemoveShell,
}

/// Whether shells are set up to follow the toggle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellIntegration {
    /// The rc files that have earwig's block (`~/.zshrc`).
    pub installed_in: Vec<String>,
    /// Where Install writes (`~/.zshrc`).
    pub install_to: String,
    /// Why the rc files cannot be read or changed, if they cannot.
    pub problem: Option<String>,
}

impl ShellIntegration {
    pub fn installed(&self) -> bool {
        !self.installed_in.is_empty()
    }
}

/// Everything the panel shows.
#[derive(Clone, Debug)]
pub struct ShellProxyPanel<'a> {
    pub state: &'a ShellProxyState,
    /// Whether shells follow the toggle.
    pub integration: &'a ShellIntegration,
    /// What Install or Remove just did ("Added the earwig block to
    /// ~/.zshrc").
    pub message: Option<&'a str>,
    /// The manual line for the shell's rc file: `eval "$(earwig shell-init
    /// zsh --default-on)"`.
    pub setup_line: &'a str,
    /// Where it goes: `~/.zshrc`.
    pub rc_file: &'a str,
    /// The user's login shell (`$SHELL`), when known.
    pub login_shell: Option<&'a str>,
    /// Whether earwig can set up that shell (zsh or bash).
    pub shell_supported: bool,
    /// The last failure.
    pub error: Option<&'a str>,
    /// The setup line was just copied.
    pub copied: bool,
    /// Whether "Details" starts open (the user can toggle it; egui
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

fn small(ui: &mut Ui, text: &str, tone: Option<Tone>) {
    let mut t = RichText::new(text).small();
    t = match tone {
        Some(tone) => t.color(tone.of(ui)),
        None => t.weak(),
    };
    ui.add(egui::Label::new(t).wrap());
}

/// Draw the panel; returns what the user clicked.
pub fn shell_proxy_panel(ui: &mut Ui, p: &ShellProxyPanel<'_>) -> Option<ShellProxyAction> {
    let mut action = None;
    let mut on = !matches!(p.state, ShellProxyState::Off { .. });
    let r = ui.checkbox(&mut on, TOGGLE_LABEL).on_hover_text(
        "Runs earwig's HTTPS proxy on 127.0.0.1. Every shell with earwig's integration \
             sends the commands it starts through it from its next prompt, so their HTTPS is \
             decrypted and shown in a tab. Off (or quitting earwig): those shells put their \
             own proxy settings back at their next prompt. Remembered for the next start.",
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
            small(
                ui,
                "Off: shells connect directly, with their own settings.",
                None,
            );
            if let Some(n) = note {
                small(ui, n, Some(Tone::Warn));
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
                    RichText::new(format!("Running in another process ({who}) on {address}."))
                        .color(Tone::Info.of(ui)),
                )
                .wrap(),
            );
            small(
                ui,
                "Shells follow it; its traffic shows there. Untick to turn it off.",
                None,
            );
        }
    }
    // Whether the toggle reaches any shell.
    let i = p.integration;
    if let Some(problem) = &i.problem {
        small(ui, problem, Some(Tone::Warn));
    } else if i.installed() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Shells follow it: set up in {}",
                    i.installed_in.join(", ")
                ))
                .small()
                .color(Tone::Good.of(ui)),
            );
            if ui
                .small_button(REMOVE_LABEL)
                .on_hover_text(format!(
                    "take earwig's marked block out of {} (nothing else changes)",
                    i.installed_in.join(", ")
                ))
                .clicked()
            {
                action = Some(ShellProxyAction::RemoveShell);
            }
        });
    } else {
        small(
            ui,
            "Shells are not set up: the toggle reaches only shells with earwig's integration.",
            Some(Tone::Warn),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(INSTALL_LABEL)
                .on_hover_text(format!(
                    "add a marked block to {} that loads earwig's prompt hook (no sudo; \
                     `earwig uninstall --shell-only` or Remove takes it out)",
                    i.install_to
                ))
                .clicked()
            {
                action = Some(ShellProxyAction::InstallShell);
            }
            ui.label(
                RichText::new(format!("adds a block to {}", i.install_to))
                    .weak()
                    .small(),
            );
        });
    }
    if let Some(m) = p.message {
        small(ui, m, Some(Tone::Good));
    }
    if let Some(e) = p.error {
        small(ui, e, Some(Tone::Bad));
    }
    egui::CollapsingHeader::new(RichText::new("Details").small())
        .id_salt("earwig-shell-setup")
        .default_open(p.setup_open)
        .show(ui, |ui| {
            small(
                ui,
                if cfg!(target_os = "macos") {
                    "Only commands started from a set-up shell while the proxy runs are decrypted, \
                     not apps already running or opened from the Finder or Dock."
                } else {
                    "Only commands started from a set-up shell while the proxy runs are decrypted, \
                     not apps already running or opened from the desktop's menus."
                },
                None,
            );
            small(
                ui,
                "Without the window: `earwig proxy on` / `earwig proxy off`. One shell only: \
                 `earwig-proxy off` (or `on`).",
                None,
            );
            ui.label(
                RichText::new(format!("By hand instead, in {}:", p.rc_file))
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
            match (p.login_shell, p.shell_supported) {
                (Some(sh), true) => small(ui, &format!("Your login shell: {sh}"), Some(Tone::Good)),
                (Some(sh), false) => small(
                    ui,
                    &format!("Your login shell is {sh}: earwig sets up zsh and bash only."),
                    Some(Tone::Warn),
                ),
                (None, _) => small(
                    ui,
                    "Login shell unknown ($SHELL is not set).",
                    Some(Tone::Warn),
                ),
            }
        });
    action
}
