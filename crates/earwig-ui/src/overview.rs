//! The Overview tab: what the process is (command, folder, where its
//! output goes), what it uses (CPU, memory, descriptors, with recent
//! history), its ports and connections, its runtime, project and git
//! state, and its environment's variable names.

use std::time::{Duration, Instant};

use earwig_core::overview::{EnvVar, ProcessOverview, ResourceSample, StdStream, StreamKind};
use earwig_core::table::{date_time, human_bytes, human_duration};
use earwig_core::{Session, TapStatus, now_ms};
use egui::{RichText, Ui, Vec2};

use crate::actions::{SessionAction, tap_running};
use crate::badge::{badge, runtime_tone, sparkline};
use crate::theme::Tone;

/// How often the overview is read from the session.
const REFRESH: Duration = Duration::from_millis(1000);

#[derive(Default)]
pub struct OverviewView {
    cached: Option<ProcessOverview>,
    history: Vec<ResourceSample>,
    fetched: Option<Instant>,
    /// Environment values, once asked for.
    env: Option<Result<Vec<EnvVar>, String>>,
    env_filter: String,
}

fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(14.0));
        ui.add_space(2.0);
        add(ui);
    });
    ui.add_space(6.0);
}

fn row(ui: &mut Ui, key: &str, value: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(key).weak());
    value(ui);
    ui.end_row();
}

fn mono(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).monospace())
            .wrap()
            .selectable(true),
    );
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).weak().italics()).wrap());
}

fn stream_tone(s: &StdStream) -> Tone {
    match s.kind {
        StreamKind::File => Tone::Good,
        StreamKind::Terminal | StreamKind::Pipe => Tone::Warn,
        StreamKind::Null | StreamKind::Closed => Tone::Muted,
        _ => Tone::Info,
    }
}

impl OverviewView {
    fn refresh(&mut self, session: &Session) {
        if self.fetched.is_some_and(|t| t.elapsed() < REFRESH) {
            return;
        }
        self.fetched = Some(Instant::now());
        if let Some(o) = session.overview() {
            self.cached = Some(o);
        }
        self.history = session.resource_history();
    }

    /// The latest overview (for the Logs tab's explanation).
    pub fn latest(&mut self, session: &Session) -> Option<&ProcessOverview> {
        self.refresh(session);
        self.cached.as_ref()
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        live: bool,
        launched: bool,
        reduced: bool,
        tap: Option<&TapStatus>,
    ) -> Option<SessionAction> {
        self.refresh(session);
        let Some(o) = self.cached.clone() else {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                if live {
                    ui.spinner();
                    ui.label(RichText::new("Reading the process...").weak());
                } else {
                    ui.label(
                        RichText::new(
                            "This recording has no overview (exported by an older earwig).",
                        )
                        .weak(),
                    );
                }
            });
            return None;
        };
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                action = self.header(ui, &o, live, launched, reduced, tap);
                ui.add_space(6.0);
                let wide = ui.available_width() > 900.0;
                if wide {
                    ui.columns(2, |cols| {
                        self.process(&mut cols[0], &o);
                        self.env(&mut cols[0], &o, session, live);
                        self.resources(&mut cols[1], &o);
                        self.network(&mut cols[1], &o);
                        self.code(&mut cols[1], &o);
                    });
                } else {
                    self.process(ui, &o);
                    self.resources(ui, &o);
                    self.network(ui, &o);
                    self.code(ui, &o);
                    self.env(ui, &o, session, live);
                }
            });
        action
    }

    fn header(
        &self,
        ui: &mut Ui,
        o: &ProcessOverview,
        live: bool,
        launched: bool,
        reduced: bool,
        tap: Option<&TapStatus>,
    ) -> Option<SessionAction> {
        let mut action = None;
        let p = &o.process;
        ui.horizontal_wrapped(|ui| {
            if let Some(rt) = &o.code.runtime {
                let label = match &rt.version {
                    Some(v) => format!("{} {v}", rt.kind.label()),
                    None => rt.kind.label().to_string(),
                };
                badge(ui, &label, runtime_tone(rt.kind), false);
            }
            ui.label(RichText::new(&p.name).strong().size(16.0));
            ui.label(RichText::new(format!("pid {}", p.pid)).weak());
            if let Some(pr) = &o.code.project {
                ui.label(
                    RichText::new(format!("project {}", pr.name.as_deref().unwrap_or("?")))
                        .color(Tone::Info.of(ui)),
                );
                if let Some(g) = &pr.git
                    && let Some(b) = &g.branch
                {
                    let mut t = format!("{b} {}", g.commit.as_deref().unwrap_or(""));
                    if g.dirty == Some(true) {
                        t.push_str(" (modified)");
                    }
                    ui.label(RichText::new(t.trim_end()).color(Tone::Purple.of(ui)));
                }
            }
            for f in &o.code.frameworks {
                badge(ui, f, Tone::Teal, false);
            }
            if !live {
                ui.label(RichText::new(format!("as of {}", date_time(o.ts_ms))).weak());
            }
        });
        // Output that cannot be read, and the ways to see more.
        let unreadable = [&p.stdout, &p.stderr].into_iter().find(|s| {
            matches!(
                s.kind,
                StreamKind::Terminal | StreamKind::Pipe | StreamKind::Null
            )
        });
        if live {
            ui.horizontal_wrapped(|ui| {
                if !launched && let Some(s) = unreadable {
                    ui.label(
                        RichText::new(format!("Its output goes to {}.", s.describe()))
                            .color(Tone::Warn.of(ui)),
                    );
                    if ui
                        .button("Restart under earwig")
                        .on_hover_text("to read its output (asks first)")
                        .clicked()
                    {
                        action = Some(SessionAction::Restart);
                    }
                }
                if !o.network.listening.is_empty()
                    && !tap.is_some_and(|t| t.running)
                    && ui
                        .button("Tap incoming requests")
                        .on_hover_text("see requests to it in full, through a relay on a new port")
                        .clicked()
                {
                    action = Some(SessionAction::StartTap);
                }
                if reduced
                    && ui
                        .button("Enable full capture")
                        .on_hover_text("one-time setup with your administrator password")
                        .clicked()
                {
                    action = Some(SessionAction::EnableCapture);
                }
            });
        }
        if let Some(t) = tap.filter(|t| t.running)
            && let Some(a) = tap_running(ui, t, live)
        {
            action = Some(a);
        }
        action
    }

    fn process(&self, ui: &mut Ui, o: &ProcessOverview) {
        let p = &o.process;
        section(ui, "Process", |ui| {
            egui::Grid::new("ov-process")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    row(ui, "Command", |ui| {
                        match (&p.argv_note, p.argv.is_empty()) {
                            (Some(n), true) => note(ui, n),
                            _ => mono(ui, &p.argv.join(" ")),
                        }
                    });
                    row(ui, "Folder", |ui| match (&p.cwd, &p.cwd_note) {
                        (Some(c), _) => mono(ui, c),
                        (None, Some(n)) => note(ui, n),
                        _ => note(ui, "not known"),
                    });
                    row(ui, "Program", |ui| match &p.executable {
                        Some(e) => mono(ui, e),
                        None => note(ui, "not readable"),
                    });
                    row(ui, "Started", |ui| match p.started_ms {
                        Some(s) => {
                            ui.label(format!(
                                "{} ({} ago){}",
                                date_time(s),
                                human_duration(now_ms().saturating_sub(s)),
                                p.state
                                    .as_deref()
                                    .map(|x| format!(", {x}"))
                                    .unwrap_or_default()
                            ));
                        }
                        None => note(ui, "not known"),
                    });
                    row(ui, "User", |ui| {
                        ui.label(p.user.clone().unwrap_or_else(|| {
                            p.uid
                                .map(|u| format!("uid {u}"))
                                .unwrap_or_else(|| "?".into())
                        }));
                    });
                    row(ui, "Parent", |ui| match &p.parent {
                        Some(parent) => {
                            ui.label(parent.label()).on_hover_text(&parent.command);
                        }
                        None => note(ui, "launchd"),
                    });
                    for (name, s) in [
                        ("stdin", &p.stdin),
                        ("stdout", &p.stdout),
                        ("stderr", &p.stderr),
                    ] {
                        row(ui, name, |ui| {
                            ui.label(RichText::new(s.describe()).color(stream_tone(s).of(ui)));
                        });
                    }
                    if !p.children.is_empty() {
                        row(ui, "Children", |ui| {
                            ui.vertical(|ui| {
                                for c in &p.children {
                                    ui.label(c.label()).on_hover_text(&c.command);
                                }
                            });
                        });
                    }
                });
        });
    }

    fn resources(&self, ui: &mut Ui, o: &ProcessOverview) {
        section(ui, "Resources", |ui| {
            let Some(r) = &o.resources else {
                note(ui, o.resources_note.as_deref().unwrap_or("not readable"));
                return;
            };
            let w = (ui.available_width() - 200.0).clamp(80.0, 260.0);
            let size = Vec2::new(w, 26.0);
            egui::Grid::new("ov-res")
                .num_columns(3)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    let cpu: Vec<f64> = self
                        .history
                        .iter()
                        .map(|s| f64::from(s.cpu_tenths.unwrap_or(0)) / 10.0)
                        .collect();
                    ui.label(RichText::new("CPU").weak());
                    ui.label(
                        RichText::new(
                            r.cpu_pct()
                                .map(|c| format!("{c:.1}%"))
                                .unwrap_or_else(|| "-".into()),
                        )
                        .strong(),
                    );
                    sparkline(ui, &cpu, Tone::Info, size)
                        .on_hover_text("CPU over the last two minutes (100% = one core)");
                    ui.end_row();
                    let mem: Vec<f64> = self
                        .history
                        .iter()
                        .map(|s| s.footprint_bytes.or(s.resident_bytes).unwrap_or(0) as f64)
                        .collect();
                    ui.label(RichText::new("Memory").weak());
                    ui.label(
                        RichText::new(
                            r.footprint_bytes
                                .or(r.resident_bytes)
                                .map(human_bytes)
                                .unwrap_or_else(|| "-".into()),
                        )
                        .strong(),
                    )
                    .on_hover_text(format!(
                        "footprint (what macOS charges it) {}; resident {}",
                        r.footprint_bytes
                            .map(human_bytes)
                            .unwrap_or_else(|| "-".into()),
                        r.resident_bytes
                            .map(human_bytes)
                            .unwrap_or_else(|| "-".into())
                    ));
                    sparkline(ui, &mem, Tone::Purple, size)
                        .on_hover_text("memory footprint over the last two minutes");
                    ui.end_row();
                });
            ui.label(
                RichText::new(format!(
                    "{} threads · {} open files · {} sockets · {} CPU time",
                    r.threads
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "-".into()),
                    r.open_files
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "-".into()),
                    r.sockets
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "-".into()),
                    human_duration(r.cpu_time_ms),
                ))
                .weak(),
            );
        });
    }

    fn network(&self, ui: &mut Ui, o: &ProcessOverview) {
        let n = &o.network;
        section(ui, "Network", |ui| {
            if n.listening.is_empty() {
                note(ui, "not listening on any TCP port");
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Listening").weak());
                    for l in &n.listening {
                        badge(ui, &format!("{}:{}", l.address, l.port), Tone::Teal, false);
                    }
                });
            }
            ui.label(format!(
                "{} incoming and {} outgoing connections open",
                n.inbound_open, n.outbound_open
            ));
            for r in n.top_remotes.iter().take(6) {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("x{}", r.connections))
                            .weak()
                            .monospace(),
                    );
                    ui.label(&r.name);
                    if let Some(s) = &r.service {
                        ui.label(RichText::new(s).color(Tone::Purple.of(ui)));
                    }
                });
            }
            if let Some(t) = &n.note {
                note(ui, t);
            }
        });
    }

    fn code(&self, ui: &mut Ui, o: &ProcessOverview) {
        let c = &o.code;
        section(ui, "Code", |ui| {
            egui::Grid::new("ov-code")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    row(ui, "Runtime", |ui| match &c.runtime {
                        Some(rt) => {
                            let mut t = rt.kind.label().to_string();
                            if let Some(v) = &rt.version {
                                t.push_str(&format!(" {v}"));
                            }
                            ui.label(RichText::new(t).color(runtime_tone(rt.kind).of(ui)));
                        }
                        None => note(ui, "not known"),
                    });
                    if let Some(rt) = &c.runtime {
                        if let Some(v) = &rt.venv {
                            row(ui, "Virtualenv", |ui| mono(ui, v));
                        }
                        if let Some(i) = &rt.interpreter {
                            row(ui, "Interpreter", |ui| mono(ui, i));
                        }
                    }
                    if let Some(e) = &c.entry {
                        row(ui, "Entry", |ui| mono(ui, e));
                    }
                    if !c.frameworks.is_empty() {
                        row(ui, "Frameworks", |ui| {
                            ui.label(c.frameworks.join(", "));
                        });
                    }
                    match &c.project {
                        Some(p) => {
                            row(ui, "Project", |ui| {
                                ui.label(format!(
                                    "{} ({})",
                                    p.name.as_deref().unwrap_or("?"),
                                    p.markers.join(", ")
                                ));
                            });
                            if let Some(pkg) = &p.package {
                                row(ui, "Package", |ui| {
                                    ui.label(pkg);
                                });
                            }
                            row(ui, "Root", |ui| mono(ui, &p.root));
                            row(ui, "Git", |ui| match &p.git {
                                Some(g) => {
                                    let mut t = format!(
                                        "{} {}",
                                        g.branch.as_deref().unwrap_or("?"),
                                        g.commit.as_deref().unwrap_or("")
                                    );
                                    match g.dirty {
                                        Some(true) => t.push_str(", uncommitted changes"),
                                        Some(false) => t.push_str(", clean"),
                                        None => {}
                                    }
                                    ui.label(t);
                                    if let Some(n) = &g.note {
                                        note(ui, n);
                                    }
                                }
                                None => note(ui, "not a git repository"),
                            });
                        }
                        None => row(ui, "Project", |ui| {
                            note(ui, c.project_note.as_deref().unwrap_or("none found"))
                        }),
                    }
                    if let Some(s) = &c.symbols {
                        row(ui, "Symbols", |ui| {
                            let tone = match s.symbols {
                                Some(0) => Tone::Warn,
                                Some(_) if s.dsym.is_some() || s.dwarf_in_binary => Tone::Good,
                                _ => Tone::Info,
                            };
                            ui.add(
                                egui::Label::new(RichText::new(&s.summary).color(tone.of(ui)))
                                    .wrap(),
                            );
                        });
                    }
                    row(ui, "Source files", |ui| {
                        ui.vertical(|ui| {
                            for f in c.source_files.iter().take(12) {
                                mono(ui, f);
                            }
                            if c.source_files.len() > 12 {
                                note(ui, &format!("and {} more", c.source_files.len() - 12));
                            }
                            if let Some(n) = &c.source_note {
                                note(ui, n);
                            }
                        });
                    });
                });
        });
    }

    fn env(&mut self, ui: &mut Ui, o: &ProcessOverview, session: &Session, live: bool) {
        section(ui, "Environment", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} variables", o.env.names.len()));
                if live {
                    let shown = matches!(self.env, Some(Ok(_)));
                    let label = if shown { "Hide values" } else { "Show values" };
                    if ui
                        .button(label)
                        .on_hover_text(
                            "read the values the process started with; tokens, keys, \
                             passwords and passwords in URLs stay redacted unless the \
                             session reveals secrets",
                        )
                        .clicked()
                    {
                        self.env = if shown {
                            None
                        } else {
                            Some(session.environment(true).map_err(|e| e.to_string()))
                        };
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.env_filter)
                        .hint_text("filter")
                        .desired_width(120.0),
                );
            });
            let f = self.env_filter.to_ascii_lowercase();
            let keep = |n: &str| f.is_empty() || n.to_ascii_lowercase().contains(&f);
            egui::ScrollArea::vertical()
                .id_salt("ov-env")
                .max_height(220.0)
                .show(ui, |ui| match &self.env {
                    Some(Ok(vars)) => {
                        egui::Grid::new("ov-env-grid")
                            .num_columns(2)
                            .show(ui, |ui| {
                                for v in vars.iter().filter(|v| keep(&v.name)) {
                                    ui.label(RichText::new(&v.name).monospace());
                                    let val = v.value.clone().unwrap_or_default();
                                    let tone = if v.redacted { Tone::Muted } else { Tone::Info };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(val).monospace().color(tone.of(ui)),
                                        )
                                        .truncate(),
                                    );
                                    ui.end_row();
                                }
                            });
                    }
                    Some(Err(e)) => note(ui, e),
                    None => {
                        let names: Vec<&str> = o
                            .env
                            .names
                            .iter()
                            .map(String::as_str)
                            .filter(|n| keep(n))
                            .collect();
                        ui.add(
                            egui::Label::new(RichText::new(names.join("  ")).monospace().small())
                                .wrap(),
                        );
                    }
                });
            if let Some(n) = &o.env.note {
                note(ui, n);
            }
        });
    }
}
