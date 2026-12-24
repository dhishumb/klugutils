//! The Whole program tab: sampled function times, module rollup, call tree,
//! flame graph, and the heap (growth chart, live types, leaks,
//! allocation sites).
//!
//! All numbers come from `earwig_core::profile`; this only draws them.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;

use earwig_core::profile::{
    FlameRect, HeapGrowth, busy_only, flame_layout, flame_rows, heap_growth, subtree,
};
use earwig_core::table::{SortDir, clock, clock_secs, human_bytes, human_duration, human_us};
use earwig_core::{
    AllocColumn, AllocSite, AllocSites, CallNode, Frame, FuncColumn, FunctionTime, HeapSnapshot,
    HeapTypeColumn, HeapTypeStat, LeakReport, ModuleColumn, ModuleTime, ProfileRequest,
    ProfileSample, Runtime, Session, pct,
};
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::table::{TableStyle, TableView};
use crate::theme::Tone;

/// Profiles and heap snapshots kept by the view (the session keeps its own).
const KEEP_PROFILES: usize = 50;
const KEEP_HEAP: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileTab {
    Functions,
    Modules,
    CallTree,
    Flame,
    Heap,
}

fn func_tone(f: &FunctionTime, col: FuncColumn) -> Option<Tone> {
    if f.waiting {
        return Some(Tone::Muted);
    }
    match col {
        FuncColumn::Function if f.missing_symbols => Some(Tone::Warn),
        // Python: the app's own functions stand out from libraries.
        FuncColumn::Function if f.origin == Some(earwig_core::model::CodeOrigin::App) => {
            Some(Tone::Teal)
        }
        FuncColumn::SelfPct if f.self_pct() >= 10.0 => Some(Tone::Bad),
        FuncColumn::SelfPct if f.self_pct() >= 2.0 => Some(Tone::Warn),
        _ => None,
    }
}

fn func_details(f: &FunctionTime) -> String {
    format!(
        "{}\nimage: {}{}{}\nself: {} samples ≈ {} ({:.1}%)\ntotal: {} samples ≈ {} ({:.1}%)\n\
         of {} samples in the window. Times are estimates: samples × interval.{}{}",
        f.function,
        f.module,
        f.namespace
            .as_deref()
            .map(|n| format!("\nmodule: {n}"))
            .unwrap_or_default(),
        f.source
            .as_deref()
            .map(|s| format!("\nsource: {s}"))
            .unwrap_or_default(),
        f.self_samples,
        human_us(f.self_us),
        f.self_pct(),
        f.total_samples,
        human_us(f.total_us),
        f.total_pct(),
        f.sample_count,
        if f.waiting {
            "\nwaiting: the thread was blocked here (sleep, I/O, lock), not using CPU"
        } else {
            ""
        },
        if f.missing_symbols {
            "\nno symbol: the image has no symbols for this address (stripped, no dSYM)"
        } else {
            ""
        },
    )
}

fn module_details(m: &ModuleTime) -> String {
    format!(
        "{} ({:?})\n{} functions\nself: {} samples ≈ {} ({:.1}%)\ntotal: {} samples ≈ {} ({:.1}%)",
        m.name,
        m.kind,
        m.functions,
        m.self_samples,
        human_us(m.self_us),
        m.self_pct(),
        m.total_samples,
        human_us(m.total_us),
        m.total_pct()
    )
}

fn stack_text(stack: &[Frame]) -> String {
    let mut s = String::new();
    // Outermost first; print innermost first like a backtrace.
    for (i, f) in stack.iter().rev().enumerate() {
        s.push_str(&format!(
            "{i:>3}  {}  ({}){}{}\n",
            f.function,
            f.module,
            f.source
                .as_deref()
                .map(|x| format!("  {x}"))
                .unwrap_or_default(),
            if f.missing_symbols {
                "  [no symbol]"
            } else {
                ""
            }
        ));
    }
    s
}

fn alloc_details(a: &AllocSite) -> String {
    format!(
        "{}\n{} live blocks, {}\n\nallocation stack (innermost first):\n{}",
        a.function,
        a.count,
        human_bytes(a.bytes),
        stack_text(&a.stack)
    )
}

/// Function table with earwig's default columns, sorted by self time.
pub fn functions_table() -> TableView<FunctionTime> {
    let mut t = TableView::new(
        100_000,
        TableStyle {
            widths: vec![420.0, 220.0, 80.0, 60.0, 80.0, 60.0],
            color: func_tone,
            details: func_details,
            details_height: 150.0,
            noun: "functions",
            streaming: false,
        },
    );
    t.query_mut().sort = Some((FuncColumn::SelfTime, SortDir::Desc));
    t
}

/// Module rollup table, sorted by total time.
pub fn modules_table() -> TableView<ModuleTime> {
    let mut t = TableView::new(
        20_000,
        TableStyle {
            widths: vec![360.0, 80.0, 80.0, 60.0, 80.0, 60.0],
            color: |m: &ModuleTime, c| match c {
                ModuleColumn::TotalPct if m.total_pct() >= 10.0 => Some(Tone::Warn),
                _ => None,
            },
            details: module_details,
            details_height: 110.0,
            noun: "modules",
            streaming: false,
        },
    );
    t.query_mut().sort = Some((ModuleColumn::TotalTime, SortDir::Desc));
    t
}

/// Live heap by type, sorted by bytes.
pub fn heap_types_table() -> TableView<HeapTypeStat> {
    let mut t = TableView::new(
        50_000,
        TableStyle {
            widths: vec![420.0, 70.0, 200.0, 80.0, 90.0, 70.0],
            color: |_: &HeapTypeStat, _| None,
            details: |h: &HeapTypeStat| {
                format!(
                    "{}\n{} blocks, {} ({} each on average){}",
                    h.name,
                    h.count,
                    human_bytes(h.bytes),
                    human_bytes(h.bytes / h.count.max(1)),
                    h.module
                        .as_deref()
                        .map(|m| format!("\nbinary: {m}"))
                        .unwrap_or_default()
                )
            },
            details_height: 80.0,
            noun: "types",
            streaming: false,
        },
    );
    t.query_mut().sort = Some((HeapTypeColumn::Bytes, SortDir::Desc));
    t
}

/// Allocation sites, sorted by live bytes.
pub fn alloc_sites_table() -> TableView<AllocSite> {
    let mut t = TableView::new(
        50_000,
        TableStyle {
            widths: vec![380.0, 200.0, 160.0, 90.0, 80.0],
            color: |_: &AllocSite, _| None,
            details: alloc_details,
            details_height: 220.0,
            noun: "allocation sites",
            streaming: false,
        },
    );
    t.query_mut().sort = Some((AllocColumn::Bytes, SortDir::Desc));
    t
}

/// A stable colour per module, warm for code and grey for waiting.
/// Thread rows (slate) and waiting frames (grey) are dark: white text.
const THREAD_FILL: Color32 = Color32::from_rgb(70, 85, 110);
const WAITING_FILL: Color32 = Color32::from_rgb(100, 100, 100);

fn module_color(module: &str, waiting: bool, thread: bool) -> Color32 {
    if waiting {
        return WAITING_FILL;
    }
    if thread {
        return THREAD_FILL;
    }
    let mut h = DefaultHasher::new();
    module.hash(&mut h);
    let v = h.finish();
    // Flame palette: reds through yellows.
    let r = 200 + (v % 50) as u8;
    let g = 90 + ((v >> 8) % 120) as u8;
    let b = 40 + ((v >> 16) % 50) as u8;
    Color32::from_rgb(r, g, b)
}

/// Flame graph state: zoom and the cached layout.
#[derive(Default)]
pub struct FlameGraph {
    /// Child indices from the profile's root to the zoomed node.
    zoom: Vec<u32>,
    pub hide_waiting: bool,
    key: Option<(u64, Vec<u32>, bool, u32)>,
    layout: Vec<FlameRect>,
}

const ROW_H: f32 = 18.0;

impl FlameGraph {
    pub fn reset(&mut self) {
        self.zoom.clear();
        self.key = None;
    }

    /// Draw `root` (a profile's call tree); `key` identifies the profile.
    pub fn show(&mut self, ui: &mut Ui, root: &CallNode, key: u64) {
        let busy;
        let base = if self.hide_waiting {
            busy = busy_only(root);
            &busy
        } else {
            root
        };
        let node = match subtree(base, &self.zoom) {
            Some(n) => n,
            None => {
                self.zoom.clear();
                base
            }
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.zoom.is_empty(), egui::Button::new("Zoom out"))
                .clicked()
            {
                self.zoom.pop();
            }
            if ui
                .add_enabled(!self.zoom.is_empty(), egui::Button::new("Reset zoom"))
                .clicked()
            {
                self.zoom.clear();
            }
            ui.checkbox(&mut self.hide_waiting, "Hide waiting")
                .on_hover_text("leave out time threads spent blocked (sleep, I/O, locks)");
            ui.add(
                egui::Label::new(format!("{}  ·  {} samples", node.function, node.samples))
                    .truncate(),
            );
            ui.add(egui::Label::new("click a box to zoom, width = share of samples").extend());
        });
        let width = ui.available_width().max(100.0);
        let px = width.round() as u32;
        let k = (key, self.zoom.clone(), self.hide_waiting, px);
        if self.key.as_ref() != Some(&k) {
            self.layout = flame_layout(node, 1.0 / width as f64);
            self.key = Some(k);
        }
        let n_rows = flame_rows(&self.layout).max(1);
        let mut zoom_to: Option<Vec<u32>> = None;
        egui::ScrollArea::vertical()
            .id_salt("flame")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(width, n_rows as f32 * ROW_H), Sense::click());
                let painter = ui.painter_at(rect);
                let font = FontId::proportional(11.5);
                let hover = resp.hover_pos();
                let mut hovered: Option<&FlameRect> = None;
                for r in &self.layout {
                    let x0 = rect.left() + (r.x * width as f64) as f32;
                    let w = (r.width * width as f64) as f32;
                    if w < 0.5 {
                        continue;
                    }
                    let y0 = rect.top() + r.depth as f32 * ROW_H;
                    let b = Rect::from_min_size(Pos2::new(x0, y0), Vec2::new(w, ROW_H - 1.0));
                    let fill = module_color(&r.module, r.waiting, r.thread);
                    painter.rect_filled(b, 1.0, fill);
                    if hover.is_some_and(|p| b.contains(p)) {
                        hovered = Some(r);
                        painter.rect_stroke(
                            b,
                            1.0,
                            Stroke::new(1.5, ui.visuals().strong_text_color()),
                            StrokeKind::Inside,
                        );
                    }
                    if w > 28.0 {
                        let max_chars = ((w - 6.0) / 6.5).max(1.0) as usize;
                        let label: String = if r.function.chars().count() > max_chars {
                            let mut s: String = r
                                .function
                                .chars()
                                .take(max_chars.saturating_sub(1))
                                .collect();
                            s.push('…');
                            s
                        } else {
                            r.function.clone()
                        };
                        painter.with_clip_rect(b).text(
                            Pos2::new(b.left() + 3.0, b.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            font.clone(),
                            if fill == THREAD_FILL || fill == WAITING_FILL {
                                Color32::WHITE
                            } else {
                                Color32::BLACK
                            },
                        );
                    }
                }
                if let Some(r) = hovered {
                    let total = node.samples.max(1);
                    let text = format!(
                        "{}\n{}\n{} samples ({:.1}%), self {} ({:.1}%){}",
                        r.function,
                        r.module,
                        r.samples,
                        pct(r.samples, total),
                        r.self_samples,
                        pct(r.self_samples, total),
                        if r.waiting {
                            "\nwaiting (blocked, not on CPU)"
                        } else {
                            ""
                        }
                    );
                    if resp.clicked() && !r.path.is_empty() {
                        zoom_to = Some(r.path.clone());
                    }
                    resp.on_hover_text_at_pointer(text);
                }
            });
        if let Some(p) = zoom_to {
            self.zoom.extend(p);
        }
    }
}

/// A call-tree row without children: indented like the text of a
/// collapsing row beside it, on one line (the tree scrolls sideways).
fn leaf_row(ui: &mut Ui, text: RichText) {
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
        ui.add(egui::Label::new(text).extend());
    });
}

/// Draw the call tree, children busiest first, collapsing small branches.
fn call_tree(ui: &mut Ui, root: &CallNode, total: u64, hide_waiting: bool) {
    fn node(
        ui: &mut Ui,
        n: &CallNode,
        total: u64,
        depth: usize,
        path: &mut Vec<usize>,
        budget: &mut usize,
    ) {
        let min = (total / 1000).max(1);
        for (i, c) in n.children.iter().enumerate() {
            if *budget == 0 {
                leaf_row(ui, RichText::new("… more (tree truncated)").weak());
                return;
            }
            if c.samples < min {
                let rest: u64 = n.children[i..].iter().map(|c| c.samples).sum();
                let calls = n.children.len() - i;
                leaf_row(
                    ui,
                    RichText::new(format!(
                        "… {calls} smaller call{}, {rest} sample{}",
                        if calls == 1 { "" } else { "s" },
                        if rest == 1 { "" } else { "s" }
                    ))
                    .weak(),
                );
                return;
            }
            *budget -= 1;
            path.push(i);
            let mut text = RichText::new(format!(
                "{:>5.1}%  {}   self {:.1}%  ·  {}{}",
                pct(c.samples, total),
                c.function,
                pct(c.self_samples, total),
                c.namespace.as_deref().unwrap_or(&c.module),
                c.source
                    .as_deref()
                    .map(|s| format!("  {s}"))
                    .unwrap_or_default()
            ))
            .monospace();
            if c.waiting {
                text = text.color(Tone::Muted.of(ui));
            } else if c.missing_symbols {
                text = text.color(Tone::Warn.of(ui));
            }
            if c.children.is_empty() {
                leaf_row(ui, text);
            } else {
                egui::CollapsingHeader::new(text)
                    .id_salt(("calltree", path.clone()))
                    .default_open(depth < 2 || pct(c.samples, total) >= 20.0)
                    .show(ui, |ui| node(ui, c, total, depth + 1, path, budget));
            }
            path.pop();
        }
    }
    let busy;
    let root = if hide_waiting {
        busy = busy_only(root);
        &busy
    } else {
        root
    };
    let mut budget = 3000;
    egui::ScrollArea::both()
        .id_salt("calltree-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            node(ui, root, total.max(1), 0, &mut Vec::new(), &mut budget);
        });
}

/// A line chart of heap series over time.
fn heap_chart(ui: &mut Ui, growth: &HeapGrowth) {
    let pts = &growth.points;
    let height = 150.0;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    let grey = Tone::Muted.of(ui);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, grey), StrokeKind::Inside);
    if pts.len() < 2 {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "growth appears after two snapshots",
            FontId::proportional(12.0),
            grey,
        );
        return;
    }
    let t0 = pts[0].ts_ms;
    let t1 = pts[pts.len() - 1].ts_ms.max(t0 + 1);
    type Get = fn(&earwig_core::profile::HeapPoint) -> Option<u64>;
    let series: [(&str, Color32, Get); 3] = [
        ("footprint", Tone::Warn.of(ui), |p| p.footprint),
        ("malloc", Tone::Info.of(ui), |p| p.malloc_bytes),
        ("JS heap", Tone::Good.of(ui), |p| p.js_heap_used),
    ];
    let max = pts
        .iter()
        .flat_map(|p| series.iter().filter_map(move |(_, _, g)| g(p)))
        .max()
        .unwrap_or(1)
        .max(1);
    let inner = rect.shrink2(Vec2::new(8.0, 16.0));
    let to_screen = |ts: u64, v: u64| {
        Pos2::new(
            inner.left() + inner.width() * (ts - t0) as f32 / (t1 - t0) as f32,
            inner.bottom() - inner.height() * v as f32 / max as f32,
        )
    };
    let mut legend_x = rect.left() + 8.0;
    for (name, color, get) in series {
        let line: Vec<Pos2> = pts
            .iter()
            .filter_map(|p| get(p).map(|v| to_screen(p.ts_ms, v)))
            .collect();
        if line.len() < 2 {
            continue;
        }
        painter.add(egui::Shape::line(line, Stroke::new(1.8, color)));
        let r = painter.text(
            Pos2::new(legend_x, rect.top() + 2.0),
            Align2::LEFT_TOP,
            name,
            FontId::proportional(12.0),
            color,
        );
        legend_x = r.right() + 12.0;
    }
    painter.text(
        Pos2::new(rect.right() - 6.0, rect.top() + 2.0),
        Align2::RIGHT_TOP,
        human_bytes(max),
        FontId::proportional(12.0),
        grey,
    );
    painter.text(
        Pos2::new(rect.right() - 6.0, rect.bottom() - 2.0),
        Align2::RIGHT_BOTTOM,
        format!("{} to {}", clock_secs(t0), clock_secs(t1)),
        FontId::proportional(12.0),
        grey,
    );
    if let Some(h) = resp.hover_pos() {
        let ts =
            t0 + (((h.x - inner.left()) / inner.width()).clamp(0.0, 1.0) * (t1 - t0) as f32) as u64;
        if let Some(p) = pts.iter().min_by_key(|p| p.ts_ms.abs_diff(ts)) {
            let x = to_screen(p.ts_ms, 0).x;
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, grey),
            );
            let fmt = |v: Option<u64>| v.map(human_bytes).unwrap_or_else(|| "-".into());
            resp.on_hover_text_at_pointer(format!(
                "{}\nfootprint {}\nmalloc {} in {} blocks\nJS heap {}",
                clock(p.ts_ms),
                fmt(p.footprint),
                fmt(p.malloc_bytes),
                p.malloc_count
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "-".into()),
                fmt(p.js_heap_used)
            ));
        }
    }
}

/// A Python program's own memory (tracemalloc, from earwig's agent):
/// totals, then the lines holding the most and what grew since the last
/// snapshot.
fn python_heap(ui: &mut Ui, py: &earwig_core::model::PyHeap) {
    use earwig_core::model::CodeOrigin;
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Python memory").strong());
        ui.label(format!(
            "{} live in {} blocks (peak {}), pid {}",
            human_bytes(py.traced_bytes),
            py.traced_count,
            human_bytes(py.peak_bytes),
            py.pid
        ));
        if let Some(since) = py.since_ms {
            ui.label(RichText::new(format!("traced since {}", clock_secs(since))).weak());
        }
    });
    let mut growing: Vec<_> = py
        .sites
        .iter()
        .filter(|s| s.bytes_diff.is_some_and(|d| d > 0))
        .collect();
    growing.sort_by_key(|s| std::cmp::Reverse(s.bytes_diff.unwrap_or(0)));
    if let Some(top) = growing.first() {
        ui.colored_label(
            Tone::Warn.of(ui),
            format!(
                "Growing most since the last snapshot: {} ({}) {}",
                top.function,
                top.source(),
                signed_bytes(top.bytes_diff.unwrap_or(0))
            ),
        );
    }
    egui::Grid::new("py-heap-grid")
        .striped(true)
        .num_columns(5)
        .show(ui, |ui| {
            for h in ["live", "blocks", "since last", "function", "where"] {
                ui.strong(h);
            }
            ui.end_row();
            for s in py.sites.iter().take(15) {
                ui.label(human_bytes(s.bytes));
                ui.label(s.count.to_string());
                match s.bytes_diff {
                    Some(d) if d > 0 => {
                        ui.colored_label(Tone::Warn.of(ui), signed_bytes(d));
                    }
                    Some(d) => {
                        ui.label(signed_bytes(d));
                    }
                    None => {
                        ui.label(RichText::new("-").weak());
                    }
                }
                let name = RichText::new(&s.function).monospace();
                if s.origin == Some(CodeOrigin::App) {
                    ui.label(name.color(Tone::Teal.of(ui)))
                        .on_hover_text("your code");
                } else {
                    ui.label(name);
                }
                ui.label(RichText::new(s.source()).weak().monospace());
                ui.end_row();
            }
        });
}

fn signed_bytes(d: i64) -> String {
    if d < 0 {
        format!("-{}", human_bytes(d.unsigned_abs()))
    } else {
        format!("+{}", human_bytes(d as u64))
    }
}

/// When to use the Whole program tab's memory tools, one line.
pub const MEMORY_WHEN: &str = "Memory growing? Poll heap and watch the chart; then Check leaks; to \
     see where it was allocated, restart with `earwig run --malloc-stacks` and use Allocation sites.";

/// "Python" or "Node" when the session's process runs one (its own name,
/// or the command that started it), for the memory tools' caveat.
pub fn script_runtime(p: &earwig_core::model::ProcessInfo) -> Option<&'static str> {
    use earwig_core::profile::{node::is_node, python::is_python};
    if is_python(p) {
        return Some("Python");
    }
    if is_node(p) {
        return Some("Node");
    }
    let words: Vec<&str> = p.command.split_whitespace().take(4).collect();
    let last = |w: &&str| w.rsplit('/').next().unwrap_or(w).to_ascii_lowercase();
    if words.iter().any(|w| {
        let w = last(w);
        w.starts_with("python")
            || w == "uv"
            || w == "uvicorn"
            || w == "gunicorn"
            || w.ends_with(".py")
    }) {
        return Some("Python");
    }
    if words.iter().any(|w| {
        let w = last(w);
        w == "node"
            || w == "npm"
            || w == "npx"
            || w == "bun"
            || w.ends_with(".js")
            || w.ends_with(".mjs")
    }) {
        return Some("Node");
    }
    None
}

/// The Whole program tab of one session.
pub struct ProfileView {
    profiles: Vec<ProfileSample>,
    /// Index into `profiles`; `None` follows the latest.
    selected: Option<usize>,
    /// (index, id, ts) of the profile loaded into the tables.
    loaded: Option<(usize, u64, u64)>,
    heap: Vec<HeapSnapshot>,
    growth: HeapGrowth,
    leaks: Option<LeakReport>,
    alloc: Option<AllocSites>,
    functions: TableView<FunctionTime>,
    modules: TableView<ModuleTime>,
    images: TableView<ModuleTime>,
    heap_types: TableView<HeapTypeStat>,
    loaded_heap: Option<(u64, u64)>,
    alloc_sites: TableView<AllocSite>,
    flame: FlameGraph,
    pub tab: ProfileTab,
    by_image: bool,
    hide_waiting: bool,
    secs: u32,
    interval_ms: u32,
    runtime: Runtime,
    repeat: bool,
    heap_every_s: u32,
    error: Option<String>,
    /// When a call's Profile pane last read a window's per-sample times
    /// (at most one entry per window kept).
    timelines_read: Vec<(u64, u64)>,
}

impl Default for ProfileView {
    fn default() -> Self {
        ProfileView::new()
    }
}

impl ProfileView {
    pub fn new() -> Self {
        ProfileView {
            profiles: Vec::new(),
            selected: None,
            loaded: None,
            heap: Vec::new(),
            growth: HeapGrowth::default(),
            leaks: None,
            alloc: None,
            functions: functions_table(),
            modules: modules_table(),
            images: modules_table(),
            heap_types: heap_types_table(),
            loaded_heap: None,
            alloc_sites: alloc_sites_table(),
            flame: FlameGraph::default(),
            tab: ProfileTab::Functions,
            by_image: false,
            hide_waiting: false,
            secs: 3,
            interval_ms: 1,
            runtime: Runtime::Auto,
            repeat: false,
            heap_every_s: 10,
            error: None,
            timelines_read: Vec::new(),
        }
    }

    /// "Sample for", in seconds (the setting `profile_seconds`).
    pub fn default_secs(&self) -> u32 {
        self.secs
    }

    /// Set "Sample for" (clamped to the box's 1-300 s).
    pub fn set_default_secs(&mut self, secs: u32) {
        self.secs = secs.clamp(1, 300);
    }

    pub fn add_profile(&mut self, p: ProfileSample) {
        if let Some(i) = self.profiles.iter().position(|x| x.id == p.id && p.id != 0) {
            self.profiles[i] = p;
            self.loaded = None;
            return;
        }
        if self.profiles.len() >= KEEP_PROFILES {
            self.profiles.remove(0);
            self.selected = self.selected.and_then(|s| s.checked_sub(1));
            self.loaded = None;
        }
        self.profiles.push(p);
        // Per-sample times (for a call's Profile pane) within their
        // budget: the oldest windows let theirs go first.
        earwig_core::profile::timeline::keep_budget(&mut self.profiles);
        let ids: Vec<u64> = self.profiles.iter().map(|p| p.id).collect();
        self.timelines_read.retain(|(id, _)| ids.contains(id));
    }

    /// Every window kept, oldest first (a call's Profile pane reads them).
    pub fn profiles(&self) -> &[ProfileSample] {
        &self.profiles
    }

    /// Every heap snapshot kept, oldest first.
    pub fn heap(&self) -> &[HeapSnapshot] {
        &self.heap
    }

    /// A call's Profile pane read these windows' per-sample times at
    /// `now_ms`: they stay a day from then.
    pub fn mark_timelines_read(&mut self, ids: &[u64], now_ms: u64) {
        for id in ids {
            if let Some(e) = self.timelines_read.iter_mut().find(|(i, _)| i == id) {
                e.1 = e.1.max(now_ms);
            } else if self.timelines_read.len() < KEEP_PROFILES {
                self.timelines_read.push((*id, now_ms));
            }
        }
    }

    /// Let go of the per-sample times of windows nobody has read for a
    /// day (their totals stay). Returns how many windows let them go.
    pub fn expire_timelines(&mut self, now_ms: u64) -> usize {
        let before = now_ms.saturating_sub(earwig_core::aging::UNUSED_MS);
        let read = &self.timelines_read;
        let n = earwig_core::profile::timeline::expire(&mut self.profiles, before, |p| {
            read.iter().find(|(i, _)| *i == p.id).map_or(0, |(_, t)| *t)
        });
        let ids: Vec<u64> = self
            .profiles
            .iter()
            .filter(|p| !p.timelines.is_empty())
            .map(|p| p.id)
            .collect();
        self.timelines_read.retain(|(id, _)| ids.contains(id));
        n
    }

    pub fn add_heap(&mut self, h: HeapSnapshot) {
        if self.heap.len() >= KEEP_HEAP {
            self.heap.remove(0);
        }
        self.heap.push(h);
        // Only the newest keep their breakdown; the chart reads totals.
        earwig_core::shed_old_heap_detail(&mut self.heap);
        self.growth = heap_growth(&self.heap);
    }

    pub fn set_leaks(&mut self, l: LeakReport) {
        self.leaks = Some(l);
    }

    pub fn set_alloc_sites(&mut self, a: AllocSites) {
        self.alloc_sites.clear();
        for s in a.sites.iter().cloned() {
            self.alloc_sites.push(s);
        }
        self.alloc = Some(a);
    }

    pub fn profile_count(&self) -> usize {
        self.profiles.len()
    }

    pub fn heap_count(&self) -> usize {
        self.heap.len()
    }

    fn current_index(&self) -> Option<usize> {
        if self.profiles.is_empty() {
            None
        } else {
            Some(
                self.selected
                    .unwrap_or(self.profiles.len() - 1)
                    .min(self.profiles.len() - 1),
            )
        }
    }

    /// The profile shown now.
    pub fn current(&self) -> Option<&ProfileSample> {
        self.current_index().map(|i| &self.profiles[i])
    }

    fn load_tables(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        let p = &self.profiles[i];
        let key = (i, p.id, p.ts_ms);
        if self.loaded == Some(key) {
            return;
        }
        self.functions.clear();
        for f in &p.functions {
            if !(self.hide_waiting && f.waiting) {
                self.functions.push(f.clone());
            }
        }
        self.modules.clear();
        for m in &p.modules {
            self.modules.push(m.clone());
        }
        self.images.clear();
        for m in &p.images {
            self.images.push(m.clone());
        }
        self.flame.reset();
        self.loaded = Some(key);
    }

    fn load_heap_table(&mut self) {
        let Some(h) = self.heap.iter().rev().find(|h| !h.by_type.is_empty()) else {
            return;
        };
        if self.loaded_heap == Some((h.id, h.ts_ms)) {
            return;
        }
        self.heap_types.clear();
        for t in &h.by_type {
            self.heap_types.push(t.clone());
        }
        self.loaded_heap = Some((h.id, h.ts_ms));
    }

    fn controls(&mut self, ui: &mut Ui, session: &Session) {
        if !session.is_running() {
            // Nothing can be sampled: no controls, just say so.
            ui.label(RichText::new("process not running: showing what was recorded").weak());
            return;
        }
        let status = session.profile_status();
        ui.horizontal_wrapped(|ui| {
            ui.label("Sample for");
            ui.add(
                egui::DragValue::new(&mut self.secs)
                    .range(1..=300)
                    .suffix(" s"),
            );
            ui.label("every");
            ui.add(
                egui::DragValue::new(&mut self.interval_ms)
                    .range(1..=100)
                    .suffix(" ms"),
            );
            egui::ComboBox::from_id_salt("runtime")
                .selected_text(match self.runtime {
                    Runtime::Auto => "auto",
                    Runtime::Native => "native",
                    Runtime::Node => "node",
                })
                .width(70.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.runtime, Runtime::Auto, "auto")
                        .on_hover_text(if cfg!(target_os = "linux") {
                            "Node's inspector when available (native sampling is not available on Linux)"
                        } else {
                            "Node's inspector when available, else /usr/bin/sample"
                        });
                    ui.selectable_value(&mut self.runtime, Runtime::Native, "native")
                        .on_hover_text(if cfg!(target_os = "linux") {
                            "native frames: not available on Linux (/usr/bin/sample is macOS's)"
                        } else {
                            "/usr/bin/sample: native frames"
                        });
                    ui.selectable_value(&mut self.runtime, Runtime::Node, "node")
                        .on_hover_text("Node inspector only (start node with --inspect)");
                });
            ui.checkbox(&mut self.repeat, "Repeat");
            if status.sampling {
                if ui.button("Stop").clicked() {
                    session.stop_profile();
                }
                ui.spinner();
            } else if ui.button("Capture").clicked() {
                let req = ProfileRequest {
                    duration: Duration::from_secs(self.secs.into()),
                    interval: Duration::from_millis(self.interval_ms.into()),
                    repeat: self.repeat,
                    runtime: self.runtime,
                };
                self.error = session.start_profile(req).err().map(|e| e.to_string());
                self.selected = None;
            }
        });
        // The memory tools see the process's native memory (malloc): for a
        // Python or Node program that is the runtime's, not its objects,
        // so the group starts folded there.
        let scripted = script_runtime(&session.info().process);
        let title = match scripted {
            Some(r) => format!("Memory: native (the {r} runtime's allocations, not your objects)"),
            None => "Memory".to_string(),
        };
        egui::CollapsingHeader::new(title)
            .id_salt("whole-program-memory")
            .default_open(scripted.is_none())
            .show(ui, |ui| {
                ui.label(
                    RichText::new(MEMORY_WHEN)
                        .weak()
                        .small(),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Heap every");
                    ui.add(
                        egui::DragValue::new(&mut self.heap_every_s)
                            .range(1..=3600)
                            .suffix(" s"),
                    );
                    if status.heap_polling {
                        if ui.button("Stop polling").clicked() {
                            session.stop_heap_polling();
                        }
                    } else if ui
                        .button("Poll heap")
                        .on_hover_text(
                            "heap + vmmap --summary on an interval (each pauses the process briefly)",
                        )
                        .clicked()
                    {
                        self.error = session
                            .start_heap_polling(Duration::from_secs(self.heap_every_s.into()))
                            .err()
                            .map(|e| e.to_string());
                    }
                    if ui.button("Snapshot").clicked() {
                        self.error = session.snapshot_heap().err().map(|e| e.to_string());
                    }
                    let leaks = ui.add_enabled(!status.leak_check, egui::Button::new("Check leaks"));
                    if leaks.on_hover_text("run `leaks` once").clicked() {
                        self.error = session.check_leaks().err().map(|e| e.to_string());
                    }
                    let sites = ui.add_enabled(!status.alloc_sites, egui::Button::new("Allocation sites"));
                    if sites
                        .on_hover_text(if status.malloc_stacks {
                            "malloc_history call tree of live memory"
                        } else {
                            "needs MallocStackLogging: start the program with `earwig run --malloc-stacks`"
                        })
                        .clicked()
                    {
                        self.error = session.collect_alloc_sites().err().map(|e| e.to_string());
                    }
                });
            });
        if let Some(e) = &self.error {
            ui.colored_label(Tone::Bad.of(ui), e);
        }
    }

    fn summary(&mut self, ui: &mut Ui) {
        let n = self.profiles.len();
        let Some(i) = self.current_index() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if n > 1 {
                egui::ComboBox::from_id_salt("profile-window")
                    .selected_text(format!("window {} of {n}", i + 1))
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(self.selected.is_none(), "latest").clicked() {
                            self.selected = None;
                        }
                        for (j, p) in self.profiles.iter().enumerate().rev() {
                            let label = format!(
                                "{} · {} · {} samples",
                                clock(p.ts_ms),
                                human_duration(p.duration_ms),
                                p.sample_count
                            );
                            if ui.selectable_label(self.selected == Some(j), label).clicked() {
                                self.selected = Some(j);
                            }
                        }
                    });
            }
            let p = &self.profiles[i];
            ui.label(format!(
                "{} · {} window · {} samples ({} thread{}) every ≈{}",
                p.source.as_str(),
                human_duration(p.duration_ms),
                p.sample_count,
                p.threads,
                if p.threads == 1 { "" } else { "s" },
                human_us(p.interval_us)
            ))
            .on_hover_text(
                "Sampled, not traced: each sample is one stack snapshot per thread. \
                 Self = samples with the function on top of the stack; total = samples with it anywhere. \
                 Times are samples × interval.",
            );
            if p.waiting_samples > 0 {
                ui.label(
                    RichText::new(format!(
                        "{:.0}% waiting",
                        pct(p.waiting_samples, p.sample_count)
                    ))
                    .color(Tone::Muted.of(ui)),
                )
                .on_hover_text("samples where the thread was blocked (sleep, I/O, locks), not on CPU");
            }
            if p.missing_symbol_samples > 0 {
                ui.label(
                    RichText::new(format!(
                        "{:.0}% without symbols",
                        pct(p.missing_symbol_samples, p.sample_count)
                    ))
                    .color(Tone::Warn.of(ui)),
                );
            }
            if p.partial {
                ui.colored_label(Tone::Warn.of(ui), "partial window");
            }
        });
        let p = &self.profiles[i];
        for w in &p.warnings {
            ui.label(RichText::new(w).color(Tone::Warn.of(ui)));
        }
        if p.timelines_shed {
            ui.label(
                RichText::new(
                    "This window's per-sample times were let go to keep memory bounded: its \
                     totals stay, but calls it covered have no This call profile.",
                )
                .weak(),
            );
        }
    }

    fn heap_panel(&mut self, ui: &mut Ui, live: bool) {
        self.load_heap_table();
        egui::ScrollArea::vertical()
            .id_salt("heap-panel")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let Some(last) = self.heap.last() else {
                    ui.add_space(16.0);
                    let text = if live {
                        "No heap snapshots yet. Poll heap (or Snapshot) to chart growth; \
                         Check leaks runs `leaks` once."
                    } else {
                        "No heap snapshots were recorded in this session."
                    };
                    ui.label(RichText::new(text).weak());
                    self.leaks_and_sites(ui);
                    return;
                };
                let fmt = |v: Option<u64>| v.map(human_bytes).unwrap_or_else(|| "-".into());
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("footprint {}", fmt(last.physical_footprint)));
                    if last.footprint_peak.is_some() {
                        ui.label(format!("(peak {})", fmt(last.footprint_peak)));
                    }
                    if last.malloc_bytes.is_some() {
                        ui.separator();
                        ui.label(format!(
                            "malloc {} in {} blocks",
                            fmt(last.malloc_bytes),
                            last.malloc_count
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "-".into())
                        ));
                    }
                    if let Some(js) = &last.js_heap {
                        ui.separator();
                        ui.label(format!(
                            "JS heap {} of {}",
                            human_bytes(js.used_bytes),
                            human_bytes(js.total_bytes)
                        ));
                    }
                    ui.separator();
                    ui.label(format!("{} snapshots", self.heap.len()));
                });
                let g = &self.growth;
                if g.points.len() >= 2 {
                    let mut parts = Vec::new();
                    if let Some(d) = g.malloc_delta {
                        parts.push(format!("malloc {}", signed_bytes(d)));
                    }
                    if let Some(d) = g.footprint_delta {
                        parts.push(format!("footprint {}", signed_bytes(d)));
                    }
                    if let Some(d) = g.js_heap_delta {
                        parts.push(format!("JS heap {}", signed_bytes(d)));
                    }
                    let rate = g
                        .bytes_per_sec
                        .map(|r| format!(" · trend {}/s", signed_bytes(r.round() as i64)))
                        .unwrap_or_default();
                    let growing = g.bytes_per_sec.is_some_and(|r| r > 1024.0);
                    let text = format!(
                        "over {}: {}{rate}",
                        human_duration(g.span_ms),
                        parts.join(", ")
                    );
                    if growing {
                        ui.colored_label(Tone::Warn.of(ui), text);
                    } else {
                        ui.label(text);
                    }
                }
                heap_chart(ui, &self.growth);
                for n in &last.notes {
                    ui.label(RichText::new(n).weak());
                }
                if let Some(py) = &last.python {
                    python_heap(ui, py);
                }
                ui.add_space(6.0);
                egui::CollapsingHeader::new(format!(
                    "Live heap by type ({})",
                    self.heap_types.len()
                ))
                .id_salt("heap-types")
                .default_open(true)
                .show(ui, |ui| {
                    ui.set_min_height(260.0);
                    self.heap_types.show(ui, "heap-types-table");
                });
                if !last.size_classes.is_empty() {
                    egui::CollapsingHeader::new("Allocation sizes")
                        .id_salt("size-classes")
                        .show(ui, |ui| {
                            egui::Grid::new("size-grid").striped(true).show(ui, |ui| {
                                ui.strong("size");
                                ui.strong("blocks");
                                ui.end_row();
                                for c in &last.size_classes {
                                    ui.label(human_bytes(c.size));
                                    ui.label(c.count.to_string());
                                    ui.end_row();
                                }
                            });
                        });
                }
                if !last.zones.is_empty() || !last.regions.is_empty() {
                    egui::CollapsingHeader::new("Malloc zones and memory regions")
                        .id_salt("zones")
                        .show(ui, |ui| {
                            egui::Grid::new("zone-grid").striped(true).show(ui, |ui| {
                                for h in [
                                    "zone",
                                    "virtual",
                                    "resident",
                                    "dirty",
                                    "blocks",
                                    "allocated",
                                    "frag",
                                ] {
                                    ui.strong(h);
                                }
                                ui.end_row();
                                for z in &last.zones {
                                    ui.label(&z.name);
                                    ui.label(human_bytes(z.virtual_bytes));
                                    ui.label(human_bytes(z.resident_bytes));
                                    ui.label(human_bytes(z.dirty_bytes));
                                    ui.label(z.allocations.to_string());
                                    ui.label(human_bytes(z.allocated_bytes));
                                    ui.label(format!("{}%", z.frag_percent));
                                    ui.end_row();
                                }
                            });
                            ui.add_space(6.0);
                            egui::Grid::new("region-grid").striped(true).show(ui, |ui| {
                                for h in ["region", "virtual", "resident", "dirty", "count"] {
                                    ui.strong(h);
                                }
                                ui.end_row();
                                for r in &last.regions {
                                    ui.label(&r.name);
                                    ui.label(human_bytes(r.virtual_bytes));
                                    ui.label(human_bytes(r.resident_bytes));
                                    ui.label(human_bytes(r.dirty_bytes));
                                    ui.label(r.regions.to_string());
                                    ui.end_row();
                                }
                            });
                        });
                }
                self.leaks_and_sites(ui);
            });
    }

    fn leaks_and_sites(&mut self, ui: &mut Ui) {
        if let Some(l) = &self.leaks {
            let title = format!(
                "Leaks at {}: {} ({} block{})",
                clock_secs(l.ts_ms),
                human_bytes(l.leaked_bytes),
                l.leak_count,
                if l.leak_count == 1 { "" } else { "s" }
            );
            let tone = if l.leak_count > 0 {
                Tone::Warn
            } else {
                Tone::Good
            };
            egui::CollapsingHeader::new(RichText::new(title).color(tone.of(ui)))
            .id_salt("leaks")
            .default_open(l.leak_count > 0)
            .show(ui, |ui| {
                if !l.has_stacks && l.leak_count > 0 {
                    ui.label(
                        RichText::new(
                            "No allocation stacks: start the program with `earwig run --malloc-stacks` \
                             to see where leaked blocks were allocated.",
                        )
                        .weak(),
                    );
                }
                for (i, g) in l.groups.iter().enumerate() {
                    let head = format!(
                        "{} × {} ({}) {}",
                        g.count,
                        human_bytes(g.size),
                        human_bytes(g.bytes),
                        g.name
                    );
                    if g.stack.is_empty() {
                        ui.add(egui::Label::new(RichText::new(head).monospace()).truncate());
                    } else {
                        // A collapsing header never wraps or truncates its
                        // title, so cut it to the width here (full on hover).
                        let font = egui::TextStyle::Monospace.resolve(ui.style());
                        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'M')).max(1.0);
                        let room = ui.available_width() - ui.spacing().indent - 8.0;
                        let fit = ((room / char_w).floor() as usize).max(16);
                        let short = if head.chars().count() > fit {
                            let cut: String = head.chars().take(fit - 1).collect();
                            format!("{cut}\u{2026}")
                        } else {
                            head.clone()
                        };
                        egui::CollapsingHeader::new(RichText::new(short).monospace())
                            .id_salt(("leak", i))
                            .show(ui, |ui| {
                                ui.label(RichText::new(stack_text(&g.stack)).monospace().small());
                            })
                            .header_response
                            .on_hover_text(head);
                    }
                }
                for n in &l.notes {
                    ui.label(RichText::new(n).weak());
                }
            });
        }
        if let Some(a) = &self.alloc {
            let title = format!(
                "Allocation sites at {}: {} live in {} blocks",
                clock_secs(a.ts_ms),
                human_bytes(a.total_bytes),
                a.total_count
            );
            egui::CollapsingHeader::new(title)
                .id_salt("alloc-sites")
                .default_open(true)
                .show(ui, |ui| {
                    for n in &a.notes {
                        ui.label(RichText::new(n).weak());
                    }
                    ui.set_min_height(240.0);
                    self.alloc_sites.show(ui, "alloc-sites-table");
                });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, session: &Session) {
        self.controls(ui, session);
        self.summary(ui);
        ui.horizontal_wrapped(|ui| {
            for (t, name) in [
                (ProfileTab::Functions, "Functions"),
                (ProfileTab::Modules, "Modules"),
                (ProfileTab::CallTree, "Call tree"),
                (ProfileTab::Flame, "Flame graph"),
                (ProfileTab::Heap, "Heap"),
            ] {
                ui.selectable_value(&mut self.tab, t, name);
            }
            if matches!(self.tab, ProfileTab::Functions | ProfileTab::CallTree)
                && ui
                    .checkbox(&mut self.hide_waiting, "Hide waiting")
                    .on_hover_text("leave out time threads spent blocked (sleep, I/O, locks)")
                    .changed()
            {
                self.loaded = None;
            }
            if self.tab == ProfileTab::Modules {
                ui.separator();
                ui.radio_value(&mut self.by_image, false, "by module path")
                    .on_hover_text("Rust/C++ namespaces from symbol names, else the image");
                ui.radio_value(&mut self.by_image, true, "by image");
            }
        });
        ui.separator();
        let live = session.is_running();
        if self.tab == ProfileTab::Heap {
            self.heap_panel(ui, live);
            return;
        }
        if self.profiles.is_empty() {
            ui.add_space(16.0);
            let text = if live {
                "No profile yet. Capture samples the process's stacks for a few seconds \
                 (Python functions through earwig's agent in programs earwig started, \
                 Node's inspector, else /usr/bin/sample) and shows where time goes."
            } else {
                "No profile was recorded in this session."
            };
            ui.label(RichText::new(text).weak());
            return;
        }
        self.load_tables();
        match self.tab {
            ProfileTab::Functions => self.functions.show(ui, "profile-functions"),
            ProfileTab::Modules => {
                if self.by_image {
                    self.images.show(ui, "profile-images")
                } else {
                    self.modules.show(ui, "profile-modules")
                }
            }
            ProfileTab::CallTree => {
                let hide = self.hide_waiting;
                if let Some(p) = self.current() {
                    match &p.call_tree {
                        Some(t) => call_tree(ui, t, p.sample_count, hide),
                        None => {
                            ui.label("this profile has no call tree");
                        }
                    }
                }
            }
            ProfileTab::Flame => {
                let Some(i) = self.current_index() else {
                    return;
                };
                let key = {
                    let p = &self.profiles[i];
                    p.id ^ (p.ts_ms << 16) ^ i as u64
                };
                let ProfileView {
                    flame, profiles, ..
                } = self;
                if let Some(t) = &profiles[i].call_tree {
                    flame.show(ui, t, key);
                } else {
                    ui.label("this profile has no call tree");
                }
            }
            ProfileTab::Heap => {}
        }
    }
}
