//! Heap reports: `vmmap --summary`, `heap`, `leaks`, `malloc_history
//! -callTree`, and the growth of a series of snapshots.
//!
//! The formats vary between macOS versions, so every parser reads what it
//! recognises and skips the rest; none of them panics.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::header::ReportHeader;
use super::symbols::{demangle, is_allocator};
use super::tree::{RawGraph, frame_names, parse_call_graph, parse_size};
use crate::model::{
    AllocSite, AllocSites, Frame, HeapSnapshot, HeapTypeStat, LeakGroup, LeakReport, MallocZone,
    Millis, ProfileSource, SizeClass, VmRegion,
};

/// What `vmmap --summary` says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VmmapSummary {
    pub footprint: Option<u64>,
    pub footprint_peak: Option<u64>,
    pub regions: Vec<VmRegion>,
    pub zones: Vec<MallocZone>,
    /// The MALLOC ZONE table's TOTAL row.
    pub malloc_total: Option<MallocZone>,
}

/// Rows of a table: name, then a run of numeric columns.
fn numeric_row(line: &str, min_numbers: usize) -> Option<(String, Vec<u64>, Vec<String>)> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let is_num = |t: &str| parse_size(t.trim_end_matches('%')).is_some();
    // The name ends where a run of at least `min_numbers` numbers starts.
    let start = (1..toks.len()).find(|&i| {
        toks[i..].len() >= min_numbers && toks[i..i + min_numbers].iter().all(|t| is_num(t))
    })?;
    let mut nums = Vec::new();
    let mut raw = Vec::new();
    for t in &toks[start..] {
        if !is_num(t) {
            break;
        }
        raw.push(t.to_string());
        nums.push(parse_size(t.trim_end_matches('%')).unwrap_or(0));
    }
    Some((toks[..start].join(" "), nums, raw))
}

/// Parse `vmmap --summary`.
pub fn parse_vmmap(text: &str) -> VmmapSummary {
    let h = ReportHeader::parse(text);
    let mut out = VmmapSummary {
        footprint: h.footprint,
        footprint_peak: h.footprint_peak,
        ..Default::default()
    };
    #[derive(PartialEq)]
    enum In {
        None,
        Regions,
        Zones,
    }
    let mut section = In::None;
    let mut rules = 0;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("REGION TYPE") {
            section = In::Regions;
            rules = 0;
            continue;
        }
        if t.starts_with("MALLOC ZONE") {
            section = In::Zones;
            rules = 0;
            continue;
        }
        if t.starts_with("====") {
            rules += 1;
            continue;
        }
        if t.is_empty() {
            if rules >= 2 {
                section = In::None;
            }
            continue;
        }
        match section {
            In::Regions if rules == 1 => {
                if let Some((name, n, _)) = numeric_row(t, 4) {
                    out.regions.push(VmRegion {
                        name,
                        virtual_bytes: n[0],
                        resident_bytes: n[1],
                        dirty_bytes: n[2],
                        regions: *n.last().unwrap_or(&0),
                    });
                }
            }
            In::Zones if rules >= 1 => {
                if let Some((name, n, raw)) = numeric_row(t, 6) {
                    // VIRTUAL RESIDENT DIRTY SWAPPED COUNT ALLOCATED FRAG %FRAG REGIONS
                    let frag = raw
                        .iter()
                        .find(|r| r.ends_with('%'))
                        .and_then(|r| r.trim_end_matches('%').parse().ok())
                        .unwrap_or(0);
                    let z = MallocZone {
                        name: name.clone(),
                        virtual_bytes: n[0],
                        resident_bytes: n[1],
                        dirty_bytes: n[2],
                        allocations: n.get(4).copied().unwrap_or(0),
                        allocated_bytes: n.get(5).copied().unwrap_or(0),
                        frag_percent: frag,
                    };
                    if name == "TOTAL" {
                        out.malloc_total = Some(z);
                    } else if rules == 1 {
                        out.zones.push(z);
                    }
                }
            }
            _ => {}
        }
    }
    out.regions
        .sort_by_key(|a| std::cmp::Reverse(a.resident_bytes));
    out
}

/// What `heap <pid>` says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeapReport {
    pub footprint: Option<u64>,
    pub footprint_peak: Option<u64>,
    pub nodes: Option<u64>,
    pub bytes: Option<u64>,
    pub size_classes: Vec<SizeClass>,
    pub types: Vec<HeapTypeStat>,
    pub notes: Vec<String>,
}

const TYPE_KINDS: [&str; 7] = ["C", "ObjC", "C++", "Swift", "CF", "Rust", "Java"];

fn heap_row(line: &str) -> Option<HeapTypeStat> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    if toks.len() < 4 {
        return None;
    }
    let count: u64 = toks[0].parse().ok()?;
    let bytes: u64 = toks[1].parse().ok()?;
    toks[2].parse::<f64>().ok()?;
    let rest = &toks[3..];
    let (name, kind, module) = if rest.len() >= 3 && TYPE_KINDS.contains(&rest[rest.len() - 2]) {
        (
            &rest[..rest.len() - 2],
            Some(rest[rest.len() - 2].to_string()),
            Some(rest[rest.len() - 1].to_string()),
        )
    } else if rest.len() >= 2
        && (rest[rest.len() - 1] == "<unknown>" || rest[rest.len() - 1].ends_with(".dylib"))
    {
        (
            &rest[..rest.len() - 1],
            None,
            Some(rest[rest.len() - 1].to_string()),
        )
    } else {
        (rest, None, None)
    };
    let mut name = name.join(" ");
    // `malloc in <mangled symbol>`: demangle the symbol.
    for prefix in ["malloc in ", "calloc in ", "realloc in "] {
        if let Some(sym) = name.strip_prefix(prefix) {
            name = format!("{prefix}{}", demangle(sym).function);
            break;
        }
    }
    Some(HeapTypeStat {
        name,
        module: module.filter(|m| m != "<unknown>"),
        count,
        bytes,
        kind,
    })
}

/// Parse `heap <pid>`.
pub fn parse_heap(text: &str) -> HeapReport {
    let h = ReportHeader::parse(text);
    let mut out = HeapReport {
        footprint: h.footprint,
        footprint_peak: h.footprint_peak,
        ..Default::default()
    };
    let mut in_table = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("All zones:") {
            let rest = rest.trim();
            if let Some((_, sizes)) = rest.split_once("Sizes:") {
                // `64KB[540] 24KB[1] 768[1] ...`
                for tok in sizes.split_whitespace() {
                    if let Some((size, count)) = tok.split_once('[')
                        && let (Some(size), Ok(count)) =
                            (parse_size(size), count.trim_end_matches(']').parse::<u64>())
                    {
                        out.size_classes.push(SizeClass { size, count });
                    }
                }
            } else if let Some((nodes, bytes)) = rest.split_once(" nodes (") {
                out.nodes = nodes.trim().parse().ok();
                out.bytes = bytes.split_whitespace().next().and_then(|b| b.parse().ok());
            }
            continue;
        }
        if t.contains("MallocStackLogging") || t.starts_with("Derived ") {
            out.notes.push(t.to_string());
            continue;
        }
        if t.starts_with("COUNT") && t.contains("BYTES") {
            in_table = true;
            continue;
        }
        if !in_table || t.starts_with("====") {
            continue;
        }
        if t.is_empty() || t.starts_with("----") || t.starts_with("[stderr]") {
            in_table = false;
            continue;
        }
        if let Some(row) = heap_row(t) {
            out.types.push(row);
        }
    }
    out.types.sort_by_key(|a| std::cmp::Reverse(a.bytes));
    out.size_classes.sort_by_key(|a| std::cmp::Reverse(a.size));
    out
}

/// Build one snapshot from `heap` and (optionally) `vmmap --summary`.
pub fn snapshot_from_reports(
    pid: u32,
    ts_ms: Millis,
    heap: Option<&HeapReport>,
    vmmap: Option<&VmmapSummary>,
) -> HeapSnapshot {
    let mut s = HeapSnapshot {
        pid,
        ts_ms,
        physical_footprint: None,
        malloc_bytes: None,
        malloc_count: None,
        by_type: Vec::new(),
        id: 0,
        source: ProfileSource::MallocTools,
        footprint_peak: None,
        size_classes: Vec::new(),
        zones: Vec::new(),
        regions: Vec::new(),
        js_heap: None,
        python: None,
        notes: Vec::new(),
    };
    if let Some(v) = vmmap {
        s.physical_footprint = v.footprint;
        s.footprint_peak = v.footprint_peak;
        s.zones = v.zones.clone();
        s.regions = v.regions.clone();
        if let Some(t) = &v.malloc_total {
            s.malloc_bytes = Some(t.allocated_bytes);
            s.malloc_count = Some(t.allocations);
        }
    }
    if let Some(h) = heap {
        // `heap` counts exact bytes; prefer it.
        s.physical_footprint = h.footprint.or(s.physical_footprint);
        s.footprint_peak = h.footprint_peak.or(s.footprint_peak);
        s.malloc_bytes = h.bytes.or(s.malloc_bytes);
        s.malloc_count = h.nodes.or(s.malloc_count);
        s.by_type = h.types.clone();
        s.size_classes = h.size_classes.clone();
        s.notes = h.notes.clone();
    }
    s
}

fn leak_type_name(desc: &str) -> String {
    // `<malloc in sym 0x7bcd038000>` → `malloc in sym`; `0x104e06250` → malloc.
    let d = desc.trim();
    if let Some(inner) = d.strip_prefix('<') {
        let inner = inner.trim_end_matches('>');
        let mut parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.last().is_some_and(|p| p.starts_with("0x")) {
            parts.pop();
        }
        let name = parts.join(" ");
        for prefix in ["malloc in ", "calloc in ", "realloc in "] {
            if let Some(sym) = name.strip_prefix(prefix) {
                return format!("{prefix}{}", demangle(sym).function);
            }
        }
        return name;
    }
    "malloc".into()
}

/// One frame line of a `leaks` stack: `6   myapp  0x10242f2d4 sym + 856  main.rs:76`.
fn leak_frame(line: &str) -> Option<Frame> {
    let mut toks = line.split_whitespace();
    toks.next()?.parse::<u32>().ok()?;
    let image = toks.next()?.to_string();
    let addr = toks.next()?;
    if !addr.starts_with("0x") {
        return None;
    }
    let rest: Vec<&str> = toks.collect();
    let plus = rest.iter().position(|t| *t == "+").unwrap_or(rest.len());
    let symbol = rest[..plus].join(" ");
    if symbol.is_empty() {
        return None;
    }
    let source = rest
        .last()
        .filter(|t| {
            t.contains(':')
                && t.rsplit(':')
                    .next()
                    .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()) && !l.is_empty())
        })
        .map(|s| s.to_string());
    let missing = symbol == "???" || symbol.starts_with("0x");
    let s = demangle(&symbol);
    Some(Frame {
        function: s.function,
        module: image,
        namespace: s.namespace,
        source,
        missing_symbols: missing,
    })
}

/// Parse `leaks <pid>`.
pub fn parse_leaks(text: &str, pid: u32, ts_ms: Millis) -> LeakReport {
    let mut r = LeakReport {
        id: 0,
        pid,
        ts_ms,
        leak_count: 0,
        leaked_bytes: 0,
        malloc_count: None,
        malloc_bytes: None,
        groups: Vec::new(),
        has_stacks: false,
        notes: Vec::new(),
    };
    let mut groups: HashMap<(String, u64), LeakGroup> = HashMap::new();
    let mut stacks: HashMap<String, Vec<Frame>> = HashMap::new();
    let mut current_stack: Option<(String, Vec<Frame>)> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some((_, rest)) = t.strip_prefix("Process ").and_then(|r| r.split_once(": ")) {
            // `1364 nodes malloced for 37430 KB` / `581 leaks for 148736 total leaked bytes.`
            let toks: Vec<&str> = rest.split_whitespace().collect();
            if rest.contains("nodes malloced for") && toks.len() >= 6 {
                r.malloc_count = toks[0].parse().ok();
                r.malloc_bytes = parse_size(&format!("{}{}", toks[4], toks[5]));
            } else if rest.contains("leaks for") && toks.len() >= 4 {
                r.leak_count = toks[0].parse().unwrap_or(0);
                r.leaked_bytes = toks[3].parse().unwrap_or(0);
            }
            continue;
        }
        if t.contains("is not debuggable") || t.contains("MallocStackLogging") {
            r.notes.push(t.to_string());
            continue;
        }
        if let Some(rest) = t.strip_prefix("STACK OF ") {
            // `STACK OF 237 INSTANCES OF 'ROOT LEAK: <malloc in X>':`
            let name = rest
                .split_once("'ROOT LEAK: ")
                .or_else(|| rest.split_once("'ROOT CYCLE: "))
                .map(|(_, n)| leak_type_name(n.trim_end_matches(':').trim_end_matches('\'')))
                .unwrap_or_else(|| "malloc".into());
            current_stack = Some((name, Vec::new()));
            r.has_stacks = true;
            continue;
        }
        if let Some((_, frames)) = current_stack.as_mut() {
            if t.starts_with("====") || t.is_empty() {
                // Printed outermost caller first (highest frame number).
                if let Some((name, frames)) = current_stack.take() {
                    stacks.entry(name).or_insert(frames);
                }
                continue;
            }
            if let Some(f) = leak_frame(t) {
                frames.push(f);
            }
            continue;
        }
        // `1 (256 bytes) ROOT LEAK: 0x104e06250 [256]`
        let Some(pos) = t.find("ROOT LEAK: ").or_else(|| t.find("ROOT CYCLE: ")) else {
            continue;
        };
        let after = &t[pos..];
        let desc = after.split_once(": ").map(|(_, d)| d).unwrap_or("");
        let desc = desc.rsplit_once(" [").map(|(d, _)| d).unwrap_or(desc);
        let size = after
            .rsplit_once('[')
            .and_then(|(_, s)| s.trim_end_matches(']').parse::<u64>().ok())
            .unwrap_or(0);
        let name = leak_type_name(desc);
        let g = groups.entry((name.clone(), size)).or_insert(LeakGroup {
            name,
            size,
            count: 0,
            bytes: 0,
            stack: Vec::new(),
        });
        g.count += 1;
        g.bytes += size;
    }
    if let Some((name, frames)) = current_stack.take() {
        stacks.entry(name).or_insert(frames);
    }
    let mut groups: Vec<LeakGroup> = groups.into_values().collect();
    for g in &mut groups {
        if let Some(s) = stacks.get(&g.name) {
            g.stack = s.clone();
        }
    }
    // Stacks for types whose instance lines were cut off.
    for (name, stack) in stacks {
        if !groups.iter().any(|g| g.name == name) {
            groups.push(LeakGroup {
                name,
                size: 0,
                count: 0,
                bytes: 0,
                stack,
            });
        }
    }
    groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    let listed: u64 = groups.iter().map(|g| g.count).sum();
    if r.leak_count > listed && listed > 0 {
        r.notes.push(format!(
            "{} of {} leaked blocks listed (the report was cut short)",
            listed, r.leak_count
        ));
    }
    if r.leak_count == 0 && listed > 0 {
        r.leak_count = listed;
        r.leaked_bytes = groups.iter().map(|g| g.bytes).sum();
    }
    r.groups = groups;
    r
}

fn frame_of(g: &RawGraph, idx: usize) -> Frame {
    let n = &g.nodes[idx];
    let (key, ns) = frame_names(&n.frame);
    Frame {
        function: key.function,
        module: key.module,
        namespace: ns,
        source: n.frame.source.clone(),
        missing_symbols: n.frame.missing_symbols,
    }
}

/// Allocation sites from `malloc_history <pid> -callTree`: each live
/// block is charged to the first frame above the allocator on its stack.
pub fn alloc_sites_from_malloc_history(
    text: &str,
    pid: u32,
    ts_ms: Millis,
) -> Result<AllocSites, String> {
    if text.contains("has no stack logs") || text.contains("no stack logs") {
        return Err(
            "the process has no allocation stacks: start it with `earwig run --malloc-stacks` (sets MallocStackLogging)"
                .into(),
        );
    }
    let g = parse_call_graph(text);
    if g.roots.is_empty() {
        return Err("malloc_history printed no call tree".into());
    }
    struct Acc {
        site: Frame,
        count: u64,
        bytes: u64,
        best: (u64, Vec<Frame>),
    }
    let mut sites: HashMap<(String, String), Acc> = HashMap::new();
    let mut total_count = 0;
    let mut total_bytes = 0;
    // Depth-first with the path of node indices.
    fn walk(
        g: &RawGraph,
        idx: usize,
        path: &mut Vec<usize>,
        sites: &mut HashMap<(String, String), Acc>,
        totals: (&mut u64, &mut u64),
        depth: usize,
    ) {
        if depth > 512 {
            return;
        }
        let n = &g.nodes[idx];
        let real = !n.frame.total && !n.frame.thread;
        if real {
            path.push(idx);
        }
        let child_count: u64 = n.children.iter().map(|&c| g.nodes[c].count).sum();
        let child_bytes: u64 = n
            .children
            .iter()
            .map(|&c| g.nodes[c].bytes.unwrap_or(0))
            .sum();
        let self_count = n.count.saturating_sub(child_count);
        let self_bytes = n.bytes.unwrap_or(0).saturating_sub(child_bytes);
        // Sizes are printed rounded (`8.67M`), so a parent's bytes minus its
        // children's is noise unless blocks were counted here too.
        if real && self_count > 0 {
            *totals.0 += self_count;
            *totals.1 += self_bytes;
            // Walk up past the allocator.
            let frames: Vec<Frame> = path.iter().map(|&i| frame_of(g, i)).collect();
            let site_at = frames
                .iter()
                .rposition(|f| !is_allocator(&f.module, &f.function, f.namespace.as_deref()))
                .unwrap_or(frames.len() - 1);
            let site = frames[site_at].clone();
            let key = (site.module.clone(), site.function.clone());
            let a = sites.entry(key).or_insert(Acc {
                site,
                count: 0,
                bytes: 0,
                best: (0, Vec::new()),
            });
            a.count += self_count;
            a.bytes += self_bytes;
            if self_bytes >= a.best.0 {
                a.best = (self_bytes, frames[..=site_at].to_vec());
            }
        }
        for &c in &n.children {
            walk(
                g,
                c,
                path,
                sites,
                (&mut *totals.0, &mut *totals.1),
                depth + 1,
            );
        }
        if real {
            path.pop();
        }
    }
    let mut path = Vec::new();
    for &r in &g.roots {
        walk(
            &g,
            r,
            &mut path,
            &mut sites,
            (&mut total_count, &mut total_bytes),
            0,
        );
    }
    let mut out: Vec<AllocSite> = sites
        .into_values()
        .map(|a| AllocSite {
            function: a.site.function,
            module: a.site.module,
            namespace: a.site.namespace,
            source: a.site.source,
            count: a.count,
            bytes: a.bytes,
            stack: a.best.1,
        })
        .collect();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.function.cmp(&b.function)));
    let mut notes = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Malloc blocks with no stack") || t.starts_with("Stack logging was") {
            notes.push(t.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    Ok(AllocSites {
        id: 0,
        pid,
        ts_ms,
        source: ProfileSource::MallocTools,
        total_count,
        total_bytes,
        sites: out,
        notes,
    })
}

/// One point of the heap chart.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeapPoint {
    pub ts_ms: Millis,
    pub footprint: Option<u64>,
    pub malloc_bytes: Option<u64>,
    pub malloc_count: Option<u64>,
    pub js_heap_used: Option<u64>,
}

/// How the heap changed over a series of snapshots.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeapGrowth {
    /// Oldest first.
    pub points: Vec<HeapPoint>,
    /// Last minus first live malloc bytes.
    pub malloc_delta: Option<i64>,
    pub footprint_delta: Option<i64>,
    pub js_heap_delta: Option<i64>,
    /// Least-squares slope of live malloc bytes (or the JS heap, when
    /// there is no malloc data) over time.
    pub bytes_per_sec: Option<f64>,
    pub span_ms: u64,
}

/// The growth of a series of snapshots (in any order).
pub fn heap_growth(snaps: &[HeapSnapshot]) -> HeapGrowth {
    let mut points: Vec<HeapPoint> = snaps
        .iter()
        .map(|s| HeapPoint {
            ts_ms: s.ts_ms,
            footprint: s.physical_footprint,
            malloc_bytes: s.malloc_bytes,
            malloc_count: s.malloc_count,
            js_heap_used: s.js_heap.map(|j| j.used_bytes),
        })
        .collect();
    points.sort_by_key(|p| p.ts_ms);
    let delta = |f: fn(&HeapPoint) -> Option<u64>| {
        let first = points.iter().find_map(f)?;
        let last = points.iter().rev().find_map(f)?;
        Some(last as i64 - first as i64)
    };
    let slope = |f: fn(&HeapPoint) -> Option<u64>| -> Option<f64> {
        let xy: Vec<(f64, f64)> = points
            .iter()
            .filter_map(|p| f(p).map(|v| (p.ts_ms as f64 / 1000.0, v as f64)))
            .collect();
        if xy.len() < 2 {
            return None;
        }
        let n = xy.len() as f64;
        let mx = xy.iter().map(|p| p.0).sum::<f64>() / n;
        let my = xy.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = xy.iter().map(|p| (p.0 - mx) * (p.0 - mx)).sum();
        if sxx == 0.0 {
            return None;
        }
        let sxy: f64 = xy.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        Some(sxy / sxx)
    };
    HeapGrowth {
        malloc_delta: delta(|p| p.malloc_bytes),
        footprint_delta: delta(|p| p.footprint),
        js_heap_delta: delta(|p| p.js_heap_used),
        bytes_per_sec: slope(|p| p.malloc_bytes).or_else(|| slope(|p| p.js_heap_used)),
        span_ms: match (points.first(), points.last()) {
            (Some(a), Some(b)) => b.ts_ms - a.ts_ms,
            _ => 0,
        },
        points,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VMMAP: &str = include_str!("../../tests/fixtures/profile/vmmap_summary.txt");
    const HEAP: &str = include_str!("../../tests/fixtures/profile/heap.txt");
    const HEAP_MSL: &str = include_str!("../../tests/fixtures/profile/heap_msl.txt");
    const LEAKS: &str = include_str!("../../tests/fixtures/profile/leaks.txt");
    const LEAKS_MSL: &str = include_str!("../../tests/fixtures/profile/leaks_msl.txt");
    const MH: &str = include_str!("../../tests/fixtures/profile/malloc_history_calltree.txt");
    const MH_NONE: &str = include_str!("../../tests/fixtures/profile/malloc_history_nostacks.txt");

    fn cuts(text: &str) -> impl Iterator<Item = &str> {
        (0..text.len()).step_by(331).map(move |mut c| {
            while !text.is_char_boundary(c) {
                c -= 1;
            }
            &text[..c]
        })
    }

    #[test]
    fn vmmap_summary() {
        let v = parse_vmmap(VMMAP);
        assert_eq!(v.footprint, parse_size("32.2M"));
        assert_eq!(v.zones.len(), 2);
        let z = &v.zones[0];
        assert_eq!(z.name, "DefaultMallocZone_0x104bd0000");
        assert_eq!((z.allocations, z.frag_percent), (1046, 2));
        assert_eq!(z.allocated_bytes, parse_size("30.8M").unwrap());
        let t = v.malloc_total.as_ref().unwrap();
        assert_eq!(t.allocations, 1182);
        let small = v.regions.iter().find(|r| r.name == "Malloc Small").unwrap();
        assert_eq!(
            (small.resident_bytes, small.regions),
            (parse_size("30.9M").unwrap(), 15)
        );
        assert!(v.regions.iter().any(|r| r.name == "Malloc Small (empty)"));
        assert!(
            v.regions
                .iter()
                .any(|r| r.name == "unused but dirty shlib __DATA")
        );
        assert!(!v.regions.iter().any(|r| r.name.starts_with("TOTAL")));
        for c in cuts(VMMAP) {
            let _ = parse_vmmap(c);
        }
        assert_eq!(
            parse_vmmap("nonsense\n==== \n x 1 2"),
            VmmapSummary::default()
        );
    }

    #[test]
    fn heap_report() {
        let h = parse_heap(HEAP);
        assert_eq!((h.nodes, h.bytes), (Some(1280), Some(35_564_144)));
        assert_eq!(
            h.size_classes[0],
            SizeClass {
                size: 65536,
                count: 540
            }
        );
        assert_eq!(h.size_classes.len(), 15);
        assert_eq!(h.types[0].name, "non-object");
        assert_eq!(h.types[0].bytes, 35_558_624);
        let meta = h
            .types
            .iter()
            .find(|t| t.name == "Metaclass.data (metaclass_rw_v2_t)")
            .unwrap();
        assert_eq!(
            (meta.kind.as_deref(), meta.module.as_deref()),
            (Some("C"), Some("libobjc.A.dylib"))
        );
        assert!(h.notes.iter().any(|n| n.contains("MallocStackLogging")));
        let s = snapshot_from_reports(9, 1, Some(&h), Some(&parse_vmmap(VMMAP)));
        assert_eq!(s.malloc_bytes, Some(35_564_144));
        assert_eq!(s.physical_footprint, parse_size("35.3M"));
        assert_eq!(s.zones.len(), 2);
        for c in cuts(HEAP) {
            let _ = parse_heap(c);
        }
    }

    #[test]
    fn heap_with_stack_logging_names_types_by_allocating_function() {
        let h = parse_heap(HEAP_MSL);
        let top = &h.types[0];
        assert_eq!(
            top.name,
            "malloc in <alloc::raw_vec::RawVecInner>::try_allocate_in"
        );
        assert_eq!(
            (top.count, top.module.as_deref()),
            (92, Some("profile_target"))
        );
        let unknown = h
            .types
            .iter()
            .find(|t| t.name.starts_with("non-object in zone"))
            .unwrap();
        assert_eq!(unknown.module, None);
        let cpp = h
            .types
            .iter()
            .find(|t| t.kind.as_deref() == Some("C++"))
            .unwrap();
        assert!(cpp.name.contains("dyld::ThreadLocalVariables"));
        assert!(h.notes.iter().any(|n| n.starts_with("Derived 11")));
    }

    #[test]
    fn leaks_without_stacks() {
        let r = parse_leaks(LEAKS, 1, 2);
        assert_eq!((r.leak_count, r.leaked_bytes), (581, 148_736));
        assert_eq!(r.malloc_count, Some(1364));
        assert_eq!(r.malloc_bytes, Some(37_430 * 1024));
        assert_eq!(r.groups.len(), 1);
        assert_eq!(
            (r.groups[0].name.as_str(), r.groups[0].size),
            ("malloc", 256)
        );
        assert!(!r.has_stacks);
        // The fixture is cut short of the 581 listed leaks.
        assert!(
            r.notes.iter().any(|n| n.contains("listed")),
            "{:?}",
            r.notes
        );
        for c in cuts(LEAKS) {
            let _ = parse_leaks(c, 1, 2);
        }
    }

    #[test]
    fn leaks_with_stacks_point_at_the_leaking_function() {
        let r = parse_leaks(LEAKS_MSL, 1, 2);
        assert_eq!(r.leak_count, 237);
        assert!(r.has_stacks);
        let g = &r.groups[0];
        assert_eq!(
            g.name,
            "malloc in <alloc::raw_vec::RawVecInner>::try_allocate_in"
        );
        assert_eq!(g.size, 320);
        assert_eq!(g.stack.first().unwrap().function, "start");
        let leak_fn = g
            .stack
            .iter()
            .find(|f| f.function == "profile_target::work::leak_some")
            .unwrap();
        assert_eq!(leak_fn.source.as_deref(), Some("profile_target.rs:43"));
        assert_eq!(leak_fn.module, "profile_target");
        for c in cuts(LEAKS_MSL) {
            let _ = parse_leaks(c, 1, 2);
        }
    }

    #[test]
    fn allocation_sites_skip_allocator_frames() {
        let a = alloc_sites_from_malloc_history(MH, 1, 2).unwrap();
        let top = &a.sites[0];
        assert_eq!(top.function, "profile_target::work::grow_buffer");
        assert_eq!(top.namespace.as_deref(), Some("profile_target::work"));
        assert_eq!(top.source.as_deref(), Some("profile_target.rs:34"));
        assert_eq!(top.count, 111);
        assert_eq!(top.bytes, parse_size("8.67M").unwrap());
        assert_eq!(top.stack.last().unwrap().function, top.function);
        assert_eq!(top.stack.first().unwrap().function, "start");
        let leak = a
            .sites
            .iter()
            .find(|s| s.function == "profile_target::work::leak_some")
            .unwrap();
        assert_eq!(leak.count, 111);
        assert_eq!(leak.source.as_deref(), Some("profile_target.rs:42"));
        // `kept.push` growing its buffer is charged to main.
        assert!(a.sites.iter().any(|s| s.function == "profile_target::main"));
        assert!(a.sites.iter().all(|s| s.count > 0));
        assert!(
            !a.sites
                .iter()
                .any(|s| s.function.contains("spec_from_elem"))
        );
        assert!(a.total_bytes >= top.bytes);
        assert!(
            a.notes
                .iter()
                .any(|n| n.starts_with("Malloc blocks with no stack"))
        );
        let e = alloc_sites_from_malloc_history(MH_NONE, 1, 2).unwrap_err();
        assert!(e.contains("--malloc-stacks"), "{e}");
        for c in cuts(MH) {
            let _ = alloc_sites_from_malloc_history(c, 1, 2);
        }
    }

    #[test]
    fn growth_series() {
        let snap = |ts: u64, malloc: u64, fp: u64| {
            let mut s = snapshot_from_reports(1, ts, None, None);
            s.malloc_bytes = Some(malloc);
            s.physical_footprint = Some(fp);
            s
        };
        // Out of order on purpose; +1 MB/s.
        let snaps = vec![
            snap(3000, 3 << 20, 30 << 20),
            snap(1000, 1 << 20, 10 << 20),
            snap(2000, 2 << 20, 20 << 20),
        ];
        let g = heap_growth(&snaps);
        assert_eq!(g.points[0].ts_ms, 1000);
        assert_eq!(g.malloc_delta, Some(2 << 20));
        assert_eq!(g.footprint_delta, Some(20 << 20));
        assert_eq!(g.span_ms, 2000);
        let slope = g.bytes_per_sec.unwrap();
        assert!((slope - (1 << 20) as f64).abs() < 1.0, "{slope}");
        let one = heap_growth(&snaps[..1]);
        assert_eq!((one.malloc_delta, one.bytes_per_sec), (Some(0), None));
        assert_eq!(heap_growth(&[]).malloc_delta, None);
    }
}
