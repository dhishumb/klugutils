//! Ready-made views: a session's tabs (the listener picker is in
//! [`crate::picker`]).

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use earwig_core::net::protobuf;
use earwig_core::table::{clock, clock_secs, date_time, human_bytes, human_duration};
use earwig_core::{
    Capabilities, ConnColumn, ConnState, Connection, Envelope, Event, Feature, Flow, FlowColumn,
    FlowKind, GrpcCall, GrpcMessage, HttpMessage, Level, LogColumn, LogRecord, Mode, Notice,
    NoticeLevel, ProxyStatus, Recorded, Session, TapStatus,
};
use egui::{RichText, TextEdit, Ui};

use crate::actions::{
    CaptureFlow, RestartFlow, RestartOutcome, SessionAction, logs_explainer, reduced_banner,
};
use crate::aws::AwsView;
pub use crate::badge::level_tone;
use crate::badge::{direction_tone, method_tone, service_tone, status_tone};
use crate::console::ConsoleView;
use crate::keys::{Action, Outcome};
use crate::overview::OverviewView;
pub use crate::picker::{ListenerPicker, PickerAction};
use crate::profile::ProfileView;
use crate::table::{KeyTable, TableStyle, TableView};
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
                // One JSON document on one line: indented to read.
                let pretty = earwig_core::body::pretty_json(p);
                let p = pretty.as_deref().unwrap_or(p);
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

/// What a call's Profile pane reads: the session's profiles, heap
/// snapshots, processes and resource readings, and the outbound flows
/// the app's processes made while `call` ran (from the Traffic rows that
/// come with it).
fn call_context<'a>(
    session: &'a Session,
    profile: &'a ProfileView,
    in_process: Option<&earwig_core::InProcessStatus>,
    main_name: &str,
    recorded: bool,
    call: Option<(&Flow, &[Flow])>,
    own_packages: &'a [String],
) -> crate::detail::profile::CallContext<'a> {
    let python = in_process.map(|s| s.python.clone()).unwrap_or_default();
    let overview = session.overview();
    let status = session.profile_status();
    let processes = crate::detail::profile::app_processes(
        (session.pid(), main_name),
        overview.as_ref(),
        if python.active() { &python.pids } else { &[] },
        status.node_inspect,
    );
    let now_ms = earwig_core::now_ms();
    let called_from = call.and_then(|(f, flows)| {
        earwig_core::profile::callpath::called_from(f, flows).map(|g| {
            (
                g.id,
                earwig_core::Tabular::cell(g, FlowColumn::Request, 0),
                f.ts_ms.saturating_sub(g.ts_ms),
            )
        })
    });
    let outbound = call.map_or_else(Vec::new, |(f, flows)| {
        let pids: Vec<u32> = processes.iter().map(|p| p.pid).collect();
        let end = f.end_ms.unwrap_or(now_ms);
        earwig_core::profile::callpath::outbound_during(flows, &pids, f.ts_ms, end, f.id, now_ms)
    });
    crate::detail::profile::CallContext {
        profiles: profile.profiles(),
        heap: profile.heap(),
        timed: python.active() || processes.iter().any(|p| p.inspector),
        processes,
        sampling: status.sampling,
        live: session.is_running() && !recorded,
        launched: session.info().launched,
        now_ms,
        resources: Some(session),
        outbound,
        own_packages,
        called_from,
    }
}

impl crate::detail::profile::Readings for Session {
    fn between(
        &self,
        from_ms: earwig_core::model::Millis,
        to_ms: earwig_core::model::Millis,
    ) -> Vec<earwig_core::overview::ResourceSample> {
        self.resources_between(from_ms, to_ms)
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
    if f.detail_dropped {
        s.push_str(
            "bodies dropped: an older row, past the memory earwig keeps for traffic \
             (headers and sizes remain)\n",
        );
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
    if let Some(a) = &f.aws {
        s.push('\n');
        s.push_str(&earwig_core::aws::call_text(a));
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

/// The Status cell's hover: the gRPC message, the AWS error code and
/// message, or why the exchange has no status.
fn flow_hover(f: &Flow, col: FlowColumn) -> Option<String> {
    match col {
        FlowColumn::Status => {
            if let Some(g) = &f.grpc
                && let (Some(n), Some(name)) = (g.status, g.status_name())
            {
                return Some(match &g.message {
                    Some(m) => format!("gRPC {n} {name}: {m}"),
                    None => format!("gRPC {n} {name}"),
                });
            }
            let status = f.response.as_ref().and_then(|r| r.status);
            if let Some(a) = &f.aws
                && let Some(code) = &a.error_code
            {
                return Some(format!(
                    "{}{code}{}",
                    status.map(|s| format!("{s} ")).unwrap_or_default(),
                    a.error_message
                        .as_deref()
                        .map(|m| format!(": {m}"))
                        .unwrap_or_default()
                ));
            }
            match (status, &f.note) {
                (None, Some(n)) => Some(n.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Traffic columns, in `FlowColumn` display order: Time, Kind, Host,
/// Request, Summary, Status, Service, Bytes in, Bytes out, Duration,
/// Process.
const FLOW_WIDTHS: [f32; 11] = [
    95.0, 95.0, 190.0, 250.0, 190.0, 90.0, 140.0, 75.0, 75.0, 70.0, 130.0,
];
/// Which Traffic columns give way first in a narrow window (higher
/// first): byte counts, then service and kind, duration, ...; Request and
/// Status stay.
const FLOW_PRIORITY: [u8; 11] = [2, 3, 2, 0, 1, 0, 4, 6, 5, 3, 2];
/// Request and Summary keep room to be read.
const FLOW_MIN_WIDTHS: [f32; 11] = [0.0, 0.0, 0.0, 160.0, 160.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
/// For polled connections (no request or status): the byte counts are
/// the point, so they stay longest.
const POLLED_PRIORITY: [u8; 11] = [3, 4, 0, 0, 0, 0, 5, 1, 1, 2, 2];

/// A traffic table (flows, HTTP exchanges) with earwig's default columns
/// and colours.
pub fn flows_table() -> TableView<Flow> {
    TableView::new(
        20_000,
        TableStyle {
            widths: FLOW_WIDTHS.to_vec(),
            color: flow_tone,
            details: flow_details,
            details_height: 340.0,
            noun: "flows",
            streaming: true,
        },
    )
    .with_badges(flow_badge)
    .with_hover(flow_hover)
    .with_priorities(&FLOW_PRIORITY)
    .with_min_widths(&FLOW_MIN_WIDTHS)
    .with_time((FlowColumn::Time, |f: &Flow| f.ts_ms))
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
    // Time, Host, Port, Proto, Service, State, Bytes in, Bytes out,
    // Duration: the protocol and service give way first, the byte counts
    // late.
    .with_priorities(&[3, 0, 0, 6, 5, 1, 2, 2, 4])
    .with_time((ConnColumn::Time, |c: &Connection| c.first_seen_ms))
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
    .with_priorities(&[1, 0, 2, 0])
    .with_time((LogColumn::Time, |l: &LogRecord| l.ts_ms))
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
pub(crate) fn capabilities_text(caps: &Capabilities) -> String {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Traffic,
    Connections,
    Logs,
    Profile,
    /// AWS API calls (shown once there is one).
    Aws,
}

/// Traffic columns left out: Process unless the session sees many
/// programs (proxy-only), Summary until a row has one.
fn traffic_hidden(proxy_only: bool, has_summary: bool) -> Vec<FlowColumn> {
    let mut v = Vec::new();
    if !proxy_only {
        v.push(FlowColumn::Process);
    }
    if !has_summary {
        v.push(FlowColumn::Summary);
    }
    v
}

/// One session's tabs: Overview, Traffic, Connections, Logs, Profile,
/// and AWS when the app calls AWS.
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
    aws: AwsView,
    notices: Vec<Notice>,
    title: String,
    /// What the app is called in the listener list (its project), when
    /// the tab should say that rather than the process name.
    app_title: Option<String>,
    /// The project's package name from the listener list, used instead of
    /// `app_title` when naming by package.
    app_package: Option<String>,
    /// The project's folder: where the run box started it, else the
    /// listener list's project root.
    project_dir: Option<String>,
    /// How projects are named (folder or package name).
    naming: earwig_core::ProjectNaming,
    /// The app as the last overview saw it (for a launched program, the
    /// server it started): name, pid, project. Titles the tab when the
    /// listener list did not.
    seen_app: Option<(String, u32, Option<earwig_core::overview::ProjectInfo>)>,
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
    /// Installed packages the Profile pane counts as the app's code
    /// (`profile_own_packages`).
    own_packages: Vec<String>,
    /// The packages the project names as its own (path, editable and
    /// workspace dependencies: `earwig_core::own_deps`), read once per
    /// project folder: (the folder, the names; at most
    /// `own_deps::MAX_NAMES`), let go with the session.
    found_own: std::sync::Mutex<Option<(String, Vec<String>)>>,
    /// "mine" was clicked on a package in the Profile pane: the window
    /// adds it to `profile_own_packages`.
    own_package_ask: Option<String>,
    /// Options for a restarted program's session.
    restart_opts: earwig_core::SessionOptions,
    /// An overview event arrived (recordings: the export had one).
    has_overview: bool,
    /// What earwig sees from inside a program it started.
    in_process: Option<earwig_core::InProcessStatus>,
    /// A Traffic row has a body summary (the Summary column shows).
    has_summary: bool,
    /// "Tap incoming requests" on an app with several ports: which one.
    tap_picker: Option<TapPicker>,
    /// When [`SessionView::expire_unused`] last ran (ms).
    swept_ms: u64,
    /// `xx`: no header and no tab row (the window hides its own strip).
    bars_hidden: bool,
    /// The tables' Time column as `12s ago`.
    relative_time: bool,
    /// The open Traffic row's panes (Headers, Payload, ...): built for
    /// that row only, let go when it closes.
    detail: crate::detail::FlowDetail,
    /// An earwig started the process this session attached to (from its
    /// overview: `earwig (63651)`): the Overview says so instead of
    /// "earwig did not start it".
    started_by: Option<String>,
    /// A restart replaced this session's program since the window last
    /// asked: the new title ([`SessionView::take_restarted`]).
    restarted: Option<String>,
}

/// Which table a tab shows, for the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Traffic,
    Polled,
    Connections,
    Logs,
    Aws,
}

/// Choosing the port the tap relays to, for an app that listens on
/// several (`earwig stream --tap-to PORT` on the command line).
#[derive(Clone, Debug)]
struct TapPicker {
    ports: Vec<u16>,
    chosen: u16,
}

impl SessionView {
    pub fn new(session: Session) -> Self {
        let events = session.subscribe();
        let info = session.info();
        let recorded = session.recorded();
        let is_recorded = recorded.is_some();
        let mut polled = flows_table().with_priorities(&POLLED_PRIORITY);
        // Polled sockets have no request or status; their process is the
        // session's.
        polled.set_hidden_columns(&[
            FlowColumn::Request,
            FlowColumn::Summary,
            FlowColumn::Status,
            FlowColumn::Process,
        ]);
        // A proxy-only session (pid 0) sees many programs: name each
        // flow's. Other sessions watch one process.
        let proxy_only = info.process.pid == 0;
        let mut traffic = flows_table().with_removal();
        traffic.set_hidden_columns(&traffic_hidden(proxy_only, false));
        let tab = if proxy_only {
            // The proxy-only session watches no process: it has nothing
            // but traffic.
            Tab::Traffic
        } else if recorded.is_some() {
            if info.capabilities.mode == Mode::Full {
                Tab::Traffic
            } else {
                Tab::Connections
            }
        } else if info.launched {
            Tab::Logs
        } else {
            Tab::Overview
        };
        let mut v = SessionView {
            title: if proxy_only {
                info.process.name.clone()
            } else {
                format!("{} ({})", info.process.name, info.process.pid)
            },
            session,
            events,
            tab,
            mode: info.capabilities.mode,
            connections: connections_table(),
            traffic,
            polled,
            logs: logs_table(),
            aws: AwsView::default(),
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
            own_packages: Vec::new(),
            found_own: std::sync::Mutex::new(None),
            own_package_ask: None,
            // "Restart under earwig" promises the helpers inside the
            // program (off by default in the SDK); `set_restart_options`
            // changes that.
            restart_opts: earwig_core::SessionOptions {
                in_process: earwig_core::InProcessOptions::ON,
                ..Default::default()
            },
            has_overview: false,
            app_title: None,
            app_package: None,
            project_dir: None,
            naming: earwig_core::ProjectNaming::Folder,
            seen_app: None,
            in_process: None,
            has_summary: false,
            tap_picker: None,
            swept_ms: 0,
            bars_hidden: false,
            relative_time: false,
            detail: crate::detail::FlowDetail::default(),
            started_by: None,
            restarted: None,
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
        self.aws.set_recorded(true);
    }

    /// The Traffic table (for tests and embedding).
    #[doc(hidden)]
    pub fn traffic_table(&self) -> &TableView<Flow> {
        &self.traffic
    }

    /// The Traffic table, to read its rows in display order (tests).
    #[doc(hidden)]
    pub fn traffic_table_mut(&mut self) -> &mut TableView<Flow> {
        &mut self.traffic
    }

    /// The AWS table, to read and select its rows (tests).
    #[doc(hidden)]
    pub fn aws_table_mut(&mut self) -> &mut TableView<earwig_core::aws::AwsRow> {
        self.aws.table_mut()
    }

    /// The Traffic details' pane shown (Headers, Payload, ...).
    pub fn detail_tab(&self) -> crate::detail::DetailTab {
        self.detail.tab
    }

    pub fn set_detail_tab(&mut self, t: crate::detail::DetailTab) {
        self.detail.tab = t;
    }

    /// The This call pane's `?` text is open (the window remembers it in
    /// `window.json`, for every session; closed at first).
    pub fn call_help_open(&self) -> bool {
        self.detail.call_view.help_open
    }

    pub fn set_call_help_open(&mut self, open: bool) {
        self.detail.call_view.help_open = open;
    }

    /// The packages a call's This call pane counts as the app's code:
    /// `profile_own_packages`, then those the project's manifests name as
    /// built from a folder (read once per project folder; nothing when
    /// the session knows no project).
    pub fn owned_packages(&self) -> Vec<String> {
        let mut own = self.own_packages.clone();
        let root = self
            .session
            .overview()
            .and_then(|o| o.code.project)
            .map(|p| p.root);
        if let Some(root) = root
            && let Ok(mut found) = self.found_own.lock()
        {
            if found.as_ref().is_none_or(|(r, _)| *r != root) {
                let names = earwig_core::own_deps::own_packages(std::path::Path::new(&root));
                *found = Some((root, names));
            }
            if let Some((_, names)) = found.as_ref() {
                for n in names {
                    if !own.contains(n) {
                        own.push(n.clone());
                    }
                }
            }
        }
        own
    }

    /// Installed packages the Profile pane counts as the app's own code
    /// (`profile_own_packages`).
    pub fn set_own_packages(&mut self, own: &[String]) {
        if self.own_packages != own {
            self.own_packages = own.to_vec();
        }
    }

    /// The Python locals that name a step (`profile_step_labels`), for
    /// the session's next profile windows.
    pub fn set_step_labels(&mut self, names: &[String]) {
        self.session.set_step_labels(names);
    }

    /// A package "mine" was clicked on in the Profile pane since the
    /// last call (the window adds it to `profile_own_packages`).
    pub fn take_own_package_ask(&mut self) -> Option<String> {
        self.own_package_ask.take()
    }

    /// The reader opened or closed the `?` text here since the last
    /// call: whether it is open now.
    pub fn take_call_help_change(&mut self) -> Option<bool> {
        let v = &mut self.detail.call_view;
        std::mem::take(&mut v.help_clicked).then_some(v.help_open)
    }

    /// The This call pane's sub-tab (Summary, Call path, ...), remembered
    /// in `window.json` for the window, not per row.
    pub fn call_tab(&self) -> crate::detail::profile::CallTab {
        self.detail.call_view.tab
    }

    pub fn set_call_tab(&mut self, tab: crate::detail::profile::CallTab) {
        self.detail.call_view.tab = tab;
    }

    /// Show a sub-tab as a click on it does (the window remembers it).
    pub fn choose_call_tab(&mut self, tab: crate::detail::profile::CallTab) {
        self.detail.call_view.set_tab(tab);
    }

    /// The reader chose a sub-tab here since the last call: which.
    pub fn take_call_tab_change(&mut self) -> Option<crate::detail::profile::CallTab> {
        let v = &mut self.detail.call_view;
        std::mem::take(&mut v.tab_clicked).then_some(v.tab)
    }

    /// The Python step functions timed exactly from their first call
    /// (`profile_step_functions`), for the session's next profile windows.
    pub fn set_step_functions(&mut self, patterns: &[String]) {
        self.session.set_step_functions(patterns);
    }

    /// The Profile pane's view state (tests: expand all, framework frames).
    #[doc(hidden)]
    pub fn call_view(&self) -> &crate::detail::profile::CallView {
        &self.detail.call_view
    }

    /// The outbound call opened from a call's Profile pane, if one is.
    #[doc(hidden)]
    pub fn outbound_jump(&self) -> Option<&crate::detail::Jump> {
        self.detail.jump.as_ref()
    }

    /// The row whose panes are held, and roughly the bytes they hold
    /// (tests of the bound: nothing for a row that is not open).
    #[doc(hidden)]
    pub fn detail_held(&self) -> (Option<u64>, usize) {
        (self.detail.holds(), self.detail.weight())
    }

    /// The Traffic table, its open row's details drawn as panes.
    fn show_traffic(&mut self, ui: &mut Ui) {
        let mut ask = None;
        let open =
            self.detail.tab == crate::detail::DetailTab::Profile && self.traffic.details_open();
        let own = if open {
            self.owned_packages()
        } else {
            Vec::new()
        };
        let cx = if open {
            let main_name = self
                .seen_app
                .as_ref()
                .map(|a| a.0.clone())
                .unwrap_or_else(|| self.title.clone());
            Some(call_context(
                &self.session,
                &self.profile,
                self.in_process.as_ref(),
                &main_name,
                self.recorded.is_some(),
                self.traffic
                    .selected_row()
                    .map(|f| (f, self.traffic.rows())),
                &own,
            ))
        } else {
            None
        };
        let detail = &mut self.detail;
        let empty = crate::detail::profile::CallContext {
            profiles: &[],
            heap: &[],
            processes: Vec::new(),
            sampling: false,
            live: false,
            timed: false,
            launched: false,
            now_ms: 0,
            resources: None,
            outbound: Vec::new(),
            own_packages: &[],
            called_from: None,
        };
        self.traffic.show_with(
            ui,
            "traffic",
            Some(&mut |ui: &mut Ui, f: &Flow| {
                ask = detail.show(ui, f, cx.as_ref().unwrap_or(&empty));
            }),
        );
        drop(cx);
        let read = self.detail.call_reads().to_vec();
        if !read.is_empty() {
            self.profile
                .mark_timelines_read(&read, earwig_core::now_ms());
        }
        match ask {
            Some(crate::detail::profile::CallAsk::ProfileCalls(on)) => {
                self.action_error = self.profile_calls(on).err();
            }
            Some(crate::detail::profile::CallAsk::Restart { inspect }) => {
                self.act(if inspect {
                    SessionAction::RestartInspecting
                } else {
                    SessionAction::Restart
                });
            }
            Some(crate::detail::profile::CallAsk::Open { id, index }) => {
                self.open_outbound(id, index);
            }
            Some(crate::detail::profile::CallAsk::Back) => {
                self.outbound_back();
            }
            Some(crate::detail::profile::CallAsk::Caller(id)) => {
                if self.traffic.row(id).is_some() {
                    self.detail.jump = None;
                    self.traffic.select(Some(id));
                    self.set_detail_tab(crate::detail::DetailTab::Profile);
                } else {
                    self.action_error = Some("that call is no longer in the Traffic table".into());
                }
            }
            Some(crate::detail::profile::CallAsk::Mine(package)) => {
                self.own_package_ask = Some(package);
            }
            None => {}
        }
        self.release_detail();
    }

    /// Open the outbound call `id` (the `index`th of the open call's
    /// Profile pane) in its own details, remembering the call to come
    /// back to (`gb`).
    fn open_outbound(&mut self, id: u64, index: usize) {
        let Some(from) = self.traffic.selected_row() else {
            return;
        };
        if self.traffic.row(id).is_none() {
            self.action_error = Some("that call is no longer in the Traffic table".into());
            return;
        }
        // From the call's pane: remember it; from an outbound call (go):
        // keep the call it came from.
        let jump = match self.detail.jump.take() {
            Some(mut j) if j.list.get(j.at) == Some(&from.id) => {
                j.at = index.min(j.list.len().saturating_sub(1));
                j
            }
            _ => {
                let list = self
                    .detail
                    .call_built()
                    .filter(|b| b.id == from.id)
                    .map(|b| b.outbound_ids())
                    .unwrap_or_default();
                crate::detail::Jump {
                    from: from.id,
                    from_label: earwig_core::Tabular::cell(
                        from,
                        earwig_core::table::FlowColumn::Request,
                        0,
                    ),
                    at: index.min(list.len().saturating_sub(1)),
                    list,
                }
            }
        };
        self.detail.jump = Some(jump);
        self.traffic.select(Some(id));
        self.set_detail_tab(crate::detail::DetailTab::Headers);
    }

    /// `go`: the open call's first outbound call, or from an outbound
    /// call the next one. False (and nothing changes) when there is none.
    pub fn outbound_next(&mut self) -> bool {
        let open = self.traffic.selected();
        if let Some(j) = &self.detail.jump
            && j.list.get(j.at).copied() == open
        {
            let at = j.at + 1;
            return match j.list.get(at) {
                Some(&id) => {
                    self.open_outbound(id, at);
                    true
                }
                None => false,
            };
        }
        let Some(open) = open else {
            return false;
        };
        let first = self
            .detail
            .call_built()
            .filter(|b| b.id == open)
            .and_then(|b| b.outbound_ids().first().copied());
        match first {
            Some(id) => {
                self.open_outbound(id, 0);
                true
            }
            None => false,
        }
    }

    /// `gb`: back to the call an outbound call was opened from, on its
    /// Profile pane. False when no outbound call is open from one.
    pub fn outbound_back(&mut self) -> bool {
        let Some(j) = self.detail.jump.take() else {
            return false;
        };
        if self.traffic.row(j.from).is_none() {
            self.action_error = Some("that call is no longer in the Traffic table".into());
            return false;
        }
        self.traffic.select(Some(j.from));
        self.set_detail_tab(crate::detail::DetailTab::Profile);
        true
    }

    /// The Profile pane of the Traffic row `f`, as text (tests, and the
    /// owner's report): what the window would draw for it now.
    #[doc(hidden)]
    pub fn call_pane_text(&self, f: &Flow) -> String {
        let own = self.owned_packages();
        let main_name = self
            .seen_app
            .as_ref()
            .map(|a| a.0.clone())
            .unwrap_or_else(|| self.title.clone());
        let cx = call_context(
            &self.session,
            &self.profile,
            self.in_process.as_ref(),
            &main_name,
            self.recorded.is_some(),
            Some((f, self.traffic.rows())),
            &own,
        );
        crate::detail::profile::CallBuilt::new(f, &cx).text()
    }

    /// The Profile pane of the Traffic row `f`, built (structured tests).
    #[doc(hidden)]
    pub fn call_pane(&self, f: &Flow) -> crate::detail::profile::CallBuilt {
        let own = self.owned_packages();
        let main_name = self
            .seen_app
            .as_ref()
            .map(|a| a.0.clone())
            .unwrap_or_else(|| self.title.clone());
        let cx = call_context(
            &self.session,
            &self.profile,
            self.in_process.as_ref(),
            &main_name,
            self.recorded.is_some(),
            Some((f, self.traffic.rows())),
            &own,
        );
        crate::detail::profile::CallBuilt::new(f, &cx)
    }

    /// Profile the next calls (`:profile on`, the Profile pane's button):
    /// sample window after window until stopped, with the Profile tab's
    /// window length. Only where a process times its samples (earwig's
    /// Python agent, a node with its inspector open): elsewhere a window
    /// cannot be cut to one call, so nothing is started and the error
    /// says why.
    pub fn profile_calls(&mut self, on: bool) -> Result<String, String> {
        if !on {
            self.session.stop_profile();
            return Ok("profiling: off".into());
        }
        if !self.session.is_running() || self.recorded.is_some() {
            return Err("the program is not running".into());
        }
        let python = self.in_process.as_ref().is_some_and(|s| {
            s.python.active() || s.python.state == earwig_core::ProbeState::Waiting
        });
        let main_name = self
            .seen_app
            .as_ref()
            .map(|a| a.0.clone())
            .unwrap_or_else(|| self.title.clone());
        let processes = crate::detail::profile::app_processes(
            (self.session.pid(), &main_name),
            self.session.overview().as_ref(),
            &[],
            self.session.profile_status().node_inspect,
        );
        if !python && !processes.iter().any(|p| p.inspector) {
            return Err(crate::detail::profile::cannot_profile(
                &processes,
                self.session.info().launched,
            ));
        }
        let req = earwig_core::ProfileRequest {
            duration: std::time::Duration::from_secs(self.profile.default_secs().into()),
            interval: std::time::Duration::from_millis(5),
            repeat: true,
            runtime: earwig_core::Runtime::Auto,
        };
        self.session.start_profile(req).map_err(|e| e.to_string())?;
        Ok(format!(
            "profiling the next calls: windows of {} s, one after another, until p again (or \
             :profile off)",
            self.profile.default_secs()
        ))
    }

    /// Let go of the panes' contents when their row is no longer open
    /// (closed, another row selected, or let go by the table).
    fn release_detail(&mut self) {
        let open = self
            .traffic
            .selected_row()
            .filter(|_| self.traffic.details_open())
            .map(|f| f.id);
        // The way back lasts while the outbound call it opened is open.
        if self
            .detail
            .jump
            .as_ref()
            .is_some_and(|j| open.is_none() || j.list.get(j.at).copied() != open)
        {
            self.detail.jump = None;
        }
        let Some(held) = self.detail.holds() else {
            return;
        };
        if open != Some(held) {
            self.detail.release();
        }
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

    /// `xx`: leave out the header (title, command, export, status lines)
    /// and the tab row, for more room.
    pub fn set_bars_hidden(&mut self, hidden: bool) {
        self.bars_hidden = hidden;
    }

    /// The tables' Time column as `12s ago` (true) or the clock.
    pub fn set_relative_time(&mut self, relative: bool) {
        self.relative_time = relative;
        self.traffic.set_relative_time(relative);
        self.polled.set_relative_time(relative);
        self.connections.set_relative_time(relative);
        self.logs.set_relative_time(relative);
    }

    /// The tabs this session shows, in order, with their labels
    /// (`Traffic (12)`): what `gt`, `gT` and `1`-`9` walk.
    pub fn tabs(&self) -> Vec<(Tab, String)> {
        let pid = self.session.pid();
        let mut tabs = Vec::new();
        // Recordings from before the Overview existed have none.
        if pid != 0 && (self.recorded.is_none() || self.has_overview) {
            tabs.push((Tab::Overview, "Overview".to_string()));
        }
        // A proxy-only session watches no process: no connections,
        // logs or profile can come, so it has only Traffic (and AWS).
        let proxy_only = pid == 0;
        tabs.push((
            Tab::Traffic,
            if self.mode == Mode::Full || !self.traffic.is_empty() || proxy_only {
                format!("Traffic ({})", self.traffic.len())
            } else {
                "Traffic".to_string()
            },
        ));
        if !proxy_only {
            tabs.extend([
                (
                    Tab::Connections,
                    format!("Connections ({})", self.connections.len()),
                ),
                (Tab::Logs, format!("Logs ({})", self.logs.len())),
            ]);
        }
        if !self.aws.is_empty() || self.tab == Tab::Aws {
            tabs.push((Tab::Aws, format!("AWS ({})", self.aws.len())));
        }
        if !proxy_only {
            tabs.push((
                Tab::Profile,
                match self.profile.profile_count() {
                    0 => "Whole program".to_string(),
                    n => format!("Whole program ({n})"),
                },
            ));
        }
        tabs
    }

    /// The tab shown, as the tab row names it (`Traffic`).
    pub fn tab_name(&self) -> &'static str {
        match self.tab {
            Tab::Overview => "Overview",
            Tab::Traffic => "Traffic",
            Tab::Connections => "Connections",
            Tab::Logs => "Logs",
            Tab::Profile => "Whole program",
            Tab::Aws => "AWS",
        }
    }

    /// The help's topic for where the keyboard is (its Here).
    pub fn here_topic(&self) -> &'static str {
        match self.tab {
            Tab::Profile => crate::keys::TOPIC_PROFILE,
            Tab::Overview => crate::keys::TOPIC_RESTART,
            _ if self.shown_table() == Some(Shown::Traffic) && self.traffic.details_open() => {
                crate::keys::TOPIC_REQUEST
            }
            _ if self.shown_table().is_some() => crate::keys::TOPIC_TABLE,
            _ => crate::keys::TOPIC_VIEWS,
        }
    }

    /// Do what a gap's button does (`:restart`, `:restart decrypt`).
    pub fn run_action(&mut self, a: SessionAction) {
        self.act(a);
    }

    /// Write the session to `path` (the export box's path when `None`),
    /// as Export does; the line it says.
    pub fn export_now(&mut self, path: Option<&str>) -> (bool, String) {
        if let Some(p) = path {
            self.export_path = p.to_string();
        }
        let path = self.export_path.trim().to_string();
        let r = match self.export_to(&path) {
            Ok(()) => (true, format!("saved {}", expand_tilde(&path).display())),
            Err(e) => (false, format!("export failed: {e}")),
        };
        self.export_status = Some(r.clone());
        r
    }

    /// Which table the tab shows now (the keys act on it), if any.
    fn shown_table(&self) -> Option<Shown> {
        match self.tab {
            Tab::Connections => Some(Shown::Connections),
            Tab::Logs if !self.logs_console => Some(Shown::Logs),
            Tab::Aws => Some(Shown::Aws),
            Tab::Traffic => {
                let in_process = self.in_process.as_ref().is_some_and(|s| s.traffic.active());
                match self.mode {
                    Mode::Full => Some(Shown::Traffic),
                    Mode::Reduced if self.proxy.is_some() && !in_process => Some(Shown::Traffic),
                    Mode::Reduced if in_process => {
                        (!self.traffic.is_empty()).then_some(Shown::Traffic)
                    }
                    Mode::Reduced if self.traffic.is_empty() || self.show_polled => {
                        Some(Shown::Polled)
                    }
                    Mode::Reduced => Some(Shown::Traffic),
                }
            }
            _ => None,
        }
    }

    fn key_table(&mut self) -> Option<&mut dyn KeyTable> {
        Some(match self.shown_table()? {
            Shown::Traffic => &mut self.traffic,
            Shown::Polled => &mut self.polled,
            Shown::Connections => &mut self.connections,
            Shown::Logs => &mut self.logs,
            Shown::Aws => self.aws.table_mut(),
        })
    }

    /// When the newest thing Esc would undo in this session's table was
    /// done (0: nothing to undo; see [`TableView::newest_undo`]).
    pub fn newest_undo(&mut self) -> u64 {
        self.key_table().map_or(0, |t| t.newest_undo())
    }

    /// Esc in the table: close the details, else clear the filter, else
    /// drop the selection.
    pub fn back(&mut self) -> Option<&'static str> {
        self.key_table()?.back()
    }

    /// `q` in the table: close the row's details when they are open.
    pub fn close_details(&mut self) -> bool {
        self.key_table().is_some_and(|t| t.close_details())
    }

    /// `p`: profile the next calls, or stop when it runs.
    pub fn toggle_profile_calls(&mut self) -> Result<String, String> {
        let on = !self.session.profile_status().sampling;
        self.profile_calls(on)
    }

    /// A table key (`j`, `gg`, `Enter`, `/`, `n`, `yy`, ...) on the table
    /// the tab shows.
    pub fn table_key(&mut self, a: Action) -> Outcome {
        let where_ = self.tab_name();
        let traffic = self.shown_table() == Some(Shown::Traffic);
        match a {
            Action::NextPane | Action::PrevPane if traffic => {
                if !self.traffic.details_open() && !self.traffic.open_details() {
                    return Outcome::Say(format!("{where_}: no rows"));
                }
                self.detail.tab = if a == Action::NextPane {
                    self.detail.tab.next()
                } else {
                    self.detail.tab.prev()
                };
                return Outcome::Done;
            }
            Action::NextPane | Action::PrevPane => {
                return Outcome::Say(format!("{where_}: only a Traffic row's details have panes"));
            }
            Action::CopyResponse if traffic => {
                let Some(f) = self.traffic.selected_row() else {
                    return Outcome::Say("no row selected: j or a click selects one".into());
                };
                // Built for this row now (and let go when it closes, as
                // the panes' are).
                return match self.detail.built(f).response_text() {
                    Ok(t) => Outcome::Copy(t, "response body"),
                    Err(why) => Outcome::Say(why),
                };
            }
            Action::CopyResponse => {
                return Outcome::Say(format!("{where_}: these rows have no response body"));
            }
            Action::ExpandPath | Action::FrameworkFrames => {
                if !traffic
                    || !self.traffic.details_open()
                    || self.detail.tab != crate::detail::DetailTab::Profile
                {
                    return Outcome::Say(
                        "the call path is in a Traffic row's This call pane (l moves to it)".into(),
                    );
                }
                let v = &mut self.detail.call_view;
                // The keys act on the call path: show it.
                v.set_tab(crate::detail::profile::CallTab::Path);
                return Outcome::Say(if a == Action::ExpandPath {
                    v.all_open = !v.all_open;
                    if v.all_open {
                        "call path: every line open".into()
                    } else {
                        "call path: lines under a tenth folded".into()
                    }
                } else {
                    v.frameworks = !v.frameworks;
                    if v.frameworks {
                        "call path: framework frames shown".into()
                    } else {
                        "call path: framework frames folded".into()
                    }
                });
            }
            Action::OutboundNext if traffic => {
                return if self.outbound_next() {
                    Outcome::Done
                } else if self.detail.jump.is_some() {
                    Outcome::Say("that was the call's last outbound call (gb: back)".into())
                } else {
                    Outcome::Say(
                        "no outbound calls listed: open a call's This call pane (they are matched \
                         to it there)"
                            .into(),
                    )
                };
            }
            Action::OutboundBack if traffic => {
                return if self.outbound_back() {
                    Outcome::Done
                } else {
                    Outcome::Say("no outbound call was opened from a call (go opens one)".into())
                };
            }
            Action::OutboundNext | Action::OutboundBack => {
                return Outcome::Say(format!("{where_}: outbound calls are Traffic rows"));
            }
            Action::RemoveRow | Action::RemoveAll => return self.remove_rows(a),
            Action::NextCallTab | Action::PrevCallTab => {
                if !traffic
                    || !self.traffic.details_open()
                    || self.detail.tab != crate::detail::DetailTab::Profile
                {
                    return Outcome::Say(
                        "[ and ] move between a Traffic row's This call sub-tabs (l moves to it)"
                            .into(),
                    );
                }
                let v = &mut self.detail.call_view;
                let t = if a == Action::NextCallTab {
                    v.tab.next()
                } else {
                    v.tab.prev()
                };
                v.set_tab(t);
                return Outcome::Say(format!("This call: {}", t.label()));
            }
            _ => {}
        }
        if matches!(a, Action::CopyRow | Action::CopyUrl) && traffic {
            let Some(f) = self.traffic.selected_row() else {
                return Outcome::Say("no row selected: j or a click selects one".into());
            };
            return match a {
                Action::CopyUrl => match crate::copy::flow_url(f) {
                    Some(u) => Outcome::Copy(u, "URL"),
                    None => Outcome::Say("this row has no HTTP request, so no URL".into()),
                },
                _ => match crate::copy::flow_curl(f) {
                    Some(c) => Outcome::Copy(c, "request as curl"),
                    None => Outcome::Copy(flow_details(f), "row"),
                },
            };
        }
        let Some(t) = self.key_table() else {
            return Outcome::Say(format!("{where_} has no table for that key"));
        };
        let ok = match a {
            Action::Down => t.move_selection(1),
            Action::Up => t.move_selection(-1),
            Action::First => t.select_end(false),
            Action::Last => t.select_end(true),
            Action::HalfDown => {
                let n = t.half_page();
                t.move_selection(n)
            }
            Action::HalfUp => {
                let n = t.half_page();
                t.move_selection(-n)
            }
            Action::Open => t.open_details(),
            Action::Filter => {
                t.focus_search();
                true
            }
            Action::NextMatch | Action::PrevMatch => {
                if !t.has_filter() {
                    return Outcome::Say("no filter: / starts one".into());
                }
                t.move_selection(if a == Action::NextMatch { 1 } else { -1 })
            }
            Action::CopyRow => {
                return match t.selected_details() {
                    Some(d) => Outcome::Copy(d, "row"),
                    None => Outcome::Say("no row selected: j or a click selects one".into()),
                };
            }
            Action::CopyUrl => return Outcome::Say("these rows have no URL".into()),
            _ => true,
        };
        if ok {
            Outcome::Done
        } else {
            Outcome::Say(format!("{where_}: no rows"))
        }
    }

    /// `dd` (the selected row) or `dD` (every row) in Traffic or AWS:
    /// the calls leave both tables and the session's store, so their
    /// bodies and the open row's Profile pane are let go and an export
    /// has what is left. Other views say where it works.
    pub fn remove_rows(&mut self, a: Action) -> Outcome {
        let shown = self.shown_table();
        let aws = self.tab == Tab::Aws;
        if shown != Some(Shown::Traffic) && !aws {
            return Outcome::Say(format!(
                "{}: dd and dD remove Traffic and AWS rows (Clear hides rows here)",
                self.tab_name()
            ));
        }
        let ids: Vec<u64> = if a == Action::RemoveAll {
            self.session.forget_all_flows();
            let n = self.traffic.rows().len();
            self.traffic.clear();
            self.aws.table_mut().clear();
            self.detail.release();
            self.detail.jump = None;
            return Outcome::Say(format!(
                "removed every row ({n}); an export now has none of them"
            ));
        } else {
            let selected = if aws {
                self.aws.table_mut().selected()
            } else {
                self.traffic.selected()
            };
            match selected {
                Some(id) => vec![id],
                None => return Outcome::Say("no row selected: j or a click selects one".into()),
            }
        };
        let next = if aws {
            self.aws.table_mut().neighbour(ids[0])
        } else {
            self.traffic.neighbour(ids[0])
        };
        let open = if aws {
            self.aws.table_mut().details_open()
        } else {
            self.traffic.details_open()
        };
        self.session.forget_flows(&ids);
        let set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        self.traffic.remove_rows(&set);
        self.aws.table_mut().remove_rows(&set);
        self.detail.release();
        self.detail.jump = None;
        // The selection moves to the next row, as in a list you delete from.
        if let Some(n) = next {
            if aws {
                let t = self.aws.table_mut();
                t.select(Some(n));
                if !open {
                    t.close_details();
                }
            } else {
                self.traffic.select(Some(n));
                if !open {
                    self.traffic.close_details();
                }
            }
        }
        Outcome::Say("row removed (dD removes every row)".into())
    }

    /// Write the session to `path` as one JSON file (see
    /// `earwig_core::SessionExport`). A leading `~/` is the home folder.
    pub fn export_to(&self, path: &str) -> earwig_core::Result<()> {
        self.session.export_to(expand_tilde(path))
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// What earwig's helpers inside a program it started report, as last
    /// read.
    pub fn in_process(&self) -> Option<&earwig_core::InProcessStatus> {
        self.in_process.as_ref()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Call the tab what the listener list calls the app (`apiserver
    /// (75435)` rather than `python3.13 (75435)`); kept when "Restart
    /// under earwig" replaces the process.
    pub fn set_app_title(&mut self, name: &str) {
        self.app_title = Some(name.to_string());
        self.retitle();
    }

    /// [`SessionView::set_app_title`] from the listener list's
    /// [`earwig_core::AppInfo`]: its title, and its package name for when
    /// projects are named by package.
    pub fn set_app(&mut self, app: &earwig_core::AppInfo) {
        self.app_package = (app.category == earwig_core::AppCategory::Project)
            .then(|| app.package.clone())
            .flatten();
        if app.category == earwig_core::AppCategory::Project && self.project_dir.is_none() {
            self.project_dir = app.project_root.clone();
        }
        self.set_app_title(&app.title);
    }

    /// The folder this session's program was started in from the window
    /// (`:run` and the run box start there again).
    pub fn set_project_dir(&mut self, dir: &str) {
        self.project_dir = Some(dir.to_string());
    }

    /// The session's project folder: where the window started it, the
    /// listener list's project root, else the project the overview found
    /// for a program earwig started.
    pub fn project_dir(&self) -> Option<&str> {
        self.project_dir.as_deref().or_else(|| {
            self.seen_app
                .as_ref()
                .and_then(|a| a.2.as_ref())
                .map(|p| p.root.as_str())
        })
    }

    /// Name projects by folder or package name: the tab title and the
    /// Overview follow.
    pub fn set_naming(&mut self, naming: earwig_core::ProjectNaming) {
        if self.naming != naming {
            self.naming = naming;
            self.overview.set_naming(naming);
            self.retitle();
        }
    }

    /// The tab's title from what is known: the listener list's name, else
    /// the app the overview describes (its project, else its process
    /// name), else the session's process.
    fn retitle(&mut self) {
        if self.session.pid() == 0 {
            return;
        }
        let pkg = matches!(self.naming, earwig_core::ProjectNaming::Package)
            .then_some(self.app_package.as_deref())
            .flatten();
        // The pid of the process the tab is about: for a program earwig
        // started through a launcher (`uv run`), the server it started
        // (the one the listener list shows), not the launcher.
        let pid = self.seen_app.as_ref().map_or(self.session.pid(), |a| a.1);
        if let Some(name) = pkg.or(self.app_title.as_deref()) {
            self.title = format!("{name} ({pid})");
            return;
        }
        if let Some((name, pid, project)) = &self.seen_app {
            let name = project
                .as_ref()
                .and_then(|p| p.display_name(self.naming))
                .unwrap_or(name);
            self.title = format!("{name} ({pid})");
        }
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
            (None, None) if self.ended && self.session.pid() == 0 => Some("proxy stopped".into()),
            (None, None) if self.ended => Some("process exited".into()),
            (None, None) => None,
        }
    }

    /// A live proxy-only session (the shared proxy, `earwig proxy`: pid
    /// 0) runs for days: its rows nobody has updated for a day go, as the
    /// session's own do. A session on a process keeps its rows (within
    /// the tables' caps). Returns how many went.
    pub fn expire_unused(&mut self, now_ms: u64) -> usize {
        self.swept_ms = now_ms;
        // Every live session: per-sample times nobody read for a day.
        if self.recorded.is_none() {
            self.profile.expire_timelines(now_ms);
        }
        if self.session.pid() != 0 || self.ended || self.recorded.is_some() {
            return 0;
        }
        let before = now_ms.saturating_sub(earwig_core::aging::UNUSED_MS);
        self.traffic.expire(before)
            + self.polled.expire(before)
            + self.connections.expire(before)
            + self.logs.expire(before)
            + self.aws.table_mut().expire(before)
    }

    /// Move pending events into the tables. Call every frame (the window
    /// also calls it while hidden).
    pub fn pump(&mut self) {
        let now = earwig_core::now_ms();
        if now.saturating_sub(self.swept_ms) >= earwig_core::aging::SWEEP_EVERY_MS {
            self.expire_unused(now);
        }
        // Also while the Traffic view is not shown: the row may have
        // closed (Esc) or been let go since.
        self.release_detail();
        // Bounded per frame so a flood of log lines cannot stall the UI.
        for _ in 0..20_000 {
            let Ok(env) = self.events.try_recv() else {
                break;
            };
            match env.event {
                Event::Connection(c) => {
                    if self.mode == Mode::Reduced {
                        self.polled.push(Flow::from_connection(&c));
                        // Without capture, a polled connection to AWS is
                        // all that shows the call (service and region).
                        self.aws.push_connection(&c);
                    }
                    self.connections.push(c)
                }
                Event::Flow(f) => {
                    if f.kind == FlowKind::AccessLog {
                        self.access_rows += 1;
                    }
                    self.aws.push_flow(&f);
                    if !self.has_summary && f.body_summary.is_some() {
                        self.has_summary = true;
                        let proxy_only = self.session.pid() == 0;
                        self.traffic
                            .set_hidden_columns(&traffic_hidden(proxy_only, true));
                    }
                    self.traffic.push(*f)
                }
                Event::Log(l) => {
                    self.console.push(l.clone());
                    self.logs.push(l)
                }
                Event::Tap(t) => self.tap = Some(t),
                Event::InProcess(s) => self.in_process = Some(s),
                Event::Overview(o) => {
                    self.has_overview = true;
                    // The process exec'd into another program (`cargo
                    // run`), or a launcher started the server (`uv run`):
                    // the tab follows the app the overview describes.
                    let launched_app = o.process.pid != self.session.pid();
                    if !self.session.info().launched {
                        self.started_by = o.started_by_earwig();
                    }
                    let project = o
                        .code
                        .project
                        .clone()
                        .filter(|_| self.session.info().launched || launched_app);
                    self.seen_app = Some((o.process.name.clone(), o.process.pid, project));
                    self.retitle();
                }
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
                    if real && self.session.pid() != 0 {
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
            SessionAction::Restart => self.restart.open(&self.session, false, false),
            SessionAction::RestartDecrypting => self.restart.open(&self.session, true, false),
            SessionAction::RestartInspecting => self.restart.open(&self.session, false, true),
            SessionAction::StartTap => {
                // Several ports (podman's gvproxy, an app with an admin
                // port): ask which one first.
                let ports = self.tap_ports();
                if ports.len() > 1 {
                    self.tap_picker = Some(TapPicker {
                        chosen: ports[0],
                        ports,
                    });
                } else {
                    self.start_tap(None);
                }
            }
            SessionAction::StopTap => self.session.stop_tap(),
            SessionAction::EnableCapture => self.capture.open(),
        }
    }

    fn start_tap(&mut self, port: Option<u16>) {
        self.tap_picker = None;
        if let Err(e) = self.session.start_tap(None, port) {
            self.action_error = Some(format!("tap not started: {e}"));
        }
    }

    /// The app's listening ports: from its Overview (already read), else
    /// asked now.
    fn tap_ports(&mut self) -> Vec<u16> {
        let mut ports: Vec<u16> = match self.overview.latest(&self.session) {
            Some(o) if !o.network.listening.is_empty() => {
                o.network.listening.iter().map(|l| l.port).collect()
            }
            _ => self.session.listening_ports(),
        };
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// Ask which port to tap (see [`TapPicker`]), for demos and
    /// screenshots.
    #[doc(hidden)]
    pub fn open_tap_picker(&mut self, ports: Vec<u16>) {
        if let Some(&first) = ports.first() {
            self.tap_picker = Some(TapPicker {
                chosen: first,
                ports,
            });
        }
    }

    /// The tap's port choice, when open: a line above the tab's content.
    fn tap_picker_ui(&mut self, ui: &mut Ui) {
        let Some(p) = &mut self.tap_picker else {
            return;
        };
        let mut start = None;
        let mut cancel = false;
        crate::actions::callout(ui, Tone::Teal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Tap incoming requests:")
                        .color(Tone::Teal.of(ui))
                        .strong(),
                );
                ui.label(format!(
                    "this app listens on {} ports. Relay the tap to",
                    p.ports.len()
                ));
                for &port in &p.ports {
                    ui.radio_value(&mut p.chosen, port, format!(":{port}"));
                }
                if ui
                    .button("Start tap")
                    .on_hover_text(
                        "listen on a new local port and relay it to the chosen one, decoding \
                         every request and response sent there",
                    )
                    .clicked()
                {
                    start = Some(p.chosen);
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(port) = start {
            self.start_tap(Some(port));
        } else if cancel {
            self.tap_picker = None;
        }
    }

    /// The restarted program's session replaces this one, in place.
    fn replace_session(&mut self, s: Session) {
        let admin = Arc::clone(&self.admin);
        let opts = self.restart_opts.clone();
        let app_title = self.app_title.take();
        let app_package = self.app_package.take();
        let naming = self.naming;
        let (bars_hidden, relative_time) = (self.bars_hidden, self.relative_time);
        let secs = self.profile.default_secs();
        // What the tab showed: the new program's own pid is not known
        // yet (a launcher's server starts after it).
        let was = std::mem::take(&mut self.title);
        *self = SessionView::new(s);
        self.admin = admin;
        self.restart_opts = opts;
        self.bars_hidden = bars_hidden;
        self.set_relative_time(relative_time);
        self.profile.set_default_secs(secs);
        self.tab = Tab::Logs;
        self.app_package = app_package;
        self.set_naming(naming);
        if let Some(t) = app_title {
            self.set_app_title(&t);
        }
        self.restarted = Some(was);
    }

    /// A restart replaced this session's program (in place, in the same
    /// tab) since the last call: the tab's title before it.
    pub fn take_restarted(&mut self) -> Option<String> {
        self.restarted.take()
    }

    fn logs_tab(&mut self, ui: &mut Ui, info: &earwig_core::SessionInfo, live: bool) {
        let attached = !info.launched && self.recorded.is_none();
        let mut action = None;
        if attached && let Some(o) = self.overview.latest(&self.session).cloned() {
            // The unified log is macOS's: no checkbox for it elsewhere.
            let mut unified =
                (live && cfg!(target_os = "macos")).then(|| self.session.unified_log_running());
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

    /// What the gaps are worked out from.
    fn facts<'a>(
        &'a self,
        info: &earwig_core::SessionInfo,
        live: bool,
        overview: Option<&'a earwig_core::overview::ProcessOverview>,
    ) -> crate::lead::Facts<'a> {
        crate::lead::Facts {
            live,
            launched: info.launched,
            reduced: self.mode == Mode::Reduced,
            overview,
            in_process: self.in_process.as_ref(),
            started_by: self.started_by.as_deref(),
        }
    }

    fn traffic_tab(&mut self, ui: &mut Ui, info: &earwig_core::SessionInfo, live: bool) {
        let in_process = self.in_process.as_ref().is_some_and(|s| s.traffic.active());
        if let Some(s) = &self.in_process {
            crate::lead::in_process_line(ui, s);
        }
        match self.mode {
            Mode::Full => self.show_traffic(ui),
            // Without capture, the proxy's decrypted flows are the
            // traffic.
            Mode::Reduced if self.proxy.is_some() && !in_process => {
                ui.label(
                    RichText::new(
                        "Reduced mode: showing traffic through earwig's HTTPS proxy only \
                         (no packet capture).",
                    )
                    .color(Tone::Warn.of(ui)),
                );
                self.show_traffic(ui);
            }
            // Requests are read inside the app: they are the traffic.
            Mode::Reduced if in_process => {
                if self.traffic.is_empty() {
                    placeholder(
                        ui,
                        "No requests yet",
                        "Requests to the app and the plain-HTTP calls it makes show here as \
                         they happen.",
                    );
                } else {
                    self.show_traffic(ui);
                }
            }
            Mode::Reduced => {
                let o = self.overview.latest(&self.session).cloned();
                let gap = crate::lead::gaps(&self.facts(info, live, o.as_ref()))
                    .into_iter()
                    .find(|g| g.kind == crate::lead::GapKind::Requests);
                let action = match &gap {
                    // One line and one button, then the other ways.
                    Some(g) => {
                        let a = crate::lead::show_gap(ui, g);
                        let more = more_ways(ui, g.action, self.tap.as_ref(), live, info.launched);
                        a.or(more)
                    }
                    None => {
                        reduced_banner(ui, self.access_rows, self.tap.as_ref(), info.launched, live)
                    }
                };
                if let Some(a) = action {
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
                    self.show_traffic(ui);
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.pump();
        let info = self.session.info();
        let live = self.recorded.is_none() && !self.ended && info.process.pid != 0;
        if !self.bars_hidden {
            self.header(ui, &info);
        }
        if let Some(e) = &self.action_error {
            ui.label(RichText::new(e).color(Tone::Bad.of(ui)));
        }
        if !self.bars_hidden {
            let tabs = self.tabs();
            ui.horizontal_wrapped(|ui| {
                for (t, name) in tabs {
                    ui.selectable_value(&mut self.tab, t, name);
                }
            });
            ui.separator();
        }
        if info.process.pid == 0 && matches!(self.tab, Tab::Connections | Tab::Logs | Tab::Profile)
        {
            self.tab = Tab::Traffic;
        }
        self.tap_picker_ui(ui);
        match self.tab {
            Tab::Overview => {
                let reduced = self.mode == Mode::Reduced;
                let o = self.overview.latest(&self.session).cloned();
                let lead = crate::lead::show_all(ui, &self.facts(&info, live, o.as_ref()));
                if let Some(s) = &self.in_process {
                    crate::lead::in_process_line(ui, s);
                }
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
                if let Some(a) = lead {
                    self.act(a);
                }
            }
            Tab::Traffic => self.traffic_tab(ui, &info, live),
            Tab::Connections => self.connections.show(ui, "connections"),
            Tab::Logs => self.logs_tab(ui, &info, live),
            Tab::Profile => {
                let o = self.overview.latest(&self.session).cloned();
                let f = self.facts(&info, live, o.as_ref());
                if let Some(a) = crate::lead::show_kind(ui, &f, crate::lead::GapKind::Code) {
                    self.act(a);
                }
                self.profile.show(ui, &self.session)
            }
            Tab::Aws => {
                let decrypting = self.proxy.as_ref().is_some_and(|p| p.running);
                self.aws.show(ui, decrypting)
            }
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
/// The other ways to see requests, small, under a gap's line.
fn more_ways(
    ui: &mut Ui,
    shown: Option<SessionAction>,
    tap: Option<&TapStatus>,
    live: bool,
    launched: bool,
) -> Option<SessionAction> {
    let mut action = None;
    if let Some(t) = tap.filter(|t| t.running) {
        return crate::actions::tap_running(ui, t, live);
    }
    if !live {
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Other ways:").weak());
        let mut ways = vec![SessionAction::EnableCapture, SessionAction::StartTap];
        if !launched {
            ways.push(SessionAction::RestartDecrypting);
        }
        for a in ways {
            if Some(a) == shown {
                continue;
            }
            if ui
                .small_button(crate::lead::button_label(a))
                .on_hover_text(crate::lead::button_hover(a))
                .clicked()
            {
                action = Some(a);
            }
            crate::lead::command_note(ui, a);
        }
    });
    action
}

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
