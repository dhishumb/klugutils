//! The AWS tab: every AWS API call of a session, one row each, with a
//! summary per service and operation above it.

use earwig_core::aws::{AwsColumn, AwsRow, AwsSummary, summarize};
use earwig_core::table::{Query, human_bytes, human_duration};
use earwig_core::{Connection, Flow};
use egui::{RichText, Ui};

use crate::badge::{service_tone, status_tone};
use crate::table::{TableStyle, TableView};
use crate::theme::Tone;
use crate::views::flow_details;

fn aws_tone(r: &AwsRow, col: AwsColumn) -> Option<Tone> {
    let a = r.call();
    match col {
        AwsColumn::Status if a.encrypted => Some(Tone::Muted),
        AwsColumn::Status if a.throttled => Some(Tone::Warn),
        AwsColumn::Status if a.failed() => Some(Tone::Bad),
        AwsColumn::Status => r
            .flow
            .response
            .as_ref()
            .and_then(|m| m.status)
            .and_then(status_tone),
        AwsColumn::Service => r
            .flow
            .service
            .as_ref()
            .and_then(service_tone)
            .or(Some(Tone::Warn)),
        AwsColumn::Operation if a.encrypted => Some(Tone::Muted),
        AwsColumn::Attempt if a.attempt.is_some_and(|n| n > 1) => Some(Tone::Warn),
        _ => None,
    }
}

fn aws_badge(r: &AwsRow, col: AwsColumn) -> Option<(Tone, usize)> {
    match col {
        AwsColumn::Status => aws_tone(r, col).map(|t| (t, usize::MAX)),
        _ => None,
    }
}

/// The details pane: the AWS reading first, then the exchange as the
/// Traffic tab shows it.
fn aws_details(r: &AwsRow) -> String {
    flow_details(&r.flow)
}

/// A table of AWS calls with earwig's default columns and colours.
pub fn aws_table() -> TableView<AwsRow> {
    TableView::new(
        20_000,
        TableStyle {
            widths: vec![
                // Time, Service, Operation, Status, Duration, Resource,
                // Region, Attempt, Bytes in, Bytes out, Request id.
                95.0, 125.0, 145.0, 145.0, 70.0, 240.0, 90.0, 60.0, 70.0, 70.0, 150.0,
            ],
            color: aws_tone,
            details: aws_details,
            details_height: 300.0,
            noun: "AWS calls",
            streaming: true,
        },
    )
    .with_badges(aws_badge)
}

/// The AWS tab's state.
pub struct AwsView {
    table: TableView<AwsRow>,
    /// The summary of the rows shown, and what it was computed for.
    summary: AwsSummary,
    summary_key: Option<(u64, Query<AwsColumn>)>,
    show_summary: bool,
}

impl Default for AwsView {
    fn default() -> Self {
        AwsView {
            table: aws_table(),
            summary: AwsSummary::default(),
            summary_key: None,
            show_summary: true,
        }
    }
}

impl AwsView {
    /// Take a flow: a row when it is an AWS call.
    pub fn push_flow(&mut self, f: &Flow) {
        if let Some(r) = AwsRow::new(f) {
            self.table.push(r);
        }
    }

    /// Take a polled connection (reduced mode, without the proxy): a row
    /// when it goes to AWS.
    pub fn push_connection(&mut self, c: &Connection) {
        if let Some(r) = AwsRow::from_connection(c) {
            self.table.push(r);
        }
    }

    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    pub fn set_recorded(&mut self, recorded: bool) {
        self.table.set_recorded(recorded);
    }

    /// The table (for tests and embedding).
    pub fn table_mut(&mut self) -> &mut TableView<AwsRow> {
        &mut self.table
    }

    /// The summary of the rows the table shows now (its filters and
    /// search apply).
    pub fn summary(&mut self) -> &AwsSummary {
        let key = (self.table.version(), self.table.query().clone());
        if self.summary_key.as_ref() != Some(&key) {
            let flows: Vec<&Flow> = self.table.visible().into_iter().map(|r| &r.flow).collect();
            self.summary = summarize(flows);
            self.summary_key = Some(key);
        }
        &self.summary
    }

    /// Draw the tab. `decrypting`: the session's HTTPS goes through
    /// earwig's proxy (so calls are seen in full).
    pub fn show(&mut self, ui: &mut Ui, decrypting: bool) {
        if self.table.is_empty() {
            crate::views::placeholder(
                ui,
                "No AWS calls yet",
                if decrypting {
                    "Calls to *.amazonaws.com (and AWS-signed calls to local emulators such as \
                     DynamoDB Local) show up here with their service, operation, resource, \
                     region, status, request id and retries."
                } else {
                    "Connections to AWS show up here by service and region. To see each call's \
                     operation, resource, errors and request id, start the app with \"Decrypt \
                     HTTPS\" (`earwig run --proxy`)."
                },
            );
            return;
        }
        let s = self.summary().clone();
        ui.horizontal_wrapped(|ui| {
            let line = s.line();
            let tone = if s.errors > 0 {
                Tone::Bad
            } else if s.throttled > 0 || s.retries > 0 {
                Tone::Warn
            } else {
                Tone::Good
            };
            ui.label(RichText::new(line).color(tone.of(ui)).strong());
            ui.checkbox(&mut self.show_summary, "By operation");
        });
        if s.encrypted > 0 {
            ui.label(
                RichText::new(
                    "Encrypted connections: only the service and region are known. Restart \
                     the app with \"Decrypt HTTPS\" (`earwig run --proxy`) to see each call's \
                     operation, resource, errors and request id.",
                )
                .color(Tone::Warn.of(ui)),
            );
        }
        if self.show_summary {
            // Whole rows, up to about a quarter of the room.
            let room = (ui.available_height() * 0.28).max(64.0);
            let rows = (s.by_operation.len() + 1) as f32;
            let row_h = 20.0;
            let fit = ((room / row_h).floor() * row_h).min(rows * row_h + 4.0);
            egui::ScrollArea::vertical()
                .id_salt("aws-summary")
                .max_height(fit)
                .show(ui, |ui| summary_grid(ui, &s));
        }
        ui.add_space(4.0);
        self.table.show(ui, "aws");
    }
}

/// Calls per service and operation.
fn summary_grid(ui: &mut Ui, s: &AwsSummary) {
    egui::Grid::new("aws-by-op")
        .striped(true)
        .num_columns(10)
        .spacing([14.0, 2.0])
        .show(ui, |ui| {
            for h in [
                "Service",
                "Operation",
                "Calls",
                "Errors",
                "Throttled",
                "Retries",
                "Total",
                "Slowest",
                "Bytes in/out",
                "Tokens in/out",
            ] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for o in &s.by_operation {
                ui.label(&o.service);
                ui.label(if o.operation.is_empty() {
                    RichText::new("(encrypted)").color(Tone::Muted.of(ui))
                } else {
                    RichText::new(&o.operation)
                });
                ui.label(o.calls.to_string());
                let n = |ui: &mut Ui, v: u64, tone: Tone| {
                    if v == 0 {
                        ui.label(RichText::new("0").color(Tone::Muted.of(ui)));
                    } else {
                        ui.label(RichText::new(v.to_string()).color(tone.of(ui)));
                    }
                };
                n(ui, o.errors, Tone::Bad);
                n(ui, o.throttled, Tone::Warn);
                n(ui, o.retries, Tone::Warn);
                ui.label(human_duration(o.total_ms));
                ui.label(human_duration(o.max_ms));
                ui.label(format!(
                    "{} / {}",
                    human_bytes(o.bytes_in),
                    human_bytes(o.bytes_out)
                ));
                ui.label(if o.input_tokens + o.output_tokens > 0 {
                    format!("{} / {}", o.input_tokens, o.output_tokens)
                } else {
                    String::new()
                });
                ui.end_row();
            }
        });
}
