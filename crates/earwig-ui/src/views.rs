//! Ready-made views: the listener picker and a session's tabs.

use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use earwig_core::net::protobuf;
use earwig_core::table::{clock, human_bytes, human_duration};
use earwig_core::{
    Capabilities, ConnColumn, ConnState, Connection, Envelope, Event, Feature, Flow, FlowColumn,
    FlowKind, GrpcCall, GrpcMessage, HttpMessage, Level, Listener, LogColumn, LogRecord, Mode,
    Notice, NoticeLevel, ProxyStatus, Session, list_listeners,
};
use egui::{Color32, RichText, TextEdit, Ui};

use crate::profile::ProfileView;
use crate::table::{TableStyle, TableView};

const RED: Color32 = Color32::from_rgb(230, 90, 80);
const ORANGE: Color32 = Color32::from_rgb(230, 160, 60);
const GREEN: Color32 = Color32::from_rgb(110, 190, 110);
const BLUE: Color32 = Color32::from_rgb(110, 160, 230);
const GREY: Color32 = Color32::from_rgb(140, 140, 140);

/// Colour for a log level.
pub fn level_color(level: Level) -> Option<Color32> {
    match level {
        Level::Fatal | Level::Error => Some(RED),
        Level::Warn => Some(ORANGE),
        Level::Info | Level::Notice => Some(GREEN),
        Level::Debug | Level::Trace => Some(GREY),
        Level::Unknown => None,
    }
}

fn conn_color(c: &Connection, col: ConnColumn) -> Option<Color32> {
    match col {
        ConnColumn::State => match c.state {
            ConnState::Established | ConnState::Open => Some(GREEN),
            ConnState::Closed | ConnState::TimeWait => Some(GREY),
            ConnState::CloseWait | ConnState::FinWait1 | ConnState::FinWait2 => Some(ORANGE),
            _ => None,
        },
        ConnColumn::Service => c
            .service
            .as_ref()
            .filter(|s| s.category == earwig_core::ServiceCategory::Aws)
            .map(|_| ORANGE),
        _ if c.state == ConnState::Closed => Some(GREY),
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
        "{} {} [{}] via {} ({:?})\n{}",
        clock(l.ts_ms),
        l.level.as_str(),
        l.target.as_deref().unwrap_or("-"),
        l.source.short(),
        l.format,
        l.raw
    );
    for (k, v) in &l.fields {
        s.push_str(&format!("\n  {k} = {v}"));
    }
    s
}

fn status_color(status: u16) -> Option<Color32> {
    match status {
        200..=299 => Some(GREEN),
        300..=399 => Some(BLUE),
        400..=499 => Some(ORANGE),
        500..=599 => Some(RED),
        _ => None,
    }
}

fn flow_color(f: &Flow, col: FlowColumn) -> Option<Color32> {
    match col {
        FlowColumn::Status => f
            .response
            .as_ref()
            .and_then(|r| r.status)
            .and_then(status_color)
            .or_else(|| f.note.as_ref().map(|_| ORANGE)),
        FlowColumn::Kind => match f.kind {
            FlowKind::Http | FlowKind::Http2 | FlowKind::Grpc => Some(BLUE),
            FlowKind::Tls => Some(GREEN),
            _ => None,
        },
        FlowColumn::Service => f
            .service
            .as_ref()
            .filter(|s| s.category == earwig_core::ServiceCategory::Aws)
            .map(|_| ORANGE),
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
            widths: vec![95.0, 70.0, 230.0, 260.0, 50.0, 150.0, 75.0, 75.0],
            color: flow_color,
            details: flow_details,
            details_height: 260.0,
            noun: "flows",
        },
    )
}

/// A connections table with earwig's default columns and colours.
pub fn connections_table() -> TableView<Connection> {
    TableView::new(
        10_000,
        TableStyle {
            widths: vec![95.0, 260.0, 55.0, 50.0, 170.0, 95.0, 80.0, 80.0, 70.0],
            color: conn_color,
            details: conn_details,
            details_height: 110.0,
            noun: "connections",
        },
    )
}

/// A logs table with earwig's default columns and colours.
pub fn logs_table() -> TableView<LogRecord> {
    TableView::new(
        50_000,
        TableStyle {
            widths: vec![95.0, 60.0, 170.0],
            color: |l: &LogRecord, c| match c {
                LogColumn::Level => level_color(l.level),
                LogColumn::Message if l.level >= Level::Error => Some(RED),
                _ => None,
            },
            details: log_details,
            details_height: 110.0,
            noun: "log lines",
        },
    )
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
        ui.colored_label(
            ORANGE,
            "Reduced mode: byte counts from socket polling only, no packet contents.",
        );
        ui.label(
            RichText::new(
                "Packet capture adds HTTP/1.x requests and responses, TLS and DNS hostnames, \
                 and connections shorter than the poll interval.",
            )
            .small(),
        );
        if let Some(pc) = pc {
            ui.label(RichText::new(format!("Why it is off: {}", pc.detail)).small());
            if let Some(fix) = &pc.fix {
                ui.label(
                    RichText::new(format!("To turn it on: {fix}"))
                        .small()
                        .strong(),
                );
            }
        }
    });
}

/// One line saying which mode is active and what is missing; the full
/// list on hover.
pub fn capabilities_line(ui: &mut Ui, caps: &Capabilities) {
    let color = match caps.mode {
        Mode::Full => GREEN,
        Mode::Reduced => ORANGE,
    };
    let mut details = String::new();
    for f in &caps.features {
        details.push_str(&format!(
            "{} {}: {}\n",
            if f.available { "✔" } else { "✘" },
            f.feature.label(),
            f.detail
        ));
    }
    ui.label(RichText::new(&caps.summary).color(color).small())
        .on_hover_text(details.trim_end());
}

/// What the user asked the picker to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    /// Open a session for each of these pids.
    Open(Vec<u32>),
    /// Launch this command under earwig.
    Launch(String),
}

/// The list of listening processes, refreshed in the background, with
/// multi-selection by pid.
pub struct ListenerPicker {
    listeners: Vec<Listener>,
    error: Option<String>,
    rx: Receiver<Result<Vec<Listener>, String>>,
    selected: BTreeSet<u32>,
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

    pub fn selected(&self) -> &BTreeSet<u32> {
        &self.selected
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
                    let alive: BTreeSet<u32> = self.listeners.iter().map(|l| l.pid).collect();
                    self.selected.retain(|p| alive.contains(p));
                }
                Ok(Err(e)) => self.error = Some(e),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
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
            ui.colored_label(RED, e);
        }
        let f = self.filter.to_lowercase();
        let rows: Vec<&Listener> = self
            .listeners
            .iter()
            .filter(|l| {
                f.is_empty()
                    || l.port.to_string().contains(&f)
                    || l.name.to_lowercase().contains(&f)
                    || l.command.to_lowercase().contains(&f)
                    || l.pid.to_string() == f
            })
            .collect();
        let bottom = 135.0;
        egui::ScrollArea::vertical()
            .id_salt("listeners")
            .max_height((ui.available_height() - bottom).max(100.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.label(RichText::new("No listening processes found yet.").weak());
                }
                for l in rows {
                    let mut on = self.selected.contains(&l.pid);
                    let label = format!(":{}  {}  (pid {})", l.port, l.name, l.pid);
                    let r = ui.checkbox(&mut on, label);
                    let r = r.on_hover_text(format!(
                        "{}\nbound on {}",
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
                            self.selected.insert(l.pid);
                        } else {
                            self.selected.remove(&l.pid);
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
        ui.horizontal(|ui| {
            let n = self.selected.len();
            if ui
                .add_enabled(n > 0, egui::Button::new(format!("Open {n} selected")))
                .clicked()
            {
                action = Some(PickerAction::Open(self.selected.iter().copied().collect()));
            }
            if ui.add_enabled(n > 0, egui::Button::new("Clear")).clicked() {
                self.selected.clear();
            }
        });
        ui.label(RichText::new("Run a command under earwig (captures stdout/stderr):").small());
        ui.horizontal(|ui| {
            let r = ui.add(
                TextEdit::singleline(&mut self.command)
                    .hint_text("e.g. cargo run --bin server")
                    .desired_width(ui.available_width() - 50.0),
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
    Traffic,
    Connections,
    Logs,
    Profile,
}

/// One session's tabs: Traffic, Connections, Logs, Profile.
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
    exited: Option<String>,
    profile: ProfileView,
    export_path: String,
    export_status: Option<(bool, String)>,
    proxy: Option<ProxyStatus>,
}

impl SessionView {
    pub fn new(session: Session) -> Self {
        let events = session.subscribe();
        let info = session.info();
        SessionView {
            title: format!("{} ({})", info.process.name, info.process.pid),
            session,
            events,
            tab: if info.capabilities.mode == Mode::Full {
                Tab::Traffic
            } else {
                Tab::Connections
            },
            mode: info.capabilities.mode,
            connections: connections_table(),
            traffic: flows_table(),
            polled: flows_table(),
            logs: logs_table(),
            notices: Vec::new(),
            exited: None,
            profile: ProfileView::new(),
            export_path: default_export_path(&session_file_name(&info)),
            export_status: None,
            proxy: None,
        }
    }

    /// The session's HTTPS proxy status, when it has one.
    pub fn proxy(&self) -> Option<&ProxyStatus> {
        self.proxy.as_ref()
    }

    /// The Profile tab's state (profiles, heap, leaks received so far).
    pub fn profile(&self) -> &ProfileView {
        &self.profile
    }

    pub fn profile_mut(&mut self) -> &mut ProfileView {
        &mut self.profile
    }

    /// Write the session to `path` as one JSON file (see
    /// `earwig_core::SessionExport`).
    pub fn export_to(&self, path: &str) -> earwig_core::Result<()> {
        self.session.export_to(path)
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_running(&self) -> bool {
        self.exited.is_none()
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
                Event::Flow(f) => self.traffic.push(*f),
                Event::Log(l) => self.logs.push(l),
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
                    self.exited = Some(match (x.code, x.signal) {
                        (Some(c), _) => format!("exited with code {c}"),
                        (None, Some(s)) => format!("killed by signal {s}"),
                        _ => "process exited".into(),
                    })
                }
                _ => {}
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.pump();
        let info = self.session.info();
        ui.horizontal(|ui| {
            ui.strong(&self.title);
            ui.label(RichText::new(&info.process.command).weak().small());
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
                    self.export_status = Some(match self.session.export_to(&path) {
                        Ok(()) => (true, format!("saved {path}")),
                        Err(e) => (false, format!("export failed: {e}")),
                    });
                }
                ui.add(
                    TextEdit::singleline(&mut self.export_path)
                        .desired_width(280.0)
                        .hint_text("export file"),
                );
                if let Some((ok, msg)) = &self.export_status {
                    ui.colored_label(if *ok { GREEN } else { RED }, msg);
                }
            });
        });
        ui.horizontal(|ui| {
            capabilities_line(ui, &info.capabilities);
            if let Some(p) = &self.proxy {
                let c = if p.running { GREEN } else { GREY };
                ui.label(RichText::new(proxy_line(p)).color(c).small())
                    .on_hover_text(format!(
                        "Only processes started with the proxy's variables are decrypted.\nCA certificate: {}\nPassthrough: {}",
                        p.ca_cert.as_deref().unwrap_or("-"),
                        if p.passthrough.is_empty() {
                            "-".to_string()
                        } else {
                            p.passthrough.join(", ")
                        }
                    ));
            }
            if let Some(x) = &self.exited {
                ui.colored_label(ORANGE, x);
            }
            if let Some(n) = self.notices.last() {
                let c = match n.level {
                    NoticeLevel::Info => BLUE,
                    NoticeLevel::Warn => ORANGE,
                    NoticeLevel::Error => RED,
                };
                let all = self
                    .notices
                    .iter()
                    .map(|n| n.message.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                ui.label(RichText::new(&n.message).color(c).small())
                    .on_hover_text(all);
            }
        });
        ui.horizontal(|ui| {
            for (t, name) in [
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
            ] {
                ui.selectable_value(&mut self.tab, t, name);
            }
        });
        ui.separator();
        match self.tab {
            Tab::Traffic => match self.mode {
                Mode::Full => self.traffic.show(ui, "traffic"),
                // Without capture, the proxy's decrypted flows are the
                // traffic.
                Mode::Reduced if self.proxy.is_some() => {
                    ui.label(
                        RichText::new(
                            "Reduced mode: showing traffic through earwig's HTTPS proxy only \
                             (no packet capture).",
                        )
                        .small()
                        .color(ORANGE),
                    );
                    self.traffic.show(ui, "traffic");
                }
                Mode::Reduced => {
                    capture_banner(ui, &info.capabilities);
                    ui.add_space(4.0);
                    self.polled.show(ui, "traffic-polled");
                }
            },
            Tab::Connections => self.connections.show(ui, "connections"),
            Tab::Logs => self.logs.show(ui, "logs"),
            Tab::Profile => self.profile.show(ui, &self.session),
        }
    }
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

/// `~/Downloads/<name>` when there is one, else the current directory.
fn default_export_path(name: &str) -> String {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .map(|h| h.join("Downloads"))
        .filter(|d| d.is_dir())
        .map(|d| d.join(name).to_string_lossy().into_owned())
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
