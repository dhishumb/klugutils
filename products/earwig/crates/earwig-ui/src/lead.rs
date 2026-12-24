//! What a session cannot see, why, and the one thing that fixes it: one
//! plain line and one button, shown at the top of the tab it is about
//! (Traffic, Logs, Profile) and together on the Overview.

use earwig_core::overview::{ProcessOverview, RuntimeKind, StreamKind};
use earwig_core::{InProcessStatus, ProbeState};
use egui::{RichText, Ui};

use crate::actions::{SessionAction, callout};
use crate::theme::Tone;

/// What part of the app a [`Gap`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapKind {
    /// Requests and responses (Traffic).
    Requests,
    /// Its output (Logs).
    Logs,
    /// Its functions and memory (Profile).
    Code,
}

/// One thing the session cannot see.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub kind: GapKind,
    /// Why, in one plain sentence.
    pub line: String,
    /// What fixes it, if the user can do something here.
    pub action: Option<SessionAction>,
}

/// What the gaps are worked out from.
#[derive(Clone, Copy, Default)]
pub struct Facts<'a> {
    /// The process runs (not a recording, not ended).
    pub live: bool,
    /// earwig started the program (`run`, or after a restart).
    pub launched: bool,
    /// No packet capture.
    pub reduced: bool,
    pub overview: Option<&'a ProcessOverview>,
    pub in_process: Option<&'a InProcessStatus>,
    /// Who started the process, when another earwig session did (its
    /// helpers are inside it, or it descends from earwig; see
    /// `ProcessOverview::started_by_earwig`), and this session only
    /// attached to it: `earwig (63651)`, or the tab of the window's own
    /// session that started it.
    pub started_by: Option<&'a str>,
}

/// The label of a gap's button.
pub fn button_label(a: SessionAction) -> &'static str {
    match a {
        SessionAction::Restart => "Restart under earwig",
        SessionAction::RestartDecrypting => "Restart under earwig with HTTPS decryption",
        SessionAction::RestartInspecting => "Restart under earwig with Node's inspector",
        SessionAction::EnableCapture => "Enable full capture",
        SessionAction::StartTap => "Tap incoming requests",
        SessionAction::StopTap => "Stop tap",
    }
}

/// The `:` command that does what a gap's button does, named beside the
/// button so the fix can be typed too.
pub fn command_for(a: SessionAction) -> Option<&'static str> {
    match a {
        SessionAction::Restart => Some(":restart"),
        SessionAction::RestartDecrypting => Some(":restart decrypt"),
        SessionAction::RestartInspecting => Some(":restart inspect"),
        _ => None,
    }
}

/// `or :restart`, small, after a button.
pub(crate) fn command_note(ui: &mut Ui, a: SessionAction) {
    if let Some(c) = command_for(a) {
        ui.label(RichText::new(format!("or {c}")).monospace().weak())
            .on_hover_text("type it after : (the command line)");
    }
}

/// What a gap's button does, on hover.
pub fn button_hover(a: SessionAction) -> &'static str {
    match a {
        SessionAction::RestartDecrypting => {
            "Restarts the app under earwig (same command, folder and environment) with earwig's \
             HTTPS proxy, so the HTTPS calls it makes are decrypted too. Shows the plan and asks \
             first."
        }
        SessionAction::RestartInspecting => {
            "Restarts the app under earwig (same command, folder and environment) with Node's \
             inspector open in every node process (--inspect=127.0.0.1:0 in NODE_OPTIONS), so \
             its JavaScript can be profiled call by call. Shows the plan and asks first."
        }
        SessionAction::Restart => {
            "Restarts the app: stops it and starts it again with the same command, folder and \
             environment, under earwig, so its requests, output, functions and memory show \
             here. Shows the plan and asks first."
        }
        SessionAction::EnableCapture => {
            "A one-time setup (administrator password) that lets earwig read network packets: \
             requests and responses of any program, in and out."
        }
        SessionAction::StartTap => {
            "Listen on a new local port and relay to the app, decoding every request sent there."
        }
        SessionAction::StopTap => "Stop the relay.",
    }
}

fn is_python(o: &ProcessOverview) -> bool {
    o.code
        .runtime
        .as_ref()
        .is_some_and(|r| r.kind == RuntimeKind::Python)
        || o.process.children.iter().any(|c| {
            let first = c.command.split_whitespace().next().unwrap_or("");
            let base = first.rsplit('/').next().unwrap_or(first);
            base.starts_with("python")
        })
}

fn unreadable_output(o: &ProcessOverview) -> Option<String> {
    [&o.process.stdout, &o.process.stderr]
        .into_iter()
        .find(|s| {
            matches!(
                s.kind,
                StreamKind::Terminal | StreamKind::Pipe | StreamKind::Null
            )
        })
        .map(|s| s.describe())
}

/// What the session cannot see, most important first.
pub fn gaps(f: &Facts) -> Vec<Gap> {
    let mut out = Vec::new();
    if !f.live {
        return out;
    }
    let traffic = f.in_process.map(|s| &s.traffic);
    let python = f.in_process.map(|s| &s.python);
    // An earwig started it: what it cannot see here is seen there. Never
    // "earwig did not start it", and no restart for that reason.
    if !f.launched
        && let Some(who) = f.started_by
    {
        if f.reduced {
            out.push(Gap {
                kind: GapKind::Requests,
                line: format!(
                    "{who} started this program with earwig's helpers inside it: its requests \
                     and responses show in that session."
                ),
                action: None,
            });
        }
        if let Some(o) = f.overview
            && let Some(to) = unreadable_output(o)
        {
            out.push(Gap {
                kind: GapKind::Logs,
                line: format!("Its output goes to {to}: {who} started it and shows its output."),
                action: None,
            });
        }
        if f.overview.is_some_and(is_python) && !python.is_some_and(|p| p.active()) {
            out.push(Gap {
                kind: GapKind::Code,
                line: format!(
                    "{who} started this Python program with earwig's agent: its Python \
                     functions and memory show in that session."
                ),
                action: None,
            });
        }
        return out;
    }
    // Requests.
    if f.reduced && !traffic.is_some_and(|t| t.active()) {
        if !f.launched {
            out.push(Gap {
                kind: GapKind::Requests,
                line: "earwig did not start this app, so it cannot read its requests and \
                       responses."
                    .into(),
                action: Some(SessionAction::Restart),
            });
        } else if let Some(t) = traffic.filter(|t| {
            matches!(t.state, ProbeState::Unavailable | ProbeState::Off) && t.detail.is_some()
        }) {
            out.push(Gap {
                kind: GapKind::Requests,
                line: format!(
                    "Requests are not visible: {}",
                    t.detail.as_deref().unwrap_or_default()
                ),
                action: Some(SessionAction::EnableCapture),
            });
        } else if traffic.is_none_or(|t| t.state == ProbeState::Off) {
            out.push(Gap {
                kind: GapKind::Requests,
                line: "Requests are not visible: earwig's helpers are off for this program and \
                       there is no packet capture."
                    .into(),
                action: Some(SessionAction::EnableCapture),
            });
        }
    }
    // Output.
    if !f.launched
        && let Some(o) = f.overview
        && let Some(to) = unreadable_output(o)
    {
        out.push(Gap {
            kind: GapKind::Logs,
            line: format!(
                "Its output goes to {to}, which earwig cannot read from a program it did not \
                 start."
            ),
            action: Some(SessionAction::Restart),
        });
    }
    // Code.
    if !python.is_some_and(|p| p.active()) {
        let py = f.overview.is_some_and(is_python);
        if !f.launched && py {
            out.push(Gap {
                kind: GapKind::Code,
                line: "earwig did not start this Python program, so Profile shows interpreter \
                       (C) frames, not its Python functions or memory."
                    .into(),
                action: Some(SessionAction::Restart),
            });
        } else if f.launched
            && let Some(p) = python
            && p.state == ProbeState::Unavailable
            && let Some(d) = &p.detail
        {
            out.push(Gap {
                kind: GapKind::Code,
                line: format!("Python functions are not visible: {d}"),
                action: None,
            });
        }
    }
    out
}

/// One gap: its line and its button. Returns the action when pressed.
pub fn show_gap(ui: &mut Ui, gap: &Gap) -> Option<SessionAction> {
    let mut action = None;
    callout(ui, Tone::Warn, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&gap.line).color(Tone::Warn.of(ui)));
            if let Some(a) = gap.action {
                if ui
                    .button(RichText::new(button_label(a)).strong())
                    .on_hover_text(button_hover(a))
                    .clicked()
                {
                    action = Some(a);
                }
                command_note(ui, a);
            }
        });
    });
    action
}

/// The gap of one kind, if any, drawn. Returns the action when pressed.
pub fn show_kind(ui: &mut Ui, f: &Facts, kind: GapKind) -> Option<SessionAction> {
    let g = gaps(f).into_iter().find(|g| g.kind == kind)?;
    let a = show_gap(ui, &g);
    ui.add_space(4.0);
    a
}

/// The Overview's lead: every gap in one box, with one "Restart under
/// earwig" (it fixes them all) and "Enable full capture" when it helps.
pub fn show_all(ui: &mut Ui, f: &Facts) -> Option<SessionAction> {
    let gaps = gaps(f);
    if gaps.is_empty() {
        return None;
    }
    let mut action = None;
    callout(ui, Tone::Warn, |ui| {
        for g in &gaps {
            ui.label(RichText::new(&g.line).color(Tone::Warn.of(ui)));
        }
        let mut actions: Vec<SessionAction> = Vec::new();
        for g in &gaps {
            if let Some(a) = g.action
                && !actions.contains(&a)
            {
                actions.push(a);
            }
        }
        // Packet capture also shows requests, of any program.
        if f.reduced
            && gaps.iter().any(|g| g.kind == GapKind::Requests)
            && !actions.contains(&SessionAction::EnableCapture)
        {
            actions.push(SessionAction::EnableCapture);
        }
        ui.horizontal_wrapped(|ui| {
            for a in actions {
                if ui
                    .button(RichText::new(button_label(a)).strong())
                    .on_hover_text(button_hover(a))
                    .clicked()
                {
                    action = Some(a);
                }
                command_note(ui, a);
            }
            if gaps
                .iter()
                .any(|g| g.action == Some(SessionAction::Restart))
            {
                ui.label(
                    RichText::new("restarts the app with the same command, folder and environment")
                        .weak(),
                );
            }
        });
    });
    action
}

/// A one-line note while requests are read inside the app.
pub fn in_process_line(ui: &mut Ui, s: &InProcessStatus) {
    if !s.traffic.active() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Requests captured in-process")
                .color(Tone::Teal.of(ui))
                .strong(),
        );
        ui.label(
            RichText::new(
                "read inside the app by earwig (no packet capture needed); HTTPS it sends \
                 stays encrypted",
            )
            .weak(),
        )
        .on_hover_text(s.traffic.detail.as_deref().unwrap_or_default());
        if s.traffic.dropped > 0 {
            ui.label(
                RichText::new(format!(
                    "{} messages dropped (earwig fell behind)",
                    s.traffic.dropped
                ))
                .color(Tone::Warn.of(ui)),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use earwig_core::ProbeStatus;

    fn status(traffic: ProbeState, python: ProbeState) -> InProcessStatus {
        let mut s = InProcessStatus::default();
        let probe = |state| {
            let mut p = ProbeStatus::default();
            p.state = state;
            p.detail = Some("why".into());
            p
        };
        s.traffic = probe(traffic);
        s.python = probe(python);
        s
    }

    #[test]
    fn attached_reduced_needs_a_restart_launched_does_not() {
        let f = Facts {
            live: true,
            launched: false,
            reduced: true,
            ..Facts::default()
        };
        let g = gaps(&f);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].kind, GapKind::Requests);
        assert_eq!(g[0].action, Some(SessionAction::Restart));

        let s = status(ProbeState::Active, ProbeState::Active);
        let f = Facts {
            live: true,
            launched: true,
            reduced: true,
            in_process: Some(&s),
            ..Facts::default()
        };
        assert!(gaps(&f).is_empty());

        let s = status(ProbeState::Unavailable, ProbeState::Unavailable);
        let f = Facts {
            in_process: Some(&s),
            ..f
        };
        let g = gaps(&f);
        assert_eq!(g[0].action, Some(SessionAction::EnableCapture));
        assert!(g[0].line.contains("why"));
        assert_eq!(g[1].kind, GapKind::Code);

        // Recordings and ended sessions offer nothing.
        let f = Facts { live: false, ..f };
        assert!(gaps(&f).is_empty());
        // Full capture: requests are seen.
        let f = Facts {
            live: true,
            reduced: false,
            launched: false,
            in_process: None,
            ..f
        };
        assert!(gaps(&f).is_empty());
    }

    /// The Python server `uv run` started under earwig, as the user's
    /// window showed it on 2026-12-23 (output to `pipe to earwig
    /// (63651)`, earwig's helpers in its environment): never "earwig did
    /// not start this", and no restart offered for that reason.
    #[test]
    fn a_process_an_earwig_started_is_never_said_not_started() {
        use earwig_core::overview::{ProcBrief, RuntimeInfo, StdStream};
        let mut o = ProcessOverview::default();
        o.process.pid = 65009;
        o.process.name = "python3.13".into();
        let mut earwig = ProcBrief::default();
        earwig.pid = 63651;
        earwig.name = "earwig".into();
        let mut uv = ProcBrief::default();
        uv.pid = 65006;
        uv.name = "uv".into();
        o.process.lineage = vec![uv, earwig.clone()];
        let mut pipe = StdStream::new(StreamKind::Pipe, None);
        pipe.peer = Some(earwig);
        o.process.stdout = pipe.clone();
        o.process.stderr = pipe;
        let mut rt = RuntimeInfo::default();
        rt.kind = RuntimeKind::Python;
        o.code.runtime = Some(rt);
        o.env.names = vec![
            "EARWIG_AGENT_SOCK".into(),
            "EARWIG_IP_SOCK".into(),
            "HOME".into(),
        ];
        let who = o.started_by_earwig();
        assert_eq!(who.as_deref(), Some("earwig (63651)"));
        let f = Facts {
            live: true,
            launched: false,
            reduced: true,
            overview: Some(&o),
            in_process: None,
            started_by: who.as_deref(),
        };
        let g = gaps(&f);
        assert_eq!(g.len(), 3, "{g:?}");
        for x in &g {
            assert!(!x.line.contains("did not start"), "{}", x.line);
            assert_eq!(x.action, None, "no restart: {}", x.line);
            assert!(x.line.contains("earwig (63651)"), "{}", x.line);
        }
        // Only the helpers' names in the environment: still started by
        // an earwig.
        o.process.lineage.clear();
        o.process.stdout = StdStream::default();
        o.process.stderr = StdStream::default();
        assert_eq!(o.started_by_earwig().as_deref(), Some("an earwig"));
        // A process no earwig started keeps the restart.
        o.env.names = vec!["HOME".into()];
        assert_eq!(o.started_by_earwig(), None);
        // Nor does descending from an earwig without its helpers (found
        // by `earwig drive`: its outside program was told "started with
        // earwig's agent", untrue): no helpers, no claim.
        let mut drive = ProcBrief::default();
        drive.pid = 86916;
        drive.name = "earwig".into();
        o.process.lineage = vec![drive];
        assert_eq!(o.started_by_earwig(), None);
        let mut pipe = StdStream::new(StreamKind::Pipe, None);
        pipe.peer = Some(ProcBrief::default());
        o.process.stdout = pipe;
        let f = Facts {
            live: true,
            launched: false,
            reduced: true,
            overview: Some(&o),
            in_process: None,
            started_by: None,
        };
        let g = gaps(&f);
        assert!(g.iter().any(|x| x.line.contains("did not start")));
        assert!(g.iter().all(|x| x.action == Some(SessionAction::Restart)));
    }
}
