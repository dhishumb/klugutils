//! The indented call graphs `sample` and `malloc_history -callTree` print,
//! parsed into a tree, merged, and rolled up per function and per module.
//!
//! A line looks like
//!
//! ```text
//!     +   1253 _RNvCs..._14profile_target4main  (in profile_target) + 744  [0x1044bf264]  profile_target.rs:70
//!     + ! : 111 (8.67M) myfn  (in myapp) + 44  [0x10242ca68]  main.rs:34
//! ```
//!
//! The column of the count gives the depth; `+ ! : |` are only drawing.
//! Anything that does not look like a frame is skipped, never fatal.

use std::collections::HashMap;

use super::symbols::{demangle, is_waiting};
use crate::model::{CallNode, FunctionTime, ModuleKind, ModuleTime};

/// One parsed line's frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawFrame {
    /// Symbol as printed (mangled Rust stays mangled here).
    pub symbol: String,
    /// Binary image (`in ...`); empty when not printed.
    pub image: String,
    /// `file:line` at the end of the line.
    pub source: Option<String>,
    /// `???`: the image has no symbol for this address.
    pub missing_symbols: bool,
    /// Offset into the image, for frames without symbols.
    pub offset: Option<String>,
    /// A `Thread_123 ...` root line.
    pub thread: bool,
    /// The `<< TOTAL >>` line of `malloc_history`.
    pub total: bool,
}

/// A node of the parsed (not yet merged) graph.
#[derive(Clone, Debug, Default)]
pub struct RawNode {
    pub count: u64,
    /// `(8.67M)` after the count (`malloc_history`).
    pub bytes: Option<u64>,
    pub frame: RawFrame,
    pub children: Vec<usize>,
    /// Column of the count: the depth on the page.
    col: usize,
}

/// A parsed call graph: an arena of nodes and the roots.
#[derive(Clone, Debug, Default)]
pub struct RawGraph {
    pub nodes: Vec<RawNode>,
    pub roots: Vec<usize>,
    /// Lines that looked like frames but could not be read.
    pub skipped: usize,
}

/// `32.2M`, `8864K`, `3264`, `1.5KB`, `80 bytes`, `385.0G` → bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s
        .trim()
        .trim_end_matches(" bytes")
        .trim_end_matches("bytes")
        .trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult: f64 = match unit.trim().to_ascii_uppercase().as_str() {
        "" | "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    if !n.is_finite() || n < 0.0 {
        return None;
    }
    Some((n * mult).round() as u64)
}

fn is_source_token(t: &str) -> bool {
    match t.rsplit_once(':') {
        Some((file, line)) => {
            !file.is_empty()
                && !file.starts_with('[')
                && !line.is_empty()
                && line.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

/// Parse the text after the count.
pub fn parse_frame(rest: &str) -> Option<RawFrame> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if rest.contains("<< TOTAL >>") {
        return Some(RawFrame {
            symbol: "<< TOTAL >>".into(),
            total: true,
            ..Default::default()
        });
    }
    if rest.starts_with("Thread_") || rest.starts_with("Thread ") {
        return Some(RawFrame {
            symbol: rest.split_whitespace().collect::<Vec<_>>().join(" "),
            thread: true,
            ..Default::default()
        });
    }
    let source = rest
        .rsplit("  ")
        .next()
        .map(str::trim)
        .filter(|t| is_source_token(t))
        // Line 0: compiler-generated code; the file is still a hint.
        .map(|t| t.strip_suffix(":0").unwrap_or(t).to_string());
    let (symbol, image, after) = match rest.find("  (in ") {
        Some(i) => {
            let after_in = &rest[i + 6..];
            let close = after_in.find(')')?;
            (
                rest[..i].trim().to_string(),
                after_in[..close].trim().to_string(),
                &after_in[close + 1..],
            )
        }
        None => {
            // `???  [0x1234]` or a bare name.
            let end = rest.find("  [").unwrap_or(rest.len());
            (rest[..end].trim().to_string(), String::new(), &rest[end..])
        }
    };
    if symbol.is_empty() {
        return None;
    }
    let missing = symbol == "???" || symbol.starts_with("0x");
    let offset = if missing {
        // `load address 0x102fd0000 + 0x4e8  [0x102fd04e8]`
        after
            .split_once("+ ")
            .and_then(|(_, o)| o.split_whitespace().next())
            .map(str::to_string)
            .or_else(|| {
                after
                    .split_once('[')
                    .and_then(|(_, a)| a.split(']').next())
                    .map(str::to_string)
            })
    } else {
        None
    };
    Some(RawFrame {
        symbol,
        image,
        source,
        missing_symbols: missing,
        offset,
        ..Default::default()
    })
}

/// Parse the call-graph lines of `text` (from the first line after
/// `Call graph:` until the first blank line). Text without that header is
/// read from the start.
pub fn parse_call_graph(text: &str) -> RawGraph {
    let mut g = RawGraph::default();
    let body = match text.find("Call graph:") {
        Some(i) => &text[i + "Call graph:".len()..],
        None => text,
    };
    let mut stack: Vec<usize> = Vec::new();
    let mut started = false;
    for line in body.lines() {
        if line.trim().is_empty() {
            if started {
                break;
            }
            continue;
        }
        // Skip the tree-drawing characters to the count.
        let Some(col) = line.find(|c: char| !(c == ' ' || matches!(c, '+' | '!' | ':' | '|')))
        else {
            continue;
        };
        let rest = &line[col..];
        let rest = rest.strip_prefix('*').unwrap_or(rest);
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            if started {
                g.skipped += 1;
            }
            continue;
        }
        let Ok(count) = rest[..digits].parse::<u64>() else {
            g.skipped += 1;
            continue;
        };
        let mut after = &rest[digits..];
        let mut bytes = None;
        let t = after.trim_start();
        if let Some(inner) = t.strip_prefix('(')
            && let Some(close) = inner.find(')')
        {
            bytes = parse_size(&inner[..close]);
            if bytes.is_some() {
                after = &inner[close + 1..];
            }
        }
        let Some(frame) = parse_frame(after) else {
            g.skipped += 1;
            continue;
        };
        started = true;
        let idx = g.nodes.len();
        g.nodes.push(RawNode {
            count,
            bytes,
            frame,
            children: Vec::new(),
            col,
        });
        while let Some(&top) = stack.last() {
            if g.nodes[top].col >= col {
                stack.pop();
            } else {
                break;
            }
        }
        match stack.last() {
            Some(&parent) => g.nodes[parent].children.push(idx),
            None => g.roots.push(idx),
        }
        stack.push(idx);
    }
    g
}

/// A frame's display identity after demangling.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameKey {
    pub module: String,
    pub function: String,
}

/// Demangled view of a raw frame.
pub fn frame_names(f: &RawFrame) -> (FrameKey, Option<String>) {
    if f.thread || f.total {
        return (
            FrameKey {
                module: String::new(),
                function: f.symbol.clone(),
            },
            None,
        );
    }
    if f.missing_symbols {
        let at = f.offset.as_deref().unwrap_or("?");
        return (
            FrameKey {
                module: f.image.clone(),
                function: format!("??? +{at}"),
            },
            None,
        );
    }
    let s = demangle(&f.symbol);
    (
        FrameKey {
            module: f.image.clone(),
            function: s.function,
        },
        s.namespace,
    )
}

/// Merge the raw graph into a [`CallNode`] tree under a synthetic root,
/// demangling names and merging siblings with the same function (sample
/// prints one line per address).
pub fn build_tree(g: &RawGraph, root_name: &str) -> CallNode {
    let mut root = CallNode::leaf("", root_name, 0);
    for &r in &g.roots {
        let n = &g.nodes[r];
        if n.frame.total {
            // malloc_history: the TOTAL line is the root; take its children.
            for &c in &n.children {
                merge_into(&mut root.children, g, c, 0);
            }
            continue;
        }
        merge_into(&mut root.children, g, r, 0);
    }
    root.samples = root.children.iter().map(|c| c.samples).sum();
    finish_self(&mut root);
    root
}

const MAX_DEPTH: usize = 512;

fn merge_into(siblings: &mut Vec<CallNode>, g: &RawGraph, idx: usize, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let n = &g.nodes[idx];
    let (key, ns) = frame_names(&n.frame);
    let pos = siblings
        .iter()
        .position(|s| s.function == key.function && s.module == key.module);
    let i = match pos {
        Some(i) => {
            let s = &mut siblings[i];
            // The source of the busiest line wins.
            if n.count > s.self_samples && n.frame.source.is_some() {
                s.source = n.frame.source.clone();
            }
            s.samples += n.count;
            i
        }
        None => {
            let mut c = CallNode::leaf(&key.module, &key.function, n.count);
            c.namespace = ns;
            c.source = n.frame.source.clone();
            c.thread = n.frame.thread;
            c.missing_symbols = n.frame.missing_symbols;
            // Remember the largest single line count in self_samples until
            // finish_self recomputes it.
            siblings.push(c);
            siblings.len() - 1
        }
    };
    siblings[i].self_samples = siblings[i].self_samples.max(n.count);
    for &c in &n.children {
        merge_into(&mut siblings[i].children, g, c, depth + 1);
    }
}

/// Compute self samples and the waiting flag, and sort children busiest
/// first.
fn finish_self(n: &mut CallNode) {
    let child_sum: u64 = n.children.iter().map(|c| c.samples).sum();
    n.self_samples = n.samples.saturating_sub(child_sum);
    n.waiting = !n.thread && is_waiting(&n.module, &n.function);
    n.children.sort_by_key(|a| std::cmp::Reverse(a.samples));
    for c in &mut n.children {
        finish_self(c);
    }
}

/// Per-function and per-module totals of a call tree.
#[derive(Clone, Debug, Default)]
pub struct Rollup {
    pub functions: Vec<FunctionTime>,
    pub modules: Vec<ModuleTime>,
    pub images: Vec<ModuleTime>,
    pub sample_count: u64,
    pub waiting_samples: u64,
    pub missing_symbol_samples: u64,
    pub threads: u32,
}

#[derive(Default)]
struct Acc {
    self_samples: u64,
    total_samples: u64,
    namespace: Option<String>,
    source: Option<(u64, String)>,
    waiting: bool,
    missing: bool,
    functions: std::collections::HashSet<String>,
    /// A module-path entry keyed by the image (the symbol has no path).
    by_image: bool,
    origin: Option<crate::model::CodeOrigin>,
}

struct Walk<'a> {
    funcs: HashMap<(String, String), Acc>,
    mods: HashMap<String, Acc>,
    images: HashMap<String, Acc>,
    /// How many times each key is on the current path (recursion counts
    /// once toward total).
    on_path_f: HashMap<(&'a str, &'a str), u32>,
    on_path_m: HashMap<String, u32>,
    on_path_i: HashMap<&'a str, u32>,
    waiting: u64,
    missing: u64,
}

fn module_key(n: &CallNode) -> String {
    match &n.namespace {
        Some(ns) => ns.clone(),
        None if n.module.is_empty() => "(unknown)".into(),
        None => n.module.clone(),
    }
}

impl<'a> Walk<'a> {
    fn visit(&mut self, n: &'a CallNode, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let frame = !n.thread && depth > 0;
        if frame {
            let fk = (n.module.as_str(), n.function.as_str());
            let mk = module_key(n);
            let ik = n.module.as_str();
            let f = self
                .funcs
                .entry((n.module.clone(), n.function.clone()))
                .or_default();
            f.self_samples += n.self_samples;
            if *self.on_path_f.get(&fk).unwrap_or(&0) == 0 {
                f.total_samples += n.samples;
            }
            if f.namespace.is_none() {
                f.namespace = n.namespace.clone();
            }
            if f.origin.is_none() {
                f.origin = n.origin;
            }
            if let Some(src) = &n.source
                && f.source.as_ref().is_none_or(|(c, _)| n.samples > *c)
            {
                f.source = Some((n.samples, src.clone()));
            }
            f.waiting |= n.waiting;
            f.missing |= n.missing_symbols;
            if n.waiting {
                self.waiting += n.self_samples;
            }
            if n.missing_symbols {
                self.missing += n.self_samples;
            }
            let m = self.mods.entry(mk.clone()).or_default();
            m.by_image |= n.namespace.is_none();
            m.self_samples += n.self_samples;
            if *self.on_path_m.get(&mk).unwrap_or(&0) == 0 {
                m.total_samples += n.samples;
            }
            m.functions.insert(n.function.clone());
            let im = self.images.entry(n.module.clone()).or_default();
            im.self_samples += n.self_samples;
            if *self.on_path_i.get(ik).unwrap_or(&0) == 0 {
                im.total_samples += n.samples;
            }
            im.functions.insert(n.function.clone());
            *self.on_path_f.entry(fk).or_default() += 1;
            *self.on_path_m.entry(mk.clone()).or_default() += 1;
            *self.on_path_i.entry(ik).or_default() += 1;
            for c in &n.children {
                self.visit(c, depth + 1);
            }
            if let Some(v) = self.on_path_f.get_mut(&fk) {
                *v -= 1;
            }
            if let Some(v) = self.on_path_m.get_mut(&mk) {
                *v -= 1;
            }
            if let Some(v) = self.on_path_i.get_mut(ik) {
                *v -= 1;
            }
        } else {
            for c in &n.children {
                self.visit(c, depth + 1);
            }
        }
    }
}

/// Roll a call tree up per function, per module path and per image.
/// `us_per_sample` turns samples into estimated time.
pub fn rollup(root: &CallNode, us_per_sample: u64) -> Rollup {
    let mut w = Walk {
        funcs: HashMap::new(),
        mods: HashMap::new(),
        images: HashMap::new(),
        on_path_f: HashMap::new(),
        on_path_m: HashMap::new(),
        on_path_i: HashMap::new(),
        waiting: 0,
        missing: 0,
    };
    w.visit(root, 0);
    let total = root.samples;
    let mut functions: Vec<FunctionTime> = w
        .funcs
        .into_iter()
        .map(|((module, function), a)| FunctionTime {
            module,
            function,
            self_samples: a.self_samples,
            total_samples: a.total_samples,
            self_us: a.self_samples * us_per_sample,
            total_us: a.total_samples * us_per_sample,
            namespace: a.namespace,
            source: a.source.map(|(_, s)| s),
            sample_count: total,
            waiting: a.waiting,
            missing_symbols: a.missing,
            origin: a.origin,
        })
        .collect();
    functions.sort_by(|a, b| {
        b.self_samples
            .cmp(&a.self_samples)
            .then(b.total_samples.cmp(&a.total_samples))
            .then(a.function.cmp(&b.function))
    });
    let to_modules = |m: HashMap<String, Acc>, kind: ModuleKind| {
        let mut v: Vec<ModuleTime> = m
            .into_iter()
            .map(|(name, a)| ModuleTime {
                kind: match kind {
                    ModuleKind::Namespace if name == "(unknown)" => ModuleKind::Unknown,
                    ModuleKind::Namespace if a.by_image => ModuleKind::Image,
                    k => k,
                },
                name,
                self_samples: a.self_samples,
                total_samples: a.total_samples,
                self_us: a.self_samples * us_per_sample,
                total_us: a.total_samples * us_per_sample,
                functions: a.functions.len() as u64,
                sample_count: total,
            })
            .collect();
        v.sort_by(|a, b| {
            b.self_samples
                .cmp(&a.self_samples)
                .then(b.total_samples.cmp(&a.total_samples))
                .then(a.name.cmp(&b.name))
        });
        v
    };
    Rollup {
        functions,
        modules: to_modules(w.mods, ModuleKind::Namespace),
        images: to_modules(w.images, ModuleKind::Image),
        sample_count: total,
        waiting_samples: w.waiting,
        missing_symbol_samples: w.missing,
        threads: root.children.iter().filter(|c| c.thread).count() as u32,
    }
}

/// Drop subtrees with fewer than `min_samples` samples (their time stays
/// in the parent's `samples`, so widths stay right), and stop at
/// `max_nodes` nodes, keeping the busiest branches.
pub fn prune(root: &mut CallNode, min_samples: u64, max_nodes: usize) {
    fn walk(n: &mut CallNode, min: u64, budget: &mut usize) {
        n.children.retain(|c| c.samples >= min);
        // Children are sorted busiest first, so the cut drops the least.
        let keep = n.children.len().min(*budget);
        *budget -= keep;
        n.children.truncate(keep);
        for c in &mut n.children {
            walk(c, min, budget);
        }
    }
    let mut budget = max_nodes.saturating_sub(1);
    walk(root, min_samples.max(1), &mut budget);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(
            parse_size("32.2M"),
            Some((32.2 * 1048576.0_f64).round() as u64)
        );
        assert_eq!(parse_size("8864K"), Some(8864 * 1024));
        assert_eq!(parse_size("3264"), Some(3264));
        assert_eq!(parse_size("1.5KB"), Some(1536));
        assert_eq!(parse_size("80 bytes"), Some(80));
        assert_eq!(parse_size("0K"), Some(0));
        assert_eq!(parse_size("2%"), None);
        assert_eq!(parse_size("abc"), None);
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn frame_lines() {
        let f = parse_frame("_RNvCs8h4AymoQutA_14profile_target4main  (in profile_target) + 744  [0x1044bf264]  profile_target.rs:70").unwrap();
        assert_eq!(f.image, "profile_target");
        assert_eq!(f.source.as_deref(), Some("profile_target.rs:70"));
        let f = parse_frame("start  (in dyld) + 6688  [0x180517e80]").unwrap();
        assert_eq!((f.symbol.as_str(), f.source), ("start", None));
        let f = parse_frame(
            "<core::slice::iter::Iter<u8> as core::iter::traits::iterator::Iterator>::next  (in profile_target) + 40  [0x1]  macros.rs:0",
        )
        .unwrap();
        assert_eq!(f.source.as_deref(), Some("macros.rs"));
        let f =
            parse_frame("???  (in spin)  load address 0x102fd0000 + 0x4e8  [0x102fd04e8]").unwrap();
        assert!(f.missing_symbols);
        assert_eq!(f.offset.as_deref(), Some("0x4e8"));
        let f = parse_frame("???  [0x0]").unwrap();
        assert!(f.missing_symbols);
        let f = parse_frame("Thread_67581574   DispatchQueue_1: com.apple.main-thread  (serial)")
            .unwrap();
        assert!(f.thread);
        let f = parse_frame("dyld::ThreadLocalVariables::addTermFunc(void (*)(void*), void*)  (in libdyld.dylib) + 72  [0x1804c787c]").unwrap();
        assert_eq!(f.image, "libdyld.dylib");
        assert!(parse_frame("   ").is_none());
        // Truncated mid-line: no closing paren.
        assert!(parse_frame("foo  (in libbar").is_none());
    }

    #[test]
    fn indentation_builds_the_tree_and_merges_siblings() {
        let text = "Call graph:\n    10 Thread_1\n    + 10 a  (in app) + 1  [0x1]\n    +   6 b  (in app) + 2  [0x2]\n    +   ! 6 c  (in app) + 3  [0x3]\n    +   3 b  (in app) + 9  [0x9]\n    +   1 d  (in app) + 4  [0x4]\n\nTotal number in stack:\n";
        let g = parse_call_graph(text);
        assert_eq!(g.roots.len(), 1);
        let t = build_tree(&g, "all threads");
        assert_eq!(t.samples, 10);
        let thread = &t.children[0];
        assert!(thread.thread);
        let a = &thread.children[0];
        assert_eq!(
            (a.function.as_str(), a.samples, a.self_samples),
            ("a", 10, 0)
        );
        // The two `b` lines merged.
        assert_eq!(a.children.len(), 2);
        let b = &a.children[0];
        assert_eq!(
            (b.function.as_str(), b.samples, b.self_samples),
            ("b", 9, 3)
        );
        assert_eq!(b.children[0].self_samples, 6);
        let r = rollup(&t, 1000);
        let get = |name: &str| {
            r.functions
                .iter()
                .find(|f| f.function == name)
                .unwrap()
                .clone()
        };
        assert_eq!((get("a").self_samples, get("a").total_samples), (0, 10));
        assert_eq!((get("b").self_samples, get("b").total_samples), (3, 9));
        assert_eq!((get("c").self_samples, get("c").total_us), (6, 6000));
        assert_eq!(r.functions[0].function, "c");
        assert_eq!(r.sample_count, 10);
        assert_eq!(r.threads, 1);
        let app = r.images.iter().find(|m| m.name == "app").unwrap();
        assert_eq!(app.kind, ModuleKind::Image);
        assert!(
            r.modules
                .iter()
                .all(|m| (m.kind == ModuleKind::Namespace) == m.name.contains("::")),
            "{:?}",
            r.modules
        );
        assert_eq!(
            (app.self_samples, app.total_samples, app.functions),
            (10, 10, 4)
        );
    }

    #[test]
    fn recursion_counts_once_in_total() {
        let text = "    5 Thread_1\n    + 5 f  (in app) + 1  [0x1]\n    +   5 f  (in app) + 1  [0x1]\n    +     5 f  (in app) + 1  [0x1]\n";
        let t = build_tree(&parse_call_graph(text), "root");
        let r = rollup(&t, 1);
        assert_eq!(r.functions.len(), 1);
        assert_eq!(
            (r.functions[0].self_samples, r.functions[0].total_samples),
            (5, 5)
        );
    }

    #[test]
    fn prune_keeps_widths() {
        let mut root = CallNode::leaf("", "root", 100);
        let mut big = CallNode::leaf("m", "big", 95);
        big.children.push(CallNode::leaf("m", "tiny", 1));
        root.children = vec![big, CallNode::leaf("m", "small", 5)];
        prune(&mut root, 2, 100);
        assert_eq!(root.samples, 100);
        assert_eq!(root.children.len(), 2);
        assert!(root.children[0].children.is_empty());
        prune(&mut root, 1, 2);
        assert_eq!(root.node_count(), 2);
    }
}
