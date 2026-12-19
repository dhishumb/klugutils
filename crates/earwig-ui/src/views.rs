//! Ready-made views: the listener picker and a session's tabs.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use earwig_core::net::protobuf;
use earwig_core::table::{clock, clock_secs, date_time, human_bytes, human_duration};
use earwig_core::{
    Capabilities, ConnColumn, ConnState, Connection, Envelope, Event, Feature, Flow, FlowColumn,
    FlowKind, GrpcCall, GrpcMessage, HttpMessage, Level, Listener, LogColumn, LogRecord, Mode,
    Notice, NoticeLevel, ProxyStatus, Recorded, Session, TapStatus, list_listeners,
};
use egui::{RichText, TextEdit, Ui};

use crate::actions::{
    CaptureFlow, RestartFlow, RestartOutcome, SessionAction, logs_explainer, reduced_banner,
};
pub use crate::badge::level_tone;
use crate::badge::{direction_tone, method_tone, service_tone, status_tone};
use crate::console::ConsoleView;
use crate::overview::OverviewView;
use crate::profile::ProfileView;
use crate::table::{TableStyle, TableView};
use crate::theme::Tone;

fn conn_tone(c: &Connection, col: ConnColumn) -> Option<Tone> {
    match col {
        ConnColumn::State => match c.state {
            ConnState::Established | ConnState::Open => Some(Tone::Good),
            ConnState::Closed | ConnState::TimeWait => Some(Tone::Muted),
            ConnState::CloseWait | ConnState::FinWait1 | ConnState::FinWait2 => Some(Tone::Warn),
            _ => None,
        },
        ConnColumn::Service => c.service.as_ref().and_then(service_tone),
        _ if c.state == ConnState::Closed => Some(Tone::Muted),
        _ => None,
    }
}

fn conn_details(c: &Connection) -> String {
    format!(
        "{} {} → {}  ({:?}, pid {} {})\nhost: {}{}\nservice: {}\nstate: {}\nbytes in: {}  bytes out: {}\nfirst seen {}  last seen {}{}",
        c.protocol.as_str(),
        c.local,
        c.remote,
        c.direction,
        c.pid,
        c.process,
        c.host.as_deref().unwrap_or("(no name known)"),
        c.host_source
            .map(|s| format!("  (from {})", s.as_str()))
            .unwrap_or_default(),
        c.service
            .as_ref()
            .map(|s| s.label())
            .unwrap_or_else(|| "-".into()),
        c.state.as_str(),
        c.bytes_in.map(human_bytes).unwrap_or_else(|| "-".into()),
        c.bytes_out.map(human_bytes).unwrap_or_else(|| "-".into()),
        clock(c.first_seen_ms),
        clock(c.last_seen_ms),
        c.closed_ms
            .map(|t| format!("  closed {}", clock(t)))
            .unwrap_or_default(),
    )
}

fn log_details(l: &LogRecord) -> String {
    let mut s = format!(
        "{} {} [{}] via {} ({:?})\n\n{}\n",
        clock(l.ts_ms),
        l.level.as_str(),
        l.target.as_deref().unwrap_or("-"),
        l.source.short(),
        l.format,
        l.message.trim_end()
    );
    if !l.fields.is_empty() {
        s.push_str("\nfields:\n");
        for (k, v) in &l.fields {
            s.push_str(&format!("  {k} = {v}\n"));
        }
    }
    if let Some(a) = &l.access {
        s.push_str(&format!(
            "\nrequest (from the {} access log):\n  client  {}\n  method  {}\n  path    {}\n  status  {}\n",
            a.format,
            a.client.as_deref().unwrap_or("-"),
            a.method,
            a.path,
            a.status.map(|x| x.to_string()).unwrap_or_else(|| "-".into()),
        ));
        if let Some(b) = a.bytes {
            s.push_str(&format!("  bytes   {b}\n"));
        }
        if let Some(us) = a.duration_us {
            s.push_str(&format!("  time    {:.1} ms\n", us as f64 / 1000.0));
        }
    }
    if l.raw.trim() != l.message.trim() {
        s.push_str(&format!("\nraw line:\n{}\n", l.raw));
    }
    s
}

fn flow_tone(f: &Flow, col: FlowColumn) -> Option<Tone> {
    match col {
        FlowColumn::Status => match &f.grpc {
            // gRPC: OK is good, anything else is an error.
            Some(g) if g.status.is_some() => Some(if g.status == Some(0) {
                Tone::Good
            } else {
                Tone::Bad
            }),
            _ => f
                .response
                .as_ref()
                .and_then(|r| r.status)
                .and_then(status_tone)
                .or_else(|| f.note.as_ref().map(|_| Tone::Warn)),
        },
        // Direction: in teal, out purple; rows from the access log muted.
        FlowColumn::Kind if f.kind == FlowKind::AccessLog => Some(Tone::Muted),
        FlowColumn::Kind => Some(direction_tone(f.direction)),
        FlowColumn::Service => f.service.as_ref().and_then(service_tone),
        _ => None,
    }
}

/// Method and status as badges.
fn flow_badge(f: &Flow, col: FlowColumn) -> Option<(Tone, usize)> {
    match col {
        FlowColumn::Request if f.kind.is_http() => {
            let m = f.http.as_ref()?.method.as_deref()?;
            Some((method_tone(m), m.len()))
        }
        FlowColumn::Status => match &f.grpc {
            Some(g) if g.status.is_some() => Some((
                if g.status == Some(0) {
                    Tone::Good
                } else {
                    Tone::Bad
                },
                usize::MAX,
            )),
            _ => {
                let st = f.response.as_ref()?.status?;
                Some((status_tone(st)?, usize::MAX))
            }
        },
        _ => None,
    }
}

fn http_text(out: &mut String, m: &HttpMessage) {
    if m.is_request {
        out.push_str(&format!(
            "{} {} {}\n",
            m.method.as_deref().unwrap_or("?"),
            m.path.as_deref().unwrap_or(""),
            m.version
        ));
    } else {
        out.push_str(&format!(
            "{} {}\n",
            m.version,
            m.status.map(|s| s.to_string()).unwrap_or_default()
        ));
    }
    for (k, v) in &m.headers {
        out.push_str(&format!("{k}: {v}\n"));
    }
    if m.undecoded_headers > 0 {
        out.push_str(&format!(
            "[{} header field(s) not decodable: the connection was joined mid-stream]\n",
            m.undecoded_headers
        ));
    }
    match (&m.body_len, &m.body_preview) {
        (Some(0), _) | (None, None) => {}
        (len, preview) => {
            out.push('\n');
            if let Some(p) = preview {
                out.push_str(p);
                if !p.ends_with('\n') {
                    out.push('\n');
                }
            }
            out.push_str(&format!(
                "[body {}{}{}]\n",
                len.map(human_bytes).unwrap_or_else(|| "?".into()),
                if m.chunked { ", chunked" } else { "" },
                if m.body_truncated {
                    ", preview truncated or partly not captured"
                } else {
                    ""
                }
            ));
        }
    }
    if !m.trailers.is_empty() {
        out.push_str("trailers:\n");
        for (k, v) in &m.trailers {
            out.push_str(&format!("  {k}: {v}\n"));
        }
    }
    if m.redacted {
        out.push_str("[credentials redacted; reveal with --reveal-secrets]\n");
    }
    if !m.complete {
        out.push_str("[incomplete]\n");
    }
}

fn grpc_message_text(out: &mut String, dir: &str, m: &GrpcMessage) {
    out.push_str(&format!(
        "{dir} #{} at {}: {}{}\n",
        m.index,
        clock(m.ts_ms),
        human_bytes(m.length),
        if m.compressed { ", compressed" } else { "" }
    ));
    if let Some(n) = &m.note {
        out.push_str(&format!("  ({n})\n"));
    }
    if !m.fields.is_empty() {
        protobuf::render(&m.fields, 1, out);
    } else if let Some(h) = &m.hex {
        out.push_str(&format!("  hex: {h}\n"));
    }
}

fn grpc_text(out: &mut String, c: &GrpcCall) {
    out.push_str(&format!(
        "\n── gRPC {}/{} ──\nstatus: {}{}{}\nrequests: {} ({})   responses: {} ({})\n",
        c.service,
        c.method,
        match (c.status, c.status_name()) {
            (Some(n), Some(name)) => format!("{n} {name}"),
            _ => "(no status yet)".into(),
        },
        c.message
            .as_deref()
            .map(|m| format!(" — {m}"))
            .unwrap_or_default(),
        c.encoding
            .as_deref()
            .map(|e| format!("   encoding: {e}"))
            .unwrap_or_default(),
        c.request_count,
        human_bytes(c.request_bytes),
        c.response_count,
        human_bytes(c.response_bytes),
    ));
    if c.requests.is_empty() && c.responses.is_empty() {
        return;
    }
    out.push_str(
        "messages (schema-less protobuf: field numbers and wire types only; \
         names and exact types need the .proto, so readings are guesses):\n",
    );
    for m in &c.requests {
        grpc_message_text(out, "→ request", m);
    }
    for m in &c.responses {
        grpc_message_text(out, "← response", m);
    }
}

/// Details of a flow: endpoints, timing, then the decoded HTTP request
/// and response.
pub fn flow_details(f: &Flow) -> String {
    let mut s = format!(
        "{} {} {} → {}  ({:?}{})\nhost: {}   service: {}\nstarted {}  {}  in {}  out {}{}\n",
        f.kind.as_str(),
        f.protocol.as_str(),
        f.local,
        f.remote,
        f.direction,
        f.pid.map(|p| format!(", pid {p}")).unwrap_or_default(),
        f.host_or_ip(),
        f.service
            .as_ref()
            .map(|s| s.label())
            .unwrap_or_else(|| "-".into()),
        clock(f.ts_ms),
        f.end_ms
            .map(|e| format!("took {}", human_duration(e.saturating_sub(f.ts_ms))))
            .unwrap_or_else(|| "still open".into()),
        human_bytes(f.bytes_in),
        human_bytes(f.bytes_out),
        f.connection_id
            .map(|c| format!("  connection #{c}"))
            .unwrap_or_default(),
    );
    if let Some(id) = f.stream_id {
        s.push_str(&format!("HTTP/2 stream {id}\n"));
    }
    if f.decrypted {
        s.push_str("\u{1F513} decrypted by earwig's HTTPS proxy\n");
    } else if f.proxied {
        s.push_str("through earwig's proxy (not decrypted)\n");
    }
    if let Some(sni) = &f.sni {
        s.push_str(&format!("TLS server name: {sni}"));
        if !f.alpn.is_empty() {
            s.push_str(&format!("   ALPN: {}", f.alpn.join(", ")));
        }
        if !f.decrypted {
            s.push_str("\n\u{1F512} contents encrypted (launch with \"Decrypt HTTPS\" or `earwig run --proxy` to see them)");
        }
        s.push('\n');
    }
    if let Some(n) = &f.note {
        s.push_str(&format!("note: {n}\n"));
    }
    if let Some(r) = &f.http {
        s.push_str("\n── request ──\n");
        http_text(&mut s, r);
    }
    if let Some(r) = &f.response {
        s.push_str(&format!(
            "\n── response{} ──\n",
            f.http
                .as_ref()
                .map(|q| format!(" after {}", human_duration(r.ts_ms.saturating_sub(q.ts_ms))))
                .unwrap_or_default()
        ));
        http_text(&mut s, r);
    }
    if let Some(c) = &f.grpc {
        grpc_text(&mut s, c);
    }
    if let (None, Some(p)) = (&f.http, &f.preview) {
        s.push_str(&format!("\nfirst bytes: {p}\n"));
    }
    s
}

/// One line about a session's HTTPS proxy.
pub fn proxy_line(p: &ProxyStatus) -> String {
    if !p.running {
        return "HTTPS decryption: proxy stopped".into();
    }
    let mut s = format!(
        "\u{1F513} HTTPS decryption on ({}): {} decrypted",
        p.address.as_deref().unwrap_or("?"),
        p.decrypted
    );
    if p.tunnelled > 0 {
        s.push_str(&format!(", {} passed through", p.tunnelled));
    }
    if p.upstream_failures > 0 {
        s.push_str(&format!(", {} upstream failures", p.upstream_failures));
    }
    if !p.rejected_hosts.is_empty() {
        s.push_str(&format!(", refused by {}", p.rejected_hosts.join(", ")));
    }
    s
}

/// A traffic table (flows, HTTP exchanges) with earwig's default columns
/// and colours.
pub fn flows_table() -> TableView<Flow> {
    TableView::new(
        20_000,
        TableStyle {
            widths: vec![95.0, 100.0, 230.0, 260.0, 90.0, 150.0, 75.0, 75.0, 70.0],
            color: flow_tone,
            details: flow_details,
            details_height: 260.0,
            noun: "flows",
            streaming: true,
        },
    )
    .with_badges(flow_badge)
}

/// A connections table with earwig's default columns and colours.
pub fn connections_table() -> TableView<Connection> {
    TableView::new(
        10_000,
        TableStyle {
            widths: vec![95.0, 260.0, 55.0, 50.0, 170.0, 95.0, 80.0, 80.0, 70.0],
            color: conn_tone,
            details: conn_details,
            details_height: 110.0,
            noun: "connections",
            streaming: true,
        },
    )
}

/// A logs table with earwig's default columns and colours.
pub fn logs_table() -> TableView<LogRecord> {
    TableView::new(
        50_000,
        TableStyle {
            widths: vec![95.0, 60.0, 170.0, 250.0],
            color: |l: &LogRecord, c| match c {
                LogColumn::Level => level_tone(l.level),
                LogColumn::Message if l.level >= Level::Error => Some(Tone::Bad),
                // Access-log lines: coloured by their status.
                LogColumn::Message => l
                    .access
                    .as_ref()
                    .and_then(|a| a.status)
                    .and_then(status_tone),
                _ => None,
            },
            details: log_details,
            details_height: 200.0,
            noun: "log lines",
            streaming: true,
        },
    )
    .with_badges(|l: &LogRecord, c| match c {
        LogColumn::Level => level_tone(l.level).map(|t| (t, usize::MAX)),
        _ => None,
    })
}

/// A centred title and explanation, for an empty view.
pub fn placeholder(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.heading(title);
        ui.add_space(8.0);
        ui.label(RichText::new(body).weak());
    });
}

/// What packet capture would add, why it is off, and how to turn it on.
pub fn capture_banner(ui: &mut Ui, caps: &Capabilities) {
    let pc = caps
        .features
        .iter()
        .find(|f| f.feature == Feature::PacketCapture);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(
            RichText::new(
                "Reduced mode: byte counts from socket polling only, no packet contents.",
            )
            .color(Tone::Warn.of(ui))
            .strong(),
        );
        ui.label(
            "Packet capture adds HTTP/1.x and HTTP/2 requests and responses, TLS and DNS \
             hostnames, and connections shorter than the poll interval.",
        );
        if let Some(pc) = pc {
            ui.label(format!("Why it is off: {}", pc.detail));
            if let Some(fix) = &pc.fix {
                ui.label(RichText::new(format!("To turn it on: {fix}")).strong());
            }
        }
    });
}

/// The capability list for a tooltip: one line per feature.
fn capabilities_text(caps: &Capabilities) -> String {
    let mut details = String::new();
    for f in &caps.features {
        // ✔ and × are in egui's default fonts (✘ is not).
        details.push_str(&format!(
            "{} {}: {}\n",
            if f.available { "\u{2714}" } else { "\u{D7}" },
            f.feature.label(),
            f.detail
        ));
    }
    details.trim_end().to_string()
}

/// One line saying which mode is active and what is missing; the full
/// list on hover. Normal text size: it is the most important status.
pub fn capabilities_line(ui: &mut Ui, caps: &Capabilities) -> egui::Response {
    let tone = match caps.mode {
        Mode::Full => Tone::Good,
        Mode::Reduced => Tone::Warn,
    };
    ui.add(egui::Label::new(RichText::new(&caps.summary).color(tone.of(ui))).wrap())
        .on_hover_text(capabilities_text(caps))
}

/// What the user asked the picker to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// Open a session for each of these pids.
    Open(Vec<u32>),
    /// Launch this command under earwig.
    Launch(String),
}

/// The list of listening processes, refreshed in the background. Rows
/// (a port of a process) are ticked one by one; Open starts one session
/// per ticked process.
pub struct ListenerPicker {
    listeners: Vec<Listener>,
    error: Option<String>,
    rx: Receiver<Result<Vec<Listener>, String>>,
    /// Ticked rows: (pid, port).
    selected: BTreeSet<(u32, u16)>,
    filter: String,
    command: String,
    decrypt_https: bool,
    updated: Option<Instant>,
}

impl ListenerPicker {
    /// Starts a thread that lists listeners every `every` and repaints
    /// `ctx`. The thread ends when the picker is dropped.
    pub fn new(ctx: &egui::Context, every: Duration) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = thread::Builder::new()
            .name("earwig-listeners".into())
            .spawn(move || {
                loop {
                    let r = list_listeners().map_err(|e| e.to_string());
                    if tx.send(r).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    thread::sleep(every);
                }
            });
        ListenerPicker {
            listeners: Vec::new(),
            error: None,
            rx,
            selected: BTreeSet::new(),
            filter: String::new(),
            command: String::new(),
            decrypt_https: false,
            updated: None,
        }
    }

    pub fn listeners(&self) -> &[Listener] {
        &self.listeners
    }

    /// Ticked rows, as (pid, port).
    pub fn selected_rows(&self) -> &BTreeSet<(u32, u16)> {
        &self.selected
    }

    /// The processes Open would start sessions for.
    pub fn selected_pids(&self) -> BTreeSet<u32> {
        self.selected.iter().map(|&(pid, _)| pid).collect()
    }

    /// The run box's "Decrypt HTTPS" option: launch the command through
    /// earwig's local HTTPS proxy (see `earwig_core::proxy`). Read it
    /// when handling [`PickerAction::Launch`].
    pub fn decrypt_https(&self) -> bool {
        self.decrypt_https
    }

    pub fn set_decrypt_https(&mut self, on: bool) {
        self.decrypt_https = on;
    }

    fn drain(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Ok(l)) => {
                    self.listeners = l;
                    self.error = None;
                    self.updated = Some(Instant::now());
                    let alive: BTreeSet<(u32, u16)> =
                        self.listeners.iter().map(|l| (l.pid, l.port)).collect();
                    self.selected.retain(|k| alive.contains(k));
                }
                Ok(Err(e)) => self.error = Some(e),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
    }

    fn matches(l: &Listener, f: &str) -> bool {
        f.is_empty()
            || l.port.to_string().contains(f)
            || l.name.to_lowercase().contains(f)
            || l.command.to_lowercase().contains(f)
            || l.pid.to_string() == f
    }

    pub fn show(&mut self, ui: &mut Ui) -> Option<PickerAction> {
        self.drain();
        let mut action = None;
        ui.horizontal(|ui| {
            ui.heading("Listening");
            if let Some(t) = self.updated {
                ui.label(
                    RichText::new(format!("updated {}s ago", t.elapsed().as_secs()))
                        .weak()
                        .small(),
                );
            }
        });
        ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text("filter by port, name, command")
                .desired_width(f32::INFINITY),
        );
        if let Some(e) = &self.error {
            ui.colored_label(Tone::Bad.of(ui), e);
        }
        let f = self.filter.to_lowercase();
        let rows: Vec<&Listener> = self
            .listeners
            .iter()
            .filter(|l| Self::matches(l, &f))
            .collect();
        let hidden = self
            .selected
            .iter()
            .filter(|k| !rows.iter().any(|l| (l.pid, l.port) == **k))
            .count();
        let bottom = 150.0;
        egui::ScrollArea::vertical()
            .id_salt("listeners")
            .max_height((ui.available_height() - bottom).max(100.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows.is_empty() {
                    let text = if self.listeners.is_empty() {
                        "No listening processes found yet."
                    } else {
                        "No listening process matches the filter."
                    };
                    ui.label(RichText::new(text).weak());
                }
                for l in rows {
                    let key = (l.pid, l.port);
                    let mut on = self.selected.contains(&key);
                    let label = format!(":{}  {}  (pid {})", l.port, l.name, l.pid);
                    let r = ui.checkbox(&mut on, label);
                    let r = r.on_hover_text(format!(
                        "{}\nbound on {}\nDouble-click to open.",
                        if l.command.is_empty() {
                            "(command line not readable)"
                        } else {
                            &l.command
                        },
                        l.addresses
                            .iter()
                            .map(|a| a.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    if r.changed() {
                        if on {
                            self.selected.insert(key);
                        } else {
                            self.selected.remove(&key);
                        }
                    }
                    if r.double_clicked() {
                        action = Some(PickerAction::Open(vec![l.pid]));
                    }
                    if !l.command.is_empty() {
                        ui.label(RichText::new(&l.command).weak().small());
                    }
                }
            });
        ui.separator();
        let pids = self.selected_pids();
        let n = pids.len();
        ui.horizontal_wrapped(|ui| {
            let label = match n {
                1 => "Open 1 process".to_string(),
                n => format!("Open {n} processes"),
            };
            if ui
                .add_enabled(n > 0, egui::Button::new(label))
                .on_hover_text("one session per process, with all its ports")
                .clicked()
            {
                action = Some(PickerAction::Open(pids.iter().copied().collect()));
            }
            if ui
                .add_enabled(!self.selected.is_empty(), egui::Button::new("Clear"))
                .on_hover_text("untick every row")
                .clicked()
            {
                self.selected.clear();
            }
        });
        // Say what Open will do when the ticks alone do not show it.
        let mut notes = Vec::new();
        let plural =
            |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
        if self.selected.len() > n {
            notes.push(format!(
                "{} ticked, {}",
                plural(self.selected.len(), "port", "ports"),
                plural(n, "process", "processes")
            ));
        }
        if hidden > 0 {
            notes.push(format!(
                "{} hidden by the filter",
                plural(hidden, "ticked row", "ticked rows")
            ));
        }
        if !notes.is_empty() {
            ui.label(RichText::new(notes.join("; ")).weak());
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Run a command under earwig (captures its output):").weak());
        ui.horizontal(|ui| {
            let r = ui.add(
                TextEdit::singleline(&mut self.command)
                    .hint_text("e.g. cargo run --bin server")
                    .desired_width((ui.available_width() - 50.0).max(60.0)),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Run").clicked() || enter) && !self.command.trim().is_empty() {
                action = Some(PickerAction::Launch(self.command.trim().to_string()));
            }
        });
        ui.checkbox(
            &mut self.decrypt_https,
            "Decrypt HTTPS (launch through proxy)",
        )
        .on_hover_text(
            "Starts earwig's local proxy on 127.0.0.1 and gives only this program \
             proxy and CA variables (HTTPS_PROXY, SSL_CERT_FILE, NODE_EXTRA_CA_CERTS, ...), \
             so its HTTPS requests and responses can be shown. Nothing system-wide changes; \
             apps that ignore the variables or pin certificates are not decrypted. \
             Credentials are redacted. Already-running processes cannot be redirected.",
        );
        action
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Traffic,
    Connections,
    Logs,
    Profile,
}

/// One session's tabs: Overview, Traffic, Connections, Logs, Profile.
pub struct SessionView {
    session: Session,
    events: Receiver<Envelope>,
    pub tab: Tab,
    connections: TableView<Connection>,
    traffic: TableView<Flow>,
    /// Reduced mode: polled connections as traffic rows.
    polled: TableView<Flow>,
    mode: Mode,
    logs: TableView<LogRecord>,
    notices: Vec<Notice>,
    title: String,
    /// How the process ended (real exits only).
    exited: Option<String>,
    /// Nothing more will arrive: the process ended, or this is a
    /// reopened export.
    ended: bool,
    recorded: Option<Recorded>,
    profile: ProfileView,
    export_path: String,
    export_status: Option<(bool, String)>,
    proxy: Option<ProxyStatus>,
    overview: OverviewView,
    tap: Option<TapStatus>,
    /// Logs as a console (launched programs) rather than a table.
    pub logs_console: bool,
    console: ConsoleView,
    /// Reduced mode: show polled connections instead of request rows.
    show_polled: bool,
    /// Traffic rows that came from the app's access log.
    access_rows: usize,
    restart: RestartFlow,
    capture: CaptureFlow,
    admin: Arc<dyn earwig_core::admin::AdminRunner + Send + Sync>,
    /// The result of the last action (tap, restart), when it failed.
    action_error: Option<String>,
    /// Options for a restarted program's session.
    restart_opts: earwig_core::SessionOptions,
    /// An overview event arrived (recordings: the export had one).
    has_overview: bool,
}

impl SessionView {
    pub fn new(session: Session) -> Self {
        let events = session.subscribe();
        let info = session.info();
        let recorded = session.recorded();
        let is_recorded = recorded.is_some();
        let mut polled = flows_table();
        // Polled sockets have no request or status.
        polled.set_hidden_columns(&[FlowColumn::Request, FlowColumn::Status]);
        let tab = if recorded.is_some() {
            if info.capabilities.mode == Mode::Full {
                Tab::Traffic
            } else {
                Tab::Connections
            }
        } else if info.launched {
            Tab::Logs
        } else if info.process.pid == 0 {
            // The proxy-only session watches no process.
            Tab::Traffic
        } else {
            Tab::Overview
        };
        let mut v = SessionView {
            title: format!("{} ({})", info.process.name, info.process.pid),
            session,
            events,
            tab,
            mode: info.capabilities.mode,
            connections: connections_table(),
            traffic: flows_table(),
            polled,
            logs: logs_table(),
            notices: Vec::new(),
            exited: None,
            ended: false,
            recorded,
            profile: ProfileView::new(),
            export_path: default_export_path(&session_file_name(&info)),
            export_status: None,
            proxy: None,
            overview: OverviewView::default(),
            tap: None,
            // Live launched programs: a console; recordings: the table.
            logs_console: info.launched && !is_recorded,
            console: ConsoleView::default(),
            show_polled: false,
            access_rows: 0,
            restart: RestartFlow::default(),
            capture: CaptureFlow::default(),
            admin: Arc::new(earwig_core::admin::Osascript),
            action_error: None,
            restart_opts: earwig_core::SessionOptions::default(),
            has_overview: false,
        };
        if v.recorded.is_some() {
            v.set_recorded();
        }
        v
    }

    fn set_recorded(&mut self) {
        self.connections.set_recorded(true);
        self.traffic.set_recorded(true);
        self.polled.set_recorded(true);
        self.logs.set_recorded(true);
    }

    /// The session's HTTPS proxy status, when it has one.
    pub fn proxy(&self) -> Option<&ProxyStatus> {
        self.proxy.as_ref()
    }

    /// The inbound tap's last status.
    pub fn tap(&self) -> Option<&TapStatus> {
        self.tap.as_ref()
    }

    /// Who shows macOS's administrator prompt for "Enable full capture"
    /// (tests give a fake one).
    pub fn set_admin_runner(&mut self, r: Arc<dyn earwig_core::admin::AdminRunner + Send + Sync>) {
        self.admin = r;
    }

    /// Session options for the program "Restart under earwig" starts.
    pub fn set_restart_options(&mut self, o: earwig_core::SessionOptions) {
        self.restart_opts = o;
    }

    /// Open the restart dialog with a given plan (demos, screenshots).
    #[doc(hidden)]
    pub fn open_restart_dialog(&mut self, plan: earwig_core::RestartPlan, decrypt: bool) {
        self.restart.open_with(plan, decrypt);
    }

    /// Open the enable-capture dialog.
    pub fn open_capture_dialog(&mut self) {
        self.capture.open();
    }

    /// A dialog (restart, enable capture) is open.
    pub fn dialog_open(&self) -> bool {
        self.restart.is_open() || self.capture.is_open()
    }

    /// The colour of this session's tab dot: running green, ended
    /// muted (red when it failed), recorded blue.
    pub fn state_tone(&self) -> (Tone, &'static str) {
        if self.recorded.is_some() {
            return (Tone::Info, "recorded session");
        }
        if !self.ended {
            return (Tone::Good, "running");
        }
        match self.session.exit_info() {
            Some(x) if x.code == Some(0) => (Tone::Muted, "exited"),
            Some(x) if x.code.is_none() && x.signal.is_none() => (Tone::Muted, "ended"),
            Some(_) => (Tone::Bad, "exited with an error"),
            None => (Tone::Muted, "ended"),
        }
    }

    /// The Profile tab's state (profiles, heap, leaks received so far).
    pub fn profile(&self) -> &ProfileView {
        &self.profile
    }

    pub fn profile_mut(&mut self) -> &mut ProfileView {
        &mut self.profile
    }

    /// Write the session to `path` as one JSON file (see
    /// `earwig_core::SessionExport`). A leading `~/` is the home folder.
    pub fn export_to(&self, path: &str) -> earwig_core::Result<()> {
        self.session.export_to(expand_tilde(path))
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Still watching a running process (false once it ended, and for a
    /// reopened export).
    pub fn is_running(&self) -> bool {
        !self.ended
    }

    /// Set for a session reopened from an export.
    pub fn recorded(&self) -> Option<&Recorded> {
        self.recorded.as_ref()
    }

    /// How the session ended, for its header and tab ("exited with code
    /// 1", "recorded session (exported 09:56)").
    pub fn state_line(&self) -> Option<String> {
        match (&self.recorded, &self.exited) {
            (Some(r), x) => Some(format!(
                "recorded session (exported {}){}",
                hh_mm(r.exported_ms),
                x.as_deref().map(|x| format!(" · {x}")).unwrap_or_default()
            )),
            (None, Some(x)) => Some(x.clone()),
            (None, None) if self.ended => Some("process exited".into()),
            (None, None) => None,
        }
    }

    /// Move pending events into the tables. Call every frame.
    pub fn pump(&mut self) {
        // Bounded per frame so a flood of log lines cannot stall the UI.
        for _ in 0..20_000 {
            let Ok(env) = self.events.try_recv() else {
                break;
            };
            match env.event {
                Event::Connection(c) => {
                    if self.mode == Mode::Reduced {
                        self.polled.push(Flow::from_connection(&c));
                    }
                    self.connections.push(c)
                }
                Event::Flow(f) => {
                    if f.kind == FlowKind::AccessLog {
                        self.access_rows += 1;
                    }
                    self.traffic.push(*f)
                }
                Event::Log(l) => {
                    self.console.push(l.clone());
                    self.logs.push(l)
                }
                Event::Tap(t) => self.tap = Some(t),
                Event::Overview(_) => self.has_overview = true,
                Event::Notice(n) => {
                    if self.notices.len() > 50 {
                        self.notices.remove(0);
                    }
                    self.notices.push(n);
                }
                Event::ProfileSample(p) => self.profile.add_profile(*p),
                Event::HeapSnapshot(h) => self.profile.add_heap(*h),
                Event::Leaks(l) => self.profile.set_leaks(*l),
                Event::AllocSites(a) => self.profile.set_alloc_sites(*a),
                Event::Proxy(p) => self.proxy = Some(p),
                Event::Exited(x) => {
                    self.ended = true;
                    self.set_recorded();
                    // A reopened export replays an `exited` also when the
                    // process was still running at export time.
                    let real = match &self.recorded {
                        Some(r) => r.exit.is_some(),
                        None => true,
                    };
                    if real {
                        self.exited = Some(match (x.code, x.signal) {
                            (Some(c), _) => format!("exited with code {c}"),
                            (None, Some(s)) => format!("killed by signal {s}"),
                            _ => "process exited".into(),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// Title, command and export on one line; mode, proxy, state and the
    /// latest notice (wrapping) on the next; the export result under them.
    fn header(&mut self, ui: &mut Ui, info: &earwig_core::SessionInfo) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Export")
                    .on_hover_text(
                        "write connections, traffic, logs, profiles and heap to one JSON file \
                         (reopen it with Open in the side panel, or `earwig open FILE`)",
                    )
                    .clicked()
                {
                    let path = self.export_path.trim().to_string();
                    self.export_status = Some(match self.export_to(&path) {
                        Ok(()) => (true, format!("saved {}", expand_tilde(&path).display())),
                        Err(e) => (false, format!("export failed: {e}")),
                    });
                }
                let w = (ui.available_width() * 0.4).clamp(180.0, 440.0);
                ui.add(
                    TextEdit::singleline(&mut self.export_path)
                        .desired_width(w)
                        .hint_text("export file"),
                )
                .on_hover_text(expand_tilde(&self.export_path).display().to_string());
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.strong(&self.title);
                    ui.add(
                        egui::Label::new(RichText::new(&info.process.command).weak().small())
                            .truncate(),
                    );
                });
            });
        });
        // One status per line, so none breaks in the middle of another:
        // the mode (wraps: it is the most important), how the session
        // ended, the proxy, the latest notice (the others on hover).
        ui.horizontal_wrapped(|ui| {
            capabilities_line(ui, &info.capabilities);
            if let Some(state) = self.state_line() {
                let tone = if self.recorded.is_some() {
                    Tone::Info
                } else {
                    Tone::Warn
                };
                let r = ui.label(RichText::new(state).color(tone.of(ui)));
                if let Some(rec) = &self.recorded {
                    r.on_hover_text(format!(
                        "Opened from an export written {}{}. Nothing new arrives; \
                         profiling and heap polling are off.",
                        date_time(rec.exported_ms),
                        match &rec.exit {
                            Some(_) => ", after the process ended",
                            None => ", while the process was still running",
                        }
                    ));
                }
            }
        });
        if let Some(p) = &self.proxy {
            let tone = if p.running { Tone::Good } else { Tone::Muted };
            let mut line = proxy_line(p);
            if self.recorded.is_some() {
                line.push_str(" (at export)");
            }
            ui.add(egui::Label::new(RichText::new(&line).color(tone.of(ui))).truncate())
                .on_hover_text(format!(
                    "{line}\nOnly processes started with the proxy's variables are decrypted.\nCA certificate: {}\nPassthrough: {}",
                    p.ca_cert.as_deref().unwrap_or("-"),
                    if p.passthrough.is_empty() {
                        "-".to_string()
                    } else {
                        p.passthrough.join(", ")
                    }
                ));
        }
        if let Some(n) = self.notices.last() {
            let tone = match n.level {
                NoticeLevel::Info => Tone::Info,
                NoticeLevel::Warn => Tone::Warn,
                NoticeLevel::Error => Tone::Bad,
            };
            let all = self
                .notices
                .iter()
                .map(|n| n.message.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let text = if self.notices.len() > 1 {
                format!("{}  (+{} earlier)", n.message, self.notices.len() - 1)
            } else {
                n.message.clone()
            };
            ui.add(egui::Label::new(RichText::new(text).color(tone.of(ui))).truncate())
                .on_hover_text(all);
        }
        if let Some((ok, msg)) = &self.export_status {
            let tone = if *ok { Tone::Good } else { Tone::Bad };
            ui.add(egui::Label::new(RichText::new(msg).color(tone.of(ui))).truncate())
                .on_hover_text(msg);
        }
    }

    /// Do what a banner or dialog asked for.
    fn act(&mut self, a: SessionAction) {
        self.action_error = None;
        match a {
            SessionAction::Restart => self.restart.open(&self.session, false),
            SessionAction::RestartDecrypting => self.restart.open(&self.session, true),
            SessionAction::StartTap => {
                if let Err(e) = self.session.start_tap(None, None) {
                    self.action_error = Some(format!("tap not started: {e}"));
                }
            }
            SessionAction::StopTap => self.session.stop_tap(),
            SessionAction::EnableCapture => self.capture.open(),
        }
    }

    /// The restarted program's session replaces this one, in place.
    fn replace_session(&mut self, s: Session) {
        let admin = Arc::clone(&self.admin);
        let opts = self.restart_opts.clone();
        *self = SessionView::new(s);
        self.admin = admin;
        self.restart_opts = opts;
        self.tab = Tab::Logs;
    }

    fn logs_tab(&mut self, ui: &mut Ui, info: &earwig_core::SessionInfo, live: bool) {
        let attached = !info.launched && self.recorded.is_none();
        let mut action = None;
        if attached && let Some(o) = self.overview.latest(&self.session).cloned() {
            let mut unified = live.then(|| self.session.unified_log_running());
            let before = unified;
            action = logs_explainer(ui, &o, !self.logs.is_empty(), live, &mut unified);
            if unified != before {
                match unified {
                    Some(true) => {
                        if let Err(e) = self.session.start_unified_log() {
                            self.action_error = Some(e.to_string());
                        }
                    }
                    _ => self.session.stop_unified_log(),
                }
            }
            let unreadable = [&o.process.stdout, &o.process.stderr].iter().any(|s| {
                matches!(
                    s.kind,
                    earwig_core::StreamKind::Terminal
                        | earwig_core::StreamKind::Pipe
                        | earwig_core::StreamKind::Null
                )
            });
            if unreadable && self.logs.is_empty() {
                // The explanation is the content: no empty table under it.
                if let Some(a) = action {
                    self.act(a);
                }
                return;
            }
            ui.add_space(4.0);
        }
        if let Some(a) = action {
            self.act(a);
        }
        if self.logs_console {
            let mut table = false;
            self.console.show(ui, |ui| {
                if ui
                    .small_button("Table")
                    .on_hover_text("sortable, filterable table of the same lines")
                    .clicked()
                {
                    table = true;
                }
            });
            if table {
                self.logs_console = false;
            }
        } else {
            if ui
                .small_button("Console view")
                .on_hover_text("the lines as a console: newest at the bottom, requests highlighted")
                .clicked()
            {
                self.logs_console = true;
            }
            self.logs.show(ui, "logs");
        }
    }

    fn traffic_tab(&mut self, ui: &mut Ui, info: &earwig_core::SessionInfo, live: bool) {
        match self.mode {
            Mode::Full => self.traffic.show(ui, "traffic"),
            // Without capture, the proxy's decrypted flows are the
            // traffic.
            Mode::Reduced if self.proxy.is_some() => {
                ui.label(
                    RichText::new(
                        "Reduced mode: showing traffic through earwig's HTTPS proxy only \
                         (no packet capture).",
                    )
                    .color(Tone::Warn.of(ui)),
                );
                self.traffic.show(ui, "traffic");
            }
            Mode::Reduced => {
                if let Some(a) =
                    reduced_banner(ui, self.access_rows, self.tap.as_ref(), info.launched, live)
                {
                    self.act(a);
                }
                ui.add_space(4.0);
                if !self.traffic.is_empty() {
                    ui.checkbox(&mut self.show_polled, "Show polled connections instead")
                        .on_hover_text(
                            "the sockets socket polling saw (addresses and byte counts), \
                             instead of the requests",
                        );
                }
                if self.traffic.is_empty() || self.show_polled {
                    self.polled.show(ui, "traffic-polled");
                } else {
                    self.traffic.show(ui, "traffic");
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.pump();
        let info = self.session.info();
        let live = self.recorded.is_none() && !self.ended && info.process.pid != 0;
        self.header(ui, &info);
        if let Some(e) = &self.action_error {
            ui.label(RichText::new(e).color(Tone::Bad.of(ui)));
        }
        ui.horizontal_wrapped(|ui| {
            let mut tabs = Vec::new();
            // Recordings from before the Overview existed have none.
            if info.process.pid != 0 && (self.recorded.is_none() || self.has_overview) {
                tabs.push((Tab::Overview, "Overview".to_string()));
            }
            tabs.extend([
                (
                    Tab::Traffic,
                    if self.mode == Mode::Full || !self.traffic.is_empty() {
                        format!("Traffic ({})", self.traffic.len())
                    } else {
                        "Traffic".to_string()
                    },
                ),
                (
                    Tab::Connections,
                    format!("Connections ({})", self.connections.len()),
                ),
                (Tab::Logs, format!("Logs ({})", self.logs.len())),
                (
                    Tab::Profile,
                    match self.profile.profile_count() {
                        0 => "Profile".to_string(),
                        n => format!("Profile ({n})"),
                    },
                ),
            ]);
            for (t, name) in tabs {
                ui.selectable_value(&mut self.tab, t, name);
            }
        });
        ui.separator();
        match self.tab {
            Tab::Overview => {
                let reduced = self.mode == Mode::Reduced;
                if let Some(a) = self.overview.show(
                    ui,
                    &self.session,
                    live,
                    info.launched,
                    reduced,
                    self.tap.as_ref(),
                ) {
                    self.act(a);
                }
            }
            Tab::Traffic => self.traffic_tab(ui, &info, live),
            Tab::Connections => self.connections.show(ui, "connections"),
            Tab::Logs => self.logs_tab(ui, &info, live),
            Tab::Profile => self.profile.show(ui, &self.session),
        }
        // Dialogs float above the tabs.
        let opts = self.restart_opts.clone();
        if let RestartOutcome::Restarted(s) = self.restart.show(ui, opts) {
            self.replace_session(*s);
        }
        let runner = Arc::clone(&self.admin);
        self.capture.show(ui, &runner);
    }
}

/// `HH:MM` in local time.
fn hh_mm(ms: earwig_core::Millis) -> String {
    let t = clock_secs(ms);
    t.get(..5).unwrap_or(&t).to_string()
}

fn session_file_name(info: &earwig_core::SessionInfo) -> String {
    let name: String = info
        .process
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("earwig-{name}-{}.json", info.process.pid)
}

/// `~/x` as `$HOME/x`; anything else unchanged.
pub fn expand_tilde(path: &str) -> std::path::PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::PathBuf::from(home).join(rest),
        _ => std::path::PathBuf::from(path),
    }
}

/// `~/Downloads/<name>` when there is one, else the current directory.
/// Written with `~` so the box shows the part that matters.
fn default_export_path(name: &str) -> String {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .map(|h| h.join("Downloads"))
        .filter(|d| d.is_dir())
        .map(|_| format!("~/Downloads/{name}"))
        .unwrap_or_else(|| name.to_string())
}

impl ListenerPicker {
    /// A picker over a fixed list, with no background thread: for tests,
    /// screenshots and demos.
    pub fn with_listeners(listeners: Vec<Listener>) -> Self {
        let (_tx, rx) = mpsc::channel();
        ListenerPicker {
            listeners,
            error: None,
            rx,
            selected: BTreeSet::new(),
            filter: String::new(),
            command: String::new(),
            decrypt_https: false,
            updated: Some(Instant::now()),
        }
    }
}
