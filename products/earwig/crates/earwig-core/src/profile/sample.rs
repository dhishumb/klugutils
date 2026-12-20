//! `sample` reports → [`ProfileSample`].

use std::collections::BTreeSet;

use super::header::ReportHeader;
use super::tree::{build_tree, parse_call_graph, prune, rollup};
use crate::model::{Millis, ProfileSample, ProfileSource, pct};

/// Keep call-tree nodes with at least this share of all samples
/// (1 in 2000), and at most this many nodes, so events stay small.
const PRUNE_SHARE: u64 = 2000;
const MAX_TREE_NODES: usize = 4000;

/// Turn a `sample` report into a profile. `interval_us` is the sampling
/// interval asked for, `duration_ms` the window's length (0 if unknown).
///
/// `sample` waits `interval` of *run time* between samples, so real
/// samples come a little slower than asked. When the window's length is
/// known, the time per sample is measured instead: window / samples per
/// thread (bounded to 1-10 times the requested interval).
///
/// Never panics: an unreadable report is an error, a truncated one gives
/// what it has.
pub fn profile_from_sample(
    text: &str,
    pid: u32,
    interval_us: u64,
    ts_ms: Millis,
    duration_ms: u64,
) -> Result<ProfileSample, String> {
    let header = ReportHeader::parse(text);
    let graph = parse_call_graph(text);
    if graph.roots.is_empty() {
        return Err(match text.lines().map(str::trim).find(|l| !l.is_empty()) {
            Some(first) if !text.contains("Call graph:") => {
                format!("sample printed no call graph: {first}")
            }
            _ => "sample printed an empty call graph".into(),
        });
    }
    let mut tree = build_tree(&graph, "all threads");
    let per_thread = tree.children.iter().map(|t| t.samples).max().unwrap_or(0);
    let requested = interval_us.max(1);
    let interval_us = if duration_ms > 0 && per_thread > 0 {
        (duration_ms * 1000 / per_thread).clamp(requested, requested * 10)
    } else {
        requested
    };
    let r = rollup(&tree, interval_us);
    prune(&mut tree, r.sample_count / PRUNE_SHARE, MAX_TREE_NODES);

    let mut warnings = Vec::new();
    if r.missing_symbol_samples > 0 {
        let images: BTreeSet<&str> = r
            .functions
            .iter()
            .filter(|f| f.missing_symbols && f.self_samples > 0)
            .map(|f| f.module.as_str())
            .collect();
        warnings.push(format!(
            "{:.0}% of samples are in code without symbols ({}): names show as ??? with an offset. \
             Build with debug info or symbols (e.g. not stripped), and keep the .dSYM next to the binary.",
            pct(r.missing_symbol_samples, r.sample_count),
            images.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if graph.skipped > 0 {
        warnings.push(format!(
            "{} lines of the sample report could not be read and were skipped",
            graph.skipped
        ));
    }
    if !text.contains("Binary Images:") {
        warnings.push("the sample report looks truncated; counts may be incomplete".into());
    }
    Ok(ProfileSample {
        pid: header.pid.unwrap_or(pid),
        ts_ms,
        duration_ms,
        interval_us,
        sample_count: r.sample_count,
        functions: r.functions,
        call_tree: Some(tree),
        id: 0,
        source: ProfileSource::Sample,
        process: header.process,
        threads: r.threads,
        waiting_samples: r.waiting_samples,
        missing_symbol_samples: r.missing_symbol_samples,
        modules: r.modules,
        images: r.images,
        warnings,
        partial: false,
        timelines: Vec::new(),
        timelines_shed: false,
        untimed_reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = include_str!("../../tests/fixtures/profile/sample_rust.txt");
    const NOSYMS: &str = include_str!("../../tests/fixtures/profile/sample_nosymbols.txt");

    fn func<'a>(p: &'a ProfileSample, name: &str) -> &'a crate::model::FunctionTime {
        p.functions
            .iter()
            .find(|f| f.function == name)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn real_rust_report() {
        let p = profile_from_sample(RUST, 1, 1000, 5, 2000).unwrap();
        assert_eq!(p.pid, 81189);
        assert_eq!(p.process.as_deref(), Some("profile_target"));
        assert_eq!(p.threads, 2);
        // Two threads, 1383 samples each.
        assert_eq!(p.sample_count, 2766);
        let slow = func(&p, "profile_target::work::slow_checksum");
        assert_eq!(slow.module, "profile_target");
        assert_eq!(slow.namespace.as_deref(), Some("profile_target::work"));
        // 932 + 312 + 7 + 2 lines merged.
        assert_eq!(slow.total_samples, 1253);
        assert_eq!(slow.self_samples, 321);
        // 2 s over 1383 samples per thread: 1446 µs per sample.
        assert_eq!(p.interval_us, 1446);
        assert_eq!(slow.total_us, 1253 * 1446);
        assert_eq!(slow.source.as_deref(), Some("profile_target.rs:23"));
        assert!(!slow.waiting);
        // The iterator it calls: the top non-waiting self time.
        let next = &p.functions.iter().find(|f| !f.waiting).unwrap();
        assert_eq!(
            next.function,
            "<core::slice::iter::Iter<u8> as core::iter::traits::iterator::Iterator>::next"
        );
        assert_eq!(next.self_samples, 932);
        // The listener thread blocks in accept: waiting, not CPU.
        let accept = func(&p, "__accept");
        assert!(accept.waiting);
        assert_eq!(accept.self_samples, 1383);
        // accept, sleep (semwait) and one mach_msg2_trap.
        assert_eq!(p.waiting_samples, 1383 + 121 + 1);
        // Among the app's own code, slow_checksum has the most total time
        // after the entry points that every sample passes through.
        let own: Vec<_> = p
            .functions
            .iter()
            .filter(|f| f.namespace.as_deref() == Some("profile_target::work"))
            .collect();
        assert_eq!(
            own.iter().max_by_key(|f| f.total_samples).unwrap().function,
            "profile_target::work::slow_checksum"
        );
        // Module rollups.
        let core_iter = p
            .modules
            .iter()
            .find(|m| m.name == "core::slice::iter")
            .unwrap();
        assert_eq!(core_iter.self_samples, 932);
        let work = p
            .modules
            .iter()
            .find(|m| m.name == "profile_target::work")
            .unwrap();
        assert_eq!(work.total_samples, 1253 + 5);
        let img = p
            .images
            .iter()
            .find(|m| m.name == "profile_target")
            .unwrap();
        assert!(img.self_samples > 1200);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        // The tree keeps the slow path.
        let tree = p.call_tree.as_ref().unwrap();
        assert_eq!(tree.samples, 2766);
        assert_eq!(tree.children.len(), 2);
        assert!(tree.children.iter().all(|t| t.thread));
    }

    #[test]
    fn report_without_symbols_says_so() {
        let p = profile_from_sample(NOSYMS, 2, 1000, 0, 1000).unwrap();
        assert_eq!(p.sample_count, 707);
        let top = &p.functions[0];
        assert_eq!(top.function, "??? +0x520");
        assert_eq!(top.module, "spin");
        assert!(top.missing_symbols);
        assert_eq!(top.self_samples, 573);
        assert_eq!(p.missing_symbol_samples, 573 + 47);
        assert_eq!(p.warnings.len(), 1);
        assert!(
            p.warnings[0].contains("without symbols (spin)"),
            "{}",
            p.warnings[0]
        );
        assert!(p.warnings[0].contains("dSYM"));
    }

    #[test]
    fn truncated_and_garbled_reports_do_not_panic() {
        // Cut at every line boundary and in the middle of lines.
        let lines: Vec<&str> = RUST.lines().collect();
        for cut in [10, 25, 30, 33, 40, 60, 90] {
            let text = lines[..cut.min(lines.len())].join("\n");
            let r = profile_from_sample(&text, 1, 1000, 0, 1000);
            if let Ok(p) = r {
                assert!(
                    p.functions
                        .iter()
                        .all(|f| f.self_samples <= f.total_samples)
                );
                assert!(p.warnings.iter().any(|w| w.contains("truncated")));
            }
        }
        for cut in (0..RUST.len()).step_by(997) {
            let mut end = cut;
            while !RUST.is_char_boundary(end) {
                end -= 1;
            }
            let _ = profile_from_sample(&RUST[..end], 1, 1000, 0, 1000);
        }
        let garbled = RUST.replace("(in ", "(ni ").replace('+', "?");
        let _ = profile_from_sample(&garbled, 1, 1000, 0, 1000);
        assert!(profile_from_sample("", 1, 1000, 0, 0).is_err());
        let e = profile_from_sample(
            "sample[1]: sample cannot examine process 1 (launchd) because you do not have appropriate privileges",
            1,
            1000,
            0,
            0,
        )
        .unwrap_err();
        assert!(e.contains("privileges"), "{e}");
        let _ = profile_from_sample(
            "Call graph:\n    12\n    + x\n    99999999999999999999999 f  (in a)\n",
            1,
            1,
            0,
            0,
        );
    }
}
