//! The window's memory over weeks: the fonts a row's glyphs make the
//! shapers load (`fallback`), and what `Renderer::sweep` lets go of a day
//! after its last use.

use super::*;
use std::time::Duration;

/// A family every Mac has, with the gaps the trap clusters need.
const FAMILY: &str = "Menlo";

/// Clusters that sent cosmic-text through every installed face of a
/// style, loading each for good in every worker's `FontSystem`: a
/// cluster only a regular or upright face has, asked for in bold or
/// italic, a Nerd Font icon Menlo lacks, and a codepoint no font has.
const TRAPS: &[(&str, bool, bool)] = &[
    ("😀", true, false),
    ("🤖", true, false),
    ("漢", false, true),
    ("⎯", false, true),
    ("\u{f101}", false, false),
    ("\u{f101}", true, false),
    ("\u{0378}", false, false),
];

/// A row with every trap as a cell of its own span, between ASCII words,
/// shaped as `update_pane` builds rows.
fn trap_row() -> (String, Vec<SpanEntry>, Vec<CellRange>) {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut cells = Vec::new();
    let mut push = |s: &str, bold: bool, italic: bool, cols: u8| {
        let start = text.len();
        for ch in s.chars() {
            let at = text.len() as u32;
            text.push(ch);
            cells.push(CellRange {
                start: at,
                end: text.len() as u32,
                cols,
            });
        }
        spans.push(SpanEntry {
            range: start..text.len(),
            color: [200, 200, 200],
            bold,
            italic,
        });
    };
    for (i, (s, bold, italic)) in TRAPS.iter().enumerate() {
        push(&format!("w{i} "), false, false, 1);
        push(s, *bold, *italic, 2);
    }
    push(" end", false, false, 1);
    (text, spans, cells)
}

fn shaper(family: &str) -> RowShaper<'_> {
    RowShaper {
        family,
        slant: italic_style(family),
        default_color: [200, 200, 200],
        cell_width: 8.4,
        font_size: 14.0,
        line_height: 18.0,
        snap: true,
    }
}

#[cfg(target_os = "macos")]
#[test]
fn no_cluster_of_a_row_sends_cosmic_text_through_every_face() {
    // A piece shaped with attrs whose own face has every glyph never
    // reaches cosmic-text's fallback, let alone its walk through every
    // face. Before `pick_fonts`, a bold emoji's piece asked Menlo Bold,
    // which has no emoji.
    let fonts = font_db(FAMILY);
    let (text, spans, cells) = trap_row();
    let sh = shaper(FAMILY);
    let row = sh.pick_fonts(&text, &spans, &cells);
    let mut fs = fonts.font_system();
    for (range, attrs) in &row.pieces {
        let piece = &row.text[range.clone()];
        if piece.trim().is_empty() {
            continue;
        }
        // Every glyph from a face of the family, weight and style the
        // attrs name: cosmic-text's first match, so no fallback ran.
        let Family::Name(family) = attrs.family else {
            panic!("rows name their family");
        };
        let glyphs = fallback::shape(&mut fs, piece, *attrs);
        let named = |id| {
            fs.db().face(id).is_some_and(|f| {
                f.families.iter().any(|(n, _)| n == family)
                    && f.weight == attrs.weight
                    && f.style == attrs.style
            })
        };
        assert!(
            glyphs.iter().all(|(f, g)| *g != 0 && named(*f)),
            "{piece:?} ({family}, weight {:?}, style {:?}) needs a fallback: {glyphs:?}",
            attrs.weight,
            attrs.style,
        );
    }
    // The pieces cover the text end to end, in order.
    let mut at = 0;
    for (range, _) in &row.pieces {
        assert_eq!(
            range.start,
            at,
            "{:?}",
            row.pieces.iter().map(|p| &p.0).collect::<Vec<_>>()
        );
        at = range.end;
    }
    assert_eq!(at, row.text.len());
    // The cells still cover the text and each still has its columns.
    assert_eq!(row.cells.len(), cells.len());
    assert_eq!(
        row.cells.last().map(|c| c.end as usize),
        Some(row.text.len())
    );
    assert!(
        row.cells
            .iter()
            .zip(cells.iter())
            .all(|(a, b)| a.cols == b.cols)
    );
    // What no font has is drawn as the replacement character, and what
    // only an upright face has is drawn upright, not as a box.
    assert!(row.text.contains('\u{FFFD}') && !row.text.contains('\u{0378}'));
    assert!(row.text.contains('漢') && row.text.contains('😀'));
}

#[cfg(target_os = "macos")]
#[test]
fn a_bold_italic_cluster_only_upright_faces_have_is_drawn_bold() {
    // No installed face has 漢 slanted; bold upright ones do (PingFang,
    // Hiragino). Dropping the weight with the slant drew bold-italic CJK
    // as regular next to bold Latin.
    let sh = shaper(FAMILY);
    let text = "a漢b";
    let cells: Vec<CellRange> = [(0, 1, 1), (1, 4, 2), (4, 5, 1)]
        .into_iter()
        .map(|(start, end, cols)| CellRange { start, end, cols })
        .collect();
    let spans = [SpanEntry {
        range: 0..text.len(),
        color: [200, 200, 200],
        bold: true,
        italic: true,
    }];
    let row = sh.pick_fonts(text, &spans, &cells);
    let (_, attrs) = row
        .pieces
        .iter()
        .find(|(r, _)| &row.text[r.clone()] == "漢")
        .expect("漢 has a piece of its own");
    assert_eq!(attrs.style, Style::Normal);
    assert!(
        attrs.weight >= Weight::SEMIBOLD,
        "漢 drawn at weight {:?}",
        attrs.weight
    );
}

#[cfg(target_os = "macos")]
pub(super) fn heap_in_use() -> usize {
    #[repr(C)]
    #[derive(Default)]
    struct MallocStats {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut MallocStats);
    }
    let mut m = MallocStats::default();
    // SAFETY: a null zone sums every zone into `m`, which outlives the call.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut m) };
    m.size_in_use
}

/// Shapes the trap row on every rayon worker, as frames do, and prints
/// how much heap that kept. Run alone by the test below, in a process of
/// its own so no other test's allocations count.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "run by trap_rows_cost_the_workers_megabytes_not_hundreds"]
fn trap_row_heap_growth() {
    let _ = font_db(FAMILY);
    prewarm_font_systems(FAMILY, italic_style(FAMILY));
    let (text, spans, cells) = trap_row();
    let shape_everywhere = || {
        rayon::broadcast(|_| {
            with_thread_font_system(|fs| {
                let mut buffer = Buffer::new(fs, Metrics::new(14.0, 18.0));
                buffer.set_size(fs, Some(4000.0), None);
                shaper(FAMILY).shape(fs, &mut buffer, &text, &spans, &cells);
            })
        });
    };
    // The first pass resolves the picks (a scratch system walks once and
    // is dropped); what stays after it and a few more is the cost.
    shape_everywhere();
    let before = heap_in_use();
    for _ in 0..3 {
        shape_everywhere();
    }
    let after = heap_in_use();
    let t = std::time::Instant::now();
    shape_everywhere();
    println!(
        "PLY_TRAP_ROW kept_mb={:.1} after_first_mb={:.1} workers={} reshape_us={}",
        after.saturating_sub(before) as f64 / 1048576.0,
        before as f64 / 1048576.0,
        rayon::current_num_threads(),
        t.elapsed().as_micros(),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn trap_rows_cost_the_workers_megabytes_not_hundreds() {
    // Each worker used to load every face of each trap's style: ~10 MB
    // for regular, ~40 MB for bold, ~85 MB for italic, per worker, kept
    // for the life of the window (650 MB on a 10-core Mac), and reshaping
    // such a row walked them all again (~40 ms a row per worker).
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "render::memory_tests::trap_row_heap_growth",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .expect("run the measurement");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find_map(|l| l.find("PLY_TRAP_ROW").map(|i| &l[i..]))
        .unwrap_or_else(|| {
            panic!(
                "no measurement: {text}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
    let field = |name: &str| -> f64 {
        line.split_whitespace()
            .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("no {name} in {line}"))
    };
    eprintln!("{line}");
    assert!(field("after_first_mb") < 160.0, "{line}");
    assert!(field("kept_mb") < 8.0, "{line}");
    assert!(field("reshape_us") < 20_000.0, "{line}");
}

#[test]
fn a_font_pick_unused_for_a_day_is_forgotten_and_a_used_one_stays() {
    let _ = font_db(FAMILY);
    let attrs = Attrs::new().family(Family::Name(FAMILY));
    // Clusters no other test asks for, so a parallel test can't touch them.
    let (old, used) = ("Ѭ", "Ѯ");
    // The picks are one table for the process. A parallel test can empty
    // it under this one: by building a font database, which throws the
    // table away, or by sweeping it with a clock days ahead of this
    // one's. Either loses a pick this test expects kept, once; a sweep
    // that forgets what it should keep loses it on every attempt.
    let attempt = || {
        let t0 = Instant::now();
        fallback::picks_at(&[(old, attrs), (used, attrs)], t0);
        let both = fallback::cached(old, attrs) && fallback::cached(used, attrs);
        fallback::picks_at(&[(used, attrs)], t0 + Duration::from_secs(23 * 3600));
        fallback::sweep(t0 + Duration::from_secs(25 * 3600));
        (
            both,
            fallback::cached(old, attrs),
            fallback::cached(used, attrs),
        )
    };
    let mut seen = attempt();
    for _ in 0..20 {
        if seen.0 && seen.2 {
            break;
        }
        seen = attempt();
    }
    let (both, old_kept, used_kept) = seen;
    assert!(both, "both picks are remembered");
    assert!(!old_kept, "unused for 25 h");
    assert!(used_kept, "used 2 h before the sweep");
}

#[test]
fn row_buffers_of_a_pane_not_drawn_for_a_day_go() {
    let t0 = Instant::now();
    let state = |drawn| PaneRenderState {
        rows: Vec::new(),
        drawn,
        overall_revision: 0,
        last_pane_w_px: 0.0,
    };
    let mut panes: HashMap<PaneId, PaneRenderState> = HashMap::new();
    panes.insert(PaneId(1), state(t0));
    panes.insert(PaneId(2), state(t0 + Duration::from_secs(20 * 3600)));
    retain_used(&mut panes, t0 + Duration::from_secs(25 * 3600), |s| s.drawn);
    assert!(!panes.contains_key(&PaneId(1)));
    assert!(panes.contains_key(&PaneId(2)));
}

#[test]
fn a_picture_texture_not_drawn_for_a_day_goes() {
    // `image_textures` holds `(GpuImage, last drawn)`; a GPU texture
    // can't be made here, so a stand-in rides in its place under the same
    // rule `sweep` applies.
    let t0 = Instant::now();
    let mut textures: HashMap<(PaneId, u32), (&str, Instant)> = HashMap::new();
    textures.insert((PaneId(1), 1), ("off screen", t0));
    textures.insert(
        (PaneId(1), 2),
        ("on screen", t0 + Duration::from_secs(24 * 3600)),
    );
    retain_used(
        &mut textures,
        t0 + Duration::from_secs(25 * 3600),
        |(_, at)| *at,
    );
    assert_eq!(textures.len(), 1);
    assert!(textures.contains_key(&(PaneId(1), 2)));
}

#[test]
fn renewing_the_font_systems_rebuilds_each_workers_on_its_next_use() {
    let _ = font_db(FAMILY);
    let epoch = || THREAD_FONT_SYSTEM.with(|c| c.borrow().as_ref().map(|(_, e, _)| *e));
    with_thread_font_system(|_| ());
    let before = epoch().expect("built on use");
    renew_font_systems(FAMILY, italic_style(FAMILY));
    // This thread is not a rayon worker: it keeps its old system until
    // it next shapes, and then builds a new one.
    assert_eq!(epoch(), Some(before));
    with_thread_font_system(|_| ());
    assert_eq!(
        epoch(),
        Some(FONT_SYSTEMS_EPOCH.load(AtomicOrdering::SeqCst))
    );
    assert_ne!(epoch(), Some(before));
}
