//! The window's keys (`earwig_ui::keys`: the one table), the `:` command
//! line, Esc, and the one-row hint at the bottom.
//!
//! - Keys never fire while a text box has the keyboard (egui says so),
//!   while a popup is open, or while the command line is open; the help
//!   reads its own keys while it is open.
//! - Esc undoes one thing per press, the newest first: the help's filter
//!   then the help, the command line, Settings, the table's details, its
//!   filter, its selection.

use std::time::{Duration, Instant};

use earwig_core::config::Config;
use earwig_ui::helpview::{About, HelpView};
use earwig_ui::keys::{self, Action, Fed, Outcome, Stroke};
use earwig_ui::settings::SettingsView;
use earwig_ui::{PickerAction, SessionAction};
use egui::{Context, Event, Key, RichText, Ui};

use super::{EarwigApp, Said};

/// How long a message stays on the hint row.
const SAY_FOR: Duration = Duration::from_secs(6);
/// A config problem stays longer: it needs reading.
const SAY_PROBLEM_FOR: Duration = Duration::from_secs(20);

/// The command line while it is open.
#[derive(Debug, Default)]
pub(crate) struct CmdLine {
    pub text: String,
    /// Give the text box the keyboard next frame.
    focus: bool,
    /// The commands that match what is typed.
    hits: Vec<String>,
}

/// The keys typed this frame, taken out of egui's events so no widget
/// behind them also acts on Enter, Esc or Tab.
fn take_strokes(ctx: &Context) -> Vec<Stroke> {
    ctx.input_mut(|i| {
        let mut out = Vec::new();
        i.events.retain(|e| match e {
            Event::Text(t) => {
                let cs: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
                if cs.is_empty() {
                    return true;
                }
                out.extend(cs.into_iter().map(Stroke::Char));
                false
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let s = if (modifiers.mac_cmd || modifiers.command) && *key == Key::Comma {
                    // ⌘, on macOS; ctrl+, elsewhere (egui's `command` is
                    // ctrl there), as the key table writes it.
                    if cfg!(target_os = "macos") {
                        Stroke::Cmd(',')
                    } else {
                        Stroke::Ctrl(',')
                    }
                } else if modifiers.ctrl && !modifiers.mac_cmd {
                    match key.symbol_or_name().chars().next() {
                        Some(c) if key.symbol_or_name().len() == 1 => {
                            Stroke::Ctrl(c.to_ascii_lowercase())
                        }
                        _ => return true,
                    }
                } else if modifiers.is_none() || modifiers.shift_only() {
                    match key {
                        Key::Enter => Stroke::Enter,
                        Key::Escape => Stroke::Esc,
                        Key::Tab if modifiers.is_none() => Stroke::Tab,
                        _ => return true,
                    }
                } else {
                    return true;
                };
                out.push(s);
                false
            }
            _ => true,
        });
        out
    })
}

impl EarwigApp {
    /// A line on the hint row for a few seconds.
    pub(crate) fn say(&mut self, tone: Said, text: impl Into<String>) {
        let long = matches!(tone, Said::Problem);
        self.message = Some((tone, text.into(), Instant::now(), long));
    }

    /// The help, on the topic of where the keyboard is.
    pub(crate) fn open_help(&mut self) {
        let here = match self.sessions.get(self.active) {
            Some(s) => s.here_topic(),
            None => keys::TOPIC_APPS,
        };
        self.help = Some(HelpView::new(Some(here)));
    }

    pub(crate) fn open_settings(&mut self) {
        self.settings = Some(SettingsView::new(&self.conf.cfg));
    }

    /// Read this frame's keys and do what they say.
    pub(crate) fn read_keys(&mut self, ctx: &Context) {
        if let Some(h) = &mut self.help {
            if !h.read_keys(ctx) {
                self.help = None;
            }
            return;
        }
        if self.cmdline.is_some() {
            return;
        }
        if ctx.text_edit_focused() || egui::Popup::is_any_open(ctx) {
            self.keys.reset();
            return;
        }
        for s in take_strokes(ctx) {
            match self.keys.feed(s) {
                Fed::Action(a) => {
                    if a != Action::HintPage {
                        self.hint_page = 0;
                    }
                    if a != Action::Quit {
                        self.quit_armed = None;
                    }
                    self.act_key(a, ctx);
                }
                Fed::Pending => self.hint_page = 0,
                Fed::Cancelled => {}
                Fed::Unbound(k) => self.say(Said::Note, format!("{k} is not a key (? lists them)")),
            }
            // A key may open the help or the command line: they take the
            // rest.
            if self.help.is_some() || self.cmdline.is_some() {
                break;
            }
        }
    }

    pub(crate) fn act_key(&mut self, a: Action, ctx: &Context) {
        match a {
            Action::Help => self.open_help(),
            Action::Settings => self.open_settings(),
            Action::Command => {
                self.cmdline = Some(CmdLine {
                    focus: true,
                    ..Default::default()
                })
            }
            Action::HintPage => self.hint_page += 1,
            Action::ToggleBars => {
                let mut c: Config = self.conf.cfg.clone();
                c.hide_bars = !c.hide_bars;
                let hidden = c.hide_bars;
                self.change_setting("hide_bars", c, ctx);
                self.say(
                    Said::Note,
                    if hidden {
                        "bars hidden: xx shows them"
                    } else {
                        "bars shown"
                    },
                );
            }
            Action::Back => self.escape(),
            Action::Quit => self.quit_key(ctx),
            Action::ProfileCalls => match self.sessions.get_mut(self.active) {
                Some(s) => match s.toggle_profile_calls() {
                    Ok(m) => self.say(Said::Good, m),
                    Err(e) => self.say(Said::Bad, e),
                },
                None => self.say(Said::Note, "no session to profile: open one first"),
            },
            Action::NextSession | Action::PrevSession => {
                let n = self.sessions.len();
                if n == 0 {
                    self.say(Said::Note, "no session open");
                } else {
                    let by = if a == Action::NextSession { 1 } else { n - 1 };
                    self.active = (self.active + by) % n;
                }
            }
            Action::NextView | Action::PrevView | Action::View(_) => {
                let Some(s) = self.sessions.get_mut(self.active) else {
                    self.say(Said::Note, "no session open");
                    return;
                };
                let tabs: Vec<_> = s.tabs().into_iter().map(|t| t.0).collect();
                let at = tabs.iter().position(|t| *t == s.tab).unwrap_or(0);
                let n = tabs.len();
                match a {
                    Action::NextView => s.tab = tabs[(at + 1) % n],
                    Action::PrevView => s.tab = tabs[(at + n - 1) % n],
                    Action::View(k) => match tabs.get(usize::from(k).saturating_sub(1)) {
                        Some(t) => s.tab = *t,
                        None => {
                            let msg = format!("this session has {n} views");
                            self.say(Said::Note, msg);
                        }
                    },
                    _ => {}
                }
            }
            _ => {
                let Some(s) = self.sessions.get_mut(self.active) else {
                    self.say(
                        Said::Note,
                        "no session open: click an app on the left, or :attach",
                    );
                    return;
                };
                match s.table_key(a) {
                    Outcome::Done => {}
                    Outcome::Say(m) => self.say(Said::Note, m),
                    Outcome::Copy(text, what) => {
                        ctx.copy_text(text);
                        self.say(Said::Good, format!("copied the {what}"));
                    }
                }
            }
        }
    }

    /// `q`: Settings, a dialog or an open row's details close first; from
    /// the table it quits as closing the window does (`on_exit` stops the
    /// shells' proxy, dropping the sessions stops what they started).
    /// While a program started here runs (it stops with earwig), the
    /// first `q` says so and a second, next, quits.
    pub(crate) fn quit_key(&mut self, ctx: &Context) {
        if self.settings.is_some() {
            self.settings = None;
            return;
        }
        if let Some(s) = self.sessions.get_mut(self.active) {
            if s.dialog_open() {
                self.say(Said::Note, "a dialog is open: its buttons or Esc close it");
                return;
            }
            if s.close_details() {
                return;
            }
        }
        let started: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| s.session().info().launched && s.session().is_running())
            .map(|s| s.title().to_string())
            .collect();
        if !started.is_empty() && self.quit_armed.is_none() {
            self.quit_armed = Some(Instant::now());
            self.say(
                Said::Note,
                format!(
                    "q again to quit: {} started here stop{} with earwig",
                    started.join(", "),
                    if started.len() == 1 { "s" } else { "" }
                ),
            );
            return;
        }
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Esc: the newest of Settings and the table's details or filter.
    pub(crate) fn escape(&mut self) {
        let table_at = self
            .sessions
            .get_mut(self.active)
            .map_or(0, |s| s.newest_undo());
        if let Some(st) = &self.settings
            && st.opened_at > table_at
        {
            self.settings = None;
            return;
        }
        if let Some(s) = self.sessions.get_mut(self.active)
            && s.back().is_some()
        {
            return;
        }
        self.settings = None;
    }

    /// Run a `:` command line.
    pub(crate) fn run_command(&mut self, line: &str, ctx: &Context) {
        let line = line.trim();
        let (name, arg) = match line.split_once(char::is_whitespace) {
            Some((n, a)) => (n, a.trim()),
            None => (line, ""),
        };
        let session = self.sessions.get_mut(self.active);
        match (name, arg) {
            ("", _) => {}
            ("settings", _) => self.open_settings(),
            ("help", _) => self.open_help(),
            ("run", "") => self.show_last_run(),
            ("run", cmd) => {
                let folder = self.command_run_folder();
                self.handle(PickerAction::Launch {
                    folder,
                    command: cmd.to_string(),
                });
            }
            ("attach", "") => self.say(Said::Note, "usage: :attach PID or :attach NAME"),
            ("attach", what) => self.attach_named(what),
            ("restart", "" | "decrypt" | "inspect") => match session {
                Some(s) => s.run_action(match arg {
                    "decrypt" => SessionAction::RestartDecrypting,
                    "inspect" => SessionAction::RestartInspecting,
                    _ => SessionAction::Restart,
                }),
                None => self.say(Said::Note, "no session to restart: open one first"),
            },
            ("proxy", "on") => {
                self.shells.start(&mut self.sessions, &mut self.active);
                self.say(Said::Note, "HTTPS proxy for my shells: on");
            }
            ("proxy", "off") => {
                self.shells.turn_off(&self.sessions);
                self.say(Said::Note, "HTTPS proxy for my shells: off");
            }
            ("proxy", _) => self.say(Said::Note, "usage: :proxy on or :proxy off"),
            ("profile", "on" | "off") => match session {
                Some(s) => match s.profile_calls(arg == "on") {
                    Ok(m) => self.say(Said::Good, m),
                    Err(e) => self.say(Said::Bad, e),
                },
                None => self.say(Said::Note, "no session to profile: open one first"),
            },
            ("profile", _) => self.say(Said::Note, "usage: :profile on or :profile off"),
            ("close", "") => {
                // As the tab's x: with the bars hidden there is no x.
                if self.sessions.is_empty() {
                    self.say(Said::Note, "no session to close");
                } else {
                    let i = self.active.min(self.sessions.len() - 1);
                    let title = self.sessions[i].title().to_string();
                    self.sessions.remove(i);
                    if self.active >= self.sessions.len() {
                        self.active = self.sessions.len().saturating_sub(1);
                    }
                    self.say(Said::Note, format!("closed {title}"));
                }
            }
            ("close", _) => self.say(Said::Note, "usage: :close (this session's tab)"),
            ("export", file) => match session {
                Some(s) => {
                    let (ok, msg) = s.export_now((!file.is_empty()).then_some(file));
                    self.say(if ok { Said::Good } else { Said::Bad }, msg);
                }
                None => self.say(Said::Note, "no session to export"),
            },
            _ => self.say(
                Said::Bad,
                format!("{line}: not a command (Tab completes; :help lists them)"),
            ),
        }
        let _ = ctx;
    }

    /// `:run` alone: the last command run in this session's folder, shown
    /// in the command line (`:run uv run server.py`); Enter runs it.
    fn show_last_run(&mut self) {
        let folder = self.command_run_folder();
        match self.last_command(&folder) {
            Some(last) => {
                self.cmdline = Some(CmdLine {
                    text: format!("run {}", last.command),
                    focus: true,
                    hits: Vec::new(),
                });
                let names: Vec<String> = last.names.iter().map(|n| format!("{n}=…")).collect();
                self.say(
                    Said::Note,
                    if names.is_empty() {
                        format!("Enter runs it again in {folder}")
                    } else {
                        format!(
                            "Enter runs it again in {folder}; last time also {} (secret-named, \
                             not kept: type it in front)",
                            names.join(" ")
                        )
                    },
                );
            }
            None => self.say(
                Said::Note,
                format!("usage: :run COMMAND (nothing was run in {folder} yet)"),
            ),
        }
    }

    /// `:attach PID|NAME`: a pid, or the one app the list shows by that
    /// name (any case, part of the name will do).
    fn attach_named(&mut self, what: &str) {
        if let Ok(pid) = what.parse::<u32>() {
            self.handle(PickerAction::Open(vec![pid]));
            return;
        }
        let naming = self.picker.naming();
        let w = what.to_lowercase();
        let mut hits: Vec<(u32, String)> = Vec::new();
        for l in self.picker.listeners() {
            let title = l
                .app
                .as_ref()
                .map_or(l.name.as_str(), |a| a.display_title(naming));
            if (title.to_lowercase().contains(&w) || l.name.to_lowercase().contains(&w))
                && !hits.iter().any(|h| h.0 == l.pid)
            {
                hits.push((l.pid, title.to_string()));
            }
        }
        match hits.as_slice() {
            [] => self.say(Said::Bad, format!("no app in the list matches {what:?}")),
            [(pid, _)] => self.handle(PickerAction::Open(vec![*pid])),
            many => {
                let names: Vec<String> = many
                    .iter()
                    .take(5)
                    .map(|(p, t)| format!("{t} ({p})"))
                    .collect();
                self.say(
                    Said::Note,
                    format!(
                        "{} apps match: {}; give a pid",
                        many.len(),
                        names.join(", ")
                    ),
                );
            }
        }
    }

    /// Which program the window shows, for the bottom row while the bars
    /// are hidden: `apiserver (65009) · started here · Traffic · 2/3`
    /// (`ended` once it stopped; the count when there are several tabs).
    pub(crate) fn place(&self) -> String {
        let Some(s) = self.sessions.get(self.active) else {
            return "earwig".to_string();
        };
        let mut out = s.title().to_string();
        if s.recorded().is_some() {
            out.push_str(" · recorded");
        } else if !s.is_running() {
            out.push_str(" · ended");
        } else if s.session().info().launched {
            out.push_str(" · started here");
        }
        out.push_str(" · ");
        out.push_str(s.tab_name());
        if self.sessions.len() > 1 {
            out.push_str(&format!(" · {}/{}", self.active + 1, self.sessions.len()));
        }
        out
    }

    /// The bottom row: the command line when open, else the hint (with a
    /// message, or where you are when the bars are hidden).
    pub(crate) fn bottom_row(&mut self, ui: &mut Ui) {
        if self.cmdline.is_some() {
            self.command_line(ui);
            return;
        }
        if let Some((_, _, at, long)) = &self.message
            && at.elapsed() > if *long { SAY_PROBLEM_FOR } else { SAY_FOR }
        {
            self.message = None;
        }
        let left = self
            .message
            .as_ref()
            .map(|(tone, text, _, _)| (tone.tone(), text.as_str()));
        let mut pages = 1;
        ui.horizontal(|ui| {
            // The tab strips are hidden: where you are, always.
            if self.conf.cfg.hide_bars {
                let place = self.place();
                ui.label(RichText::new(place).monospace().small().strong())
                    .on_hover_text("the session shown (J and K change it), and its view");
                ui.add_space(8.0);
            }
            pages = earwig_ui::hint::hint_row(ui, self.keys.pending(), self.hint_page, left);
        });
        if self.hint_page >= pages {
            self.hint_page = 0;
        }
    }

    fn command_line(&mut self, ui: &mut Ui) {
        let id = egui::Id::new("earwig-command-line");
        let mut run = None;
        let mut close = false;
        let Some(c) = &mut self.cmdline else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(":").monospace().strong());
            // Tab completes: taken before the text box would move focus.
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab)) {
                let (t, hits) = keys::complete(&c.text);
                c.text = t;
                c.hits = hits;
                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                    let end = egui::text::CCursor::new(c.text.chars().count());
                    st.cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    st.store(ui.ctx(), id);
                }
            }
            let r = ui.add(
                egui::TextEdit::singleline(&mut c.text)
                    .id(id)
                    // Tab completes here; it does not move the keyboard on.
                    .lock_focus(true)
                    .font(egui::TextStyle::Monospace)
                    .desired_width((ui.available_width() * 0.5).max(160.0))
                    .hint_text(
                        "settings, help, run, attach, restart, proxy, export (Tab completes)",
                    ),
            );
            if std::mem::take(&mut c.focus) {
                r.request_focus();
                // At the end of what is there (`:run` alone fills it in).
                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                    let end = egui::text::CCursor::new(c.text.chars().count());
                    st.cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    st.store(ui.ctx(), id);
                }
            }
            if r.changed() {
                c.hits = keys::complete(&c.text).1;
            }
            if !c.text.is_empty() && !c.hits.is_empty() {
                ui.label(RichText::new(c.hits.join("  ")).monospace().weak());
            }
            if r.lost_focus() {
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    run = Some(c.text.clone());
                }
                close = true;
            }
        });
        if close {
            self.cmdline = None;
        }
        if let Some(line) = run {
            let ctx = ui.ctx().clone();
            self.run_command(&line, &ctx);
        }
    }

    /// Help and Settings, when open.
    pub(crate) fn windows(&mut self, ctx: &Context) {
        if let Some(h) = &mut self.help {
            let about = About {
                version: env!("CARGO_PKG_VERSION"),
                caps: &self.caps,
            };
            if !h.show(ctx, &about) {
                self.help = None;
            }
        }
        if let Some(s) = &mut self.settings {
            let path = self.conf.path.clone();
            let (changed, open) = s.show(
                ctx,
                &self.conf.cfg,
                path.as_deref(),
                self.conf.problem.as_deref(),
            );
            if !open {
                self.settings = None;
            }
            if let Some((name, cfg)) = changed {
                self.change_setting(name, cfg, ctx);
            }
        }
    }
}
