//! `earwig aws FILE`: the AWS calls of an exported session.

use earwig_core::SessionExport;
use earwig_core::aws::{self, AwsCall};
use earwig_core::table::{clock, human_bytes, human_duration};
use serde_json::json;

use super::{aws_line, fail, print_json};

/// Print the summary (per service and operation) and up to `top` calls.
pub fn aws_summary(file: &std::path::Path, top: usize, json: bool) -> i32 {
    let export = match SessionExport::load(file) {
        Ok(e) => e,
        Err(e) => return fail(json, &format!("{}: {e}", file.display())),
    };
    // Read again with this version (exports keep what the earwig that
    // wrote them read, or nothing for older ones).
    let mut flows = export.flows.clone();
    for f in &mut flows {
        f.aws = aws::analyze(f).map(Box::new);
    }
    // Without packet capture, connections to AWS that did not go through
    // the proxy are all there is of those calls (as the window's AWS tab).
    if export.info.capabilities.mode == earwig_core::Mode::Reduced {
        flows.extend(
            export
                .connections
                .iter()
                .filter_map(aws::AwsRow::from_connection)
                .map(|r| r.flow),
        );
    }
    let calls: Vec<&earwig_core::Flow> = flows.iter().filter(|f| f.aws.is_some()).collect();
    let summary = aws::summarize(calls.iter().copied());
    if json {
        let list: Vec<serde_json::Value> = calls
            .iter()
            .map(|f| {
                json!({
                    "flow_id": f.id,
                    "ts_ms": f.ts_ms,
                    "duration_ms": f.end_ms.map(|e| e.saturating_sub(f.ts_ms)),
                    "status": f.response.as_ref().and_then(|r| r.status),
                    "host": f.host,
                    "decrypted": f.decrypted,
                    "bytes_in": f.bytes_in,
                    "bytes_out": f.bytes_out,
                    "aws": f.aws,
                })
            })
            .collect();
        return print_json(&json!({
            "schema": earwig_core::SCHEMA_VERSION,
            "file": file,
            "summary": summary,
            "calls": list,
        }));
    }
    if calls.is_empty() {
        println!(
            "No AWS calls in {} ({} flows). AWS calls show up when the app is started under \
             `earwig run --proxy` (HTTPS decrypted), or as encrypted connections (service and \
             region only) otherwise.",
            file.display(),
            export.flows.len()
        );
        return 0;
    }
    println!("AWS in {}: {}", file.display(), summary.line());
    if summary.encrypted > 0 {
        println!(
            "Encrypted connections show only the service and region: run the app with \
             `earwig run --proxy` to see each call."
        );
    }
    println!();
    println!(
        "{:<24} {:<28} {:>5} {:>4} {:>4} {:>5} {:>8} {:>8} {:>9} {:>9}  {:<12} RESOURCES",
        "SERVICE",
        "OPERATION",
        "CALLS",
        "ERR",
        "THR",
        "RETRY",
        "TOTAL",
        "MAX",
        "IN",
        "OUT",
        "REGION"
    );
    for s in &summary.by_operation {
        let tokens = if s.input_tokens + s.output_tokens > 0 {
            format!("  tokens {} in, {} out", s.input_tokens, s.output_tokens)
        } else {
            String::new()
        };
        println!(
            "{:<24} {:<28} {:>5} {:>4} {:>4} {:>5} {:>8} {:>8} {:>9} {:>9}  {:<12} {}{tokens}",
            s.service,
            if s.operation.is_empty() {
                "(encrypted)"
            } else {
                &s.operation
            },
            s.calls,
            s.errors,
            s.throttled,
            s.retries,
            human_duration(s.total_ms),
            human_duration(s.max_ms),
            human_bytes(s.bytes_in),
            human_bytes(s.bytes_out),
            s.regions.join(","),
            s.resources.join(", "),
        );
    }
    if top > 0 {
        println!();
        for f in calls.iter().take(top) {
            let a: &AwsCall = f.aws.as_deref().expect("filtered");
            let status = f
                .response
                .as_ref()
                .and_then(|r| r.status)
                .map(|s| s.to_string())
                .unwrap_or_else(|| "-".into());
            println!(
                "{} {:>4} {:>8}  {}",
                clock(f.ts_ms),
                status,
                f.end_ms
                    .map(|e| human_duration(e.saturating_sub(f.ts_ms)))
                    .unwrap_or_else(|| "open".into()),
                aws_line(a)
            );
        }
        if calls.len() > top {
            println!("... {} more (--top N)", calls.len() - top);
        }
    }
    0
}
