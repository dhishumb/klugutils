//! Settings › Security (3.17.0): the recovery key's three actions, as
//! `pluck recovery create | rotate | status` do them.
//!
//! A new secret is shown in a masked view: Ctrl+e reveals it, Ctrl+c
//! copies it without it entering clipboard history (`paste::copy_text(_,
//! false)`, marked so every Pluck daemon skips it), Esc or Close clears
//! it (the text is zeroed on drop). Rotate needs a second press within a
//! few seconds (`cli::Armed`).
//!
//! A key made or rotated here is sealed to at once (3.17.4): the daemon,
//! which holds Pluck's store key, is asked over the socket
//! (`storecli::seal_by_daemon`) on a thread, so this window never reads
//! the Keychain. The section says how it went (and `pluck store seal`
//! when it did not), then reads the status again.

use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Color32, Key, Modifiers, RichText, Ui};
use zeroize::Zeroizing;

use crate::sources::cli::Armed;
use crate::{paste, recovery, settings};

/// A secret on screen, until the view closes.
struct Shown {
    secret: Zeroizing<String>,
    recipient: String,
    revealed: bool,
    rotated: bool,
}

#[derive(Default)]
pub struct Security {
    shown: Option<Shown>,
    armed: Armed,
    lines: Option<Vec<String>>,
    busy: bool,
    message: Option<(bool, String)>,
    status_tx: Option<Sender<Result<Vec<String>, String>>>,
    status_rx: Option<Receiver<Result<Vec<String>, String>>>,
    /// The daemon's seal to a key just made: (sealed, the line).
    seal_rx: Option<Receiver<(bool, String)>>,
    /// A status read was on its way when the seal answered: what it brings
    /// is from before the seal, so it is dropped and read again.
    requery: bool,
}

/// The secret as the masked view shows it: the prefix, then dots.
pub fn masked(secret: &str) -> String {
    let prefix = "AGE-SECRET-KEY-1";
    if secret.starts_with(prefix) {
        format!(
            "{prefix}{}",
            "•".repeat(secret.len().saturating_sub(prefix.len()).min(58))
        )
    } else {
        "•".repeat(secret.len().min(74))
    }
}

impl Security {
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        let (tx, rx) = match (self.status_tx.clone(), self.status_rx.take()) {
            (Some(tx), Some(rx)) => (tx, rx),
            _ => mpsc::channel(),
        };
        self.status_tx = Some(tx.clone());
        self.status_rx = Some(rx);
        self.busy = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::storecli::status_lines());
            ctx.request_repaint();
        });
    }

    fn create(&mut self, rotate: bool, ctx: &egui::Context) {
        let Some(path) = recovery::recipient_path() else {
            self.message = Some((false, "no home directory".into()));
            return;
        };
        match recovery::create_at(&path, rotate) {
            Ok((secret, recipient)) => {
                say!(
                    "settings: recovery key {} (recipient {recipient})",
                    if rotate { "rotated" } else { "created" }
                );
                self.shown = Some(Shown {
                    secret,
                    recipient,
                    revealed: false,
                    rotated: rotate,
                });
                self.message = Some((true, "sealing Pluck's key to it…".into()));
                self.lines = None;
                // The daemon seals with the key it holds; the status is
                // read again once it answers.
                let (tx, rx) = mpsc::channel();
                self.seal_rx = Some(rx);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let r = crate::storecli::seal_by_daemon();
                    say!(
                        "settings: seal on {}: {}",
                        if rotate { "rotate" } else { "create" },
                        if r.0 { "sealed" } else { "not sealed" }
                    );
                    let _ = tx.send(r);
                    ctx.request_repaint();
                });
            }
            Err(e) => self.message = Some((false, e.to_string())),
        }
    }

    fn close(&mut self) {
        // Zeroizing clears the text as it drops.
        self.shown = None;
    }

    /// The section. Returns nothing; its actions are local.
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.status_rx
            && let Ok(r) = rx.try_recv()
        {
            self.busy = false;
            match r {
                // Read before the seal answered: dropped, read again below.
                _ if std::mem::take(&mut self.requery) => {}
                Ok(l) => self.lines = Some(l),
                Err(e) => self.message = Some((false, e)),
            }
        }
        if let Some(rx) = &self.seal_rx
            && let Ok((ok, line)) = rx.try_recv()
        {
            self.seal_rx = None;
            self.message = Some((ok, line));
            self.lines = None;
            self.requery = self.busy;
        }
        settings::heading(ui, "Security");
        // Not while the daemon seals: the status would be read too soon.
        if self.lines.is_none() && !self.busy && self.seal_rx.is_none() {
            self.refresh(&ctx);
        }
        if self.shown.is_some() {
            self.secret_view(ui, &ctx);
        } else {
            let exists = recovery::recipient_path().is_some_and(|p| p.exists());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!exists, egui::Button::new("Create recovery key"))
                    .on_hover_text("A key you keep offline that opens Pluck's store on any Mac")
                    .clicked()
                {
                    self.armed.clear();
                    self.create(false, &ctx);
                }
                let rotate_label = if self.armed_for_rotate() {
                    "Press again to rotate"
                } else {
                    "Rotate recovery key"
                };
                if ui
                    .add_enabled(exists, egui::Button::new(rotate_label))
                    .on_hover_text("A new key pair; old copies still open with the old key")
                    .clicked()
                {
                    if self.armed.confirm("rotate".into()) {
                        self.create(true, &ctx);
                    } else {
                        self.message = Some((true, "press Rotate again to confirm".into()));
                    }
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Status"))
                    .clicked()
                {
                    self.armed.clear();
                    self.refresh(&ctx);
                }
            });
        }
        match &self.lines {
            Some(lines) => {
                for l in lines {
                    settings::note(ui, l.trim_start().to_string());
                }
            }
            None => settings::note(ui, "checking…"),
        }
        if let Some((ok, m)) = &self.message {
            let c = if *ok {
                ui.visuals().weak_text_color()
            } else {
                Color32::from_rgb(220, 90, 80)
            };
            ui.label(RichText::new(m).size(11.0).color(c));
        }
    }

    fn armed_for_rotate(&self) -> bool {
        // Armed has no public peek outside tests; mirror its window.
        self.message
            .as_ref()
            .is_some_and(|(_, m)| m == "press Rotate again to confirm")
    }

    fn secret_view(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let chord = |k: Key| {
            (cfg!(target_os = "macos") && consume(Modifiers::COMMAND, k))
                || consume(Modifiers::CTRL, k)
        };
        let (mut reveal, mut copy, mut close) = (
            chord(Key::E),
            chord(Key::C),
            consume(Modifiers::NONE, Key::Escape),
        );
        let Some(s) = &self.shown else {
            return;
        };
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(
                RichText::new(if s.rotated {
                    "New recovery key: shown once, kept nowhere"
                } else {
                    "Recovery key: shown once, kept nowhere"
                })
                .strong(),
            );
            let text = if s.revealed {
                s.secret.to_string()
            } else {
                masked(&s.secret)
            };
            ui.label(RichText::new(text).monospace());
            settings::note(
                ui,
                "Write it down or put it in a password manager, and keep it offline. \
                 Ctrl+e reveals it, Ctrl+c copies it (not into clipboard history), Esc closes.",
            );
            if s.rotated {
                settings::note(
                    ui,
                    "Older copies, sealed before this rotation, still open with the old key.",
                );
            }
            settings::note(ui, format!("Recipient: {}", s.recipient));
            ui.horizontal(|ui| {
                reveal |= ui
                    .button(if s.revealed { "Hide" } else { "Reveal" })
                    .clicked();
                copy |= ui.button("Copy").clicked();
                close |= ui.button("Close").clicked();
            });
        });
        if reveal && let Some(s) = &mut self.shown {
            s.revealed = !s.revealed;
        }
        if copy && let Some(s) = &self.shown {
            self.message = Some(match paste::copy_text(&s.secret, false) {
                Ok(()) => (true, "copied (not into clipboard history)".into()),
                Err(e) => (false, e),
            });
        }
        if close {
            self.close();
            self.refresh(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_masked_view_shows_only_the_prefix() {
        let (secret, _) = recovery::generate();
        let m = masked(&secret);
        assert!(m.starts_with("AGE-SECRET-KEY-1•"));
        assert!(!m.contains(&secret[16..20]));
        assert_eq!(masked("abc"), "•••");
    }
}
